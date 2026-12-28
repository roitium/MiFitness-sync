use crate::canopus_connect::{ConnectPayload, DATA_MAX};
use crate::client::{ClientError, ClientEvent, MiWearClient};
use crate::cpc2::ResultCode;
use crate::health::HealthRecord;
use crate::live::{
    apply_live_payload, has_valid_pedometer_record, mark_activity_idle, LiveMetricsSnapshot,
    PEDOMETER_STALE_AFTER_MS,
};
use crate::module_manager::{ModuleManager, ModuleManagerSnapshot};
use crate::mpp1::{
    Mpp1Frame, FLAG_CANOPUS_VIRTUAL, VIRTUAL_TOPIC_SLEEP_STAGE, VIRTUAL_TOPIC_SLEEP_SUMMARY,
};
use crate::offline::{decode_segment, parse_transfer};
use crate::proto::CompanionPlatform;
use crate::sleep::{
    decode_stage_payload, decode_summary_payload, FinalSleepAssembler, SleepError, SleepSnapshot,
    StageTimeline, SummaryRecord,
};
use crate::storage::{LocalFileSnapshot, LocalStore};
use crate::waveform::{append_ppg_payload, build_waveform, PpgBuffer, PPG_WINDOW_SECONDS};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::PathBuf;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

pub const MODULE_ID: &str = "kairo_probe";

const STREAM_INTERVAL_MS: u32 = 10_000;
const PROBE_DURATION_MS: u32 = 120_000;
const WAVE_MAX_POINTS: usize = 160;
const CAP1_MAGIC: &[u8; 4] = b"CAP1";

const DEFAULT_TOPICS: &[(&str, u32)] = &[
    ("ppgq0", 3),
    ("ppgq1", 48),
    ("ppgq2", 49),
    ("ppgq3", 50),
    ("accel0", 7),
    ("gyro0", 8),
    ("mag0", 45),
    ("light0", 44),
    ("temp1", 51),
    ("compass0", 36),
    ("ots0", 46),
    ("battery_state0", 32),
    ("board_temp0", 33),
    ("screen_status0", 34),
    ("work_mode0", 52),
];

const DEFAULT_SELECTED_TOPICS: &[&str] = &[
    "ppgq0",
    "ppgq1",
    "ppgq2",
    "ppgq3",
    "accel0",
    "gyro0",
    "mag0",
    "light0",
    "temp1",
    "battery_state0",
];

/// Nodes that must never be opened during normal capture. On Band 10 Pro
/// firmware 3.101.043, opening `algo_osahs_mem0` suppresses official
/// stress/HRV output and opening `algo_stress0` interferes with official
/// stress measurement, so both stay visible but disabled in the client.
const BLOCKED_TOPICS: &[&str] = &["algo_osahs_mem0", "algo_stress0"];

fn is_topic_blocked(name: &str) -> bool {
    BLOCKED_TOPICS.contains(&name)
}

const DAILY_SELECTED_TOPICS: &[&str] = &[
    "battery_state0",
    "board_temp0",
    "algo_heartrate0",
    "topic_data_hr0",
    "topic_data_stress0",
    "topic_data_vigor0",
    "topic_data_spo20",
    "algo_pedometer0",
    "algo_off_body0",
    "algo_af0",
    "algo_osahs0",
    "algo_sleep0",
    "algo_stress1",
    "algo_hrv1",
    "algo_actigraphy0",
    "algo_vitality0",
    "daily_report0",
    "algo_wrist_tilt0",
    "canopus_sleep_stage0",
    "canopus_sleep_summary0",
];

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureConfig {
    pub high_hz: u32,
    pub low_hz: u32,
    pub p1_high: bool,
    pub p2_high: bool,
    pub record_minutes: u32,
    pub record_max_mib: u32,
    pub wave_topic: String,
    pub wave_channel: usize,
    pub wave_filtered: bool,
    pub persist_local: bool,
}

impl Default for CaptureConfig {
    fn default() -> Self {
        Self {
            high_hz: 100,
            low_hz: 25,
            p1_high: false,
            p2_high: false,
            record_minutes: 30,
            record_max_mib: 8,
            wave_topic: "ppgq0".to_string(),
            wave_channel: 1,
            wave_filtered: true,
            persist_local: true,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TopicSnapshot {
    pub id: u32,
    pub name: String,
    pub description: String,
    pub selected: bool,
    pub blocked: bool,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureMetrics {
    pub firmware_frames: u64,
    pub firmware_bytes: u64,
    pub firmware_duplicates: u64,
    pub busy: u64,
    pub lost: u64,
    pub battery: Option<u32>,
    pub charging: Option<i32>,
    pub rx_frames: u64,
    pub rx_bytes: u64,
    pub rx_gaps: u64,
    pub last_seq: Option<u32>,
    pub last_topic: Option<String>,
    pub record_frames: u64,
    pub record_raw_bytes: u64,
    pub record_stored_bytes: u64,
    pub record_segments: u32,
    pub record_duration_ms: u32,
    pub record_max_bytes: u64,
    pub record_elapsed_ms: u64,
    pub record_replay_bytes: u64,
    pub record_replay_total_bytes: u64,
    pub record_replay_files: u32,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WaveformSnapshot {
    pub topic: String,
    pub channel: usize,
    pub filtered_mode: bool,
    pub sample_rate_hz: f64,
    pub span_seconds: f64,
    pub window_samples: usize,
    pub raw: Vec<f64>,
    pub filtered: Vec<f64>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordSnapshot {
    pub capture_id: u32,
    pub segments: u32,
    pub complete_segments: u32,
    pub bytes: u64,
    pub records: u64,
    pub downloaded: bool,
    pub downloaded_segments: usize,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadedSnapshot {
    pub capture_id: u32,
    pub segments: usize,
    pub complete_segments: usize,
    pub bytes: u64,
    pub frames: u64,
    pub raw_bytes: u64,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeSnapshot {
    pub nodes: u32,
    pub completed: u32,
    pub opened: u32,
    pub data_nodes: u32,
    pub file_bytes: u64,
    pub file_frames: u64,
    pub replay_bytes: u64,
    pub replay_frames: u64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureSnapshot {
    pub authenticated: bool,
    pub listening: bool,
    pub running: bool,
    pub stopping: bool,
    pub recording: bool,
    pub probing: bool,
    pub probe_replaying: bool,
    pub record_replaying: bool,
    pub capture_id: Option<u32>,
    pub record_capture_id: Option<u32>,
    pub status: String,
    pub error: Option<String>,
    pub catalog_initialized: bool,
    pub topics: Vec<TopicSnapshot>,
    pub selected_count: usize,
    pub selected_preset: Option<String>,
    pub config: CaptureConfig,
    pub metrics: CaptureMetrics,
    pub live: LiveMetricsSnapshot,
    pub sleep: SleepSnapshot,
    pub pending_health_records: usize,
    pub waveform: WaveformSnapshot,
    pub records: Vec<RecordSnapshot>,
    pub downloaded: Vec<DownloadedSnapshot>,
    pub active_topics: Vec<String>,
    pub opened_topics: Vec<String>,
    pub probe: ProbeSnapshot,
    pub last_export: String,
    pub storage_root: String,
    pub local_files: Vec<LocalFileSnapshot>,
}

#[derive(Clone, Default)]
struct OfflineRecordGroup {
    capture_id: u32,
    bytes: u64,
    records: u64,
    segments: u32,
    complete_segments: u32,
}

struct OfflineTransfer {
    capture_id: u32,
    segment: u16,
    total_bytes: u32,
    bytes: Vec<u8>,
}

#[derive(Clone, Default)]
struct SegmentMeta {
    complete: bool,
    records: u32,
    raw_bytes: u64,
    frames: u32,
}

#[derive(Clone, Default)]
struct DownloadedCapture {
    segments: BTreeMap<u16, Vec<u8>>,
    metas: BTreeMap<u16, SegmentMeta>,
}

pub struct CaptureRuntime {
    authenticated: bool,
    running: bool,
    stopping: bool,
    recording: bool,
    probing: bool,
    probe_replaying: bool,
    record_replaying: bool,
    capture_id: Option<u32>,
    record_capture_id: Option<u32>,
    status: String,
    error: Option<String>,
    known_topics: BTreeMap<String, u32>,
    discovered_topics: BTreeMap<String, u32>,
    collecting_discovery: bool,
    catalog_initialized: bool,
    selected_topics: BTreeSet<String>,
    selected_preset: Option<String>,
    config: CaptureConfig,
    metrics: CaptureMetrics,
    live_metrics: LiveMetricsSnapshot,
    sleep_stage: StageTimeline,
    sleep_final: FinalSleepAssembler,
    sleep_errors: u64,
    sleep_last_error: Option<String>,
    health_records: VecDeque<HealthRecord>,
    pedometer_seen_ms: Option<u64>,
    active_topics: BTreeSet<String>,
    opened_topics: BTreeSet<String>,
    ppg: BTreeMap<String, PpgBuffer>,
    offline_records: BTreeMap<u32, OfflineRecordGroup>,
    active_transfer: Option<OfflineTransfer>,
    downloaded: BTreeMap<u32, DownloadedCapture>,
    probe: ProbeSnapshot,
    last_export: String,
    capture_counter: u32,
    store: Option<LocalStore>,
    live_capture_id: Option<u32>,
}

impl Default for CaptureRuntime {
    fn default() -> Self {
        Self::new()
    }
}

impl CaptureRuntime {
    pub fn new() -> Self {
        Self::with_storage(None)
    }

    pub fn with_storage(storage_root: Option<PathBuf>) -> Self {
        let known_topics = DEFAULT_TOPICS
            .iter()
            .map(|(name, id)| ((*name).to_string(), *id))
            .collect();
        let selected_topics = DEFAULT_SELECTED_TOPICS
            .iter()
            .filter(|name| !is_topic_blocked(name))
            .map(|name| (*name).to_string())
            .collect();
        let mut runtime = Self {
            authenticated: false,
            running: false,
            stopping: false,
            recording: false,
            probing: false,
            probe_replaying: false,
            record_replaying: false,
            capture_id: None,
            record_capture_id: None,
            status: "等待连接手环".to_string(),
            error: None,
            known_topics,
            discovered_topics: BTreeMap::new(),
            collecting_discovery: false,
            catalog_initialized: false,
            selected_topics,
            selected_preset: None,
            config: CaptureConfig::default(),
            metrics: CaptureMetrics::default(),
            live_metrics: LiveMetricsSnapshot::default(),
            sleep_stage: StageTimeline::default(),
            sleep_final: FinalSleepAssembler::default(),
            sleep_errors: 0,
            sleep_last_error: None,
            health_records: VecDeque::new(),
            pedometer_seen_ms: None,
            active_topics: BTreeSet::new(),
            opened_topics: BTreeSet::new(),
            ppg: BTreeMap::new(),
            offline_records: BTreeMap::new(),
            active_transfer: None,
            downloaded: BTreeMap::new(),
            probe: ProbeSnapshot::default(),
            last_export: String::new(),
            capture_counter: 1,
            store: storage_root.map(LocalStore::new),
            live_capture_id: None,
        };
        runtime.load_offline();
        runtime
    }

    fn load_offline(&mut self) {
        let Some(loaded_items) = self
            .store
            .as_ref()
            .map(LocalStore::load_offline)
        else {
            return;
        };
        let mut catalogs = BTreeMap::new();
        for loaded in loaded_items {
            let catalog = catalogs.entry(loaded.capture_id).or_insert_with(|| {
                self.store.as_ref().map(|store| store.offline_catalog(loaded.capture_id))
                    .unwrap_or_default().iter()
                    .filter_map(|text| field_value(text, "entries"))
                    .flat_map(parse_discovery_entries).collect::<BTreeMap<_, _>>()
            });
            let capture = self.downloaded.entry(loaded.capture_id).or_default();
            capture.segments.insert(loaded.segment, loaded.bytes.clone());
            capture.metas.insert(
                loaded.segment,
                SegmentMeta {
                    complete: loaded.complete,
                    records: loaded.records,
                    raw_bytes: loaded.raw_bytes,
                    frames: loaded.frames,
                },
            );
            if let Ok(decoded) = decode_segment(&loaded.bytes) {
                for frame in decoded.frames {
                    self.apply_offline_health_frame(&frame, catalog);
                }
            }
        }
    }

    pub fn set_authenticated(&mut self, authenticated: bool) {
        self.authenticated = authenticated;
        if authenticated {
            self.status = "Canopus 通道已就绪".to_string();
            self.error = None;
        } else {
            self.on_disconnected();
        }
    }

    pub fn set_listening(&mut self, listening: bool) {
        if listening {
            self.status = "已订阅 Canopus 模块 kairo_probe".to_string();
            self.error = None;
        } else {
            self.status = "Canopus 模块监听已断开".to_string();
        }
    }

    pub fn on_disconnected(&mut self) {
        self.authenticated = false;
        self.running = false;
        self.stopping = false;
        self.recording = false;
        self.probing = false;
        self.probe_replaying = false;
        self.record_replaying = false;
        self.capture_id = None;
        self.record_capture_id = None;
        self.active_topics.clear();
        self.opened_topics.clear();
        self.active_transfer = None;
        self.offline_records.clear();
        self.live_capture_id = None;
        if let Some(store) = self.store.as_mut() {
            store.end_live();
        }
        for buffer in self.ppg.values_mut() {
            buffer.clear();
        }
        self.status = "手环已断开".to_string();
    }

    pub fn set_error(&mut self, message: impl Into<String>) {
        let message = message.into();
        self.error = Some(message.clone());
        self.status = message;
    }

    pub fn configure(
        &mut self,
        high_hz: Option<u32>,
        low_hz: Option<u32>,
        p1_high: Option<bool>,
        p2_high: Option<bool>,
        record_minutes: Option<u32>,
        record_max_mib: Option<u32>,
        wave_topic: Option<String>,
        wave_channel: Option<usize>,
        wave_filtered: Option<bool>,
        persist_local: Option<bool>,
    ) {
        let was_persisting = self.config.persist_local;
        if let Some(value) = high_hz {
            self.config.high_hz = value.clamp(1, 1_000);
        }
        if let Some(value) = low_hz {
            self.config.low_hz = value.clamp(1, 1_000);
        }
        if let Some(value) = p1_high {
            self.config.p1_high = value;
        }
        if let Some(value) = p2_high {
            self.config.p2_high = value;
        }
        if let Some(value) = record_minutes {
            self.config.record_minutes = value.min(1_440);
        }
        if let Some(value) = record_max_mib {
            self.config.record_max_mib = value.clamp(1, 16);
        }
        if let Some(value) = wave_topic {
            if ["ppgq0", "ppgq1", "ppgq2", "ppgq3"].contains(&value.as_str()) {
                self.config.wave_topic = value;
            }
        }
        if let Some(value) = wave_channel {
            self.config.wave_channel = value.min(3);
        }
        if let Some(value) = wave_filtered {
            self.config.wave_filtered = value;
        }
        if let Some(value) = persist_local {
            self.config.persist_local = value;
        }
        if was_persisting != self.config.persist_local {
            if !self.config.persist_local {
                if let Some(store) = self.store.as_mut() {
                    store.end_live();
                }
            } else if let Some(capture_id) = self.live_capture_id {
                if self.running && !self.recording && !self.record_replaying {
                    self.begin_live(capture_id);
                }
            }
        }
    }

    pub fn select_topic(&mut self, name: &str, selected: bool) {
        if is_topic_blocked(name) {
            self.selected_topics.remove(name);
            return;
        }
        if !self.known_topics.contains_key(name) {
            return;
        }
        if selected {
            self.selected_topics.insert(name.to_string());
        } else {
            self.selected_topics.remove(name);
        }
        self.selected_preset = None;
    }

    pub fn set_selection_mode(&mut self, mode: &str) -> Result<(), String> {
        match mode {
            "all" => {
                self.selected_topics = self
                    .known_topics
                    .keys()
                    .filter(|name| !is_topic_blocked(name))
                    .cloned()
                    .collect();
                self.selected_preset = None;
            }
            "clear" => {
                self.selected_topics.clear();
                self.selected_preset = None;
            }
            "default" => self.set_selection_defaults(),
            "daily" => self.apply_selection_preset("daily")?,
            _ => return Err(format!("未知的节点选择模式：{mode}")),
        }
        Ok(())
    }

    fn apply_selection_preset(&mut self, preset: &str) -> Result<(), String> {
        let names = match preset {
            "daily" => DAILY_SELECTED_TOPICS,
            _ => return Err(format!("未知的采集预设：{preset}")),
        };
        // Keep the preset active even before the device catalog arrives; when
        // UORB_LIST replaces known_topics it is applied again to the new ids.
        self.selected_topics = names
            .iter()
            .filter(|name| {
                !is_topic_blocked(name) && self.known_topics.contains_key(**name)
            })
            .map(|name| (*name).to_string())
            .collect();
        self.selected_preset = Some(preset.to_string());
        Ok(())
    }

    fn set_selection_defaults(&mut self) {
        let mut defaults: BTreeSet<String> = DEFAULT_SELECTED_TOPICS
            .iter()
            .filter(|name| {
                !is_topic_blocked(name) && self.known_topics.contains_key(**name)
            })
            .map(|name| (*name).to_string())
            .collect();
        if defaults.is_empty() {
            defaults = self
                .known_topics
                .keys()
                .filter(|name| !is_topic_blocked(name))
                .take(8)
                .cloned()
                .collect();
        }
        self.selected_topics = defaults;
        self.selected_preset = None;
    }

    pub fn snapshot(&self) -> CaptureSnapshot {
        self.snapshot_with_listening(false)
    }

    pub fn pending_health_records(&self, limit: usize) -> Vec<HealthRecord> {
        self.health_records.iter().take(limit).cloned().collect()
    }

    pub fn acknowledge_health_records(&mut self, count: usize) {
        let count = count.min(self.health_records.len());
        self.health_records.drain(..count);
    }

    pub fn snapshot_with_listening(&self, listening: bool) -> CaptureSnapshot {
        let topics = ordered_topics(&self.known_topics)
            .into_iter()
            .map(|(name, id)| TopicSnapshot {
                id,
                description: topic_description(&name).to_string(),
                selected: self.selected_topics.contains(&name),
                blocked: is_topic_blocked(&name),
                name,
            })
            .collect();
        let waveform = self.waveform_snapshot();
        let mut records: BTreeMap<u32, RecordSnapshot> = self
            .offline_records
            .values()
            .map(|group| {
                (
                    group.capture_id,
                    RecordSnapshot {
                        capture_id: group.capture_id,
                        segments: group.segments,
                        complete_segments: group.complete_segments,
                        bytes: group.bytes,
                        records: group.records,
                        downloaded: self.downloaded.contains_key(&group.capture_id),
                        downloaded_segments: self
                            .downloaded
                            .get(&group.capture_id)
                            .map_or(0, |capture| capture.segments.len()),
                    },
                )
            })
            .collect();
        for (capture_id, capture) in &self.downloaded {
            records.entry(*capture_id).or_insert_with(|| RecordSnapshot {
                capture_id: *capture_id,
                segments: capture.segments.len() as u32,
                complete_segments: capture
                    .metas
                    .values()
                    .filter(|meta| meta.complete)
                    .count() as u32,
                bytes: capture.metas.values().map(|meta| meta.raw_bytes).sum(),
                records: capture.metas.values().map(|meta| u64::from(meta.records)).sum(),
                downloaded: true,
                downloaded_segments: capture.segments.len(),
            });
        }
        let records: Vec<RecordSnapshot> = records.into_values().collect();
        let downloaded = self
            .downloaded
            .iter()
            .map(|(capture_id, capture)| {
                let bytes = capture
                    .segments
                    .values()
                    .map(|value| value.len() as u64)
                    .sum();
                let complete_segments = capture.metas.values().filter(|meta| meta.complete).count();
                let frames = capture
                    .metas
                    .values()
                    .map(|meta| u64::from(meta.frames))
                    .sum();
                let raw_bytes = capture.metas.values().map(|meta| meta.raw_bytes).sum();
                DownloadedSnapshot {
                    capture_id: *capture_id,
                    segments: capture.segments.len(),
                    complete_segments,
                    bytes,
                    frames,
                    raw_bytes,
                }
            })
            .collect();
        CaptureSnapshot {
            authenticated: self.authenticated,
            listening,
            running: self.running,
            stopping: self.stopping,
            recording: self.recording,
            probing: self.probing,
            probe_replaying: self.probe_replaying,
            record_replaying: self.record_replaying,
            capture_id: self.capture_id,
            record_capture_id: self.record_capture_id,
            status: self.status.clone(),
            error: self.error.clone(),
            catalog_initialized: self.catalog_initialized,
            selected_count: self.selected_topics.len(),
            selected_preset: self.selected_preset.clone(),
            topics,
            config: self.config.clone(),
            metrics: self.metrics.clone(),
            live: self.live_metrics.clone(),
            sleep: SleepSnapshot {
                stage: self.sleep_stage.summary(),
                final_sessions: self.sleep_final.sessions(),
                errors: self.sleep_errors,
                last_error: self.sleep_last_error.clone(),
            },
            pending_health_records: self.health_records.len(),
            waveform,
            records,
            downloaded,
            active_topics: self.active_topics.iter().cloned().collect(),
            opened_topics: self.opened_topics.iter().cloned().collect(),
            probe: self.probe.clone(),
            last_export: self.last_export.clone(),
            storage_root: self
                .store
                .as_ref()
                .map(|store| store.root().to_string_lossy().into_owned())
                .unwrap_or_default(),
            local_files: self
                .store
                .as_ref()
                .map(LocalStore::local_files)
                .unwrap_or_default(),
        }
    }

    pub fn waveform_snapshot(&self) -> WaveformSnapshot {
        let topic = if self.ppg.contains_key(&self.config.wave_topic) {
            self.config.wave_topic.clone()
        } else {
            self.ppg
                .keys()
                .find(|name| name.starts_with("ppgq"))
                .cloned()
                .unwrap_or_else(|| "ppgq0".to_string())
        };
        let buffer = self.ppg.get(&topic);
        let trace = buffer
            .map(|buffer| build_waveform(buffer, self.config.wave_channel, PPG_WINDOW_SECONDS))
            .unwrap_or_default();
        let (raw, filtered) = trace.display_points(self.config.wave_filtered, WAVE_MAX_POINTS);
        WaveformSnapshot {
            topic,
            channel: self.config.wave_channel,
            filtered_mode: self.config.wave_filtered,
            sample_rate_hz: trace.sample_rate_hz,
            span_seconds: trace.span_seconds(),
            window_samples: trace.window_samples,
            raw,
            filtered,
        }
    }

    pub fn prepare_stream_start(&mut self, now_ms: u64) -> Result<(String, u32), String> {
        let (command, capture_id) = self.prepare_start_command(now_ms, false)?;
        self.reset_live_metrics(Some(capture_id));
        self.pedometer_seen_ms = Some(now_ms);
        self.running = true;
        self.stopping = false;
        self.recording = false;
        self.probing = false;
        self.record_replaying = false;
        self.error = None;
        self.status = format!("已发送开始命令 capture_id={capture_id}");
        self.begin_live(capture_id);
        Ok((command, capture_id))
    }

    pub fn prepare_record_start(&mut self, now_ms: u64) -> Result<(String, u32), String> {
        let (command, capture_id) = self.prepare_start_command(now_ms, true)?;
        self.reset_live_metrics(Some(capture_id));
        self.running = true;
        self.stopping = false;
        self.recording = true;
        self.probing = false;
        self.record_replaying = false;
        self.record_capture_id = Some(capture_id);
        self.live_capture_id = None;
        if let Some(store) = self.store.as_mut() {
            store.end_live();
        }
        self.metrics.record_duration_ms = record_duration_ms(self.config.record_minutes);
        self.metrics.record_max_bytes =
            u64::from(self.config.record_max_mib.clamp(1, 16)) * 1024 * 1024;
        self.error = None;
        self.status = format!("已发送离线记录命令 capture_id={capture_id}");
        Ok((command, capture_id))
    }

    pub fn prepare_probe_start(&mut self, now_ms: u64) -> (String, u32) {
        let capture_id = self.next_capture_id(now_ms);
        let command = format!(
            "PROBE_ALL duration_ms={} capture_id={} wake=0",
            PROBE_DURATION_MS, capture_id
        );
        self.reset_live_metrics(Some(capture_id));
        self.running = true;
        self.stopping = false;
        self.probing = true;
        self.probe_replaying = false;
        self.error = None;
        self.status = format!("已发送全节点探测命令 capture_id={capture_id}");
        self.begin_live(capture_id);
        (command, capture_id)
    }

    pub fn prepare_stop(&mut self) -> String {
        self.stopping = true;
        self.status = "已发送 STOP，等待固件确认".to_string();
        "STOP".to_string()
    }

    pub fn prepare_record_list(&mut self) -> String {
        self.status = "正在读取手环离线记录列表".to_string();
        "RECORD_LIST".to_string()
    }

    pub fn prepare_record_replay(&mut self, capture_id: u32) -> String {
        self.live_capture_id = None;
        if let Some(store) = self.store.as_mut() {
            store.end_live();
        }
        self.record_replaying = true;
        self.running = true;
        self.stopping = false;
        self.record_capture_id = Some(capture_id);
        self.capture_id = Some(capture_id);
        self.active_transfer = None;
        self.downloaded.remove(&capture_id);
        self.metrics.record_replay_bytes = 0;
        self.metrics.record_replay_total_bytes = 0;
        self.metrics.record_replay_files = 0;
        self.error = None;
        self.status = format!("正在从手环回传离线记录 capture_id={capture_id}");
        format!("RECORD_REPLAY capture_id={capture_id}")
    }

    pub fn prepare_record_delete(&mut self, capture_id: u32) -> String {
        self.offline_records.remove(&capture_id);
        self.downloaded.remove(&capture_id);
        let deleted = self
            .store
            .as_ref()
            .map(|store| store.delete_offline_capture(capture_id));
        if let Some(Err(error)) = deleted {
            self.set_error(error);
        }
        self.status = format!("已发送删除命令 capture_id={capture_id}");
        format!("RECORD_DELETE capture_id={capture_id}")
    }

    fn begin_live(&mut self, capture_id: u32) {
        self.live_capture_id = Some(capture_id);
        if !self.config.persist_local {
            if let Some(store) = self.store.as_mut() {
                store.end_live();
            }
            return;
        }
        let catalog = build_catalog_records(&self.known_topics);
        let started = self
            .store
            .as_mut()
            .map(|store| store.begin_live(capture_id, &catalog, unix_ms()));
        if let Some(Err(error)) = started {
            self.set_error(error);
        }
    }

    pub fn refresh_commands(&mut self) -> Vec<String> {
        self.status = "正在刷新模块状态".to_string();
        // 录制/采集期间固件仍可从缓存返回 uORB 目录（LIST），但 RECORD_LIST
        // 会返回 busy；因此运行中只刷新状态和采样节点。
        if self.running || self.stopping || self.recording || self.probing || self.record_replaying {
            vec!["PING".to_string(), "LIST".to_string()]
        } else {
            vec![
                "PING".to_string(),
                "LIST".to_string(),
                "RECORD_LIST".to_string(),
            ]
        }
    }

    pub fn needs_catalog_refresh_on_pong(&self, text: &str) -> bool {
        text.starts_with("PONG ")
            && text.contains("state=capturing")
            && !self.catalog_initialized
    }

    pub fn export_record(&self, capture_id: u32, format: &str) -> Result<Vec<u8>, String> {
        let capture = self
            .downloaded
            .get(&capture_id)
            .ok_or_else(|| format!("capture {capture_id} 尚未回传完成"))?;
        if capture.segments.is_empty() {
            return Err(format!("capture {capture_id} 没有可导出的分段"));
        }
        match format {
            "mpc" => {
                let mut out = Vec::new();
                for segment in capture.segments.values() {
                    out.extend_from_slice(segment);
                }
                Ok(out)
            }
            "bin" | "cap1" => self.build_cap1(capture_id, capture),
            _ => Err(format!("不支持的导出格式：{format}")),
        }
    }

    pub fn read_local_file(&self, relative_path: &str) -> Result<Vec<u8>, String> {
        let store = self
            .store
            .as_ref()
            .ok_or_else(|| "本地存储尚未配置".to_string())?;
        store.read_local_file(relative_path)
    }

    pub fn delete_local_file(&mut self, relative_path: &str) -> Result<(), String> {
        let store = self
            .store
            .as_ref()
            .ok_or_else(|| "本地存储尚未配置".to_string())?;
        store.delete_local_file(relative_path)
    }

    fn build_cap1(&self, capture_id: u32, capture: &DownloadedCapture) -> Result<Vec<u8>, String> {
        let received_ms = unix_ms();
        let mut out = Vec::new();
        for payload in build_catalog_records(&self.known_topics) {
            push_capture_record(&mut out, 1, &payload, received_ms);
        }
        for (segment_id, bytes) in &capture.segments {
            let decoded = decode_segment(bytes)
                .map_err(|error| format!("分段 {segment_id} 解码失败：{error}"))?;
            for frame in decoded.frames {
                push_capture_record(&mut out, 2, &frame, received_ms);
            }
        }
        let _ = capture_id;
        Ok(out)
    }

    fn prepare_start_command(
        &mut self,
        now_ms: u64,
        recording: bool,
    ) -> Result<(String, u32), String> {
        let high_hz = self.config.high_hz;
        let low_hz = self.config.low_hz;
        if !(1..=1_000).contains(&high_hz) {
            return Err("高频采样率必须在 1–1000 Hz 之间".to_string());
        }
        if !(1..=1_000).contains(&low_hz) {
            return Err("低频采样率必须在 1–1000 Hz 之间".to_string());
        }
        let mut topics: Vec<String> = self
            .selected_topics
            .iter()
            .filter(|name| !is_topic_blocked(name))
            .cloned()
            .collect();
        if topics.is_empty() {
            return Err(
                "至少选择一个采集节点（algo_osahs_mem0 / algo_stress0 已被禁用）".to_string(),
            );
        }
        topics.sort_by(|left, right| topic_rank(left).cmp(&topic_rank(right)));
        let capture_id = self.next_capture_id(now_ms);
        let mut command = if recording {
            let duration_ms = record_duration_ms(self.config.record_minutes);
            let max_bytes = self.config.record_max_mib.clamp(1, 16) * 1024 * 1024;
            format!(
                "RECORD_START duration_ms={} max_bytes={} segment_bytes={} capture_id={} wake=0",
                duration_ms,
                max_bytes,
                512u32 * 1024,
                capture_id
            )
        } else {
            format!(
                "START_STREAM duration_ms={} capture_id={} wake=0",
                STREAM_INTERVAL_MS, capture_id
            )
        };
        let mut intervals = String::new();
        if self.selected_topics.contains("ppgq0") {
            intervals.push_str(&format!(" ppgq0_interval_us={}", interval_us(high_hz)));
        }
        if self.selected_topics.contains("ppgq1") {
            let rate = if self.config.p1_high { high_hz } else { low_hz };
            intervals.push_str(&format!(" ppgq1_interval_us={}", interval_us(rate)));
        }
        if self.selected_topics.contains("ppgq2") {
            let rate = if self.config.p2_high { high_hz } else { low_hz };
            intervals.push_str(&format!(" ppgq2_interval_us={}", interval_us(rate)));
        }
        let topics_arg = format!(" topics={}", topics.join(","));
        if command.len() + topics_arg.len() + intervals.len() <= 475 {
            command.push_str(&topics_arg);
        } else if let Some(mask) = self.selection_mask() {
            command.push_str(&format!(" select_mask={mask}"));
        } else {
            command.push_str(&topics_arg);
        }
        command.push_str(&intervals);
        Ok((command, capture_id))
    }

    fn selection_mask(&self) -> Option<String> {
        if !self.catalog_initialized {
            return None;
        }
        let mut bytes = [0u8; 32];
        for name in &self.selected_topics {
            if is_topic_blocked(name) {
                continue;
            }
            let id = *self.known_topics.get(name)?;
            if id > u8::MAX as u32 {
                return None;
            }
            bytes[(id / 8) as usize] |= 1u8 << (id % 8);
        }
        Some(
            bytes
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>(),
        )
    }

    fn next_capture_id(&mut self, now_ms: u64) -> u32 {
        let value = (now_ms as u32) ^ self.capture_counter.wrapping_mul(0x9e37_79b9);
        self.capture_counter = self.capture_counter.wrapping_add(1);
        if value == 0 {
            1
        } else {
            value
        }
    }

    fn reset_live_metrics(&mut self, capture_id: Option<u32>) {
        self.capture_id = capture_id;
        self.metrics = CaptureMetrics {
            battery: self.metrics.battery,
            charging: self.metrics.charging,
            record_duration_ms: self.metrics.record_duration_ms,
            record_max_bytes: self.metrics.record_max_bytes,
            ..CaptureMetrics::default()
        };
        self.live_metrics = LiveMetricsSnapshot::default();
        self.pedometer_seen_ms = None;
        self.active_topics.clear();
        self.opened_topics.clear();
        self.probing = false;
        self.probe_replaying = false;
        self.probe = ProbeSnapshot::default();
        self.record_replaying = false;
        self.recording = false;
        self.record_capture_id = None;
        for buffer in self.ppg.values_mut() {
            buffer.clear();
        }
    }

    pub fn handle_module_payload(&mut self, payload: ConnectPayload, now_ms: u64) {
        self.expire_live_activity(now_ms);
        match payload {
            ConnectPayload::Text(text) => self.handle_text(&text),
            ConnectPayload::Binary(bytes) => self.handle_binary(&bytes, now_ms),
        }
    }

    /// Falls back to idle after `PEDOMETER_STALE_AFTER_MS` without a valid
    /// pedometer record. Firmware does not send `cadence=0` on stopping.
    pub fn expire_live_activity(&mut self, now_ms: u64) {
        let Some(last_seen_ms) = self.pedometer_seen_ms else {
            return;
        };
        if now_ms.saturating_sub(last_seen_ms) < PEDOMETER_STALE_AFTER_MS {
            return;
        }
        self.pedometer_seen_ms = None;
        let _ = mark_activity_idle(&mut self.live_metrics);
    }

    fn handle_text(&mut self, text: &str) {
        if self.config.persist_local {
            if let (Some(capture_id), Some(store)) =
                (self.live_capture_id, self.store.as_mut())
            {
                let result = store.append_live(capture_id, 1, text.as_bytes(), unix_ms());
                if let Err(error) = result {
                    self.set_error(error);
                    return;
                }
            }
        }
        if self.handle_catalog_text(text) {
            return;
        }
        self.parse_capture_text(text);
    }

    fn handle_catalog_text(&mut self, text: &str) -> bool {
        if text.starts_with("UORB_NODES ") {
            let entries = field_value(text, "entries")
                .map(parse_discovery_entries)
                .unwrap_or_default();
            if !self.collecting_discovery {
                self.discovered_topics.clear();
                self.collecting_discovery = true;
            }
            for (name, id) in entries {
                if !ignored_topic(&name) {
                    self.discovered_topics.insert(name, id);
                }
            }
            self.merge_discovered_topics();
            return true;
        }
        if text.starts_with("UORB_NODE ") {
            let id = field_u32(text, "id");
            let name = field_value(text, "name").map(str::to_string);
            if !self.collecting_discovery {
                self.discovered_topics.clear();
                self.collecting_discovery = true;
            }
            if let (Some(id), Some(name)) = (id, name) {
                if !ignored_topic(&name) {
                    self.discovered_topics.insert(name, id);
                    self.merge_discovered_topics();
                }
            }
            return true;
        }
        if text.starts_with("UORB_LIST") {
            if !self.discovered_topics.is_empty() {
                self.known_topics = std::mem::take(&mut self.discovered_topics);
                self.catalog_initialized = true;
                self.reconcile_selection_after_catalog();
            }
            self.collecting_discovery = false;
            self.status = format!("已发现 {} 个 uORB 节点", self.known_topics.len());
            return true;
        }
        false
    }

    /// Chunks of `UORB_NODES`/`UORB_NODE` can arrive over time. Publish each
    /// newly discovered topic immediately so the UI grows progressively; the
    /// terminal `UORB_LIST` still replaces the catalog to drop stale entries.
    fn merge_discovered_topics(&mut self) {
        if self.discovered_topics.is_empty() {
            return;
        }
        for (name, id) in &self.discovered_topics {
            self.known_topics.insert(name.clone(), *id);
        }
        self.reconcile_selection_after_catalog();
        self.status = format!("已发现 {} 个 uORB 节点", self.known_topics.len());
    }

    fn reconcile_selection_after_catalog(&mut self) {
        if let Some(preset) = self.selected_preset.clone() {
            let _ = self.apply_selection_preset(&preset);
            return;
        }
        let known = self.known_topics.clone();
        self.selected_topics
            .retain(|name| !is_topic_blocked(name) && known.contains_key(name));
        if self.selected_topics.is_empty()
            && known.keys().any(|name| !is_topic_blocked(name))
        {
            self.set_selection_defaults();
        }
    }

    fn parse_capture_text(&mut self, text: &str) {
        let summary = preview(text);
        let mut handled = true;
        if text.starts_with("RECORD_REPLAY_START") {
            self.record_replaying = true;
            self.running = true;
            self.stopping = false;
            self.recording = false;
            self.probing = false;
            self.probe_replaying = false;
            self.record_capture_id = field_u32(text, "capture_id").or(self.record_capture_id);
            self.capture_id = self.record_capture_id;
            self.metrics.record_replay_bytes = 0;
            self.metrics.record_replay_files = 0;
            self.metrics.record_replay_total_bytes =
                field_u64(text, "bytes").unwrap_or(self.metrics.record_replay_total_bytes);
            self.active_transfer = None;
            if let Some(capture_id) = self.record_capture_id {
                self.downloaded.remove(&capture_id);
            }
        } else if text.starts_with("PONG ") {
            let mode = field_value(text, "mode");
            match field_value(text, "state") {
                Some("capturing") => {
                    self.running = true;
                    self.stopping = false;
                    self.probing = mode == Some("probe");
                    self.probe_replaying = mode == Some("replay");
                    self.recording = mode == Some("record");
                    self.record_replaying = mode == Some("record_replay");
                    self.capture_id = field_u32(text, "capture_id").or(self.capture_id);
                    if self.recording || self.record_replaying {
                        self.record_capture_id = self.capture_id;
                    }
                }
                Some("idle") => {
                    self.running = false;
                    self.stopping = false;
                    self.probing = false;
                    self.probe_replaying = false;
                    self.recording = false;
                    self.record_replaying = false;
                    self.capture_id = None;
                    self.active_topics.clear();
                    self.opened_topics.clear();
                }
                _ => {}
            }
            self.error = None;
        } else if text.starts_with("PROBE_STARTED") {
            self.running = true;
            self.stopping = false;
            self.probing = true;
            self.probe_replaying = false;
            self.capture_id = field_u32(text, "capture_id").or(self.capture_id);
            self.probe.nodes = field_u32(text, "nodes").unwrap_or(0);
            self.probe.completed = 0;
            self.probe.opened = 0;
            self.probe.data_nodes = 0;
            self.probe.file_bytes = 0;
            self.probe.file_frames = 0;
            self.probe.replay_bytes = 0;
            self.probe.replay_frames = 0;
            self.error = None;
        } else if text.starts_with("PROBE_PROGRESS") {
            self.running = true;
            self.probing = true;
            self.probe_replaying = false;
            if let Some(value) = field_u32(text, "nodes") {
                self.probe.nodes = value;
            }
            if let Some(value) = field_u32(text, "completed") {
                self.probe.completed = value;
            }
            if let Some(value) = field_u32(text, "opened") {
                self.probe.opened = value;
            }
            if let Some(value) = field_u32(text, "data") {
                self.probe.data_nodes = value;
            }
            if let Some(value) = field_u64(text, "file_bytes") {
                self.probe.file_bytes = value;
            }
            if let Some(value) = field_u64(text, "frames") {
                self.probe.file_frames = value;
            }
        } else if text.starts_with("PROBE_CAPTURE_DONE") {
            self.probing = false;
            if let Some(value) = field_u32(text, "nodes") {
                self.probe.nodes = value;
            }
            if let Some(value) = field_u32(text, "opened") {
                self.probe.opened = value;
            }
            if let Some(value) = field_u32(text, "data") {
                self.probe.data_nodes = value;
            }
            if let Some(value) = field_u64(text, "file_bytes") {
                self.probe.file_bytes = value;
            }
            if let Some(value) = field_u64(text, "frames") {
                self.probe.file_frames = value;
            }
            self.probe.completed = self.probe.nodes;
        } else if text.starts_with("PROBE_RESULT") {
            if field_i32(text, "open_rc").is_some_and(|value| value >= 0) {
                self.probe.completed = self.probe.completed.min(self.probe.nodes);
            }
        } else if text.starts_with("PROBE_REPLAY_START") {
            self.running = true;
            self.stopping = false;
            self.probing = false;
            self.probe_replaying = true;
            self.capture_id = field_u32(text, "capture_id").or(self.capture_id);
            if let Some(value) = field_u64(text, "file_bytes") {
                self.probe.file_bytes = value;
            }
            if let Some(value) = field_u64(text, "frames") {
                self.probe.file_frames = value;
            }
            self.probe.replay_bytes = 0;
            self.probe.replay_frames = 0;
        } else if text.starts_with("PROBE_REPLAY_PROGRESS") {
            if let Some(value) = field_u64(text, "bytes") {
                self.probe.replay_bytes = value;
            }
            if let Some(value) = field_u64(text, "frames") {
                self.probe.replay_frames = value;
            }
        } else if text.starts_with("PROBE_REPLAY_DONE") {
            self.running = false;
            self.stopping = false;
            self.probing = false;
            self.probe_replaying = false;
            self.active_topics.clear();
            self.opened_topics.clear();
            if let Some(value) = field_u64(text, "bytes") {
                self.probe.replay_bytes = value;
            }
            if let Some(value) = field_u64(text, "frames") {
                self.probe.replay_frames = value;
            }
            if let Some(value) = field_u64(text, "file_bytes") {
                self.probe.file_bytes = value;
            }
        } else if text.starts_with("RECORD_STARTED") {
            self.running = true;
            self.stopping = false;
            self.recording = true;
            self.record_replaying = false;
            self.probing = false;
            self.probe_replaying = false;
            self.record_capture_id = field_u32(text, "capture_id");
            self.capture_id = self.record_capture_id;
            self.metrics.record_frames = 0;
            self.metrics.record_raw_bytes = 0;
            self.metrics.record_stored_bytes = 0;
            self.metrics.record_segments = 1;
            self.metrics.record_duration_ms =
                field_u32(text, "duration_ms").unwrap_or(self.metrics.record_duration_ms);
            self.metrics.record_max_bytes =
                field_u64(text, "max_bytes").unwrap_or(self.metrics.record_max_bytes);
            self.metrics.record_elapsed_ms = 0;
            self.error = None;
        } else if text.starts_with("RECORD_PROGRESS") {
            self.running = true;
            self.recording = true;
            self.record_capture_id = field_u32(text, "capture_id").or(self.record_capture_id);
            if let Some(value) = field_u64(text, "frames") {
                self.metrics.record_frames = value;
            }
            if let Some(value) = field_u64(text, "raw_bytes") {
                self.metrics.record_raw_bytes = value;
            }
            if let Some(value) = field_u64(text, "stored_bytes") {
                self.metrics.record_stored_bytes = value;
            }
            if let Some(value) = field_u32(text, "segments") {
                self.metrics.record_segments = value;
            }
            if let Some(value) = field_u64(text, "elapsed_ms") {
                self.metrics.record_elapsed_ms = value;
            }
        } else if text.starts_with("RECORD_DONE") {
            self.running = false;
            self.stopping = false;
            self.recording = false;
            self.record_replaying = false;
            self.record_capture_id = field_u32(text, "capture_id").or(self.record_capture_id);
            if let Some(value) = field_u64(text, "frames") {
                self.metrics.record_frames = value;
            }
            if let Some(value) = field_u64(text, "raw_bytes") {
                self.metrics.record_raw_bytes = value;
            }
            if let Some(value) = field_u64(text, "stored_bytes") {
                self.metrics.record_stored_bytes = value;
            }
            if let Some(value) = field_u32(text, "segments") {
                self.metrics.record_segments = value;
            }
            self.active_topics.clear();
            self.opened_topics.clear();
        } else if text.starts_with("RECORD_LIST_START") {
            self.offline_records.clear();
        } else if text.starts_with("RECORD_ITEM") {
            if let (Some(capture_id), Some(segment)) =
                (field_u32(text, "capture_id"), field_u32(text, "segment"))
            {
                let _ = segment;
                let group =
                    self.offline_records
                        .entry(capture_id)
                        .or_insert_with(|| OfflineRecordGroup {
                            capture_id,
                            ..OfflineRecordGroup::default()
                        });
                group.bytes += field_u64(text, "bytes").unwrap_or(0);
                group.records += field_u64(text, "records").unwrap_or(0);
                group.segments += 1;
                if field_u32(text, "complete").unwrap_or(0) != 0 {
                    group.complete_segments += 1;
                }
            }
        } else if text.starts_with("RECORD_LIST_DONE") {
            self.status = format!("手环离线记录：{} 条", self.offline_records.len());
        } else if text.starts_with("RECORD_REPLAY_PROGRESS") {
            if let Some(value) = field_u64(text, "bytes") {
                self.metrics.record_replay_bytes = value;
            }
            if let Some(value) = field_u64(text, "total_bytes") {
                self.metrics.record_replay_total_bytes = value;
            }
            if let Some(value) = field_u32(text, "files") {
                self.metrics.record_replay_files = value;
            }
        } else if text.starts_with("RECORD_REPLAY_DONE") {
            self.running = false;
            self.stopping = false;
            self.record_replaying = false;
            if let Some(value) = field_u64(text, "bytes") {
                self.metrics.record_replay_bytes = value;
            }
            if let Some(value) = field_u64(text, "total_bytes") {
                self.metrics.record_replay_total_bytes = value;
            }
            if let Some(value) = field_u32(text, "files") {
                self.metrics.record_replay_files = value;
            }
            self.active_topics.clear();
            self.opened_topics.clear();
            self.active_transfer = None;
            self.status = self
                .record_capture_id
                .map(|capture_id| format!("离线记录 capture {capture_id} 回传完成"))
                .unwrap_or_else(|| "离线记录回传完成".to_string());
        } else if text.starts_with("CAPTURE_ALREADY_RUNNING") {
            self.running = true;
            self.stopping = false;
            self.probing = false;
            self.probe_replaying = false;
            self.capture_id = field_u32(text, "capture_id").or(self.capture_id);
        } else if text.starts_with("CAPTURE_STARTED") {
            self.running = true;
            self.stopping = false;
            self.probing = false;
            self.probe_replaying = false;
            self.capture_id = field_u32(text, "capture_id").or(self.capture_id);
            if let Some(topic) = field_value(text, "topic") {
                self.active_topics.insert(topic.to_string());
                self.opened_topics.insert(topic.to_string());
            }
            self.error = None;
        } else if text.starts_with("CAPTURE_OPENED") {
            if let Some(topic) = field_value(text, "topic") {
                self.opened_topics.insert(topic.to_string());
            }
        } else if text.starts_with("CAPTURE_PROGRESS") {
            self.running = true;
            self.capture_id = field_u32(text, "capture_id").or(self.capture_id);
            if let Some(value) = field_u64(text, "frames") {
                self.metrics.firmware_frames = value;
            }
            if let Some(value) = field_u64(text, "bytes") {
                self.metrics.firmware_bytes = value;
            }
            if let Some(value) = field_u64(text, "busy") {
                self.metrics.busy = value;
            }
            if let Some(value) = field_u64(text, "lost") {
                self.metrics.lost = value;
            }
            if let Some(value) = field_u64(text, "dup") {
                self.metrics.firmware_duplicates = value;
            }
            if let Some(value) = field_u32(text, "battery") {
                if value <= 100 {
                    self.metrics.battery = Some(value);
                }
            }
            if let Some(value) = field_i32(text, "charging") {
                self.metrics.charging = Some(value);
            }
        } else if text.starts_with("CAPTURE_PLAN_DONE") {
            self.stopping = false;
            self.probing = false;
            self.probe_replaying = false;
            if field_u32(text, "stopped").unwrap_or(0) != 0
                || field_value(text, "reason").is_some_and(|reason| reason != "duration")
            {
                self.running = false;
                self.active_topics.clear();
            }
            if let Some(value) = field_u64(text, "frames") {
                self.metrics.firmware_frames = value;
            }
            if let Some(value) = field_u64(text, "bytes") {
                self.metrics.firmware_bytes = value;
            }
            if let Some(value) = field_u64(text, "busy") {
                self.metrics.busy = value;
            }
            if let Some(value) = field_u64(text, "lost") {
                self.metrics.lost = value;
            }
            if let Some(value) = field_u64(text, "dup") {
                self.metrics.firmware_duplicates = value;
            }
        } else if text.starts_with("CAPTURE_ERROR") || text.starts_with("ERROR ") {
            if text.contains("busy") && self.running {
                handled = true;
            } else {
                self.running = false;
                self.stopping = false;
                self.probing = false;
                self.probe_replaying = false;
                self.record_replaying = false;
                self.capture_id = None;
                self.active_topics.clear();
                self.opened_topics.clear();
                self.set_error(summary.clone());
            }
        } else if text.starts_with("PPG_INTERVAL") {
            if field_value(text, "rc").is_some_and(|value| value != "0") {
                self.set_error(summary.clone());
            }
        } else if text.starts_with("READY ") {
            self.error = None;
            self.status = summary.clone();
        } else {
            handled = false;
        }
        if handled && !text.starts_with("CAPTURE_ERROR") && !text.starts_with("ERROR ") {
            self.status = summary;
        }
    }

    fn handle_binary(&mut self, bytes: &[u8], now_ms: u64) {
        if bytes.starts_with(b"MRT1") {
            self.handle_offline_transfer(bytes);
            return;
        }
        let mut offset = 0usize;
        while offset + 32 <= bytes.len() && bytes[offset..].starts_with(b"MPP1") {
            let payload_len = u16::from_le_bytes([bytes[offset + 24], bytes[offset + 25]]) as usize;
            let frame_len = 32 + payload_len;
            if offset + frame_len > bytes.len() {
                break;
            }
            self.handle_mpp1(&bytes[offset..offset + frame_len], now_ms);
            offset += frame_len;
        }
    }

    fn handle_mpp1(&mut self, bytes: &[u8], now_ms: u64) {
        let frame = match Mpp1Frame::parse(bytes) {
            Ok(frame) => frame,
            Err(error) => {
                self.set_error(format!("MPP1 校验失败：{error}"));
                return;
            }
        };
        if self.capture_id != Some(frame.capture_id) {
            self.reset_live_metrics(Some(frame.capture_id));
            if self.live_capture_id.is_some() {
                self.begin_live(frame.capture_id);
            }
        }
        if self.config.persist_local {
            if let (Some(capture_id), Some(store)) = (self.live_capture_id, self.store.as_mut()) {
                let result = store.append_live(capture_id, 2, bytes, now_ms.max(unix_ms()));
                if let Err(error) = result {
                    self.set_error(error);
                }
            }
        }
        self.running = true;
        self.metrics.rx_frames += 1;
        self.metrics.rx_bytes += frame.payload.len() as u64;
        if let Some(previous) = self.metrics.last_seq {
            let delta = frame.sequence.wrapping_sub(previous);
            if delta > 1 {
                self.metrics.rx_gaps += u64::from(delta - 1);
            }
        }
        self.metrics.last_seq = Some(frame.sequence);
        if frame.is_canopus_virtual() {
            self.apply_sleep_mpp1(&frame);
        } else {
            let topic_name = self
                .known_topics
                .iter()
                .find_map(|(name, id)| (*id == u32::from(frame.topic_id)).then(|| name.clone()));
            if let Some(topic_name) = topic_name {
                self.metrics.last_topic = Some(topic_name.clone());
                if !self.probing && !self.probe_replaying {
                    self.health_records.extend(HealthRecord::ordinary(&frame, &topic_name));
                }
                if topic_name.starts_with("ppgq") {
                    let buffer = self.ppg.entry(topic_name).or_default();
                    let _ = append_ppg_payload(buffer, frame.payload);
                } else if !self.probing && !self.probe_replaying && !self.record_replaying {
                    if self.pedometer_seen_ms.is_none()
                        && self.live_metrics.cadence_spm.is_none()
                    {
                        self.pedometer_seen_ms = Some(now_ms);
                    }
                    if topic_name == "algo_pedometer0"
                        && has_valid_pedometer_record(frame.payload)
                    {
                        self.pedometer_seen_ms = Some(now_ms);
                    }
                    let _ = apply_live_payload(&mut self.live_metrics, &topic_name, frame.payload);
                    self.expire_live_activity(now_ms);
                }
            }
        }
        if self.probe_replaying {
            self.probe.replay_bytes += frame.payload.len() as u64;
            self.probe.replay_frames += 1;
        }
    }

    fn apply_offline_health_frame(&mut self, bytes: &[u8], catalog: &BTreeMap<String, u32>) {
        match Mpp1Frame::parse(bytes) {
            Ok(frame) if frame.is_canopus_virtual() => self.apply_sleep_mpp1(&frame),
            Ok(frame) => {
                for name in ["algo_sleep0", "algo_hrv1"] {
                    if catalog.get(name) == Some(&u32::from(frame.topic_id)) {
                        self.health_records.extend(HealthRecord::ordinary(&frame, name));
                    }
                }
            }
            Err(error) if bytes.get(6).is_some_and(|flags| flags & FLAG_CANOPUS_VIRTUAL != 0) => {
                self.record_sleep_error(format!("MPP1 校验失败：{error}"));
            }
            Err(_) => {}
        }
    }

    fn apply_sleep_mpp1(&mut self, frame: &Mpp1Frame<'_>) {
        let mut error = None;
        match frame.topic_id {
            VIRTUAL_TOPIC_SLEEP_STAGE => {
                self.metrics.last_topic = Some("canopus_sleep_stage0".to_string());
                match decode_stage_payload(frame.payload) {
                    Ok(records) => {
                        self.health_records.extend(records.iter().enumerate().map(|(index, record)| HealthRecord::stage(frame, index, record)));
                        for record in &records {
                            if let Err(apply_error) = self.sleep_stage.apply(record) {
                                error = Some(apply_error);
                                break;
                            }
                        }
                    }
                    Err(decode_error) => error = Some(decode_error),
                }
            }
            VIRTUAL_TOPIC_SLEEP_SUMMARY => {
                self.metrics.last_topic = Some("canopus_sleep_summary0".to_string());
                match decode_summary_payload(frame.payload) {
                    Ok(records) => {
                        for (index, record) in records.iter().enumerate() {
                            match self.sleep_final.apply(record) {
                                Ok(true) => {
                                    if let SummaryRecord::Commit { session_id, .. } = record {
                                        if let Some(session) = self.sleep_final.session(*session_id) {
                                            self.health_records.push_back(HealthRecord::final_sleep(frame, index, session));
                                        }
                                    }
                                }
                                Ok(false) => {}
                                Err(apply_error) => { error = Some(apply_error); break; }
                            }
                        }
                    }
                    Err(decode_error) => error = Some(decode_error),
                }
            }
            other => error = Some(SleepError::UnknownVirtualTopic(other)),
        }
        if let Some(error) = error {
            self.record_sleep_error(error.to_string());
        }
    }

    fn record_sleep_error(&mut self, message: impl Into<String>) {
        self.sleep_errors += 1;
        self.sleep_last_error = Some(message.into());
    }

    fn handle_offline_transfer(&mut self, bytes: &[u8]) {
        let chunk = match parse_transfer(bytes) {
            Ok(chunk) => chunk,
            Err(error) => {
                self.set_error(error);
                return;
            }
        };
        if chunk.total_bytes as usize > 8 * 1024 * 1024 {
            self.set_error("离线分段超过 8 MiB 上限");
            return;
        }
        if chunk.offset == 0 {
            self.active_transfer = Some(OfflineTransfer {
                capture_id: chunk.capture_id,
                segment: chunk.segment,
                total_bytes: chunk.total_bytes,
                bytes: Vec::new(),
            });
        }
        let Some(mut transfer) = self.active_transfer.take() else {
            self.set_error("收到没有起始块的离线数据");
            return;
        };
        if transfer.capture_id != chunk.capture_id
            || transfer.segment != chunk.segment
            || transfer.total_bytes != chunk.total_bytes
            || transfer.bytes.len() != chunk.offset as usize
        {
            self.set_error("离线分块顺序或元数据不一致");
            return;
        }
        transfer.bytes.extend_from_slice(chunk.data);
        if chunk.last {
            if transfer.bytes.len() != transfer.total_bytes as usize {
                self.set_error(format!(
                    "离线分段长度不完整：收到 {} / {} B",
                    transfer.bytes.len(),
                    transfer.total_bytes
                ));
                return;
            }
            self.finalize_offline_segment(transfer);
        } else {
            self.active_transfer = Some(transfer);
        }
    }

    fn finalize_offline_segment(&mut self, transfer: OfflineTransfer) {
        let decoded = decode_segment(&transfer.bytes);
        let (meta, sleep_frames) = match decoded {
            Ok(decoded) => (
                SegmentMeta {
                    complete: decoded.complete,
                    records: decoded.record_count,
                    raw_bytes: decoded.raw_bytes,
                    frames: decoded.frames.len() as u32,
                },
                Some(decoded.frames),
            ),
            Err(error) => {
                self.set_error(format!("压缩分段解析失败：{error}"));
                (SegmentMeta::default(), None)
            }
        };
        if let Some(frames) = sleep_frames {
            let catalog = self.known_topics.clone();
            for frame in frames {
                self.apply_offline_health_frame(&frame, &catalog);
            }
        }
        let capture = self.downloaded.entry(transfer.capture_id).or_default();
        let segment = transfer.segment;
        let catalog = build_catalog_records(&self.known_topics);
        let saved = if self.config.persist_local {
            if let Some(store) = self.store.as_mut() {
                store.save_offline_segment(
                    transfer.capture_id,
                    segment,
                    &transfer.bytes,
                    &catalog,
                    unix_ms(),
                )
            } else {
                Ok(())
            }
        } else {
            Ok(())
        };
        capture.segments.insert(segment, transfer.bytes);
        capture.metas.insert(segment, meta.clone());
        if let Err(error) = saved {
            self.set_error(format!("保存离线记录失败：{error}"));
        }
        if !meta.complete && self.error.is_none() {
            self.status = format!(
                "已回传 capture {} 分段 {}（不完整，保留 {} 个完整帧）",
                transfer.capture_id, segment, meta.records
            );
        } else if self.error.is_none() {
            self.status = format!(
                "已回传 capture {} 分段 {}：{} 帧 / {} B",
                transfer.capture_id, segment, meta.records, meta.raw_bytes
            );
        }
    }
}

fn record_duration_ms(minutes: u32) -> u32 {
    if minutes == 0 {
        0
    } else {
        minutes.clamp(1, 1_440) * 60_000
    }
}

fn interval_us(hz: u32) -> u32 {
    1_000_000u32 / hz.max(1)
}

fn parse_discovery_entries(raw: &str) -> Vec<(String, u32)> {
    let mut entries = Vec::new();
    for item in raw.split(',') {
        let Some((id, name)) = item.split_once(':') else {
            continue;
        };
        let Ok(id) = id.trim().parse::<u32>() else {
            continue;
        };
        let name = name.trim();
        if !name.is_empty() {
            entries.push((name.to_string(), id));
        }
    }
    entries
}

fn field_value<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let prefix = format!("{key}=");
    text.split_whitespace()
        .find_map(|part| part.strip_prefix(&prefix))
}

fn field_u64(text: &str, key: &str) -> Option<u64> {
    field_value(text, key)?.parse().ok()
}

fn field_u32(text: &str, key: &str) -> Option<u32> {
    field_value(text, key)?.parse().ok()
}

fn field_i32(text: &str, key: &str) -> Option<i32> {
    field_value(text, key)?.parse().ok()
}

fn preview(text: &str) -> String {
    let single = text.replace(['\r', '\n'], " ");
    if single.chars().count() <= 140 {
        single
    } else {
        let mut out: String = single.chars().take(137).collect();
        out.push_str("...");
        out
    }
}

fn ignored_topic(name: &str) -> bool {
    name.starts_with("gnss") || name.starts_with("gps_")
}

fn ordered_topics(topics: &BTreeMap<String, u32>) -> Vec<(String, u32)> {
    let mut values: Vec<(String, u32)> = topics
        .iter()
        .map(|(name, id)| (name.clone(), *id))
        .collect();
    values.sort_by(|left, right| topic_rank(&left.0).cmp(&topic_rank(&right.0)));
    values
}

fn topic_rank(name: &str) -> (u8, &str) {
    let rank = match name {
        "ppgq0" => 0,
        "ppgq1" => 1,
        "ppgq2" => 2,
        "ppgq3" => 3,
        "accel0" => 4,
        "gyro0" => 5,
        "mag0" => 6,
        "light0" => 7,
        "temp1" => 8,
        "compass0" => 9,
        "ots0" => 10,
        "battery_state0" => 11,
        "board_temp0" => 12,
        "screen_status0" => 13,
        "work_mode0" => 14,
        name if name.starts_with("algo_heartrate") => 15,
        "topic_data_hr0" => 16,
        "topic_data_stress0" => 17,
        "topic_data_vigor0" => 18,
        "topic_data_spo20" => 19,
        "algo_pedometer0" => 20,
        "algo_wrist_tilt0" => 21,
        "algo_off_body0" => 22,
        "algo_all_day_event0" => 23,
        name if name.starts_with("algo_") => 24,
        name if name.starts_with("topic_data_") || name.starts_with("daily_") => 25,
        "canopus_sleep_stage0" => 26,
        "canopus_sleep_summary0" => 27,
        _ => 30,
    };
    (rank, name)
}

fn topic_description(name: &str) -> &'static str {
    match name {
        "ppgq0" => "PPG Q0 · 4 通道原始波形",
        "ppgq1" => "PPG P1 · 高/低频可选",
        "ppgq2" => "PPG P2 · 高/低频可选",
        "ppgq3" => "PPG Q3 · 节点默认低频",
        "accel0" => "三轴加速度计",
        "gyro0" => "三轴陀螺仪",
        "mag0" => "三轴磁力计",
        "compass0" => "罗盘融合节点",
        "light0" => "环境光 / 红外",
        "temp1" => "温度节点",
        "ots0" => "原始传感器节点",
        "battery_state0" => "电量 / 充电状态",
        "board_temp0" => "板载温度节点",
        "screen_status0" => "屏幕状态",
        "work_mode0" => "工作模式",
        "algo_blood_oxygen0" | "algo_blood_oxygen1" => "血氧算法节点",
        "topic_data_spo20" => "血氧记录",
        "algo_heartrate0" | "algo_heartrate1" | "algo_heartrate2" | "algo_heartrate3"
        | "algo_heartrate4" | "algo_heartrate5" | "algo_heartrate6" => "官方实时心率与心率区间",
        "topic_data_hr0" => "心率记录",
        "topic_data_stress0" => "压力记录",
        "topic_data_vigor0" => "活力三环：步数 / 距离 / 热量 / 锻炼 / 站立",
        "algo_pedometer0" => "计步与步频",
        "algo_wrist_tilt0" => "抬腕 / 翻腕状态",
        "algo_off_body0" => "佩戴检测",
        "algo_all_day_event0" => "全天活动事件",
        "algo_stress0" => "压力算法过程节点 · 禁止打开（会干扰官方压力测量）",
        "algo_stress1" => "压力算法结果节点",
        "algo_hrv0" => "HRV 启停控制节点 · 打开即启动算法",
        "algo_hrv1" => "HRV 结果节点 · 官方睡眠 HRV 输出",
        "algo_hrv2" => "HRV 保留节点 · 无数据输出（请勿打开）",
        "algo_sleep0" => "睡眠算法节点",
        "algo_af0" => "房颤算法节点",
        "algo_osahs0" => "睡眠呼吸暂停算法节点",
        "algo_osahs_mem0" => "睡眠呼吸暂停内存节点 · 禁止打开（会干扰官方压力/HRV 输出）",
        "canopus_sleep_stage0" => "Canopus 实时睡眠分期观察 · 暂定且可修订",
        "canopus_sleep_summary0" => "Canopus 睡眠最终分期快照 · 完整提交后生效",
        "algo_calories0" => "热量算法节点",
        "algo_stand0" => "站立检测算法节点",
        "quick_guesture0" | "quick_guesture_snap0" => "快捷手势",
        "daily_record0" => "每日记录",
        "daily_report0" => "每日报告",
        "data_triple_loop0" => "活力三环数据",
        "bt_stack_state0" => "蓝牙协议栈状态",
        "a2dp_state0" => "蓝牙音频状态",
        _ => "",
    }
}

fn build_catalog_records(known_topics: &BTreeMap<String, u32>) -> Vec<Vec<u8>> {
    let mut entries: Vec<(String, u32)> = known_topics
        .iter()
        .map(|(name, id)| (name.clone(), *id))
        .collect();
    entries.sort_by(|left, right| left.1.cmp(&right.1).then_with(|| left.0.cmp(&right.0)));
    let mut payloads = Vec::new();
    let mut chunk = format!("UORB_NODES count={} entries=", entries.len());
    for (name, id) in &entries {
        let item = format!("{id}:{name},");
        if chunk.len() + item.len() > DATA_MAX && !chunk.ends_with("entries=") {
            payloads.push(chunk.into_bytes());
            chunk = format!("UORB_NODES count={} entries=", entries.len());
        }
        chunk.push_str(&item);
    }
    payloads.push(chunk.into_bytes());
    payloads.push(format!("UORB_LIST source=fs count={}", entries.len()).into_bytes());
    payloads
}

fn push_capture_record(out: &mut Vec<u8>, kind: u8, payload: &[u8], received_ms: u64) {
    let device = b"kairo-node";
    out.extend_from_slice(CAP1_MAGIC);
    out.push(kind);
    out.push(device.len() as u8);
    out.extend_from_slice(&(payload.len() as u16).to_le_bytes());
    out.extend_from_slice(&received_ms.to_le_bytes());
    out.extend_from_slice(device);
    out.extend_from_slice(payload);
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

pub struct StandaloneSession {
    client: MiWearClient,
    capture: CaptureRuntime,
    modules: ModuleManager,
    device: crate::device::DeviceRuntime,
    watchface: crate::watchface::WatchfaceInstaller,
    listening: bool,
    listen_in_flight: bool,
    send_in_flight: bool,
    device_send_in_flight: bool,
    command_queue: VecDeque<String>,
}

impl StandaloneSession {
    pub fn new(
        auth_key: [u8; 16],
        phone_nonce: [u8; 16],
        max_write_len: usize,
        platform: CompanionPlatform,
        device_name: impl Into<String>,
        now: Instant,
    ) -> Self {
        Self::new_with_storage(
            auth_key,
            phone_nonce,
            max_write_len,
            platform,
            device_name,
            now,
            None,
        )
    }

    pub fn new_with_storage(
        auth_key: [u8; 16],
        phone_nonce: [u8; 16],
        max_write_len: usize,
        platform: CompanionPlatform,
        device_name: impl Into<String>,
        now: Instant,
        storage_root: Option<PathBuf>,
    ) -> Self {
        Self {
            client: MiWearClient::new(
                auth_key,
                phone_nonce,
                max_write_len,
                platform,
                device_name,
                now,
            ),
            capture: CaptureRuntime::with_storage(storage_root),
            modules: ModuleManager::new(),
            device: crate::device::DeviceRuntime::new(),
            watchface: crate::watchface::WatchfaceInstaller::new(),
            listening: false,
            listen_in_flight: false,
            send_in_flight: false,
            device_send_in_flight: false,
            command_queue: VecDeque::new(),
        }
    }

    pub fn is_authenticated(&self) -> bool {
        self.client.is_authenticated()
    }

    pub fn auth_state(&self) -> crate::auth::AuthState {
        self.client.auth_state()
    }

    pub fn drain_ble_writes(&mut self) -> Vec<Vec<u8>> {
        self.client.drain_ble_writes()
    }

    pub fn receive_ble(
        &mut self,
        bytes: &[u8],
        now: Instant,
    ) -> Result<Vec<ClientEvent>, ClientError> {
        let events = self.client.receive_ble(bytes, now)?;
        self.process_events(&events, now);
        self.device.on_tick(unix_ms());
        self.pump(now);
        Ok(events)
    }

    pub fn tick(&mut self, now: Instant) -> Vec<ClientEvent> {
        let events = self.client.tick(now);
        self.process_events(&events, now);
        self.device.on_tick(unix_ms());
        self.pump(now);
        events
    }

    /// Queue a semantic device action (vibrate, notify, display, ...) for the
    /// watch module. Returns the local action id used to poll its result.
    pub fn device_action(&mut self, action_json: &str, now: Instant) -> Result<String, String> {
        self.require_authenticated()?;
        let id = self.device.enqueue_json(action_json, unix_ms())?;
        self.pump(now);
        Ok(id)
    }

    pub fn device_snapshot(&self) -> crate::device::DeviceSnapshot {
        self.device.snapshot()
    }

    pub fn install_watchface(
        &mut self,
        file_name: &str,
        id_override: Option<&str>,
        version_override: Option<u32>,
        force_overwrite: bool,
        bytes: &[u8],
        now: Instant,
    ) -> Result<(), String> {
        if !self.client.is_authenticated() {
            return Err("手环尚未完成认证，无法安装表盘".to_owned());
        }
        self.watchface.start(
            file_name,
            id_override,
            version_override,
            force_overwrite,
            bytes,
            &mut self.client,
            now,
        )
    }

    pub fn watchface_snapshot(&self) -> crate::watchface::WatchfaceSnapshot {
        self.watchface.snapshot()
    }

    pub fn device_result(&self, id: &str) -> Option<crate::device::DeviceResult> {
        self.device.poll(id)
    }

    pub fn send_canopus(&mut self, payload: Vec<u8>, now: Instant) -> Result<u8, ClientError> {
        self.client.send_canopus(payload, now)
    }

    pub fn send_system_time(
        &mut self,
        props: &crate::proto::SystemTimeSync,
        now: Instant,
    ) -> Result<u8, ClientError> {
        self.client.send_system_time(props, now)
    }

    pub fn send_connect_listen(
        &mut self,
        module_id: &str,
        enable: bool,
        now: Instant,
    ) -> Result<u32, ClientError> {
        let request_id = self.client.send_connect_listen(module_id, enable, now)?;
        if module_id == MODULE_ID {
            self.listen_in_flight = enable;
            if !enable {
                self.listening = false;
                self.capture.set_listening(false);
            }
        }
        Ok(request_id)
    }

    pub fn capture(&mut self) -> CaptureSnapshot {
        self.capture.expire_live_activity(unix_ms());
        self.capture.snapshot_with_listening(self.listening)
    }

    pub fn pending_health_records(&self, limit: usize) -> Vec<HealthRecord> {
        self.capture.pending_health_records(limit)
    }

    pub fn acknowledge_health_records(&mut self, count: usize) {
        self.capture.acknowledge_health_records(count);
    }

    pub fn next_tick_deadline(&self) -> Option<Instant> {
        match (self.client.next_tick_deadline(), self.watchface.next_deadline()) {
            (Some(client), Some(watchface)) => Some(client.min(watchface)),
            (client, watchface) => client.or(watchface),
        }
    }

    pub fn module_snapshot(&self) -> ModuleManagerSnapshot {
        self.modules.snapshot()
    }

    pub fn refresh_modules(&mut self, now: Instant) -> Result<(), String> {
        self.require_authenticated()?;
        self.modules.refresh(&mut self.client, now)
    }

    pub fn module_action(
        &mut self,
        action: &str,
        module_id: &str,
        now: Instant,
    ) -> Result<(), String> {
        self.require_authenticated()?;
        self.modules
            .module_action(action, module_id, &mut self.client, now)
    }

    pub fn set_module_boot(&mut self, pinned: bool, now: Instant) -> Result<(), String> {
        self.require_authenticated()?;
        self.modules.set_boot(pinned, &mut self.client, now)
    }

    pub fn install_module(&mut self, package: &[u8], now: Instant) -> Result<(), String> {
        self.require_authenticated()?;
        self.modules.install(package, &mut self.client, now)
    }

    pub fn upload_file(
        &mut self,
        path: &str,
        bytes: &[u8],
        now: Instant,
    ) -> Result<(), String> {
        self.require_authenticated()?;
        self.modules.upload_file(path, bytes, &mut self.client, now)
    }

    pub fn read_local_file(&self, relative_path: &str) -> Result<Vec<u8>, String> {
        self.capture.read_local_file(relative_path)
    }

    pub fn delete_local_file(&mut self, relative_path: &str) -> Result<(), String> {
        self.capture.delete_local_file(relative_path)
    }

    pub fn configure(
        &mut self,
        high_hz: Option<u32>,
        low_hz: Option<u32>,
        p1_high: Option<bool>,
        p2_high: Option<bool>,
        record_minutes: Option<u32>,
        record_max_mib: Option<u32>,
        wave_topic: Option<String>,
        wave_channel: Option<usize>,
        wave_filtered: Option<bool>,
        persist_local: Option<bool>,
    ) {
        self.capture.configure(
            high_hz,
            low_hz,
            p1_high,
            p2_high,
            record_minutes,
            record_max_mib,
            wave_topic,
            wave_channel,
            wave_filtered,
            persist_local,
        );
    }

    pub fn select_topic(&mut self, name: &str, selected: bool) {
        self.capture.select_topic(name, selected);
    }

    pub fn set_selection_mode(&mut self, mode: &str) -> Result<(), String> {
        self.capture.set_selection_mode(mode)
    }

    pub fn start_stream(&mut self, now: Instant) -> Result<(), String> {
        self.require_authenticated()?;
        let now_ms = unix_ms();
        let (command, _) = self.capture.prepare_stream_start(now_ms)?;
        self.queue_command(command);
        self.pump(now);
        Ok(())
    }

    pub fn start_record(&mut self, now: Instant) -> Result<(), String> {
        self.require_authenticated()?;
        let now_ms = unix_ms();
        let (command, _) = self.capture.prepare_record_start(now_ms)?;
        self.queue_command(command);
        self.pump(now);
        Ok(())
    }

    pub fn stop(&mut self, now: Instant) -> Result<(), String> {
        self.require_authenticated()?;
        let command = self.capture.prepare_stop();
        self.queue_command(command);
        self.pump(now);
        Ok(())
    }

    pub fn list_records(&mut self, now: Instant) -> Result<(), String> {
        self.require_authenticated()?;
        let command = self.capture.prepare_record_list();
        self.queue_command(command);
        self.pump(now);
        Ok(())
    }

    pub fn replay_record(&mut self, capture_id: u32, now: Instant) -> Result<(), String> {
        self.require_authenticated()?;
        let command = self.capture.prepare_record_replay(capture_id);
        self.queue_command(command);
        self.pump(now);
        Ok(())
    }

    pub fn delete_record(&mut self, capture_id: u32, now: Instant) -> Result<(), String> {
        self.require_authenticated()?;
        let command = self.capture.prepare_record_delete(capture_id);
        self.queue_command(command);
        self.pump(now);
        Ok(())
    }

    pub fn probe_all(&mut self, now: Instant) -> Result<(), String> {
        self.require_authenticated()?;
        let now_ms = unix_ms();
        let (command, _) = self.capture.prepare_probe_start(now_ms);
        self.queue_command(command);
        self.pump(now);
        Ok(())
    }

    pub fn refresh(&mut self, now: Instant) -> Result<(), String> {
        self.require_authenticated()?;
        for command in self.capture.refresh_commands() {
            self.queue_command(command);
        }
        self.pump(now);
        Ok(())
    }

    pub fn audio_command(&mut self, command: &str, now: Instant) -> Result<(), String> {
        self.require_authenticated()?;
        if !matches!(command, "AUDIO_START" | "AUDIO_STOP" | "AUDIO_STATUS") {
            return Err(format!("未知的音频动作：{command}"));
        }
        self.queue_command(command.to_string());
        self.pump(now);
        Ok(())
    }

    pub fn export_record(&self, capture_id: u32, format: &str) -> Result<Vec<u8>, String> {
        self.capture.export_record(capture_id, format)
    }

    fn require_authenticated(&self) -> Result<(), String> {
        if self.client.is_authenticated() {
            Ok(())
        } else {
            Err("手环尚未完成认证，无法发送采集命令".to_string())
        }
    }

    fn process_events(&mut self, events: &[ClientEvent], now: Instant) {
        let mut authenticated = false;
        let mut disconnected = false;
        for event in events {
            match event {
                ClientEvent::Authenticated => authenticated = true,
                ClientEvent::Watchface(message) => {
                    self.watchface
                        .on_message(message, &mut self.client, now);
                }
                ClientEvent::SessionReset | ClientEvent::Failed(_) => disconnected = true,
                ClientEvent::CanopusEvent { opcode, payload }
                    if *opcode == crate::canopus_connect::CONNECT_MESSAGE_OPCODE =>
                {
                    if let Ok(message) = crate::canopus_connect::decode_module_message(payload) {
                        if message.module_id == MODULE_ID {
                            let reply_ms = unix_ms();
                            let (handled_by_device, text) = match &message.payload {
                                ConnectPayload::Text(text) => (
                                    self.device.handle_reply(text, reply_ms),
                                    Some(text.clone()),
                                ),
                                ConnectPayload::Binary(bytes) => (
                                    self.device.handle_binary_reply(bytes, reply_ms),
                                    None,
                                ),
                            };
                            if !handled_by_device {
                                let wake_idle = text.as_deref().is_some_and(|text| {
                                    text.starts_with("PONG ") && text.contains("state=idle")
                                });
                                let refresh_capturing_catalog =
                                    text.as_deref().is_some_and(|text| {
                                        self.capture.needs_catalog_refresh_on_pong(text)
                                    });
                                self.capture
                                    .handle_module_payload(message.payload, reply_ms);
                                if wake_idle {
                                    // 连接后先 PING 确认模块状态；idle 时查询节点和离线记录。
                                    self.queue_command("LIST".to_string());
                                    self.queue_command("RECORD_LIST".to_string());
                                } else if refresh_capturing_catalog {
                                    // 手环已在录制时启动的模块仍有完整缓存目录，LIST 可取回。
                                    self.queue_command("LIST".to_string());
                                }
                            }
                        }
                    }
                }
                ClientEvent::CanopusResponse(response) => {
                    if response.opcode == crate::canopus_connect::CONNECT_LISTEN_OPCODE {
                        self.listen_in_flight = false;
                        if response.result_success() {
                            self.listening = true;
                            self.capture.set_listening(true);
                        } else {
                            self.listening = false;
                            self.capture
                                .set_error(format!("订阅 kairo_probe 失败：{:?}", response.result));
                        }
                    } else if response.opcode == crate::canopus_connect::CONNECT_SEND_OPCODE {
                        if self.device_send_in_flight {
                            self.device_send_in_flight = false;
                            if !response.result_success() {
                                self.device.on_capture_send_failed(
                                    &format!("{:?}", response.result),
                                    unix_ms(),
                                );
                            }
                        } else {
                            self.send_in_flight = false;
                            if !response.result_success() {
                                self.capture
                                    .set_error(format!("发送模块命令失败：{:?}", response.result));
                            }
                        }
                    }
                    self.modules
                        .handle_response(response, &mut self.client, now);
                }
                ClientEvent::CanopusTimeout { opcode, request_id } => {
                    if *opcode == crate::canopus_connect::CONNECT_LISTEN_OPCODE {
                        self.listen_in_flight = false;
                    } else if *opcode == crate::canopus_connect::CONNECT_SEND_OPCODE {
                        if self.device_send_in_flight {
                            self.device_send_in_flight = false;
                            self.device.on_capture_send_failed("timeout", unix_ms());
                        } else {
                            self.send_in_flight = false;
                        }
                    }
                    self.capture.set_error("Canopus 模块请求超时");
                    self.modules
                        .handle_timeout(*opcode, *request_id, &mut self.client, now);
                }
                _ => {}
            }
        }
        self.watchface.on_tick(&mut self.client, now);
        if disconnected {
            self.watchface.on_disconnected();
            self.listening = false;
            self.listen_in_flight = false;
            self.send_in_flight = false;
            self.device_send_in_flight = false;
            self.command_queue.clear();
            self.modules.on_disconnected();
            self.device.on_disconnected(unix_ms());
            self.capture.set_authenticated(false);
        } else if authenticated {
            self.capture.set_authenticated(true);
            self.listening = false;
            self.listen_in_flight = false;
            self.send_in_flight = false;
            self.device_send_in_flight = false;
            self.command_queue.clear();
            self.device.on_authenticated(unix_ms());
            self.command_queue.push_back("PING".to_string());
            self.pump(now);
            self.modules.on_authenticated(&mut self.client, now);
        }
    }

    fn queue_command(&mut self, command: String) {
        self.command_queue.push_back(command);
    }

    fn pump(&mut self, now: Instant) {
        if !self.client.is_authenticated() {
            return;
        }
        let device_work = self.device.has_work();
        if !device_work && self.command_queue.is_empty() {
            return;
        }
        if !self.listening {
            if self.listen_in_flight {
                return;
            }
            match self.client.send_connect_listen(MODULE_ID, true, now) {
                Ok(_) => self.listen_in_flight = true,
                Err(error) => self
                    .capture
                    .set_error(format!("订阅 Canopus 失败：{error}")),
            }
            return;
        }
        if device_work {
            if self.device_send_in_flight || self.send_in_flight {
                return;
            }
            let now_ms = unix_ms();
            if let Some((id, frame)) = self.device.next_frame_to_send(now_ms) {
                let payload = match frame {
                    crate::device::DeviceFrame::Text(text) => ConnectPayload::Text(text),
                    crate::device::DeviceFrame::Binary(bytes) => ConnectPayload::Binary(bytes),
                };
                match self
                    .client
                    .send_connect_send(MODULE_ID, payload, now)
                {
                    Ok(_) => {
                        self.device_send_in_flight = true;
                        if let Some(id) = id {
                            self.device.mark_sent(&id, now_ms);
                        }
                    }
                    Err(error) => self
                        .device
                        .on_capture_send_failed(&error.to_string(), now_ms),
                }
            }
            return;
        }
        if self.send_in_flight {
            return;
        }
        let Some(command) = self.command_queue.pop_front() else {
            return;
        };
        match self
            .client
            .send_connect_send(MODULE_ID, ConnectPayload::Text(command), now)
        {
            Ok(_) => self.send_in_flight = true,
            Err(error) => self.capture.set_error(format!("发送模块命令失败：{error}")),
        }
    }
}

trait ResultCodeExt {
    fn result_success(&self) -> bool;
}

impl ResultCodeExt for crate::client::CanopusResponse {
    fn result_success(&self) -> bool {
        matches!(
            self.result,
            ResultCode::Accepted
                | ResultCode::Queued
                | ResultCode::Running
                | ResultCode::Completed
                | ResultCode::None
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_initializes_defaults_and_builds_stream_command() {
        let mut runtime = CaptureRuntime::new();
        runtime.handle_text("UORB_NODES count=2 entries=3:ppgq0,7:accel0,");
        runtime.handle_text("UORB_LIST source=fs count=2");
        assert!(runtime.catalog_initialized);
        assert!(runtime.selected_topics.contains("ppgq0"));
        assert!(runtime.selected_topics.contains("accel0"));
        runtime.configure(
            Some(100),
            Some(25),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        );
        let (command, capture_id) = runtime.prepare_stream_start(1_000).unwrap();
        assert_ne!(capture_id, 0);
        assert!(command.starts_with("START_STREAM "));
        assert!(command.contains("ppgq0_interval_us=10000"));
        assert!(command.contains("topics=ppgq0,accel0"));
    }

    #[test]
    fn refresh_while_capturing_still_requests_catalog_without_record_list() {
        let mut runtime = CaptureRuntime::new();
        runtime.handle_text(
            "PONG state=capturing mode=record capture_id=42 continuous=0 active=112 topics=112 selected=112 wake=0 bg=0",
        );
        assert!(runtime.needs_catalog_refresh_on_pong(
            "PONG state=capturing mode=record topics=112"
        ));
        let commands = runtime.refresh_commands();
        assert_eq!(commands, vec!["PING".to_string(), "LIST".to_string()]);
        assert!(!commands.iter().any(|command| command == "RECORD_LIST"));
    }

    #[test]
    fn incremental_topic_announcements_refresh_snapshot_before_list_done() {
        let mut runtime = CaptureRuntime::new();
        runtime.handle_text("UORB_NODES count=3 entries=3:ppgq0,7:accel0,");
        let first = runtime.snapshot();
        assert!(first.topics.iter().any(|topic| topic.name == "ppgq0"));
        assert!(first.topics.iter().any(|topic| topic.name == "accel0"));
        let initial_count = first.topics.len();
        assert!(!runtime.catalog_initialized);

        runtime.handle_text("UORB_NODE id=110 name=algo_pedometer0 path=/dev/uorb/algo_pedometer0");
        let second = runtime.snapshot();
        assert!(second
            .topics
            .iter()
            .any(|topic| topic.name == "algo_pedometer0"));
        assert_eq!(second.topics.len(), initial_count + 1);
        assert!(runtime.selected_topics.contains("ppgq0"));

        runtime.handle_text("UORB_NODES count=2 entries=3:ppgq0,8:algo_heartrate0,");
        runtime.handle_text("UORB_LIST source=fs count=2");
        assert!(runtime.catalog_initialized);
        let final_snapshot = runtime.snapshot();
        assert!(final_snapshot
            .topics
            .iter()
            .any(|topic| topic.name == "algo_heartrate0"));
        assert_eq!(final_snapshot.topics.len(), 4);
        assert!(!final_snapshot
            .topics
            .iter()
            .any(|topic| topic.name == "compass0"));
    }

    #[test]
    fn later_single_node_announcement_updates_known_catalog_without_list_message() {
        let mut runtime = CaptureRuntime::new();
        runtime.handle_text("UORB_NODES count=1 entries=3:ppgq0,");
        runtime.handle_text("UORB_LIST source=fs count=1");
        runtime.handle_text("UORB_NODE id=110 name=algo_pedometer0");
        let snapshot = runtime.snapshot();
        assert!(snapshot
            .topics
            .iter()
            .any(|topic| topic.name == "algo_pedometer0"));
        assert_eq!(runtime.status, "已发现 2 个 uORB 节点");
    }

    #[test]
    fn daily_preset_survives_catalog_and_clears_on_manual_edit() {
        let mut runtime = CaptureRuntime::new();
        runtime.set_selection_mode("daily").unwrap();
        assert_eq!(runtime.selected_preset.as_deref(), Some("daily"));
        assert!(runtime.selected_topics.contains("battery_state0"));
        assert!(!runtime.selected_topics.contains("ppgq0"));

        runtime.handle_text(
            "UORB_NODES count=4 entries=1:ppgq0,32:battery_state0,33:board_temp0,100:daily_report0,",
        );
        runtime.handle_text("UORB_LIST source=fs count=4");
        let expected: BTreeSet<String> = ["battery_state0", "board_temp0", "daily_report0"]
            .into_iter()
            .map(str::to_string)
            .collect();
        assert_eq!(runtime.selected_topics, expected);
        let snapshot = runtime.snapshot();
        assert_eq!(snapshot.selected_preset.as_deref(), Some("daily"));
        assert_eq!(snapshot.selected_count, 3);

        runtime.select_topic("ppgq0", true);
        assert_eq!(runtime.selected_preset, None);
        assert!(runtime.selected_topics.contains("ppgq0"));
    }

    #[test]
    fn daily_preset_selects_sleep_virtual_nodes_when_advertised() {
        let mut runtime = CaptureRuntime::new();
        runtime.handle_text(
            "UORB_NODES count=4 entries=32:battery_state0,100:daily_report0,240:canopus_sleep_stage0,241:canopus_sleep_summary0,",
        );
        runtime.handle_text("UORB_LIST source=fs count=4");
        runtime.set_selection_mode("daily").unwrap();

        assert!(runtime.selected_topics.contains("canopus_sleep_stage0"));
        assert!(runtime.selected_topics.contains("canopus_sleep_summary0"));

        let snapshot = runtime.snapshot();
        assert_eq!(snapshot.selected_preset.as_deref(), Some("daily"));
        assert!(snapshot.topics.iter().any(|topic| {
            topic.name == "canopus_sleep_stage0" && topic.id == 240 && topic.selected
        }));
        assert!(snapshot.topics.iter().any(|topic| {
            topic.name == "canopus_sleep_summary0" && topic.id == 241 && topic.selected
        }));

        let (command, _) = runtime.prepare_stream_start(2_000).unwrap();
        assert!(command.contains("canopus_sleep_stage0"));
        assert!(command.contains("canopus_sleep_summary0"));
    }

    #[test]
    fn hrv_topics_have_distinct_descriptions_and_only_hrv1_is_in_daily_preset() {
        let mut runtime = CaptureRuntime::new();
        runtime.handle_text(
            "UORB_NODES count=3 entries=129:algo_hrv0,130:algo_hrv1,131:algo_hrv2,",
        );
        runtime.handle_text("UORB_LIST source=fs count=3");
        runtime.set_selection_mode("daily").unwrap();

        assert!(!runtime.selected_topics.contains("algo_hrv0"));
        assert!(runtime.selected_topics.contains("algo_hrv1"));
        assert!(!runtime.selected_topics.contains("algo_hrv2"));

        let snapshot = runtime.snapshot();
        let description = |name: &str| {
            snapshot
                .topics
                .iter()
                .find(|topic| topic.name == name)
                .map(|topic| topic.description.as_str())
                .unwrap()
        };
        let hrv0 = description("algo_hrv0");
        let hrv1 = description("algo_hrv1");
        let hrv2 = description("algo_hrv2");
        assert_ne!(hrv0, hrv1);
        assert_ne!(hrv0, hrv2);
        assert_ne!(hrv1, hrv2);
        assert!(hrv0.contains("启停"));
        assert!(hrv1.contains("结果"));
        assert!(hrv2.contains("保留"));
    }

    #[test]
    fn blocked_osahs_mem_node_is_never_selected_or_started() {
        let mut runtime = CaptureRuntime::new();
        runtime.handle_text(
            "UORB_NODES count=3 entries=3:ppgq0,101:algo_osahs_mem0,32:battery_state0,",
        );
        runtime.handle_text("UORB_LIST source=fs count=3");
        assert!(runtime.selected_topics.contains("ppgq0"));
        assert!(!runtime.selected_topics.contains("algo_osahs_mem0"));
        let snapshot = runtime.snapshot();
        let blocked = snapshot
            .topics
            .iter()
            .find(|topic| topic.name == "algo_osahs_mem0")
            .expect("blocked topic remains visible in catalog");
        assert!(blocked.blocked);
        assert!(!blocked.selected);

        runtime.select_topic("algo_osahs_mem0", true);
        assert!(!runtime.selected_topics.contains("algo_osahs_mem0"));
        runtime.set_selection_mode("all").unwrap();
        assert!(!runtime.selected_topics.contains("algo_osahs_mem0"));
        runtime.set_selection_mode("daily").unwrap();
        assert!(!runtime.selected_topics.contains("algo_osahs_mem0"));
        runtime.select_topic("algo_osahs_mem0", true);
        runtime.configure(
            Some(100),
            Some(25),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        );
        let (command, _) = runtime.prepare_stream_start(2_000).unwrap();
        assert!(!command.contains("algo_osahs_mem0"));
    }

    #[test]
    fn blocked_stress_process_node_is_never_selected_or_started() {
        let mut runtime = CaptureRuntime::new();
        runtime.handle_text(
            "UORB_NODES count=4 entries=3:ppgq0,101:algo_osahs_mem0,102:algo_stress0,32:battery_state0,",
        );
        runtime.handle_text("UORB_LIST source=fs count=4");
        assert!(!runtime.selected_topics.contains("algo_stress0"));
        let snapshot = runtime.snapshot();
        let blocked = snapshot
            .topics
            .iter()
            .find(|topic| topic.name == "algo_stress0")
            .expect("blocked topic remains visible in catalog");
        assert!(blocked.blocked);
        assert!(!blocked.selected);

        runtime.select_topic("algo_stress0", true);
        assert!(!runtime.selected_topics.contains("algo_stress0"));
        runtime.set_selection_mode("daily").unwrap();
        assert!(runtime.selected_topics.contains("battery_state0"));
        assert!(!runtime.selected_topics.contains("algo_stress0"));
        runtime.set_selection_mode("all").unwrap();
        assert!(!runtime.selected_topics.contains("algo_stress0"));
        runtime.set_selection_mode("clear").unwrap();
        runtime.select_topic("algo_stress0", true);
        let error = runtime.prepare_stream_start(2_000).unwrap_err();
        assert!(error.contains("algo_stress0"));
    }

    #[test]
    fn mpp1_ppg_payload_updates_waveform_snapshot() {
        let mut runtime = CaptureRuntime::new();
        let mut payload = Vec::new();
        for index in 0..4u64 {
            let mut record = [0u8; 40];
            record[0..8].copy_from_slice(&(index * 10_000).to_le_bytes());
            for channel in 0..4u32 {
                let offset = 8 + channel as usize * 4;
                record[offset..offset + 4]
                    .copy_from_slice(&(100 + index as u32 + channel).to_le_bytes());
            }
            for channel in 0..4usize {
                let offset = 28 + channel * 2;
                record[offset..offset + 2].copy_from_slice(&2u16.to_le_bytes());
            }
            payload.extend_from_slice(&record);
        }
        let frame = Mpp1Frame {
            topic_id: 3,
            flags: 0,
            capture_id: 9,
            sequence: 1,
            device_ms: 100,
            payload: &payload,
        }
        .encode();
        runtime.handle_binary(&frame, 1);
        let snapshot = runtime.snapshot();
        assert_eq!(snapshot.capture_id, Some(9));
        assert_eq!(snapshot.waveform.window_samples, 4);
        assert!(!snapshot.waveform.raw.is_empty());
    }

    fn build_segment(capture_id: u32) -> Vec<u8> {
        let payload = [1u8, 2, 3, 4];
        let mut record = Vec::new();
        record.push(3);
        record.push(0);
        record.extend_from_slice(&(payload.len() as u16).to_le_bytes());
        record.extend_from_slice(&(payload.len() as u16).to_le_bytes());
        record.extend_from_slice(&1u32.to_le_bytes());
        record.extend_from_slice(&0u32.to_le_bytes());
        record.extend_from_slice(&0u32.to_le_bytes());
        record.extend_from_slice(&payload);
        let mut covered = record[..14].to_vec();
        covered.extend_from_slice(&payload);
        let frame_crc = crate::offline::crc32(&covered);
        record[14..18].copy_from_slice(&frame_crc.to_le_bytes());

        let mut footer = Vec::from(*b"MPE1");
        footer.extend_from_slice(&1u32.to_le_bytes());
        footer.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        let footer_crc = crate::offline::crc32(&footer);
        footer.extend_from_slice(&footer_crc.to_le_bytes());

        let mut segment = vec![0u8; 32];
        segment[0..4].copy_from_slice(b"MPR1");
        segment[4] = 1;
        segment[6..8].copy_from_slice(&32u16.to_le_bytes());
        segment[8..12].copy_from_slice(&capture_id.to_le_bytes());
        segment[12..14].copy_from_slice(&1u16.to_le_bytes());
        segment[16..24].copy_from_slice(&100u64.to_le_bytes());
        let header_crc = crate::offline::crc32(&segment[..28]);
        segment[28..32].copy_from_slice(&header_crc.to_le_bytes());
        segment.extend_from_slice(&record);
        segment.extend_from_slice(&footer);
        segment
    }

    #[test]
    fn offline_segment_replay_exports_mpc_and_cap1() {
        let mut runtime = CaptureRuntime::new();
        let segment = build_segment(42);
        let mut chunk = vec![0u8; 32 + segment.len()];
        chunk[0..4].copy_from_slice(b"MRT1");
        chunk[4] = 1;
        chunk[5] = 1;
        chunk[6..8].copy_from_slice(&32u16.to_le_bytes());
        chunk[8..12].copy_from_slice(&42u32.to_le_bytes());
        chunk[12..14].copy_from_slice(&1u16.to_le_bytes());
        chunk[16..20].copy_from_slice(&0u32.to_le_bytes());
        chunk[20..24].copy_from_slice(&(segment.len() as u32).to_le_bytes());
        chunk[24..26].copy_from_slice(&(segment.len() as u16).to_le_bytes());
        chunk[28..32].copy_from_slice(&crate::offline::crc32(&segment).to_le_bytes());
        chunk[32..].copy_from_slice(&segment);

        runtime.handle_text(&format!(
            "RECORD_REPLAY_START capture_id=42 bytes={}",
            segment.len()
        ));
        runtime.handle_binary(&chunk, 1);
        runtime.handle_text("RECORD_REPLAY_DONE capture_id=42");
        assert_eq!(runtime.export_record(42, "mpc").unwrap(), segment);
        let cap1 = runtime.export_record(42, "bin").unwrap();
        assert!(cap1.starts_with(b"CAP1"));
    }

    #[test]
    fn snapshot_uses_camel_case_json() {
        let value = serde_json::to_value(CaptureRuntime::new().snapshot()).unwrap();
        assert!(value.get("captureId").is_some());
        assert!(value["config"].get("highHz").is_some());
    }

    #[test]
    fn p1_and_p2_select_high_or_low_rate_independently() {
        let mut runtime = CaptureRuntime::new();
        runtime.configure(
            Some(100),
            Some(25),
            Some(true),
            Some(false),
            None,
            None,
            None,
            None,
            None,
            None,
        );
        let (command, _) = runtime.prepare_stream_start(1_000).unwrap();
        assert!(command.contains("ppgq0_interval_us=10000"));
        assert!(command.contains("ppgq1_interval_us=10000"));
        assert!(command.contains("ppgq2_interval_us=40000"));
    }

    #[test]
    fn unlimited_record_uses_zero_duration_and_skips_gnss_topics() {
        let mut runtime = CaptureRuntime::new();
        runtime.handle_text("UORB_NODES count=3 entries=3:ppgq0,60:gnss0,7:accel0,");
        runtime.handle_text("UORB_LIST_DONE count=3 fallback=0");
        assert!(runtime.known_topics.contains_key("ppgq0"));
        assert!(runtime.known_topics.contains_key("accel0"));
        assert!(!runtime.known_topics.contains_key("gnss0"));

        runtime.configure(None, None, None, None, Some(0), Some(8), None, None, None, None);
        let (command, _) = runtime.prepare_record_start(2_000).unwrap();
        assert!(command.contains("duration_ms=0"));
    }

    #[test]
    fn persist_local_false_keeps_live_and_offline_samples_in_memory_only() {
        let root = std::env::temp_dir().join(format!(
            "kairo-persist-off-test-{}-{}",
            std::process::id(),
            unix_ms()
        ));
        let mut runtime = CaptureRuntime::with_storage(Some(root.clone()));
        runtime.handle_text("UORB_NODES count=1 entries=3:ppgq0,");
        runtime.handle_text("UORB_LIST source=fs count=1");
        runtime.configure(
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            Some(false),
        );
        assert!(!runtime.snapshot().config.persist_local);

        let (_, capture_id) = runtime.prepare_stream_start(1_000).unwrap();
        runtime.handle_text("CAPTURE_STARTED topic=ppgq0");
        let payload = [0u8; 40];
        let frame = Mpp1Frame {
            topic_id: 3,
            flags: 0,
            capture_id,
            sequence: 1,
            device_ms: 100,
            payload: &payload,
        }
        .encode();
        runtime.handle_binary(&frame, 2);
        let snapshot = runtime.snapshot();
        assert_eq!(snapshot.capture_id, Some(capture_id));
        assert_eq!(snapshot.metrics.rx_frames, 1);
        assert!(snapshot.local_files.is_empty());
        assert!(!root.join("live").exists());

        let segment = build_segment(42);
        let mut chunk = vec![0u8; 32 + segment.len()];
        chunk[0..4].copy_from_slice(b"MRT1");
        chunk[4] = 1;
        chunk[5] = 1;
        chunk[6..8].copy_from_slice(&32u16.to_le_bytes());
        chunk[8..12].copy_from_slice(&42u32.to_le_bytes());
        chunk[12..14].copy_from_slice(&1u16.to_le_bytes());
        chunk[16..20].copy_from_slice(&0u32.to_le_bytes());
        chunk[20..24].copy_from_slice(&(segment.len() as u32).to_le_bytes());
        chunk[24..26].copy_from_slice(&(segment.len() as u16).to_le_bytes());
        chunk[28..32].copy_from_slice(&crate::offline::crc32(&segment).to_le_bytes());
        chunk[32..].copy_from_slice(&segment);
        runtime.handle_text(&format!(
            "RECORD_REPLAY_START capture_id=42 bytes={}",
            segment.len()
        ));
        runtime.handle_binary(&chunk, 3);
        runtime.handle_text("RECORD_REPLAY_DONE capture_id=42");
        assert_eq!(runtime.export_record(42, "mpc").unwrap(), segment);
        assert!(runtime.snapshot().local_files.is_empty());
        assert!(!root.join("offline").exists());
    }

    #[test]
    fn toggling_persist_local_mid_capture_keeps_old_files_and_resumes_new_ones() {
        let root = std::env::temp_dir().join(format!(
            "kairo-persist-toggle-test-{}-{}",
            std::process::id(),
            unix_ms()
        ));
        let mut runtime = CaptureRuntime::with_storage(Some(root.clone()));
        runtime.handle_text("UORB_NODES count=1 entries=3:ppgq0,");
        runtime.handle_text("UORB_LIST source=fs count=1");
        let (_, capture_id) = runtime.prepare_stream_start(1_000).unwrap();
        let payload = [0u8; 40];
        let frame = |sequence: u32| {
            Mpp1Frame {
                topic_id: 3,
                flags: 0,
                capture_id,
                sequence,
                device_ms: 100 + u64::from(sequence),
                payload: &payload,
            }
            .encode()
        };
        runtime.handle_binary(&frame(1), 2);
        let first = runtime.snapshot().local_files;
        assert_eq!(first.len(), 1);
        let first_path = first[0].relative_path.clone();
        let first_size = first[0].size;

        runtime.configure(
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            Some(false),
        );
        runtime.handle_binary(&frame(2), 2);
        assert_eq!(runtime.snapshot().local_files.len(), 1);
        assert_eq!(runtime.read_local_file(&first_path).unwrap().len() as u64, first_size);

        runtime.configure(
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            Some(true),
        );
        runtime.handle_binary(&frame(3), 2);
        let after = runtime.snapshot().local_files;
        assert_eq!(after.len(), 2);
        assert_eq!(runtime.read_local_file(&first_path).unwrap().len() as u64, first_size);
        let resumed = after
            .iter()
            .find(|file| file.relative_path != first_path)
            .expect("resumed live file");
        let bytes = runtime.read_local_file(&resumed.relative_path).unwrap();
        assert!(bytes.windows(4).any(|window| window == b"MPP1"));
    }

    #[test]
    fn live_and_offline_files_survive_runtime_restart() {
        let root = std::env::temp_dir().join(format!(
            "kairo-capture-test-{}-{}",
            std::process::id(),
            unix_ms()
        ));
        let mut runtime = CaptureRuntime::with_storage(Some(root.clone()));
        runtime.handle_text("UORB_NODES count=1 entries=3:ppgq0,");
        runtime.handle_text("UORB_LIST source=fs count=1");
        let (_, capture_id) = runtime.prepare_stream_start(1_000).unwrap();
        runtime.handle_text("CAPTURE_STARTED topic=ppgq0");
        let payload = [0u8; 40];
        let frame = Mpp1Frame {
            topic_id: 3,
            flags: 0,
            capture_id,
            sequence: 1,
            device_ms: 100,
            payload: &payload,
        }
        .encode();
        runtime.handle_binary(&frame, 2);
        let live_files = runtime.snapshot().local_files;
        let live = live_files
            .iter()
            .find(|file| file.kind == "live")
            .expect("live file");
        let live_bytes = runtime.read_local_file(&live.relative_path).unwrap();
        assert!(live_bytes.windows(4).any(|window| window == b"MPP1"));

        let segment = build_segment(42);
        let mut chunk = vec![0u8; 32 + segment.len()];
        chunk[0..4].copy_from_slice(b"MRT1");
        chunk[4] = 1;
        chunk[5] = 1;
        chunk[6..8].copy_from_slice(&32u16.to_le_bytes());
        chunk[8..12].copy_from_slice(&42u32.to_le_bytes());
        chunk[12..14].copy_from_slice(&1u16.to_le_bytes());
        chunk[16..20].copy_from_slice(&0u32.to_le_bytes());
        chunk[20..24].copy_from_slice(&(segment.len() as u32).to_le_bytes());
        chunk[24..26].copy_from_slice(&(segment.len() as u16).to_le_bytes());
        chunk[28..32].copy_from_slice(&crate::offline::crc32(&segment).to_le_bytes());
        chunk[32..].copy_from_slice(&segment);
        runtime.handle_text("RECORD_REPLAY_START capture_id=42 bytes=55");
        runtime.handle_binary(&chunk, 3);
        runtime.handle_text("RECORD_REPLAY_DONE capture_id=42");

        let offline_files = runtime.snapshot().local_files;
        assert!(offline_files
            .iter()
            .any(|file| file.kind == "offline_cap1" && file.capture_id == Some(42)));
        assert!(offline_files
            .iter()
            .any(|file| file.kind == "offline_mpc" && file.capture_id == Some(42)));

        drop(runtime);
        let mut restored = CaptureRuntime::with_storage(Some(root.clone()));
        let snapshot = restored.snapshot();
        assert!(snapshot
            .records
            .iter()
            .any(|record| record.capture_id == 42 && record.downloaded));
        assert_eq!(restored.export_record(42, "mpc").unwrap(), segment);
        let cap1 = restored.export_record(42, "bin").unwrap();
        assert!(cap1.starts_with(b"CAP1"));

        restored
            .delete_local_file("offline/42/capture.mpc")
            .unwrap();
        assert!(!restored
            .snapshot()
            .local_files
            .iter()
            .any(|file| file.kind == "offline_mpc"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn pedometer_activity_times_out_to_idle_and_revives_on_new_frame() {
        let mut runtime = CaptureRuntime::new();
        runtime.handle_text("UORB_NODES count=1 entries=20:algo_pedometer0,");
        runtime.handle_text("UORB_LIST source=fs count=1");
        let (_, capture_id) = runtime.prepare_stream_start(10_000).unwrap();

        let mut payload = vec![0u8; 32];
        payload[20..24].copy_from_slice(&145u32.to_le_bytes());
        let active_frame = Mpp1Frame {
            topic_id: 20,
            flags: 0,
            capture_id,
            sequence: 1,
            device_ms: 100,
            payload: &payload,
        }
        .encode();
        runtime.handle_binary(&active_frame, 10_000);
        let active = runtime.snapshot();
        assert_eq!(active.live.cadence_spm, Some(145));
        assert_eq!(active.live.activity.as_deref(), Some("active"));

        runtime.expire_live_activity(14_999);
        let still_active = runtime.snapshot();
        assert_eq!(still_active.live.cadence_spm, Some(145));
        assert_eq!(still_active.live.activity.as_deref(), Some("active"));

        runtime.expire_live_activity(15_000);
        let idle = runtime.snapshot();
        assert_eq!(idle.live.cadence_spm, Some(0));
        assert_eq!(idle.live.activity.as_deref(), Some("idle"));

        payload[20..24].copy_from_slice(&60u32.to_le_bytes());
        let walking_frame = Mpp1Frame {
            topic_id: 20,
            flags: 0,
            capture_id,
            sequence: 2,
            device_ms: 200,
            payload: &payload,
        }
        .encode();
        runtime.handle_binary(&walking_frame, 20_000);
        let walking = runtime.snapshot();
        assert_eq!(walking.live.cadence_spm, Some(60));
        assert_eq!(walking.live.activity.as_deref(), Some("walking"));

        runtime.expire_live_activity(25_000);
        let idle_again = runtime.snapshot();
        assert_eq!(idle_again.live.cadence_spm, Some(0));
        assert_eq!(idle_again.live.activity.as_deref(), Some("idle"));
    }

    #[test]
    fn silent_pedometer_stream_also_expires_to_idle_from_capture_start() {
        let mut runtime = CaptureRuntime::new();
        runtime.handle_text("UORB_NODES count=1 entries=20:algo_pedometer0,");
        runtime.handle_text("UORB_LIST source=fs count=1");
        runtime.prepare_stream_start(1_000).unwrap();
        runtime.expire_live_activity(5_999);
        assert_eq!(runtime.snapshot().live.cadence_spm, None);
        runtime.expire_live_activity(6_000);
        let idle = runtime.snapshot();
        assert_eq!(idle.live.cadence_spm, Some(0));
        assert_eq!(idle.live.activity.as_deref(), Some("idle"));
    }

    #[test]
    fn virtual_sleep_frames_update_realtime_revision_and_committed_summary() {
        use crate::sleep::{SleepStage, StageRecord, SummaryRecord};

        let mut runtime = CaptureRuntime::new();
        let start = 1_700_000_000_000u64;
        let observed = start + 60_000;
        let stage_records = [
            StageRecord::Stage {
                sequence: 1,
                session_id: 0x55,
                slot_index: 0,
                slot_start_unix_ms: start,
                observed_unix_ms: observed,
                stage: SleepStage::Light,
                backfill: true,
            },
            StageRecord::Stage {
                sequence: 2,
                session_id: 0x55,
                slot_index: 0,
                slot_start_unix_ms: start,
                observed_unix_ms: observed + 1_000,
                stage: SleepStage::Deep,
                backfill: false,
            },
        ];
        let mut payload = Vec::new();
        for record in &stage_records {
            payload.extend_from_slice(&record.encode());
        }
        let stage_frame = Mpp1Frame {
            topic_id: VIRTUAL_TOPIC_SLEEP_STAGE,
            flags: FLAG_CANOPUS_VIRTUAL,
            capture_id: 77,
            sequence: 1,
            device_ms: 100,
            payload: &payload,
        }
        .encode();
        runtime.handle_binary(&stage_frame, 100);
        let stage_snapshot = runtime.snapshot().sleep.stage;
        assert_eq!(stage_snapshot.session_id, Some(0x55));
        assert!(stage_snapshot.active);
        assert_eq!(stage_snapshot.slot_count, 1);
        assert_eq!(stage_snapshot.revision_count, 1);
        assert_eq!(stage_snapshot.latest_stage, Some(SleepStage::Deep));
        assert_eq!(runtime.snapshot().metrics.last_topic.as_deref(), Some("canopus_sleep_stage0"));

        let end = start + 3_600_000;
        let summary = [
            SummaryRecord::Begin {
                sequence: 10,
                session_id: 0x88,
                count: 3,
                revision: 1,
                start_unix_ms: start,
                end_unix_ms: end,
            },
            SummaryRecord::Interval {
                sequence: 11,
                session_id: 0x88,
                index: 0,
                revision: 1,
                stage: SleepStage::Awake,
                start_unix_ms: start,
                end_unix_ms: start + 600_000,
            },
            SummaryRecord::Interval {
                sequence: 12,
                session_id: 0x88,
                index: 1,
                revision: 1,
                stage: SleepStage::Light,
                start_unix_ms: start + 600_000,
                end_unix_ms: start + 1_800_000,
            },
            SummaryRecord::Interval {
                sequence: 13,
                session_id: 0x88,
                index: 2,
                revision: 1,
                stage: SleepStage::Rem,
                start_unix_ms: start + 1_800_000,
                end_unix_ms: end,
            },
            SummaryRecord::Commit {
                sequence: 14,
                session_id: 0x88,
                count: 3,
                revision: 1,
                start_unix_ms: start,
                end_unix_ms: end,
            },
        ];
        for (frame_index, chunk) in summary.chunks(3).enumerate() {
            let mut payload = Vec::new();
            for record in chunk {
                payload.extend_from_slice(&record.encode());
            }
            let frame = Mpp1Frame {
                topic_id: VIRTUAL_TOPIC_SLEEP_SUMMARY,
                flags: FLAG_CANOPUS_VIRTUAL,
                capture_id: 77,
                sequence: (frame_index + 2) as u32,
                device_ms: 200 + frame_index as u64,
                payload: &payload,
            }
            .encode();
            runtime.handle_binary(&frame, 200);
        }
        let snapshot = runtime.snapshot();
        assert_eq!(snapshot.sleep.errors, 0);
        assert_eq!(snapshot.sleep.final_sessions.len(), 1);
        let session = &snapshot.sleep.final_sessions[0];
        assert_eq!(session.session_id, 0x88);
        assert_eq!(session.revision, 1);
        assert_eq!(session.stats.total_span_ms, 3_600_000);
        assert_eq!(session.stats.awake_duration_ms, 600_000);
        assert_eq!(session.stats.sleep_duration_ms, 3_000_000);
        assert_eq!(session.stats.unrecorded_duration_ms, 0);
        assert_eq!(snapshot.metrics.last_topic.as_deref(), Some("canopus_sleep_summary0"));
        let health = runtime.pending_health_records(128);
        assert_eq!(health.len(), 3);
        assert_eq!(health[0].kind, "sleep_stage");
        assert_eq!(health[0].data["stage"], "light");
        assert_eq!(health[1].data["stage"], "deep");
        assert_eq!(health[2].kind, "sleep_summary");
        assert_eq!(health[2].data["sessionId"], "136");
        assert_eq!(health[2].data["intervals"].as_array().unwrap().len(), 3);
        runtime.acknowledge_health_records(2);
        assert_eq!(runtime.pending_health_records(128).len(), 1);
    }
}
