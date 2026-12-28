use crate::auth::{AuthError, AuthFlow, AuthState};
use crate::canopus_connect::{
    build_connect_listen_with_request_id, build_connect_send_with_request_id, ConnectPayload,
};
use crate::cpc2::{encode_request, Cpc2Frame, MessageKind, ResultCode};
use crate::crypto::AUTH_KEY_LEN;
use crate::layer1::{L1Packet, L1StreamDecoder};
use crate::layer2::{L2Cipher, L2Opcode, L2Packet, CHANNEL_CANOPUS, CHANNEL_MASS, CHANNEL_PB};
use crate::proto::{
    build_system_time_sync, decode_wear_message, CompanionPlatform, ProtoError, SystemTimeSync,
    WearMessage,
};
use crate::sar::{split_frame_stream, SarController, SarLinkParams};
use core::fmt;
use std::collections::HashMap;
use std::time::{Duration, Instant};

const CANOPUS_REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanopusResponse {
    pub opcode: u32,
    pub request_id: u32,
    pub result: ResultCode,
    pub payload: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientEvent {
    HandshakeComplete,
    Authenticated,
    Debug(String),
    CanopusPayload(Vec<u8>),
    CanopusEvent { opcode: u32, payload: Vec<u8> },
    CanopusResponse(CanopusResponse),
    CanopusTimeout { opcode: u32, request_id: u32 },
    AccountError { account_id: u32, code: u32 },
    Watchface(crate::watchface::WatchfaceMessage),
    SessionReset,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientError {
    NotAuthenticated,
    Auth(AuthError),
    Proto(ProtoError),
    L2(String),
    Canopus(String),
    SessionFailed,
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAuthenticated => write!(f, "the Xiaomi session is not authenticated yet"),
            Self::Auth(error) => write!(f, "{error}"),
            Self::Proto(error) => write!(f, "{error}"),
            Self::L2(error) => write!(f, "{error}"),
            Self::Canopus(error) => write!(f, "Canopus encoding failed: {error}"),
            Self::SessionFailed => write!(f, "the Xiaomi L1/SAR session failed"),
        }
    }
}

impl std::error::Error for ClientError {}

impl From<AuthError> for ClientError {
    fn from(value: AuthError) -> Self {
        Self::Auth(value)
    }
}

impl From<ProtoError> for ClientError {
    fn from(value: ProtoError) -> Self {
        Self::Proto(value)
    }
}

pub struct MiWearClient {
    sar: SarController,
    stream: L1StreamDecoder,
    max_write_len: usize,
    auth_boundary: AuthSeed,
    auth: AuthFlow,
    cipher: Option<L2Cipher>,
    auth_step_sent: bool,
    authenticated: bool,
    handshake_reported: bool,
    failure_reported: bool,
    next_request_id: u32,
    pending_canopus: HashMap<u32, PendingCanopus>,
}

#[derive(Debug, Clone, Copy)]
struct PendingCanopus {
    opcode: u32,
    deadline: Instant,
}

#[derive(Clone)]
struct AuthSeed {
    auth_key: [u8; AUTH_KEY_LEN],
    phone_nonce: [u8; 16],
    platform: CompanionPlatform,
    device_name: String,
}

impl MiWearClient {
    pub fn new(
        auth_key: [u8; AUTH_KEY_LEN],
        phone_nonce: [u8; 16],
        max_write_len: usize,
        platform: CompanionPlatform,
        device_name: impl Into<String>,
        now: Instant,
    ) -> Self {
        let auth_boundary = AuthSeed {
            auth_key,
            phone_nonce,
            platform,
            device_name: device_name.into(),
        };
        let auth = AuthFlow::new(
            auth_boundary.auth_key,
            auth_boundary.phone_nonce,
            auth_boundary.platform,
            auth_boundary.device_name.clone(),
        );
        Self {
            sar: SarController::new(SarLinkParams::ble(max_write_len), now),
            stream: L1StreamDecoder::new(),
            max_write_len,
            auth_boundary,
            auth,
            cipher: None,
            auth_step_sent: false,
            authenticated: false,
            handshake_reported: false,
            failure_reported: false,
            next_request_id: 0,
            pending_canopus: HashMap::new(),
        }
    }

    pub fn is_authenticated(&self) -> bool {
        self.authenticated
    }

    pub fn auth_state(&self) -> AuthState {
        self.auth.state()
    }

    pub fn drain_ble_writes(&mut self) -> Vec<Vec<u8>> {
        split_frame_stream(&self.sar.drain_outgoing(), self.max_write_len)
    }

    pub fn receive_ble(
        &mut self,
        bytes: &[u8],
        now: Instant,
    ) -> Result<Vec<ClientEvent>, ClientError> {
        let mut events = Vec::new();
        let frames = self.stream.push(bytes);
        for frame in frames {
            self.handle_l1(&frame, now, &mut events)?;
        }
        let tick = self.sar.tick(now);
        if tick.session_reset {
            self.reset_after_session_loss();
            events.push(ClientEvent::SessionReset);
        }
        if tick.failed {
            self.report_failure("L1 handshake timed out", &mut events);
        }
        self.poll_canopus_timeouts(now, &mut events);
        Ok(events)
    }

    /// Next instant at which a protocol tick is required, if any.
    pub fn next_tick_deadline(&self) -> Option<Instant> {
        let canopus = self
            .pending_canopus
            .values()
            .map(|pending| pending.deadline)
            .min();
        match (self.sar.next_deadline(), canopus) {
            (Some(sar), Some(canopus)) => Some(sar.min(canopus)),
            (sar, canopus) => sar.or(canopus),
        }
    }

    pub fn tick(&mut self, now: Instant) -> Vec<ClientEvent> {
        let mut events = Vec::new();
        let tick = self.sar.tick(now);
        if tick.session_reset {
            self.reset_after_session_loss();
            events.push(ClientEvent::SessionReset);
        }
        if tick.failed {
            self.report_failure("L1 handshake timed out", &mut events);
        }
        self.poll_canopus_timeouts(now, &mut events);
        events
    }

    pub fn send_canopus(&mut self, payload: Vec<u8>, now: Instant) -> Result<u8, ClientError> {
        if !self.authenticated {
            return Err(ClientError::NotAuthenticated);
        }
        let cipher = self.cipher.as_ref().ok_or(ClientError::NotAuthenticated)?;
        let l2 = L2Packet::canopus_write(payload, Some(cipher));
        Ok(self.sar.enqueue(l2.encode(), now))
    }

    pub fn send_system_time(
        &mut self,
        props: &SystemTimeSync,
        now: Instant,
    ) -> Result<u8, ClientError> {
        if !self.authenticated {
            return Err(ClientError::NotAuthenticated);
        }
        let cipher = self.cipher.as_ref().ok_or(ClientError::NotAuthenticated)?;
        let packet = build_system_time_sync(props);
        let l2 = L2Packet::pb_write_enc(packet, cipher);
        Ok(self.sar.enqueue(l2.encode(), now))
    }

    /// Send an encrypted Wear PB request for watchface / MASS prepare.
    pub fn send_watchface_pb(
        &mut self,
        packet: &[u8],
        now: Instant,
    ) -> Result<u8, ClientError> {
        if !self.authenticated {
            return Err(ClientError::NotAuthenticated);
        }
        let cipher = self.cipher.as_ref().ok_or(ClientError::NotAuthenticated)?;
        let l2 = L2Packet::pb_write_enc(packet.to_vec(), cipher);
        Ok(self.sar.enqueue(l2.encode(), now))
    }

    /// Send a plaintext L2 channel 2 mass fragment (watchface upload).
    pub fn send_mass_fragment(&mut self, frame: &[u8], now: Instant) -> Result<u8, ClientError> {
        if !self.authenticated {
            return Err(ClientError::NotAuthenticated);
        }
        let l2 = L2Packet::new(CHANNEL_MASS, L2Opcode::Write, frame.to_vec());
        Ok(self.sar.enqueue(l2.encode(), now))
    }

    pub fn pending_sar_packets(&self) -> usize {
        self.sar.pending_packets()
    }

    pub fn send_canopus_request(
        &mut self,
        opcode: u32,
        payload: &[u8],
        now: Instant,
    ) -> Result<u32, ClientError> {
        if !self.authenticated {
            return Err(ClientError::NotAuthenticated);
        }
        let request_id = self.allocate_request_id();
        let frame = encode_request(opcode, request_id, payload);
        self.send_canopus(frame, now)?;
        self.pending_canopus.insert(
            request_id,
            PendingCanopus {
                opcode,
                deadline: now + CANOPUS_REQUEST_TIMEOUT,
            },
        );
        Ok(request_id)
    }

    #[cfg(test)]
    pub(crate) fn authenticated_for_test(now: Instant) -> Self {
        let mut client = Self::new(
            [0x11; 16],
            [0x22; 16],
            244,
            CompanionPlatform::Android,
            "Kairo Node",
            now,
        );
        client.authenticated = true;
        client.cipher = Some(L2Cipher::new([0x33; 16], [0x44; 16]));
        client
    }

    pub fn send_connect_listen(
        &mut self,
        module_id: &str,
        enable: bool,
        now: Instant,
    ) -> Result<u32, ClientError> {
        if !self.authenticated {
            return Err(ClientError::NotAuthenticated);
        }
        let request_id = self.allocate_request_id();
        let frame = build_connect_listen_with_request_id(module_id, enable, request_id)
            .map_err(|error| ClientError::Canopus(error.to_string()))?;
        self.send_canopus(frame, now)?;
        self.pending_canopus.insert(
            request_id,
            PendingCanopus {
                opcode: crate::canopus_connect::CONNECT_LISTEN_OPCODE,
                deadline: now + CANOPUS_REQUEST_TIMEOUT,
            },
        );
        Ok(request_id)
    }

    pub fn send_connect_send(
        &mut self,
        module_id: &str,
        payload: ConnectPayload,
        now: Instant,
    ) -> Result<u32, ClientError> {
        if !self.authenticated {
            return Err(ClientError::NotAuthenticated);
        }
        let request_id = self.allocate_request_id();
        let frame = build_connect_send_with_request_id(module_id, &payload, request_id)
            .map_err(|error| ClientError::Canopus(error.to_string()))?;
        self.send_canopus(frame, now)?;
        self.pending_canopus.insert(
            request_id,
            PendingCanopus {
                opcode: crate::canopus_connect::CONNECT_SEND_OPCODE,
                deadline: now + CANOPUS_REQUEST_TIMEOUT,
            },
        );
        Ok(request_id)
    }

    fn handle_l1(
        &mut self,
        frame: &L1Packet,
        now: Instant,
        events: &mut Vec<ClientEvent>,
    ) -> Result<(), ClientError> {
        let received = self.sar.receive(frame, now);
        if received.session_reset {
            self.reset_after_session_loss();
            events.push(ClientEvent::SessionReset);
        }
        if received.failed {
            self.report_failure("SAR retransmission limit reached", events);
            return Ok(());
        }
        if received.handshake_complete && !self.handshake_reported {
            self.handshake_reported = true;
            events.push(ClientEvent::HandshakeComplete);
        }
        if received.handshake_complete && !self.auth_step_sent {
            self.auth_step_sent = true;
            let plaintext = self.auth.first_packet();
            self.sar
                .enqueue(L2Packet::pb_write(plaintext).encode(), now);
        }
        if received.data.is_none() {
            return Ok(());
        }

        let Some(l1) = Some(frame).filter(|packet| packet.kind == crate::layer1::L1Type::Data)
        else {
            return Ok(());
        };
        let l2 = L2Packet::decode(&l1.payload, self.cipher.as_ref()).map_err(|error| {
            ClientError::L2(format!(
                "{error} (channel=0x{:02x} opcode=0x{:02x} len={} cipher={})",
                l1.payload.first().copied().unwrap_or(0),
                l1.payload.get(1).copied().unwrap_or(0),
                l1.payload.len(),
                self.cipher.is_some()
            ))
        })?;
        if l2.channel != CHANNEL_PB {
            events.push(ClientEvent::Debug(format!(
                "l2_rx channel=0x{:02x} opcode={} encrypted={} payload={}",
                l2.channel,
                l2.opcode as u8,
                l2.opcode == crate::layer2::L2Opcode::WriteEnc,
                l2.payload.len()
            )));
        }
        match l2.channel {
            CHANNEL_PB => self.handle_pb(l2.payload, now, events)?,
            CHANNEL_CANOPUS if self.authenticated => {
                self.handle_canopus(l2.payload, events);
            }
            _ => {}
        }
        Ok(())
    }

    fn handle_pb(
        &mut self,
        payload: Vec<u8>,
        now: Instant,
        events: &mut Vec<ClientEvent>,
    ) -> Result<(), ClientError> {
        let message = decode_wear_message(&payload)?;
        if let WearMessage::AccountError { account_id, code } = &message {
            events.push(ClientEvent::AccountError {
                account_id: *account_id,
                code: *code,
            });
        }
        if let WearMessage::Other { packet_type, .. } = &message {
            if let Some(watchface) =
                crate::watchface::decode_watchface_response(*packet_type, &payload)
            {
                events.push(ClientEvent::Watchface(watchface));
            }
            return Ok(());
        }
        let step = match self.auth.process(message) {
            Ok(step) => step,
            Err(error) => {
                self.authenticated = false;
                self.cipher = None;
                events.push(ClientEvent::Failed(error.to_string()));
                return Err(ClientError::Auth(error));
            }
        };
        if let Some(outgoing) = step.outgoing {
            self.sar.enqueue(L2Packet::pb_write(outgoing).encode(), now);
            if let Some(keys) = self.auth.pending_keys() {
                self.cipher = Some(L2Cipher::new(keys.enc_key, keys.dec_key));
            }
        }
        if step.authenticated {
            let keys = self.auth.keys().ok_or(ClientError::NotAuthenticated)?;
            self.cipher = Some(L2Cipher::new(keys.enc_key, keys.dec_key));
            self.authenticated = true;
            events.push(ClientEvent::Authenticated);
        }
        Ok(())
    }

    fn reset_after_session_loss(&mut self) {
        self.auth = AuthFlow::new(
            self.auth_boundary.auth_key,
            self.auth_boundary.phone_nonce,
            self.auth_boundary.platform,
            self.auth_boundary.device_name.clone(),
        );
        self.cipher = None;
        self.auth_step_sent = false;
        self.authenticated = false;
        self.handshake_reported = false;
        self.failure_reported = false;
        self.pending_canopus.clear();
    }

    fn handle_canopus(&mut self, payload: Vec<u8>, events: &mut Vec<ClientEvent>) {
        match Cpc2Frame::decode(&payload) {
            Ok(frame) => {
                events.push(ClientEvent::Debug(format!(
                    "canopus_frame kind={:?} opcode={} request={} result={:?} payload={}",
                    frame.header.message_kind,
                    frame.header.opcode,
                    frame.header.request_id,
                    frame.header.result,
                    frame.payload.len()
                )));
                self.handle_cpc2_frame(frame, &payload, events);
            }
            Err(error) => {
                events.push(ClientEvent::Debug(format!(
                    "canopus_cpc2_error={error} len={} head={:02x?}",
                    payload.len(),
                    &payload[..payload.len().min(4)]
                )));
                events.push(ClientEvent::CanopusPayload(payload));
            }
        }
    }

    fn handle_cpc2_frame(
        &mut self,
        frame: Cpc2Frame<'_>,
        payload: &[u8],
        events: &mut Vec<ClientEvent>,
    ) {
        match frame.header.message_kind {
            MessageKind::Response => {
                if let Some(pending) = self.pending_canopus.remove(&frame.header.request_id) {
                    events.push(ClientEvent::CanopusResponse(CanopusResponse {
                        opcode: pending.opcode,
                        request_id: frame.header.request_id,
                        result: frame.header.result,
                        payload: frame.payload.to_vec(),
                    }));
                } else {
                    events.push(ClientEvent::CanopusPayload(payload.to_vec()));
                }
            }
            MessageKind::Event => {
                events.push(ClientEvent::CanopusEvent {
                    opcode: frame.header.opcode,
                    payload: frame.payload.to_vec(),
                });
            }
            MessageKind::Request => events.push(ClientEvent::CanopusPayload(payload.to_vec())),
        }
    }

    fn allocate_request_id(&mut self) -> u32 {
        loop {
            self.next_request_id = self.next_request_id.wrapping_add(1);
            if self.next_request_id != 0
                && !self.pending_canopus.contains_key(&self.next_request_id)
            {
                return self.next_request_id;
            }
        }
    }

    fn poll_canopus_timeouts(&mut self, now: Instant, events: &mut Vec<ClientEvent>) {
        let mut expired: Vec<(u32, u32)> = self
            .pending_canopus
            .iter()
            .filter(|(_, pending)| now >= pending.deadline)
            .map(|(request_id, pending)| (*request_id, pending.opcode))
            .collect();
        expired.sort_unstable_by_key(|(request_id, _)| *request_id);
        for (request_id, opcode) in expired {
            self.pending_canopus.remove(&request_id);
            events.push(ClientEvent::CanopusTimeout { opcode, request_id });
        }
    }

    fn report_failure(&mut self, message: &str, events: &mut Vec<ClientEvent>) {
        if !self.failure_reported {
            self.failure_reported = true;
            events.push(ClientEvent::Failed(message.to_owned()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cpc2::{Cpc2Header, HEADER_SIZE};
    use crate::crypto::{derive_miwear_keys, hmac_sha256};
    use crate::layer1::{L1Command, L1CommandKind, L1Type};
    use crate::proto::{build_auth_app_verify, build_system_time_sync, SystemTimeSync};

    fn start_rsp() -> L1Packet {
        L1Packet::new(
            L1Type::Cmd,
            false,
            0,
            L1Command::new(L1CommandKind::StartRsp)
                .version(1, 0, 0)
                .mps(64512)
                .tx_window(8)
                .send_timeout_ms(9000)
                .encode(),
        )
    }

    fn decode_plain_wear(packet: &L1Packet) -> Vec<u8> {
        let l2 = L2Packet::decode(&packet.payload, None).unwrap();
        assert_eq!(l2.channel, CHANNEL_PB);
        l2.payload
    }

    fn drain_l1_frames(client: &mut MiWearClient) -> Vec<L1Packet> {
        let bytes = client.drain_ble_writes().concat();
        let mut decoder = L1StreamDecoder::new();
        decoder.push(&bytes)
    }

    fn data_frames(client: &mut MiWearClient) -> Vec<L1Packet> {
        drain_l1_frames(client)
            .into_iter()
            .filter(|frame| frame.kind == L1Type::Data)
            .collect()
    }

    #[test]
    fn client_handshake_sends_auth_verify_and_completes_auth() {
        let now = Instant::now();
        let auth_key = [0x42; 16];
        let phone_nonce = [0x11; 16];
        let watch_nonce = [0x22; 16];
        let keys = derive_miwear_keys(&auth_key, &phone_nonce, &watch_nonce);
        let mut client = MiWearClient::new(
            auth_key,
            phone_nonce,
            244,
            CompanionPlatform::Android,
            "Kairo Node",
            now,
        );
        let start_req_chunks = client.drain_ble_writes();
        assert!(!start_req_chunks.is_empty());

        let frame_bytes = {
            let mut all = Vec::new();
            for chunk in start_req_chunks {
                all.extend_from_slice(&chunk);
            }
            all
        };
        assert_eq!(L1Packet::decode(&frame_bytes).unwrap().kind, L1Type::Cmd);

        let events = client.receive_ble(&start_rsp().encode(), now).unwrap();
        assert!(events.contains(&ClientEvent::HandshakeComplete));
        let frame = data_frames(&mut client).remove(0);
        let auth_verify = decode_plain_wear(&frame);
        assert_eq!(auth_verify, build_auth_app_verify(&phone_nonce));

        let watch_sign = hmac_sha256(&keys.dec_key, &[&watch_nonce, &phone_nonce]);
        let device_verify =
            crate::proto::build_auth_device_verify_for_test(&watch_nonce, &watch_sign);
        let l1 = L1Packet::new(
            L1Type::Data,
            false,
            0,
            L2Packet::pb_write(device_verify).encode(),
        );
        client.receive_ble(&l1.encode(), now).unwrap();
        let confirm_frame = data_frames(&mut client).remove(0);
        let app_confirm = decode_plain_wear(&confirm_frame);
        assert!(!app_confirm.is_empty());

        let device_confirm = crate::proto::build_auth_device_confirm_for_test(true);
        let peer_cipher = L2Cipher::new(keys.dec_key, keys.enc_key);
        let l1 = L1Packet::new(
            L1Type::Data,
            false,
            1,
            L2Packet::pb_write_enc(device_confirm, &peer_cipher).encode(),
        );
        let events = client.receive_ble(&l1.encode(), now).unwrap();
        assert!(events.contains(&ClientEvent::Authenticated));
        assert!(client.is_authenticated());

        let time_sync = SystemTimeSync {
            year: 2026,
            month: 12,
            day: 22,
            hour: 18,
            minute: 30,
            second: 45,
            millisecond: 678,
            timezone_offset_blocks: 32,
            timezone_dst_blocks: 0,
            timezone_id: "Asia/Shanghai".to_string(),
            is_12_hour: false,
        };
        client.send_system_time(&time_sync, now).unwrap();
        let time_frame = data_frames(&mut client).remove(0);
        assert_eq!(time_frame.payload[0], CHANNEL_PB);
        assert_eq!(
            time_frame.payload[1],
            crate::layer2::L2Opcode::WriteEnc as u8
        );
        let time_l2 = L2Packet::decode(&time_frame.payload, Some(&peer_cipher)).unwrap();
        assert_eq!(time_l2.channel, CHANNEL_PB);
        assert_eq!(time_l2.opcode, crate::layer2::L2Opcode::WriteEnc);
        assert_eq!(time_l2.payload, build_system_time_sync(&time_sync));

        client.send_canopus(b"CPC2".to_vec(), now).unwrap();
        let canopus_frame = data_frames(&mut client).remove(0);
        assert_eq!(canopus_frame.payload[0], CHANNEL_CANOPUS);
        assert_eq!(canopus_frame.payload[1], 2);
        assert_eq!(
            &canopus_frame.payload[2..],
            client.cipher.as_ref().unwrap().encrypt(b"CPC2")
        );

        let request_id = client.send_connect_listen("kairo_probe", true, now).unwrap();
        let request_frame = data_frames(&mut client).remove(0);
        let request_l2 = L2Packet::decode(&request_frame.payload, Some(&peer_cipher)).unwrap();
        let request_cpc2 = Cpc2Frame::decode(&request_l2.payload).unwrap();
        assert_eq!(request_cpc2.header.request_id, request_id);
        assert_eq!(
            request_cpc2.header.opcode,
            crate::canopus_connect::CONNECT_LISTEN_OPCODE
        );

        let response = Cpc2Frame {
            header: Cpc2Header {
                header_size: HEADER_SIZE as u16,
                message_kind: MessageKind::Response,
                abi_major: 2,
                abi_minor: 0,
                total_size: HEADER_SIZE as u32,
                opcode: crate::canopus_connect::CONNECT_LISTEN_OPCODE,
                request_id,
                flags: 0,
                result: ResultCode::Completed,
                payload_size: 0,
            },
            payload: &[],
        }
        .encode();
        let response_l1 = L1Packet::new(
            L1Type::Data,
            false,
            2,
            L2Packet::canopus_write(response, Some(&peer_cipher)).encode(),
        );
        let events = client.receive_ble(&response_l1.encode(), now).unwrap();
        assert!(events.iter().any(|event| matches!(
            event,
            ClientEvent::CanopusResponse(CanopusResponse {
                request_id: id,
                result: ResultCode::Completed,
                ..
            }) if *id == request_id
        )));
    }

    #[test]
    fn canopus_is_rejected_before_authentication() {
        let mut client = MiWearClient::new(
            [0; 16],
            [1; 16],
            244,
            CompanionPlatform::Android,
            "Kairo Node",
            Instant::now(),
        );
        assert_eq!(
            client.send_canopus(vec![1, 2, 3], Instant::now()),
            Err(ClientError::NotAuthenticated)
        );
        let props = SystemTimeSync {
            year: 2026,
            month: 12,
            day: 22,
            hour: 0,
            minute: 0,
            second: 0,
            millisecond: 0,
            timezone_offset_blocks: 0,
            timezone_dst_blocks: 0,
            timezone_id: "UTC".to_string(),
            is_12_hour: false,
        };
        assert_eq!(
            client.send_system_time(&props, Instant::now()),
            Err(ClientError::NotAuthenticated)
        );
    }
}
