//! Durable, ordered outbox. Events are never dropped or reordered; only the
//! newest unsent sample in the tail is coalesced. A message that was sent at
//! least once is frozen so reconnect resends the exact same payload and seq.

use crate::protocol::{validate_field_value, DeviceMeta, FieldValue, UplinkMessage};
use anyhow::{bail, Context, Result};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

const MAX_QUEUE_ENTRIES: usize = 4096;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
struct ObservedPhone {
    ble_connected: bool,
    authenticated: bool,
    battery_pct: Option<f64>,
    charging: Option<bool>,
    worn: Option<bool>,
    activity: Option<String>,
    cadence_spm: Option<u32>,
    hr_bpm: Option<u32>,
    hr_zone: Option<u32>,
    hr_source_ts: Option<i64>,
    stress_score: Option<u32>,
    stress_status: Option<String>,
    stress_source_ts: Option<i64>,
    vitality_score: Option<u32>,
    spo2_pct: Option<u32>,
    spo2_source_ts: Option<i64>,
    temp_board_c: Option<f64>,
    temp_bat_c: Option<f64>,
    steps: Option<u32>,
    distance_m: Option<f64>,
    calories_kcal: Option<f64>,
    exercise_min: Option<u32>,
    #[serde(alias = "stand_hours")]
    stand_count: Option<u16>,
    hr_max_today: Option<u32>,
    hr_min_today: Option<u32>,
    hr_resting_today: Option<u32>,
    local_date: Option<String>,
    tz_offset_min: Option<i32>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct PhoneObservation {
    pub ble_connected: bool,
    pub authenticated: bool,
    pub battery_pct: Option<f64>,
    pub charging: Option<bool>,
    pub worn: Option<bool>,
    pub activity: Option<String>,
    pub cadence_spm: Option<u32>,
    pub hr_bpm: Option<u32>,
    pub hr_zone: Option<u32>,
    pub hr_source_ts: Option<i64>,
    pub stress_score: Option<u32>,
    pub stress_status: Option<String>,
    pub stress_source_ts: Option<i64>,
    pub vitality_score: Option<u32>,
    pub spo2_pct: Option<u32>,
    pub spo2_source_ts: Option<i64>,
    pub temp_board_c: Option<f64>,
    pub temp_bat_c: Option<f64>,
    pub steps: Option<u32>,
    pub distance_m: Option<f64>,
    pub calories_kcal: Option<f64>,
    pub exercise_min: Option<u32>,
    #[serde(alias = "standHours")]
    pub stand_count: Option<u16>,
    pub hr_max_today: Option<u32>,
    pub hr_min_today: Option<u32>,
    pub hr_resting_today: Option<u32>,
    pub local_date: Option<String>,
    pub tz_offset_min: Option<i32>,
}

impl PhoneObservation {
    fn observed(&self) -> ObservedPhone {
        ObservedPhone {
            ble_connected: self.ble_connected,
            authenticated: self.authenticated,
            battery_pct: self.battery_pct,
            charging: self.charging,
            worn: self.worn,
            activity: self.activity.clone(),
            cadence_spm: self.cadence_spm,
            hr_bpm: self.hr_bpm,
            hr_zone: self.hr_zone,
            hr_source_ts: self.hr_source_ts,
            stress_score: self.stress_score,
            stress_status: self.stress_status.clone(),
            stress_source_ts: self.stress_source_ts,
            vitality_score: self.vitality_score,
            spo2_pct: self.spo2_pct,
            spo2_source_ts: self.spo2_source_ts,
            temp_board_c: self.temp_board_c,
            temp_bat_c: self.temp_bat_c,
            steps: self.steps,
            distance_m: self.distance_m,
            calories_kcal: self.calories_kcal,
            exercise_min: self.exercise_min,
            stand_count: self.stand_count,
            hr_max_today: self.hr_max_today,
            hr_min_today: self.hr_min_today,
            hr_resting_today: self.hr_resting_today,
            local_date: self.local_date.clone(),
            tz_offset_min: self.tz_offset_min,
        }
    }
}

impl ObservedPhone {
    fn telemetry(
        &self,
        source_ts: i64,
        timestamps: &BTreeMap<String, i64>,
    ) -> (BTreeMap<String, Value>, BTreeMap<String, Value>) {
        let mut state = BTreeMap::new();
        if let Some(value) = self.battery_pct {
            state.insert("battery_pct".to_owned(), serde_json::json!(value));
        }
        if let Some(value) = self.charging {
            state.insert("charging".to_owned(), serde_json::json!(value));
        }
        if let Some(value) = self.worn {
            state.insert("worn".to_owned(), serde_json::json!(value));
        }
        if let Some(value) = &self.activity {
            state.insert("activity".to_owned(), serde_json::json!(value));
        }
        if let Some(value) = self.cadence_spm {
            state.insert("cadence_spm".to_owned(), serde_json::json!(value));
        }

        let mut metrics = BTreeMap::new();
        if let Some(value) = self.hr_bpm {
            metrics.insert("hr_bpm".to_owned(), serde_json::json!(value));
        }
        if let Some(value) = self.hr_zone {
            metrics.insert("hr_zone".to_owned(), serde_json::json!(value));
        }
        if let Some(value) = self.stress_score {
            metrics.insert("stress_score".to_owned(), serde_json::json!(value));
        }
        if let Some(value) = &self.stress_status {
            metrics.insert("stress_status".to_owned(), serde_json::json!(value));
        }
        if let Some(value) = self.vitality_score {
            metrics.insert("vitality_score".to_owned(), serde_json::json!(value));
        }
        if let Some(value) = self.spo2_pct {
            metrics.insert("spo2_pct".to_owned(), serde_json::json!(value));
        }
        if let Some(value) = self.temp_board_c {
            metrics.insert("temp_board_c".to_owned(), serde_json::json!(value));
        }
        if let Some(value) = self.temp_bat_c {
            metrics.insert("temp_bat_c".to_owned(), serde_json::json!(value));
        }
        let daily_ts = timestamps
            .get("metrics.daily_summary")
            .copied()
            .unwrap_or(source_ts);
        if let Some(summary) = self.daily_summary(daily_ts) {
            metrics.insert("daily_summary".to_owned(), summary);
        }
        (state, metrics)
    }

    fn daily_summary(&self, source_ts: i64) -> Option<Value> {
        let local_date = self.local_date.as_ref()?;
        let has_values = self.steps.is_some()
            || self.distance_m.is_some()
            || self.calories_kcal.is_some()
            || self.exercise_min.is_some()
            || self.stand_count.is_some()
            || self.hr_max_today.is_some()
            || self.hr_min_today.is_some()
            || self.hr_resting_today.is_some();
        if !has_values {
            return None;
        }
        let mut summary = serde_json::Map::new();
        summary.insert("local_date".to_owned(), serde_json::json!(local_date));
        if let Some(value) = self.tz_offset_min {
            summary.insert("tz_offset_min".to_owned(), serde_json::json!(value));
        }
        if let Some(value) = self.steps {
            summary.insert("steps".to_owned(), serde_json::json!(value));
        }
        if let Some(value) = self.distance_m {
            summary.insert("distance_m".to_owned(), serde_json::json!(value));
        }
        if let Some(value) = self.calories_kcal {
            summary.insert("calories_kcal".to_owned(), serde_json::json!(value));
        }
        if let Some(value) = self.exercise_min {
            summary.insert("exercise_minutes".to_owned(), serde_json::json!(value));
        }
        if let Some(value) = self.stand_count {
            summary.insert("stand_count".to_owned(), serde_json::json!(value));
        }
        if let Some(value) = self.hr_max_today {
            summary.insert("hr_max_today".to_owned(), serde_json::json!(value));
        }
        if let Some(value) = self.hr_min_today {
            summary.insert("hr_min_today".to_owned(), serde_json::json!(value));
        }
        if let Some(value) = self.hr_resting_today {
            summary.insert("hr_resting_today".to_owned(), serde_json::json!(value));
        }
        summary.insert("source_ts".to_owned(), serde_json::json!(source_ts));
        Some(Value::Object(summary))
    }

    fn daily_summary_changed(&self, previous: &Self) -> bool {
        if self.local_date.is_none()
            || (self.steps.is_none()
                && self.distance_m.is_none()
                && self.calories_kcal.is_none()
                && self.exercise_min.is_none()
                && self.stand_count.is_none()
                && self.hr_max_today.is_none()
                && self.hr_min_today.is_none()
                && self.hr_resting_today.is_none())
        {
            return false;
        }
        self.local_date != previous.local_date
            || self.steps != previous.steps
            || self.distance_m != previous.distance_m
            || self.calories_kcal != previous.calories_kcal
            || self.exercise_min != previous.exercise_min
            || self.stand_count != previous.stand_count
            || self.hr_max_today != previous.hr_max_today
            || self.hr_min_today != previous.hr_min_today
            || self.hr_resting_today != previous.hr_resting_today
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct OutboxEntry {
    #[serde(default)]
    attempted: bool,
    #[serde(flatten)]
    message: UplinkMessage,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
struct OutboxFile {
    endpoint: String,
    session_id: String,
    next_seq: i64,
    snapshot_sent: bool,
    last_acked_seq: i64,
    entries: Vec<OutboxEntry>,
    last_observed: Option<ObservedPhone>,
    last_field_source_ts: BTreeMap<String, i64>,
}

impl Default for OutboxFile {
    fn default() -> Self {
        Self {
            endpoint: String::new(),
            session_id: String::new(),
            next_seq: 1,
            snapshot_sent: false,
            last_acked_seq: 0,
            entries: Vec::new(),
            last_observed: None,
            last_field_source_ts: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct OutboxStatus {
    pub session_id: String,
    pub next_seq: i64,
    pub snapshot_sent: bool,
    pub last_acked_seq: i64,
    pub pending_count: usize,
    pub pending_events: usize,
    pub pending_bytes: usize,
}

pub struct Outbox {
    path: PathBuf,
    state: OutboxFile,
}

impl Outbox {
    /// Opens (or creates) the queue. A corrupt queue is moved aside instead of
    /// silently deleting it, then a fresh queue is started.
    pub fn open(dir: &Path, endpoint: &str, now_ms: i64) -> Result<Self> {
        fs::create_dir_all(dir).with_context(|| format!("create outbox dir {}", dir.display()))?;
        let path = dir.join("outbox.json");
        let mut state = match fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<OutboxFile>(&bytes) {
                Ok(state) => state,
                Err(error) => {
                    let backup = dir.join(format!("outbox.corrupt-{now_ms}.json"));
                    log::warn!(
                        "relay outbox is corrupt ({error}); moving {} to {}",
                        path.display(),
                        backup.display()
                    );
                    let _ = fs::rename(&path, &backup);
                    OutboxFile::default()
                }
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => OutboxFile::default(),
            Err(error) => return Err(error).context("read relay outbox"),
        };
        if state.session_id.is_empty() {
            state.session_id = new_session_id();
        }
        if state.next_seq < 1 {
            state.next_seq = 1;
        }
        let endpoint = endpoint.trim();
        let differs = !endpoint.is_empty() && state.endpoint != endpoint;
        let mut outbox = Self { path, state };
        if differs {
            outbox.reset_for_endpoint(endpoint);
        } else if outbox.state.endpoint.is_empty() && !endpoint.is_empty() {
            outbox.state.endpoint = endpoint.to_owned();
        }
        outbox.save()?;
        Ok(outbox)
    }

    pub fn endpoint(&self) -> &str {
        &self.state.endpoint
    }

    pub fn session_id(&self) -> &str {
        &self.state.session_id
    }

    /// Changing servers resets the session identity and pending queue. This is
    /// an explicit fresh start, never an implicit retry.
    pub fn set_endpoint(&mut self, endpoint: &str) -> Result<bool> {
        let endpoint = endpoint.trim();
        if endpoint.is_empty() || endpoint == self.state.endpoint {
            return Ok(false);
        }
        // First configuration of a fresh outbox is not a server migration.
        if self.state.endpoint.is_empty() {
            self.state.endpoint = endpoint.to_owned();
            self.save()?;
            return Ok(false);
        }
        self.reset_for_endpoint(endpoint);
        self.save()?;
        Ok(true)
    }

    fn reset_for_endpoint(&mut self, endpoint: &str) {
        self.state = OutboxFile {
            endpoint: endpoint.to_owned(),
            session_id: new_session_id(),
            ..OutboxFile::default()
        };
    }

    pub fn enqueue_event(
        &mut self,
        name: &str,
        data: Value,
        source: &str,
        now_ms: i64,
    ) -> Result<()> {
        if name.is_empty()
            || name.len() > 128
            || !name
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.'))
        {
            bail!("invalid event name {name:?}");
        }
        self.make_room()?;
        let seq = self.allocate_seq();
        self.state.entries.push(OutboxEntry {
            attempted: false,
            message: UplinkMessage {
                kind: "event".to_owned(),
                session_id: self.state.session_id.clone(),
                seq,
                source_ts: Some(now_ms),
                stale: false,
                source: Some(source.to_owned()),
                device: None,
                state: BTreeMap::new(),
                metrics: BTreeMap::new(),
                name: Some(name.to_owned()),
                data: Some(data),
                cmd_id: None,
                ok: None,
                error: None,
                rtt_ms: None,
            },
        });
        self.save()
    }

    /// Queues the delivery result for a server-originated device command.
    pub fn enqueue_cmd_ack(
        &mut self,
        cmd_id: &str,
        ok: bool,
        error: Option<String>,
        rtt_ms: Option<i64>,
        now_ms: i64,
    ) -> Result<()> {
        if cmd_id.is_empty() || cmd_id.len() > 128 {
            bail!("invalid command id {cmd_id:?}");
        }
        self.make_room()?;
        let seq = self.allocate_seq();
        self.state.entries.push(OutboxEntry {
            attempted: false,
            message: UplinkMessage {
                kind: "cmd_ack".to_owned(),
                session_id: self.state.session_id.clone(),
                seq,
                source_ts: Some(now_ms),
                stale: false,
                source: Some("android".to_owned()),
                device: None,
                state: BTreeMap::new(),
                metrics: BTreeMap::new(),
                name: None,
                data: None,
                cmd_id: Some(cmd_id.to_owned()),
                ok: Some(ok),
                error: error.filter(|value| !value.trim().is_empty()),
                rtt_ms,
            },
        });
        self.save()
    }

    pub fn enqueue_telemetry_fields(
        &mut self,
        state_fields: BTreeMap<String, Value>,
        metric_fields: BTreeMap<String, Value>,
        source: &str,
        source_ts: i64,
        device: Option<&DeviceMeta>,
        now_ms: i64,
    ) -> Result<()> {
        self.enqueue_telemetry_fields_with_kind(
            state_fields,
            metric_fields,
            source,
            source_ts,
            device,
            now_ms,
            false,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn enqueue_telemetry_fields_with_kind(
        &mut self,
        state_fields: BTreeMap<String, Value>,
        metric_fields: BTreeMap<String, Value>,
        source: &str,
        source_ts: i64,
        device: Option<&DeviceMeta>,
        now_ms: i64,
        force_snapshot: bool,
        field_timestamps: Option<&BTreeMap<String, i64>>,
    ) -> Result<()> {
        if state_fields.is_empty() && metric_fields.is_empty() {
            return Ok(());
        }
        for (name, value) in &state_fields {
            validate_field_value("state", name, value)?;
        }
        for (name, value) in &metric_fields {
            validate_field_value("metrics", name, value)?;
        }
        let mut state = BTreeMap::new();
        for (name, value) in state_fields {
            let field_ts = field_timestamps
                .and_then(|timestamps| timestamps.get(&format!("state.{name}")).copied())
                .unwrap_or(source_ts);
            state.insert(
                name,
                FieldValue::new(value, source.to_owned(), field_ts, now_ms),
            );
        }
        let mut metrics = BTreeMap::new();
        for (name, value) in metric_fields {
            let field_ts = field_timestamps
                .and_then(|timestamps| timestamps.get(&format!("metrics.{name}")).copied())
                .unwrap_or(source_ts);
            metrics.insert(
                name,
                FieldValue::new(value, source.to_owned(), field_ts, now_ms),
            );
        }

        if let Some(last) = self.state.entries.last_mut() {
            if last.message.is_sample() && !last.attempted {
                last.message.state.extend(state);
                last.message.metrics.extend(metrics);
                last.message.source_ts = Some(source_ts);
                last.message.source = Some(source.to_owned());
                if let Some(device) = device {
                    if !device.is_empty() {
                        last.message.device = Some(device.clone());
                    }
                }
                return self.save();
            }
        }

        self.make_room()?;
        let kind = if force_snapshot
            || (!self.state.snapshot_sent
                && !self.state.entries.iter().any(|entry| entry.message.is_sample()))
        {
            "snapshot"
        } else {
            "update"
        };
        let seq = self.allocate_seq();
        let mut message = UplinkMessage {
            kind: kind.to_owned(),
            session_id: self.state.session_id.clone(),
            seq,
            source_ts: Some(source_ts),
            stale: false,
            source: Some(source.to_owned()),
            device: None,
            state,
            metrics,
            name: None,
            data: None,
            cmd_id: None,
            ok: None,
            error: None,
            rtt_ms: None,
        };
        if let Some(device) = device {
            if !device.is_empty() {
                message.device = Some(device.clone());
            }
        }
        self.state.entries.push(OutboxEntry {
            attempted: false,
            message,
        });
        self.save()
    }

    /// Records the phone's latest observable state and emits connection/auth
    /// events and battery/charging telemetry when it changes. When the relay is
    /// disabled the observation is still remembered for a fresh baseline once
    /// enabled, but nothing is queued.
    pub fn observe_phone(
        &mut self,
        observation: &PhoneObservation,
        enabled: bool,
        device: Option<&DeviceMeta>,
        now_ms: i64,
    ) -> Result<bool> {
        let current = observation.observed();
        if self.state.last_observed.as_ref() == Some(&current) {
            return Ok(false);
        }
        let previous = self.state.last_observed.clone().unwrap_or_default();
        if enabled {
            if current.ble_connected && !previous.ble_connected {
                self.enqueue_event(
                    "ble_connected",
                    serde_json::json!({"transport": "ble"}),
                    "android",
                    now_ms,
                )?;
            }
            if current.ble_connected
                && current.authenticated
                && (!previous.ble_connected || !previous.authenticated)
            {
                self.enqueue_event(
                    "ble_authenticated",
                    serde_json::json!({"transport": "ble"}),
                    "android",
                    now_ms,
                )?;
            }
            if !current.ble_connected && previous.ble_connected {
                self.enqueue_event("ble_disconnected", serde_json::json!({}), "android", now_ms)?;
            }
            if current.ble_connected && previous.authenticated && !current.authenticated {
                self.enqueue_event("ble_auth_lost", serde_json::json!({}), "android", now_ms)?;
            }
            let mut state_fields = BTreeMap::new();
            if current.battery_pct != previous.battery_pct {
                if let Some(value) = current.battery_pct {
                    state_fields.insert("battery_pct".to_owned(), serde_json::json!(value));
                }
            }
            if current.charging != previous.charging {
                if let Some(value) = current.charging {
                    state_fields.insert("charging".to_owned(), serde_json::json!(value));
                }
            }
            if current.worn != previous.worn {
                if let Some(value) = current.worn {
                    state_fields.insert("worn".to_owned(), serde_json::json!(value));
                }
            }
            if current.activity != previous.activity {
                if let Some(value) = &current.activity {
                    state_fields.insert("activity".to_owned(), serde_json::json!(value));
                }
            }
            if current.cadence_spm != previous.cadence_spm {
                if let Some(value) = current.cadence_spm {
                    state_fields.insert("cadence_spm".to_owned(), serde_json::json!(value));
                }
            }
            let mut metric_fields = BTreeMap::new();
            let hr_changed = current.hr_bpm != previous.hr_bpm
                || current.hr_source_ts != previous.hr_source_ts;
            if hr_changed {
                if let Some(value) = current.hr_bpm {
                    metric_fields.insert("hr_bpm".to_owned(), serde_json::json!(value));
                }
            }
            if current.hr_zone != previous.hr_zone {
                if let Some(value) = current.hr_zone {
                    metric_fields.insert("hr_zone".to_owned(), serde_json::json!(value));
                }
            }
            let stress_changed = current.stress_score != previous.stress_score
                || current.stress_status != previous.stress_status
                || current.stress_source_ts != previous.stress_source_ts;
            if stress_changed {
                if let Some(value) = current.stress_score {
                    metric_fields.insert("stress_score".to_owned(), serde_json::json!(value));
                }
                if let Some(value) = &current.stress_status {
                    metric_fields.insert("stress_status".to_owned(), serde_json::json!(value));
                }
            }
            if current.vitality_score != previous.vitality_score {
                if let Some(value) = current.vitality_score {
                    metric_fields.insert("vitality_score".to_owned(), serde_json::json!(value));
                }
            }
            let spo2_changed = current.spo2_pct != previous.spo2_pct
                || current.spo2_source_ts != previous.spo2_source_ts;
            if spo2_changed {
                if let Some(value) = current.spo2_pct {
                    metric_fields.insert("spo2_pct".to_owned(), serde_json::json!(value));
                }
            }
            if current.temp_board_c != previous.temp_board_c {
                if let Some(value) = current.temp_board_c {
                    metric_fields.insert("temp_board_c".to_owned(), serde_json::json!(value));
                }
            }
            if current.temp_bat_c != previous.temp_bat_c {
                if let Some(value) = current.temp_bat_c {
                    metric_fields.insert("temp_bat_c".to_owned(), serde_json::json!(value));
                }
            }
            if current.daily_summary_changed(&previous) {
                if let Some(summary) = current.daily_summary(now_ms) {
                    metric_fields
                        .insert("daily_summary".to_owned(), summary);
                }
            }
            let mut field_timestamps = BTreeMap::new();
            if metric_fields.contains_key("hr_bpm")
                || metric_fields.contains_key("hr_zone")
            {
                let ts = current
                    .hr_source_ts
                    .filter(|ts| *ts > 0)
                    .unwrap_or(now_ms);
                if metric_fields.contains_key("hr_bpm") {
                    field_timestamps.insert("metrics.hr_bpm".to_owned(), ts);
                }
                if metric_fields.contains_key("hr_zone") {
                    field_timestamps.insert("metrics.hr_zone".to_owned(), ts);
                }
            }
            if metric_fields.contains_key("stress_score")
                || metric_fields.contains_key("stress_status")
            {
                let ts = current
                    .stress_source_ts
                    .filter(|ts| *ts > 0)
                    .unwrap_or(now_ms);
                if metric_fields.contains_key("stress_score") {
                    field_timestamps.insert("metrics.stress_score".to_owned(), ts);
                }
                if metric_fields.contains_key("stress_status") {
                    field_timestamps.insert("metrics.stress_status".to_owned(), ts);
                }
            }
            if metric_fields.contains_key("spo2_pct") {
                let ts = current
                    .spo2_source_ts
                    .filter(|ts| *ts > 0)
                    .unwrap_or(now_ms);
                field_timestamps.insert("metrics.spo2_pct".to_owned(), ts);
            }
            for name in state_fields.keys() {
                let key = format!("state.{name}");
                let ts = field_timestamps.get(&key).copied().unwrap_or(now_ms);
                self.state.last_field_source_ts.insert(key, ts);
            }
            for name in metric_fields.keys() {
                let key = format!("metrics.{name}");
                let ts = field_timestamps.get(&key).copied().unwrap_or(now_ms);
                self.state.last_field_source_ts.insert(key, ts);
            }
            self.enqueue_telemetry_fields_with_kind(
                state_fields,
                metric_fields,
                "android",
                now_ms,
                device,
                now_ms,
                false,
                Some(&field_timestamps),
            )?;
        }
        self.state.last_observed = Some(current);
        self.save()?;
        Ok(true)
    }

    /// On (re)connect, seed a new server with the last known battery/charging
    /// values if no sample is waiting. Every reconnect repeats this snapshot so
    /// a restarted server recovers without waiting for the next change.
    pub fn ensure_baseline(
        &mut self,
        enabled: bool,
        device: Option<&DeviceMeta>,
        now_ms: i64,
    ) -> Result<bool> {
        if !enabled || self.state.entries.iter().any(|entry| entry.message.is_sample()) {
            return Ok(false);
        }
        let Some(observed) = self.state.last_observed.clone() else {
            return Ok(false);
        };
        let stored = self.state.last_field_source_ts.clone();
        let (state_fields, metric_fields) = observed.telemetry(now_ms, &stored);
        if state_fields.is_empty() && metric_fields.is_empty() {
            return Ok(false);
        }
        let mut timestamps = stored;
        let mut source_ts = 0i64;
        for name in state_fields.keys() {
            let ts = *timestamps.entry(format!("state.{name}")).or_insert(now_ms);
            source_ts = source_ts.max(ts);
        }
        for name in metric_fields.keys() {
            let ts = *timestamps
                .entry(format!("metrics.{name}"))
                .or_insert(now_ms);
            source_ts = source_ts.max(ts);
        }
        if source_ts <= 0 {
            source_ts = now_ms;
        }
        self.enqueue_telemetry_fields_with_kind(
            state_fields,
            metric_fields,
            "android",
            source_ts,
            device,
            now_ms,
            true,
            Some(&timestamps),
        )?;
        Ok(true)
    }

    /// Returns the head message and marks it attempted before handing it to the
    /// transport. Retries keep the same seq/payload.
    pub fn next_to_send(&mut self, device: Option<&DeviceMeta>) -> Result<Option<UplinkMessage>> {
        let Some(entry) = self.state.entries.first_mut() else {
            return Ok(None);
        };
        let mut changed = false;
        if !entry.attempted {
            entry.attempted = true;
            changed = true;
        }
        if entry.message.device.is_none() {
            if let Some(device) = device {
                if !device.is_empty() {
                    entry.message.device = Some(device.clone());
                    changed = true;
                }
            }
        }
        let message = entry.message.clone();
        if changed {
            self.save()?;
        }
        Ok(Some(message))
    }

    /// Returns up to `limit` unacknowledged messages with seq > `after_seq`,
    /// marking them attempted and stamping the current device metadata.
    /// Lets the transport keep a bounded pipeline of messages in flight.
    pub fn next_to_send_after(
        &mut self,
        after_seq: i64,
        device: Option<&DeviceMeta>,
        limit: usize,
    ) -> Result<Vec<UplinkMessage>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let mut changed = false;
        let mut messages = Vec::new();
        for entry in self.state.entries.iter_mut() {
            if entry.message.seq <= after_seq {
                continue;
            }
            if !entry.attempted {
                entry.attempted = true;
                changed = true;
            }
            if entry.message.device.is_none() {
                if let Some(device) = device {
                    if !device.is_empty() {
                        entry.message.device = Some(device.clone());
                        changed = true;
                    }
                }
            }
            messages.push(entry.message.clone());
            if messages.len() >= limit {
                break;
            }
        }
        if changed {
            self.save()?;
        }
        Ok(messages)
    }

    pub fn acknowledge(&mut self, seq: i64) -> Result<bool> {
        let Some(index) = self
            .state
            .entries
            .iter()
            .position(|entry| entry.message.seq == seq)
        else {
            return Ok(false);
        };
        let entry = self.state.entries.remove(index);
        if seq > self.state.last_acked_seq {
            self.state.last_acked_seq = seq;
        }
        if entry.message.kind == "snapshot" {
            self.state.snapshot_sent = true;
        }
        self.save()?;
        Ok(true)
    }

    /// Server rejected the item as permanently invalid; remove it but leave
    /// later seq numbers untouched.
    pub fn reject(&mut self, seq: i64) -> Result<bool> {
        let Some(index) = self
            .state
            .entries
            .iter()
            .position(|entry| entry.message.seq == seq)
        else {
            return Ok(false);
        };
        let entry = self.state.entries.remove(index);
        if seq > self.state.last_acked_seq {
            self.state.last_acked_seq = seq;
        }
        log::warn!(
            "relay server rejected seq={} kind={} name={:?}",
            entry.message.seq,
            entry.message.kind,
            entry.message.name
        );
        self.save()?;
        Ok(true)
    }

    pub fn status(&self) -> OutboxStatus {
        let pending_bytes = self
            .state
            .entries
            .iter()
            .map(|entry| serde_json::to_vec(&entry.message).map(|v| v.len()).unwrap_or(0))
            .sum();
        OutboxStatus {
            session_id: self.state.session_id.clone(),
            next_seq: self.state.next_seq,
            snapshot_sent: self.state.snapshot_sent,
            last_acked_seq: self.state.last_acked_seq,
            pending_count: self.state.entries.len(),
            pending_events: self
                .state
                .entries
                .iter()
                .filter(|entry| entry.message.kind == "event")
                .count(),
            pending_bytes,
        }
    }

    fn make_room(&mut self) -> Result<()> {
        if self.state.entries.len() >= MAX_QUEUE_ENTRIES {
            bail!("relay outbox is full ({MAX_QUEUE_ENTRIES} entries)");
        }
        Ok(())
    }

    fn allocate_seq(&mut self) -> i64 {
        let seq = if self.state.next_seq <= self.state.last_acked_seq {
            self.state.last_acked_seq.saturating_add(1)
        } else {
            self.state.next_seq
        };
        self.state.next_seq = seq.saturating_add(1);
        seq
    }

    fn save(&self) -> Result<()> {
        let bytes = serde_json::to_vec(&self.state)?;
        let tmp = self.path.with_extension(format!("json.tmp-{}", std::process::id()));
        fs::write(&tmp, &bytes).with_context(|| format!("write {}", tmp.display()))?;
        if let Err(error) = fs::rename(&tmp, &self.path) {
            let _ = fs::remove_file(&tmp);
            return Err(error).with_context(|| format!("replace {}", self.path.display()));
        }
        Ok(())
    }
}

fn new_session_id() -> String {
    let mut bytes = [0u8; 16];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    let mut id = String::with_capacity(32);
    for byte in bytes {
        id.push_str(&format!("{byte:02x}"));
    }
    id
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "kairo-node-{name}-{}-{stamp}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn events_and_samples_persist_and_freeze_after_first_attempt() {
        let dir = temp_dir("persist");
        let endpoint = "wss://relay.example/ws/device";
        let mut outbox = Outbox::open(&dir, endpoint, 1_000).unwrap();
        let session = outbox.session_id().to_owned();

        let connected = PhoneObservation {
            ble_connected: true,
            authenticated: true,
            battery_pct: Some(80.0),
            charging: Some(false),
            ..Default::default()
        };
        assert!(outbox
            .observe_phone(&connected, true, None, 1_100)
            .unwrap());
        assert_eq!(outbox.status().pending_count, 3);
        assert_eq!(outbox.status().pending_events, 2);

        // Reopening keeps session, seqs and the queue.
        drop(outbox);
        let mut outbox = Outbox::open(&dir, endpoint, 1_200).unwrap();
        assert_eq!(outbox.session_id(), session);
        assert_eq!(outbox.status().pending_count, 3);

        // An unsent tail sample is coalesced, not appended.
        let mut changed = connected.clone();
        changed.battery_pct = Some(79.0);
        assert!(outbox
            .observe_phone(&changed, true, None, 1_300)
            .unwrap());
        assert_eq!(outbox.status().pending_count, 3);
        assert!(!outbox
            .observe_phone(&changed, true, None, 1_400)
            .unwrap());

        let first = outbox.next_to_send(None).unwrap().unwrap();
        assert_eq!(first.kind, "event");
        assert_eq!(first.name.as_deref(), Some("ble_connected"));
        let seq1 = first.seq;
        // Retry returns the exact same head message.
        assert_eq!(outbox.next_to_send(None).unwrap().unwrap(), first);
        assert!(outbox.acknowledge(seq1).unwrap());
        let second = outbox.next_to_send(None).unwrap().unwrap();
        assert_eq!(second.name.as_deref(), Some("ble_authenticated"));
        let seq2 = second.seq;
        assert_eq!(outbox.next_to_send(None).unwrap().unwrap(), second);

        // Acking events exposes the attempted snapshot. Further observations
        // append a new update because the snapshot is now frozen.
        assert!(outbox.acknowledge(seq2).unwrap());
        // Force the snapshot to be attempted, then mutate battery.
        let snapshot = outbox.next_to_send(None).unwrap().unwrap();
        assert_eq!(snapshot.kind, "snapshot");
        assert_eq!(snapshot.state["battery_pct"].value, serde_json::json!(79.0));
        let seq3 = snapshot.seq;
        let mut later = connected.clone();
        later.battery_pct = Some(78.0);
        assert!(outbox
            .observe_phone(&later, true, None, 1_500)
            .unwrap());
        assert_eq!(outbox.status().pending_count, 2);
        let head_after = outbox.state.entries[0].message.clone();
        assert_eq!(head_after.seq, seq3);
        assert_eq!(head_after.state["battery_pct"].value, serde_json::json!(79.0));

        assert!(outbox.acknowledge(seq3).unwrap());
        assert!(outbox.status().snapshot_sent);
        let update = outbox.next_to_send(None).unwrap().unwrap();
        assert_eq!(update.kind, "update");
        assert_eq!(update.state["battery_pct"].value, serde_json::json!(78.0));
        assert!(outbox.reject(update.seq).unwrap());
        assert_eq!(outbox.status().pending_count, 0);

        // Restart from disk: baseline is a new sample with a fresh seq.
        drop(outbox);
        let mut outbox = Outbox::open(&dir, endpoint, 1_600).unwrap();
        assert_eq!(outbox.session_id(), session);
        assert!(outbox.ensure_baseline(true, None, 1_600).unwrap());
        let baseline = outbox.next_to_send(None).unwrap().unwrap();
        assert_eq!(baseline.kind, "snapshot");
        assert_eq!(baseline.seq, update.seq + 1);
        assert_eq!(baseline.state["battery_pct"].value, serde_json::json!(78.0));
        // On reconnect with an empty queue, baseline repeats as a fresh snapshot.
        assert!(outbox.acknowledge(baseline.seq).unwrap());
        assert!(outbox.ensure_baseline(true, None, 1_700).unwrap());
        let baseline2 = outbox.next_to_send(None).unwrap().unwrap();
        assert_eq!(baseline2.kind, "snapshot");
        assert!(baseline2.seq > baseline.seq);

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn changing_endpoint_resets_session_and_queue() {
        let dir = temp_dir("endpoint");
        let mut outbox = Outbox::open(&dir, "wss://a.example/ws/device", 1_000).unwrap();
        let old_session = outbox.session_id().to_owned();
        let observation = PhoneObservation {
            ble_connected: true,
            authenticated: true,
            battery_pct: Some(50.0),
            charging: Some(true),
            ..Default::default()
        };
        outbox
            .observe_phone(&observation, true, None, 1_100)
            .unwrap();
        assert_eq!(outbox.status().pending_count, 3);
        // Same endpoint is a no-op.
        assert!(!outbox.set_endpoint("wss://a.example/ws/device").unwrap());
        assert_eq!(outbox.status().pending_count, 3);
        assert!(outbox.set_endpoint("wss://b.example/ws/device").unwrap());
        assert_ne!(outbox.session_id(), old_session);
        assert_eq!(outbox.status().pending_count, 0);
        // Last observation was reset too, so the new server gets events + snapshot.
        outbox
            .observe_phone(&observation, true, None, 1_200)
            .unwrap();
        assert_eq!(outbox.status().pending_count, 3);
        let first = outbox.next_to_send(None).unwrap().unwrap();
        assert_eq!(first.seq, 1);
        assert_eq!(first.session_id, outbox.session_id());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn disconnect_and_auth_loss_events() {
        let dir = temp_dir("events");
        let mut outbox = Outbox::open(&dir, "wss://a.example/ws/device", 1_000).unwrap();
        let mut observation = PhoneObservation::default();
        outbox.observe_phone(&observation, true, None, 1_000).unwrap();
        assert_eq!(outbox.status().pending_count, 0);
        observation.ble_connected = true;
        observation.authenticated = true;
        outbox.observe_phone(&observation, true, None, 1_100).unwrap();
        observation.authenticated = false;
        outbox.observe_phone(&observation, true, None, 1_200).unwrap();
        observation.ble_connected = false;
        outbox.observe_phone(&observation, true, None, 1_300).unwrap();
        let names: Vec<_> = outbox
            .state
            .entries
            .iter()
            .filter_map(|entry| entry.message.name.clone())
            .collect();
        assert_eq!(
            names,
            vec![
                "ble_connected",
                "ble_authenticated",
                "ble_auth_lost",
                "ble_disconnected"
            ]
        );
        let seqs: Vec<_> = outbox
            .state
            .entries
            .iter()
            .map(|entry| entry.message.seq)
            .collect();
        assert_eq!(seqs, vec![1, 2, 3, 4]);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn live_nodes_map_to_whitelisted_fields_and_daily_summary() {
        let dir = temp_dir("live");
        let endpoint = "wss://a.example/ws/device";
        let mut outbox = Outbox::open(&dir, endpoint, 1_000).unwrap();
        let base = PhoneObservation {
            ble_connected: true,
            authenticated: true,
            battery_pct: Some(36.0),
            charging: Some(false),
            ..Default::default()
        };
        outbox.observe_phone(&base, true, None, 1_000).unwrap();
        // Drain the two connection events and the initial snapshot.
        for _ in 0..3 {
            let message = outbox.next_to_send(None).unwrap().unwrap();
            outbox.acknowledge(message.seq).unwrap();
        }

        let mut live = base.clone();
        live.worn = Some(true);
        live.activity = Some("walking".to_owned());
        live.cadence_spm = Some(60);
        live.hr_bpm = Some(72);
        live.hr_zone = Some(2);
        live.stress_score = Some(36);
        live.stress_status = Some("valid".to_owned());
        live.vitality_score = Some(36);
        live.spo2_pct = Some(94);
        live.temp_board_c = Some(29.5);
        live.temp_bat_c = Some(27.9);
        live.steps = Some(7_036);
        live.distance_m = Some(4_599.3);
        live.calories_kcal = Some(494.0);
        live.exercise_min = Some(54);
        live.stand_count = Some(11);
        live.hr_max_today = Some(112);
        live.hr_min_today = Some(53);
        live.hr_resting_today = Some(54);
        live.local_date = Some("2026-12-21".to_owned());
        live.tz_offset_min = Some(480);
        assert!(outbox.observe_phone(&live, true, None, 2_000).unwrap());
        let update = outbox.next_to_send(None).unwrap().unwrap();
        assert_eq!(update.kind, "update");
        assert_eq!(update.state["worn"].value, serde_json::json!(true));
        assert_eq!(update.state["activity"].value, serde_json::json!("walking"));
        assert_eq!(update.state["cadence_spm"].value, serde_json::json!(60));
        assert_eq!(update.metrics["hr_bpm"].value, serde_json::json!(72));
        assert_eq!(update.metrics["hr_zone"].value, serde_json::json!(2));
        assert_eq!(update.metrics["spo2_pct"].value, serde_json::json!(94));
        assert_eq!(update.metrics["stress_score"].value, serde_json::json!(36));
        assert_eq!(update.metrics["stress_status"].value, serde_json::json!("valid"));
        assert_eq!(update.metrics["vitality_score"].value, serde_json::json!(36));
        assert_eq!(update.metrics["temp_board_c"].value, serde_json::json!(29.5));
        assert_eq!(update.metrics["temp_bat_c"].value, serde_json::json!(27.9));
        assert!(update.metrics.get("steps").is_none());
        let summary = &update.metrics["daily_summary"].value;
        assert_eq!(summary["local_date"], serde_json::json!("2026-12-21"));
        assert_eq!(summary["tz_offset_min"], serde_json::json!(480));
        assert_eq!(summary["steps"], serde_json::json!(7_036));
        assert_eq!(summary["distance_m"], serde_json::json!(4_599.3));
        assert_eq!(summary["calories_kcal"], serde_json::json!(494.0));
        assert_eq!(summary["exercise_minutes"], serde_json::json!(54));
        assert_eq!(summary["stand_count"], serde_json::json!(11));
        assert_eq!(summary["hr_max_today"], serde_json::json!(112));
        assert_eq!(summary["hr_min_today"], serde_json::json!(53));
        assert_eq!(summary["hr_resting_today"], serde_json::json!(54));
        assert_eq!(summary["source_ts"], serde_json::json!(2_000));
        outbox.acknowledge(update.seq).unwrap();

        // A battery-only change must not resend the unchanged daily summary.
        live.battery_pct = Some(35.0);
        assert!(outbox.observe_phone(&live, true, None, 3_000).unwrap());
        let battery_only = outbox.next_to_send(None).unwrap().unwrap();
        assert!(battery_only.metrics.is_empty());
        assert_eq!(battery_only.state["battery_pct"].value, serde_json::json!(35.0));
        outbox.acknowledge(battery_only.seq).unwrap();

        // Day rollover sends a fresh summary even if some values repeat.
        live.local_date = Some("2026-12-22".to_owned());
        live.steps = Some(10);
        assert!(outbox.observe_phone(&live, true, None, 4_000).unwrap());
        let rollover = outbox.next_to_send(None).unwrap().unwrap();
        assert_eq!(
            rollover.metrics["daily_summary"].value["local_date"],
            serde_json::json!("2026-12-22")
        );
        assert_eq!(
            rollover.metrics["daily_summary"].value["steps"],
            serde_json::json!(10)
        );
        outbox.acknowledge(rollover.seq).unwrap();

        // A restarted relay recovers the full latest set in one baseline snapshot.
        drop(outbox);
        let mut outbox = Outbox::open(&dir, endpoint, 5_000).unwrap();
        assert!(outbox.ensure_baseline(true, None, 5_000).unwrap());
        let baseline = outbox.next_to_send(None).unwrap().unwrap();
        assert_eq!(baseline.kind, "snapshot");
        assert_eq!(baseline.metrics["hr_bpm"].value, serde_json::json!(72));
        assert_eq!(baseline.metrics["spo2_pct"].value, serde_json::json!(94));
        assert_eq!(
            baseline.metrics["daily_summary"].value["local_date"],
            serde_json::json!("2026-12-22")
        );
        assert_eq!(baseline.state["battery_pct"].value, serde_json::json!(35.0));
        // A replayed baseline keeps each cached field's original source_ts.
        assert_eq!(baseline.source_ts, Some(4_000));
        assert_eq!(baseline.metrics["hr_bpm"].source_ts, 2_000);
        assert_eq!(baseline.metrics["spo2_pct"].source_ts, 2_000);
        assert_eq!(baseline.metrics["daily_summary"].source_ts, 4_000);
        assert_eq!(
            baseline.metrics["daily_summary"].value["source_ts"],
            serde_json::json!(4_000)
        );
        assert_eq!(baseline.state["battery_pct"].source_ts, 3_000);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn daily_report_hr_values_refresh_daily_summary() {
        let dir = temp_dir("daily-hr");
        let endpoint = "wss://a.example/ws/device";
        let mut outbox = Outbox::open(&dir, endpoint, 1_000).unwrap();
        let mut live = PhoneObservation {
            ble_connected: true,
            authenticated: true,
            battery_pct: Some(80.0),
            charging: Some(false),
            local_date: Some("2026-12-24".to_owned()),
            steps: Some(100),
            ..Default::default()
        };
        assert!(outbox.observe_phone(&live, true, None, 1_000).unwrap());
        for _ in 0..3 {
            let message = outbox.next_to_send(None).unwrap().unwrap();
            outbox.acknowledge(message.seq).unwrap();
        }

        live.hr_max_today = Some(112);
        live.hr_min_today = Some(53);
        live.hr_resting_today = Some(54);
        assert!(outbox.observe_phone(&live, true, None, 2_000).unwrap());
        let update = outbox.next_to_send(None).unwrap().unwrap();
        let summary = &update.metrics["daily_summary"].value;
        assert_eq!(summary["hr_max_today"], serde_json::json!(112));
        assert_eq!(summary["hr_min_today"], serde_json::json!(53));
        assert_eq!(summary["hr_resting_today"], serde_json::json!(54));
        assert_eq!(summary["source_ts"], serde_json::json!(2_000));
        outbox.acknowledge(update.seq).unwrap();

        // Only the resting HR changes: the whole daily snapshot is refreshed,
        // carrying forward the unchanged max/min values.
        live.hr_resting_today = Some(52);
        assert!(outbox.observe_phone(&live, true, None, 3_000).unwrap());
        let update = outbox.next_to_send(None).unwrap().unwrap();
        let summary = &update.metrics["daily_summary"].value;
        assert_eq!(summary["hr_max_today"], serde_json::json!(112));
        assert_eq!(summary["hr_min_today"], serde_json::json!(53));
        assert_eq!(summary["hr_resting_today"], serde_json::json!(52));
        assert_eq!(summary["source_ts"], serde_json::json!(3_000));
        outbox.acknowledge(update.seq).unwrap();

        // Clearing all heart fields omits them without erasing other daily data.
        live.hr_max_today = None;
        live.hr_min_today = None;
        live.hr_resting_today = None;
        assert!(outbox.observe_phone(&live, true, None, 4_000).unwrap());
        let update = outbox.next_to_send(None).unwrap().unwrap();
        let summary = &update.metrics["daily_summary"].value;
        assert!(summary.get("hr_max_today").is_none());
        assert!(summary.get("hr_min_today").is_none());
        assert!(summary.get("hr_resting_today").is_none());
        assert_eq!(summary["steps"], serde_json::json!(100));
        outbox.acknowledge(update.seq).unwrap();

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn unchanged_heart_rate_refreshes_with_measurement_timestamp() {
        let dir = temp_dir("hr-timestamp-refresh");
        let endpoint = "wss://a.example/ws/device";
        let mut outbox = Outbox::open(&dir, endpoint, 1_000).unwrap();
        let base = PhoneObservation {
            ble_connected: true,
            authenticated: true,
            battery_pct: Some(80.0),
            charging: Some(false),
            ..Default::default()
        };
        outbox.observe_phone(&base, true, None, 1_000).unwrap();
        for _ in 0..3 {
            let message = outbox.next_to_send(None).unwrap().unwrap();
            outbox.acknowledge(message.seq).unwrap();
        }

        let mut live = base.clone();
        live.hr_bpm = Some(72);
        live.hr_zone = Some(2);
        live.hr_source_ts = Some(1_700_876_000_000);
        assert!(outbox.observe_phone(&live, true, None, 2_000).unwrap());
        let first = outbox.next_to_send(None).unwrap().unwrap();
        assert_eq!(first.kind, "update");
        assert_eq!(first.metrics["hr_bpm"].value, serde_json::json!(72));
        assert_eq!(first.metrics["hr_bpm"].source_ts, 1_700_876_000_000);
        assert_eq!(first.metrics["hr_zone"].value, serde_json::json!(2));
        assert_eq!(first.metrics["hr_zone"].source_ts, 1_700_876_000_000);
        outbox.acknowledge(first.seq).unwrap();

        // Same BPM with a newer measurement timestamp must still be sent.
        live.hr_source_ts = Some(1_700_876_001_000);
        assert!(outbox.observe_phone(&live, true, None, 5_000).unwrap());
        let refresh = outbox.next_to_send(None).unwrap().unwrap();
        assert_eq!(refresh.kind, "update");
        assert_eq!(refresh.metrics["hr_bpm"].value, serde_json::json!(72));
        assert_eq!(refresh.metrics["hr_bpm"].source_ts, 1_700_876_001_000);
        assert!(refresh.metrics.get("hr_zone").is_none());
        outbox.acknowledge(refresh.seq).unwrap();

        // Exact duplicate observation is still a no-op.
        assert!(!outbox.observe_phone(&live, true, None, 5_500).unwrap());
        assert_eq!(outbox.status().pending_count, 0);

        // A restarted relay baseline preserves the HR measurement timestamp.
        drop(outbox);
        let mut outbox = Outbox::open(&dir, endpoint, 10_000).unwrap();
        assert!(outbox.ensure_baseline(true, None, 10_000).unwrap());
        let baseline = outbox.next_to_send(None).unwrap().unwrap();
        assert_eq!(baseline.kind, "snapshot");
        assert_eq!(baseline.metrics["hr_bpm"].value, serde_json::json!(72));
        assert_eq!(baseline.metrics["hr_bpm"].source_ts, 1_700_876_001_000);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn unchanged_spo2_and_stress_refresh_with_measurement_timestamps() {
        let dir = temp_dir("timestamp-refresh");
        let endpoint = "wss://a.example/ws/device";
        let mut outbox = Outbox::open(&dir, endpoint, 1_000).unwrap();
        let base = PhoneObservation {
            ble_connected: true,
            authenticated: true,
            battery_pct: Some(80.0),
            charging: Some(false),
            ..Default::default()
        };
        outbox.observe_phone(&base, true, None, 1_000).unwrap();
        for _ in 0..3 {
            let message = outbox.next_to_send(None).unwrap().unwrap();
            outbox.acknowledge(message.seq).unwrap();
        }

        let mut live = base.clone();
        live.spo2_pct = Some(98);
        live.spo2_source_ts = Some(1_700_876_810_000);
        live.stress_score = Some(36);
        live.stress_status = Some("valid".to_owned());
        live.stress_source_ts = Some(1_700_876_963_000);
        assert!(outbox
            .observe_phone(&live, true, None, 2_000)
            .unwrap());
        let first = outbox.next_to_send(None).unwrap().unwrap();
        assert_eq!(first.metrics["spo2_pct"].value, serde_json::json!(98));
        assert_eq!(first.metrics["spo2_pct"].source_ts, 1_700_876_810_000);
        assert_eq!(first.metrics["stress_score"].value, serde_json::json!(36));
        assert_eq!(first.metrics["stress_status"].value, serde_json::json!("valid"));
        assert_eq!(first.metrics["stress_score"].source_ts, 1_700_876_963_000);
        assert_eq!(first.metrics["stress_status"].source_ts, 1_700_876_963_000);
        assert_eq!(first.source_ts, Some(2_000));
        outbox.acknowledge(first.seq).unwrap();

        // Same values with newer measurement timestamps must still be sent.
        live.spo2_source_ts = Some(1_700_877_410_000);
        live.stress_source_ts = Some(1_700_877_563_000);
        assert!(outbox
            .observe_phone(&live, true, None, 10_000)
            .unwrap());
        let refresh = outbox.next_to_send(None).unwrap().unwrap();
        assert_eq!(refresh.kind, "update");
        assert_eq!(refresh.metrics["spo2_pct"].value, serde_json::json!(98));
        assert_eq!(refresh.metrics["spo2_pct"].source_ts, 1_700_877_410_000);
        assert_eq!(refresh.metrics["stress_score"].value, serde_json::json!(36));
        assert_eq!(refresh.metrics["stress_score"].source_ts, 1_700_877_563_000);
        assert_eq!(refresh.metrics["stress_status"].source_ts, 1_700_877_563_000);
        assert_eq!(refresh.source_ts, Some(10_000));
        outbox.acknowledge(refresh.seq).unwrap();

        // Exact duplicate observation is still a no-op.
        assert!(!outbox
            .observe_phone(&live, true, None, 11_000)
            .unwrap());
        assert_eq!(outbox.status().pending_count, 0);

        // Clearing stress to no_data omits the score and uses current time when
        // no payload timestamp is available.
        live.stress_score = None;
        live.stress_status = Some("no_data".to_owned());
        live.stress_source_ts = None;
        assert!(outbox
            .observe_phone(&live, true, None, 12_000)
            .unwrap());
        let no_data = outbox.next_to_send(None).unwrap().unwrap();
        assert!(no_data.metrics.get("stress_score").is_none());
        assert_eq!(no_data.metrics["stress_status"].value, serde_json::json!("no_data"));
        assert_eq!(no_data.metrics["stress_status"].source_ts, 12_000);
        outbox.acknowledge(no_data.seq).unwrap();

        // A restarted relay baseline preserves payload timestamps.
        drop(outbox);
        let mut outbox = Outbox::open(&dir, endpoint, 20_000).unwrap();
        assert!(outbox.ensure_baseline(true, None, 20_000).unwrap());
        let baseline = outbox.next_to_send(None).unwrap().unwrap();
        assert_eq!(baseline.kind, "snapshot");
        assert_eq!(baseline.metrics["spo2_pct"].value, serde_json::json!(98));
        assert_eq!(baseline.metrics["spo2_pct"].source_ts, 1_700_877_410_000);
        assert_eq!(
            baseline.metrics["stress_status"].source_ts,
            12_000
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn phone_observation_excludes_capture_health_fields() {
        let dir = temp_dir("capture-health");
        let endpoint = "wss://a.example/ws/device";
        let mut outbox = Outbox::open(&dir, endpoint, 1_000).unwrap();
        let observation: PhoneObservation = serde_json::from_value(serde_json::json!({
            "batteryPct": 80,
            "sleepState": "asleep",
            "sleepSourceTs": 1_000,
            "hrvMs": 56,
            "hrvSourceTs": 1_000
        })).unwrap();
        assert!(outbox.observe_phone(&observation, true, None, 1_000).unwrap());
        let update = outbox.next_to_send(None).unwrap().unwrap();
        assert_eq!(update.state["battery_pct"].value, serde_json::json!(80.0));
        assert!(!update.state.contains_key("sleep_state"));
        assert!(update.metrics.is_empty());
        outbox.acknowledge(update.seq).unwrap();
        drop(outbox);
        let mut outbox = Outbox::open(&dir, endpoint, 2_000).unwrap();
        assert!(outbox.ensure_baseline(true, None, 2_000).unwrap());
        let baseline = outbox.next_to_send(None).unwrap().unwrap();
        assert!(!baseline.state.contains_key("sleep_state"));
        assert!(baseline.metrics.is_empty());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn next_to_send_after_batches_unacked_messages_in_order() {
        let dir = temp_dir("batch");
        let mut outbox = Outbox::open(&dir, "wss://a.example/ws/device", 1_000).unwrap();
        let observation = PhoneObservation {
            ble_connected: true,
            authenticated: true,
            battery_pct: Some(80.0),
            charging: Some(false),
            ..Default::default()
        };
        outbox
            .observe_phone(&observation, true, None, 1_100)
            .unwrap();
        assert_eq!(outbox.status().pending_count, 3);

        let device = DeviceMeta {
            display_name: "Kairo Node".to_owned(),
            model: "Band".to_owned(),
            firmware: "1.0".to_owned(),
        };
        let batch = outbox.next_to_send_after(0, Some(&device), 2).unwrap();
        assert_eq!(batch.iter().map(|m| m.seq).collect::<Vec<_>>(), vec![1, 2]);
        assert!(batch.iter().all(|m| m.device.is_some()));
        let next = outbox.next_to_send_after(2, Some(&device), 10).unwrap();
        assert_eq!(next.iter().map(|m| m.seq).collect::<Vec<_>>(), vec![3]);
        assert!(outbox.next_to_send_after(3, Some(&device), 10).unwrap().is_empty());

        // Acked messages advance the watermark; remaining unacked entries stay pending.
        assert!(outbox.acknowledge(1).unwrap());
        assert!(outbox.acknowledge(2).unwrap());
        assert!(outbox.acknowledge(3).unwrap());
        assert_eq!(outbox.status().pending_count, 0);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn legacy_stand_hours_observation_maps_to_stand_count() {
        let legacy: ObservedPhone =
            serde_json::from_str(r#"{"stand_hours": 11, "local_date": "2026-12-21"}"#).unwrap();
        assert_eq!(legacy.stand_count, Some(11));
        let observation: PhoneObservation =
            serde_json::from_str(r#"{"standHours": 11}"#).unwrap();
        assert_eq!(observation.stand_count, Some(11));
        let summary = legacy
            .daily_summary(2_000)
            .expect("summary should include legacy stand count");
        assert_eq!(summary["source_ts"], serde_json::json!(2_000));
        let observation = PhoneObservation {
            steps: Some(10),
            stand_count: Some(11),
            local_date: Some("2026-12-21".to_owned()),
            ..Default::default()
        };
        let observed = observation.observed();
        let summary = observed.daily_summary(2_000).unwrap();
        assert_eq!(summary["stand_count"], serde_json::json!(11));
        assert!(summary.get("stand_hours").is_none());
    }
}
