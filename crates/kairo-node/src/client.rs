//! Background relay worker: owns the WebSocket/TLS transport, reconnect loop,
//! keepalive, outbox delivery, ack handling and observable phone state.

use crate::outbox::{Outbox, PhoneObservation};
use crate::protocol::{DeviceMeta, UplinkMessage};
use anyhow::{anyhow, bail, Context, Result};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashSet, VecDeque};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::runtime::Runtime;
use tokio::sync::watch;
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::WebSocketStream;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const ACK_TIMEOUT: Duration = Duration::from_secs(15);
const RECEIVE_TIMEOUT: Duration = Duration::from_secs(25);
const APP_PING_INTERVAL: Duration = Duration::from_secs(10);
const WORKER_TICK: Duration = Duration::from_millis(100);
const MAX_IN_FLIGHT: usize = 32;

#[derive(Clone, Debug, Default)]
struct RelayConfig {
    endpoint: String,
    token: String,
    enabled: bool,
}

#[derive(Clone, Debug, Default)]
struct LiveStatus {
    connected: bool,
    last_error: Option<String>,
    retry_at_ms: Option<i64>,
    last_connected_at: Option<i64>,
    last_acked_at: Option<i64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RelayStatus {
    pub enabled: bool,
    pub endpoint: String,
    pub has_token: bool,
    pub connected: bool,
    pub last_error: Option<String>,
    pub retry_at_ms: Option<i64>,
    pub last_connected_at: Option<i64>,
    pub last_acked_at: Option<i64>,
    pub pending_count: usize,
    pub pending_events: usize,
    pub pending_bytes: usize,
    pub session_id: String,
    pub device_name: String,
    pub pending_commands: usize,
}

/// A command pushed by the relay server down to the phone and then to the watch.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct DeviceCommand {
    pub id: String,
    pub action: Value,
    #[serde(default, rename = "created_at")]
    pub created_at: Option<i64>,
    #[serde(default, rename = "expires_at")]
    pub expires_at: Option<i64>,
}

#[derive(Default)]
struct CommandMailbox {
    pending: VecDeque<DeviceCommand>,
    active: Option<DeviceCommand>,
    seen: HashSet<String>,
}

impl CommandMailbox {
    fn accept(&mut self, command: DeviceCommand, now_ms: i64) {
        if command.id.is_empty() || command.id.len() > 128 {
            return;
        }
        if self.seen.contains(&command.id) {
            return;
        }
        if command.expires_at.is_some_and(|expires| expires <= now_ms) {
            return;
        }
        if self.seen.len() >= 1024 {
            let keep: HashSet<String> = self
                .pending
                .iter()
                .map(|item| item.id.clone())
                .chain(self.active.iter().map(|item| item.id.clone()))
                .collect();
            self.seen.retain(|id| keep.contains(id));
        }
        self.seen.insert(command.id.clone());
        self.pending.push_back(command);
    }

    fn clear_pending(&mut self) {
        self.pending.clear();
    }

    fn clear_all(&mut self) {
        self.pending.clear();
        self.active = None;
        self.seen.clear();
    }

    fn pending_count(&self) -> usize {
        self.pending.len() + usize::from(self.active.is_some())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ConfigureResult {
    pub status: RelayStatus,
    pub queue_reset: bool,
}

struct Shared {
    outbox: Mutex<Outbox>,
    config: Mutex<RelayConfig>,
    live: Mutex<LiveStatus>,
    device: Mutex<Option<DeviceMeta>>,
    commands: Mutex<CommandMailbox>,
    generation: AtomicU64,
    wake_tx: watch::Sender<u64>,
    wake_counter: AtomicU64,
}

impl Shared {
    fn notify(&self) {
        let value = self.wake_counter.fetch_add(1, Ordering::SeqCst) + 1;
        self.wake_tx.send_replace(value);
    }

    fn config_snapshot(&self) -> (RelayConfig, u64) {
        let config = self.config.lock().unwrap().clone();
        (config, self.generation.load(Ordering::SeqCst))
    }

    fn device_snapshot(&self) -> Option<DeviceMeta> {
        self.device.lock().unwrap().clone()
    }
}

pub struct RelayClient {
    runtime: Option<Runtime>,
    shared: Arc<Shared>,
}

impl RelayClient {
    pub fn new(
        dir: &Path,
        endpoint: &str,
        token: &str,
        enabled: bool,
        now_ms: i64,
    ) -> Result<Self> {
        let endpoint = endpoint.trim().to_owned();
        let token = token.trim().to_owned();
        if !endpoint.is_empty() {
            validate_endpoint(&endpoint)?;
        }
        if enabled && (endpoint.is_empty() || token.is_empty()) {
            bail!("relay endpoint and token are required when enabled");
        }
        let outbox = Outbox::open(dir, &endpoint, now_ms)?;
        let (wake_tx, wake_rx) = watch::channel(0u64);
        let shared = Arc::new(Shared {
            outbox: Mutex::new(outbox),
            config: Mutex::new(RelayConfig {
                endpoint,
                token,
                enabled,
            }),
            live: Mutex::new(LiveStatus::default()),
            device: Mutex::new(None),
            commands: Mutex::new(CommandMailbox::default()),
            generation: AtomicU64::new(1),
            wake_tx,
            wake_counter: AtomicU64::new(0),
        });
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("kairo-node")
            .enable_all()
            .build()
            .context("create relay runtime")?;
        let worker_shared = shared.clone();
        runtime.spawn(async move {
            worker_loop(worker_shared, wake_rx).await;
        });
        Ok(Self {
            runtime: Some(runtime),
            shared,
        })
    }

    pub fn configure(
        &self,
        endpoint: &str,
        token: &str,
        enabled: bool,
        now_ms: i64,
    ) -> Result<ConfigureResult> {
        let _ = now_ms;
        let endpoint = endpoint.trim();
        if !endpoint.is_empty() {
            validate_endpoint(endpoint)?;
        }
        let token = token.trim();
        let mut config = self.shared.config.lock().unwrap();
        let next_endpoint = if endpoint.is_empty() {
            config.endpoint.clone()
        } else {
            endpoint.to_owned()
        };
        if enabled && next_endpoint.is_empty() {
            bail!("relay endpoint is required when enabled");
        }
        if !token.is_empty() {
            config.token = token.to_owned();
        }
        if enabled && config.token.is_empty() {
            bail!("relay token is required when enabled");
        }
        let changed = config.endpoint != next_endpoint
            || config.enabled != enabled
            || !token.is_empty();
        config.endpoint = next_endpoint.clone();
        config.enabled = enabled;

        let queue_reset = if next_endpoint.is_empty() {
            false
        } else {
            self.shared
                .outbox
                .lock()
                .unwrap()
                .set_endpoint(&next_endpoint)?
        };
        {
            let mut live = self.shared.live.lock().unwrap();
            if !enabled {
                live.connected = false;
                live.retry_at_ms = None;
                live.last_error = None;
            } else if changed {
                live.last_error = None;
                live.retry_at_ms = None;
            }
        }
        if changed {
            if queue_reset || !enabled {
                self.shared.commands.lock().unwrap().clear_all();
            }
            self.shared.generation.fetch_add(1, Ordering::SeqCst);
            self.shared.notify();
        }
        drop(config);
        Ok(ConfigureResult {
            status: self.status(),
            queue_reset,
        })
    }

    pub fn set_device(&self, device: Option<DeviceMeta>) {
        let normalized = device.and_then(|mut value| {
            value.display_name = value.display_name.trim().to_owned();
            value.model = value.model.trim().to_owned();
            value.firmware = value.firmware.trim().to_owned();
            (!value.is_empty()).then_some(value)
        });
        *self.shared.device.lock().unwrap() = normalized;
        self.shared.notify();
    }

    pub fn observe_phone(&self, observation: &PhoneObservation) -> Result<bool> {
        let enabled = self.shared.config.lock().unwrap().enabled;
        let device = self.shared.device_snapshot();
        let changed = self.shared.outbox.lock().unwrap().observe_phone(
            observation,
            enabled,
            device.as_ref(),
            now_ms(),
        )?;
        if changed {
            self.shared.notify();
        }
        Ok(changed)
    }

    pub fn enqueue_event(&self, name: &str, data: serde_json::Value) -> Result<bool> {
        let enabled = self.shared.config.lock().unwrap().enabled;
        if !enabled {
            return Ok(false);
        }
        self.shared
            .outbox
            .lock()
            .unwrap()
            .enqueue_event(name, data, "android", now_ms())?;
        self.shared.notify();
        Ok(true)
    }

    /// Returns the command currently being delivered to the watch, queuing the
    /// next pending server command when none is active. The command stays
    /// active until acknowledged through `ack_command`.
    pub fn next_command(&self) -> Option<DeviceCommand> {
        let now = now_ms();
        let mut mailbox = self.shared.commands.lock().unwrap();
        if mailbox.active.is_none() {
            while let Some(command) = mailbox.pending.pop_front() {
                if command.expires_at.is_some_and(|expires| expires <= now) {
                    continue;
                }
                log::info!("relay accepted command id={}", command.id);
                mailbox.active = Some(command);
                break;
            }
        }
        mailbox.active.clone()
    }

    /// Completes the active command and queues a durable `cmd_ack` uplink.
    pub fn ack_command(
        &self,
        cmd_id: &str,
        ok: bool,
        error: Option<String>,
        rtt_ms: Option<i64>,
    ) -> Result<bool> {
        let mut mailbox = self.shared.commands.lock().unwrap();
        if mailbox.active.as_ref().map(|command| command.id.as_str()) != Some(cmd_id) {
            return Ok(false);
        }
        mailbox.active.take();
        drop(mailbox);
        self.shared
            .outbox
            .lock()
            .unwrap()
            .enqueue_cmd_ack(cmd_id, ok, error, rtt_ms, now_ms())?;
        self.shared.notify();
        Ok(true)
    }

    pub fn status(&self) -> RelayStatus {
        let config = self.shared.config.lock().unwrap().clone();
        let device_name = self
            .shared
            .device
            .lock()
            .unwrap()
            .as_ref()
            .map(|device| device.display_name.clone())
            .unwrap_or_default();
        let queue = self.shared.outbox.lock().unwrap().status();
        let live = self.shared.live.lock().unwrap().clone();
        let pending_commands = self.shared.commands.lock().unwrap().pending_count();
        RelayStatus {
            enabled: config.enabled,
            endpoint: config.endpoint,
            has_token: !config.token.is_empty(),
            connected: live.connected,
            last_error: live.last_error,
            retry_at_ms: live.retry_at_ms,
            last_connected_at: live.last_connected_at,
            last_acked_at: live.last_acked_at,
            pending_count: queue.pending_count,
            pending_events: queue.pending_events,
            pending_bytes: queue.pending_bytes,
            session_id: queue.session_id,
            device_name,
            pending_commands,
        }
    }

    pub fn shutdown(&self) {
        self.shared.generation.fetch_add(1, Ordering::SeqCst);
        self.shared.notify();
    }
}

impl Drop for RelayClient {
    fn drop(&mut self) {
        self.shared.generation.fetch_add(1, Ordering::SeqCst);
        self.shared.notify();
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

fn validate_endpoint(endpoint: &str) -> Result<()> {
    let url = url::Url::parse(endpoint).context("parse relay endpoint")?;
    if !matches!(url.scheme(), "ws" | "wss") {
        bail!("relay endpoint must use ws:// or wss://");
    }
    if url.host_str().is_none() {
        bail!("relay endpoint is missing a host");
    }
    Ok(())
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn short_error(error: &anyhow::Error) -> String {
    let text = error.to_string();
    let trimmed = text.trim();
    if trimmed.chars().count() > 300 {
        let mut short: String = trimmed.chars().take(300).collect();
        short.push('…');
        short
    } else if trimmed.is_empty() {
        "relay error".to_owned()
    } else {
        trimmed.to_owned()
    }
}

async fn worker_loop(shared: Arc<Shared>, mut wake: watch::Receiver<u64>) {
    let mut backoff_secs = 1i64;
    loop {
        // Mark current wake value as seen before deciding whether to connect,
        // so a config/queue change during setup still wakes the select below.
        let _ = *wake.borrow_and_update();
        let (config, generation) = shared.config_snapshot();
        if !config.enabled || config.endpoint.is_empty() || config.token.is_empty() {
            {
                let mut live = shared.live.lock().unwrap();
                live.connected = false;
                live.retry_at_ms = None;
            }
            let _ = wake.changed().await;
            backoff_secs = 1;
            continue;
        }
        {
            let mut live = shared.live.lock().unwrap();
            live.connected = false;
            live.retry_at_ms = None;
        }

        let connect = tokio::time::timeout(
            CONNECT_TIMEOUT,
            connect_ws(&config.endpoint, &config.token),
        )
        .await;
        let mut ws = match connect {
            Ok(Ok(ws)) => ws,
            Ok(Err(error)) => {
                let message = short_error(&error);
                log::warn!("relay connect failed: {message}");
                if !record_failure_and_wait(
                    &shared,
                    &mut wake,
                    generation,
                    message,
                    &mut backoff_secs,
                )
                .await
                {
                    continue;
                }
                continue;
            }
            Err(_) => {
                let message = "relay connect timed out".to_owned();
                log::warn!("{message}");
                let _ = record_failure_and_wait(
                    &shared,
                    &mut wake,
                    generation,
                    message,
                    &mut backoff_secs,
                )
                .await;
                continue;
            }
        };

        if shared.generation.load(Ordering::SeqCst) != generation {
            continue;
        }
        {
            let mut live = shared.live.lock().unwrap();
            live.connected = true;
            live.last_error = None;
            live.retry_at_ms = None;
            live.last_connected_at = Some(now_ms());
        }
        backoff_secs = 1;
        log::info!("relay connected to {}", config.endpoint);
        let device = shared.device_snapshot();
        if let Err(error) = shared
            .outbox
            .lock()
            .unwrap()
            .ensure_baseline(true, device.as_ref(), now_ms())
        {
            log::warn!("relay baseline failed: {error}");
        }

        let result = run_connected(&shared, &mut ws, &mut wake, generation).await;
        {
            let mut live = shared.live.lock().unwrap();
            live.connected = false;
        }
        if shared.generation.load(Ordering::SeqCst) != generation {
            backoff_secs = 1;
            continue;
        }
        let message = match result {
            Ok(()) => "relay connection closed".to_owned(),
            Err(error) => short_error(&error),
        };
        log::warn!("relay disconnected: {message}");
        if !record_failure_and_wait(
            &shared,
            &mut wake,
            generation,
            message,
            &mut backoff_secs,
        )
        .await
        {
            continue;
        }
    }
}

async fn record_failure_and_wait(
    shared: &Arc<Shared>,
    wake: &mut watch::Receiver<u64>,
    generation: u64,
    message: String,
    backoff_secs: &mut i64,
) -> bool {
    let delay = Duration::from_secs((*backoff_secs).max(1) as u64);
    {
        let mut live = shared.live.lock().unwrap();
        live.connected = false;
        live.last_error = Some(message);
        live.retry_at_ms = Some(now_ms() + delay.as_millis() as i64);
    }
    *backoff_secs = ((*backoff_secs).max(1) * 2).min(15);
    let deadline = Instant::now() + delay;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return shared.generation.load(Ordering::SeqCst) == generation;
        }
        tokio::select! {
            _ = tokio::time::sleep(remaining) => {
                return shared.generation.load(Ordering::SeqCst) == generation;
            }
            changed = wake.changed() => {
                if changed.is_err() {
                    return false;
                }
                if shared.generation.load(Ordering::SeqCst) != generation {
                    return false;
                }
            }
        }
    }
}

async fn connect_ws(
    endpoint: &str,
    token: &str,
) -> Result<
    WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
> {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let mut request = endpoint
        .into_client_request()
        .context("build relay websocket request")?;
    let authorization = http::HeaderValue::from_str(&format!("Bearer {token}"))
        .context("invalid relay token header")?;
    request.headers_mut().insert("Authorization", authorization);
    let (ws, _response) = tokio_tungstenite::connect_async(request)
        .await
        .context("relay websocket handshake")?;
    Ok(ws)
}

#[derive(Deserialize)]
struct ServerFrame {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    seq: i64,
    #[serde(default)]
    ok: Option<bool>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    command: Option<DeviceCommand>,
}

async fn run_connected<S>(
    shared: &Arc<Shared>,
    ws: &mut WebSocketStream<S>,
    wake: &mut watch::Receiver<u64>,
    generation: u64,
) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    // Wait for the server's connected frame before sending uplinks.
    let ready_deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let remaining = ready_deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            bail!("relay connected frame timed out");
        }
        tokio::select! {
            _ = wake.changed() => {
                if shared.generation.load(Ordering::SeqCst) != generation {
                    return Ok(());
                }
            }
            frame = tokio::time::timeout(remaining, ws.next()) => {
                let frame = frame.map_err(|_| anyhow!("relay connected frame timed out"))?;
                match frame {
                    None => bail!("relay connection closed during handshake"),
                    Some(Err(error)) => return Err(error).context("relay websocket read"),
                    Some(Ok(Message::Text(text))) => {
                        match serde_json::from_str::<ServerFrame>(text.as_str()) {
                            Ok(server) if server.kind == "connected" => break,
                            Ok(server) => bail!("unexpected relay frame before connected: {}", server.kind),
                            Err(error) => bail!("invalid relay connected frame: {error}"),
                        }
                    }
                    Some(Ok(Message::Ping(payload))) => {
                        ws.send(Message::Pong(payload)).await.context("relay pong")?;
                    }
                    Some(Ok(Message::Close(_))) => bail!("relay connection closed during handshake"),
                    Some(Ok(_)) => {}
                }
            }
        }
    }

    // The server replays unacknowledged commands on reconnect; drop anything
    // queued from the previous socket so only fresh server frames are handled.
    shared.commands.lock().unwrap().clear_pending();

    let mut last_rx = Instant::now();
    let mut last_ping = Instant::now();
    let mut in_flight: VecDeque<(i64, Instant)> = VecDeque::new();
    let mut last_sent_seq: i64 = 0;
    let mut tick = tokio::time::interval(WORKER_TICK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        if shared.generation.load(Ordering::SeqCst) != generation {
            return Ok(());
        }
        if last_rx.elapsed() >= RECEIVE_TIMEOUT {
            bail!("relay connection timed out");
        }
        if let Some((seq, sent_at)) = in_flight.front() {
            if sent_at.elapsed() >= ACK_TIMEOUT {
                bail!("relay ack timed out for seq {seq}");
            }
        }
        // Keep a bounded pipeline of unacknowledged messages in flight so WAN RTT
        // does not serialize telemetry updates behind one-at-a-time ACKs.
        if in_flight.len() < MAX_IN_FLIGHT {
            let device = shared.device_snapshot();
            let next: Vec<UplinkMessage> = {
                let mut outbox = shared.outbox.lock().unwrap();
                outbox.next_to_send_after(
                    last_sent_seq,
                    device.as_ref(),
                    MAX_IN_FLIGHT - in_flight.len(),
                )?
            };
            for message in next {
                let text = serde_json::to_string(&message).context("encode relay message")?;
                ws.send(Message::Text(text.into()))
                    .await
                    .context("relay websocket send")?;
                last_sent_seq = message.seq;
                in_flight.push_back((message.seq, Instant::now()));
                log::debug!("relay sent seq={} kind={}", message.seq, message.kind);
            }
        }
        if last_ping.elapsed() >= APP_PING_INTERVAL {
            let ping = json!({"type": "ping", "seq": 0}).to_string();
            ws.send(Message::Text(ping.into()))
                .await
                .context("relay ping send")?;
            last_ping = Instant::now();
        }

        tokio::select! {
            biased;
            changed = wake.changed() => {
                if changed.is_err() {
                    return Ok(());
                }
                if shared.generation.load(Ordering::SeqCst) != generation {
                    return Ok(());
                }
            }
            _ = tick.tick() => {
                // Re-check timeouts and queue at the top of the loop.
            }
            frame = ws.next() => {
                match frame {
                    None => return Ok(()),
                    Some(Err(error)) => return Err(error).context("relay websocket read"),
                    Some(Ok(message)) => match message {
                        Message::Text(text) => {
                            last_rx = Instant::now();
                            let parsed = serde_json::from_str::<ServerFrame>(text.as_str());
                            match parsed {
                                Ok(server) => {
                                    match server.kind.as_str() {
                                        "ack" => {
                                            let seq = server.seq;
                                            let was_in_flight = seq > 0
                                                && in_flight.iter().any(|(value, _)| *value == seq);
                                            if was_in_flight {
                                                in_flight.retain(|(value, _)| *value != seq);
                                                if server.ok == Some(false) {
                                                    let message = server.error.unwrap_or_else(|| "server rejected message".to_owned());
                                                    {
                                                        let mut outbox = shared.outbox.lock().unwrap();
                                                        outbox.reject(seq)?;
                                                    }
                                                    let mut live = shared.live.lock().unwrap();
                                                    live.last_error = Some(format!("服务器拒绝 seq {seq}: {message}"));
                                                } else {
                                                    {
                                                        let mut outbox = shared.outbox.lock().unwrap();
                                                        outbox.acknowledge(seq)?;
                                                    }
                                                    let mut live = shared.live.lock().unwrap();
                                                    live.last_acked_at = Some(now_ms());
                                                    live.last_error = None;
                                                }
                                            }
                                        }
                                        "error" => {
                                            let seq = server.seq;
                                            let message = server.error.unwrap_or_else(|| "server error".to_owned());
                                            let was_in_flight = seq > 0
                                                && in_flight.iter().any(|(value, _)| *value == seq);
                                            if was_in_flight {
                                                in_flight.retain(|(value, _)| *value != seq);
                                                {
                                                    let mut outbox = shared.outbox.lock().unwrap();
                                                    outbox.reject(seq)?;
                                                }
                                                let mut live = shared.live.lock().unwrap();
                                                live.last_error = Some(format!("服务器拒绝 seq {seq}: {message}"));
                                            } else if seq == 0 {
                                                return Err(anyhow!("relay server error: {message}"));
                                            } else {
                                                log::warn!("relay server error seq={seq}: {message}");
                                                let mut live = shared.live.lock().unwrap();
                                                live.last_error = Some(format!("服务器错误 seq {seq}: {message}"));
                                            }
                                        }
                                        "command" => {
                                            if let Some(command) = server.command {
                                                let now = now_ms();
                                                shared
                                                    .commands
                                                    .lock()
                                                    .unwrap()
                                                    .accept(command, now);
                                            }
                                        }
                                        "connected" | "pong" => {}
                                        other => {
                                            log::debug!("relay ignored server message type={other}");
                                        }
                                    }
                                }
                                Err(error) => {
                                    log::warn!("relay invalid server frame: {error}");
                                }
                            }
                        }
                        Message::Ping(payload) => {
                            last_rx = Instant::now();
                            ws.send(Message::Pong(payload)).await.context("relay pong")?;
                        }
                        Message::Pong(_) => {
                            last_rx = Instant::now();
                        }
                        Message::Close(_) => return Ok(()),
                        Message::Binary(_) | Message::Frame(_) => {}
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::net::TcpListener;
    use std::time::SystemTime;
    use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let stamp = SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "kairo-node-client-{name}-{}-{stamp}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn wait_until(timeout: Duration, mut check: impl FnMut() -> bool) {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if check() {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("condition not reached within {timeout:?}");
    }

    #[test]
    fn config_reset_validation_and_status() {
        let dir = temp_dir("config");
        let client = RelayClient::new(&dir, "", "", false, 1_000).unwrap();
        assert!(!client.status().enabled);
        assert!(!client.status().has_token);
        assert!(client.configure("http://bad.example/ws", "tok", true, 1_000).is_err());
        assert!(client.configure("ws://127.0.0.1:1/ws/device", "", true, 1_000).is_err());
        let result = client.configure("wss://relay.example/ws/device", "secret", false, 1_000).unwrap();
        assert!(!result.queue_reset);
        assert!(!result.status.enabled);
        assert!(result.status.has_token);
        assert_eq!(result.status.endpoint, "wss://relay.example/ws/device");
        // Token is retained when the empty field is submitted.
        let result = client.configure("wss://relay.example/ws/device", "", false, 1_000).unwrap();
        assert!(!result.queue_reset);
        // Changing endpoint resets the queue.
        let mut state_fields = BTreeMap::new();
        state_fields.insert("battery_pct".to_owned(), serde_json::json!(55));
        client
            .shared
            .outbox
            .lock()
            .unwrap()
            .enqueue_telemetry_fields(state_fields, BTreeMap::new(), "android", 1_000, None, 1_000)
            .unwrap();
        let result = client.configure("ws://127.0.0.1:1/ws/other", "", false, 1_000).unwrap();
        assert!(result.queue_reset);
        assert_eq!(result.status.pending_count, 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn uploads_events_and_telemetry_with_bearer_and_removes_acked() {
        let dir = temp_dir("upload");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let server = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async move {
                let listener = tokio::net::TcpListener::from_std(listener).unwrap();
                let (stream, _) = listener.accept().await.unwrap();
                let mut header_ok = false;
                let mut ws = tokio_tungstenite::accept_hdr_async(
                    stream,
                    |request: &Request, response: Response| {
                        header_ok = request
                            .headers()
                            .get("authorization")
                            .and_then(|value| value.to_str().ok())
                            == Some("Bearer secret");
                        Ok(response)
                    },
                )
                .await
                .unwrap();
                assert!(header_ok, "missing bearer token");
                ws.send(Message::Text(
                    json!({"type": "connected", "ok": true, "online": true})
                        .to_string()
                        .into(),
                ))
                .await
                .unwrap();
                let mut seqs = Vec::new();
                let mut kinds = Vec::new();
                let mut names = Vec::new();
                let mut battery = Vec::new();
                // Read until we have 4 uplinks: two events + snapshot + update.
                while kinds.len() < 4 {
                    let frame = tokio::time::timeout(Duration::from_secs(5), ws.next())
                        .await
                        .expect("server read timeout")
                        .unwrap()
                        .unwrap();
                    if let Message::Text(text) = frame {
                        let value: serde_json::Value = serde_json::from_str(text.as_str()).unwrap();
                        let kind = value["type"].as_str().unwrap().to_owned();
                        if kind == "ping" || kind == "keepalive" {
                            continue;
                        }
                        let seq = value["seq"].as_i64().unwrap();
                        seqs.push(seq);
                        kinds.push(kind.clone());
                        if kind == "event" {
                            names.push(value["name"].as_str().unwrap().to_owned());
                        }
                        if let Some(value) = value.pointer("/state/battery_pct/value") {
                            battery.push(value.as_f64().unwrap());
                        }
                        let ack = if kind == "event" || kind == "snapshot" || kind == "update" {
                            json!({"type": "ack", "seq": seq, "ok": true, "session_id": value["session_id"]})
                        } else {
                            json!({"type": "ack", "seq": seq, "ok": true})
                        };
                        ws.send(Message::Text(ack.to_string().into())).await.unwrap();
                    }
                }
                // Keep the socket open long enough for the client to process acks.
                tokio::time::sleep(Duration::from_millis(600)).await;
                (seqs, kinds, names, battery)
            })
        });

        let endpoint = format!("ws://127.0.0.1:{port}/ws/device");
        let client = RelayClient::new(&dir, &endpoint, "secret", true, 1_000).unwrap();
        let mut observation = PhoneObservation {
            ble_connected: true,
            authenticated: true,
            battery_pct: Some(80.0),
            charging: Some(false),
            ..Default::default()
        };
        wait_until(Duration::from_secs(5), || client.status().connected);
        client.observe_phone(&observation).unwrap();
        wait_until(Duration::from_secs(5), || {
            client.status().last_acked_at.is_some() && client.status().pending_count == 0
        });
        // Send a second update after the snapshot was acked.
        observation.battery_pct = Some(79.0);
        client.observe_phone(&observation).unwrap();
        wait_until(Duration::from_secs(5), || {
            client.status().pending_count == 0
                && client.status().pending_events == 0
                && client.status().last_acked_at.is_some()
        });
        let (seqs, kinds, names, battery) = server.join().unwrap();
        assert_eq!(seqs, vec![1, 2, 3, 4]);
        assert_eq!(names, vec!["ble_connected", "ble_authenticated"]);
        assert_eq!(kinds[2], "snapshot");
        assert_eq!(kinds[3], "update");
        assert_eq!(battery, vec![80.0, 79.0]);
        assert_eq!(client.status().pending_count, 0);
        assert!(client.status().last_acked_at.is_some());
        let _ = std::fs::remove_dir_all(dir);
    }
}
