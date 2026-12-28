wit_bindgen::generate!({
    path: "wit",
    world: "kairo-probe",
    generate_all,
});

mod gnss;
mod http_export;
mod offline;
mod waveform;

use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::hash::{Hash, Hasher};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use astrobox::psys_host_v4::canopusconnect::{self as host_connect, Payload};
use astrobox::psys_host_v4::http_server::{self, Header, Request, Response, ServerOptions};
use astrobox::psys_host_v4::ui::{self, Element, ElementType, Event as UiEvent, FlexDirection};
use astrobox::psys_host_v4::{device, timer};
use exports::astrobox::psys_plugin_v4::{canopusconnect as plugin_connect, event, http, lifecycle};
use gnss::{parse_gnss0, parse_gnss_satellites, FixMode, GnssFix, GnssSatellites};
use http_export::{
    build_index_html, is_wildcard_host, list_export_files, load_export_file, make_token,
    parse_route, safe_export_name, FileError, Route,
};
use offline::{decode_segment, parse_transfer};
use waveform::{
    append_ppg_payload, build_waveform, build_waveform_svg, PpgBuffer, Waveform, PPG_WINDOW_SECONDS,
};

const MODULE_ID: &str = "kairo_probe";
const TICK_PAYLOAD: &str = "kairo_probe_tick";
const TICK_INTERVAL_MS: u64 = 250;
const INTERACTION_GRACE_MS: u64 = 500;
const STREAM_INTERVAL_MS: u32 = 10_000;
const PROBE_DURATION_MS: u32 = 120_000;
const RESTART_DELAY_MS: u64 = 600;
const STOP_TIMEOUT_MS: u64 = 3_000;
const MAX_LOG_BYTES: u64 = 64 * 1024 * 1024;
const LOG_MAGIC: &[u8; 4] = b"CAP1";
const OFFLINE_DIR: &str = "/data/offline_records";
const FALLBACK_OFFLINE_DIR: &str = "./offline_records";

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
    "gnss0",
    "gnss_satellite0",
    "temp1",
    "battery_state0",
];

/// 打开 `algo_osahs_mem0` 会干扰官方压力/HRV 输出，打开 `algo_stress0`
/// 会影响官方压力测量，客户端必须始终禁用它们。
const BLOCKED_TOPICS: &[&str] = &["algo_osahs_mem0", "algo_stress0"];

fn is_topic_blocked(name: &str) -> bool {
    BLOCKED_TOPICS.contains(&name)
}

const COLOR_BG: &str = "#0D0D0D";
const COLOR_CARD: &str = "#151515";
const COLOR_ROW: &str = "#1C1C1C";
const COLOR_BORDER: &str = "#2A2A2A";
const COLOR_TEXT: &str = "#F2F2F2";
const COLOR_MUTED: &str = "#999999";
const COLOR_ACCENT: &str = "#D4D4D4";
const COLOR_OK: &str = "#9FC4A5";
const COLOR_OK_BG: &str = "#1B251E";
const COLOR_WARN: &str = "#D7B56D";
const COLOR_WARN_BG: &str = "#2A2418";
const COLOR_ERROR: &str = "#D98C8C";
const COLOR_ERROR_BG: &str = "#2B1B1B";
const COLOR_BUTTON: &str = "#242424";
const COLOR_PRIMARY: &str = "#EDEDED";
const COLOR_ON_PRIMARY: &str = "#151515";
const COLOR_DANGER: &str = "#2B1B1B";

const REFRESH_EVENT: &str = "refresh";
const START_EVENT: &str = "start";
const PROBE_EVENT: &str = "probe_all";
const RECORD_START_EVENT: &str = "record:start";
const RECORD_LIST_EVENT: &str = "record:list";
const RECORD_MINUTES_PREFIX: &str = "record:minutes:";
const RECORD_CAPACITY_PREFIX: &str = "record:capacity:";
const RECORD_EXPORT_PREFIX: &str = "record:export:";
const RECORD_DELETE_PREFIX: &str = "record:delete:";
const HTTP_START_EVENT: &str = "http:start";
const HTTP_STOP_EVENT: &str = "http:stop";
const STOP_EVENT: &str = "stop";
const APPLY_EVENT: &str = "apply_restart";
const DEFAULT_SELECTION_EVENT: &str = "selection:default";
const SELECT_ALL_EVENT: &str = "selection:all";
const CLEAR_SELECTION_EVENT: &str = "selection:clear";
const P1_EVENT: &str = "rate:p1";
const P2_EVENT: &str = "rate:p2";
const HIGH_RATE_EVENT: &str = "rate:high";
const LOW_RATE_EVENT: &str = "rate:low";
const DEVICE_PREFIX: &str = "device:";
const TOPIC_PREFIX: &str = "topic:";
const WAVE_TOPIC_PREFIX: &str = "wave:topic:";
const WAVE_CHANNEL_PREFIX: &str = "wave:channel:";
const WAVE_FILTERED_EVENT: &str = "wave:mode:filtered";
const WAVE_RAW_EVENT: &str = "wave:mode:raw";

#[derive(Clone, Default)]
struct OfflineRecordGroup {
    capture_id: u32,
    bytes: u64,
    records: u64,
    segments: u32,
    complete_segments: u32,
}

#[derive(Clone)]
struct HttpExportState {
    server_id: u32,
    host: String,
    port: u16,
    token: String,
    lan: bool,
}

struct OfflineTransfer {
    capture_id: u32,
    segment: u16,
    total_bytes: u32,
    bytes: Vec<u8>,
    last_seen_ms: u64,
}

struct OfflineExportSession {
    capture_id: u32,
    cap1_path: String,
    compact_path: String,
    catalog_written: bool,
}

#[derive(Clone)]
struct DeviceStatus {
    name: String,
    listening: bool,
    permission_denied: bool,
    running: bool,
    probing: bool,
    probe_replaying: bool,
    stopping: bool,
    stop_requested_ms: u64,
    capture_id: Option<u32>,
    firmware_frames: u64,
    firmware_bytes: u64,
    firmware_duplicates: u64,
    busy: u64,
    lost: u64,
    battery: Option<u32>,
    charging: Option<i32>,
    rx_frames: u64,
    rx_bytes: u64,
    rx_gaps: u64,
    last_seq: Option<u32>,
    last_topic: Option<String>,
    active_topics: BTreeSet<String>,
    opened_topics: BTreeSet<String>,
    ppg: BTreeMap<String, PpgBuffer>,
    gnss_fix: Option<GnssFix>,
    gnss_satellites: Option<GnssSatellites>,
    gnss_fix_rx_ms: u64,
    gnss_satellites_rx_ms: u64,
    probe_nodes: u32,
    probe_completed: u32,
    probe_opened: u32,
    probe_data_nodes: u32,
    probe_file_bytes: u64,
    probe_file_frames: u64,
    probe_replay_bytes: u64,
    probe_replay_frames: u64,
    recording: bool,
    record_replaying: bool,
    record_capture_id: Option<u32>,
    record_frames: u64,
    record_raw_bytes: u64,
    record_stored_bytes: u64,
    record_segments: u32,
    record_duration_ms: u32,
    record_max_bytes: u64,
    record_elapsed_ms: u64,
    record_replay_bytes: u64,
    record_replay_total_bytes: u64,
    record_replay_files: u32,
    offline_records: BTreeMap<u32, OfflineRecordGroup>,
    last_status: String,
    last_error: Option<String>,
}

impl DeviceStatus {
    fn new(name: String) -> Self {
        Self {
            name,
            listening: false,
            permission_denied: false,
            running: false,
            probing: false,
            probe_replaying: false,
            stopping: false,
            stop_requested_ms: 0,
            capture_id: None,
            firmware_frames: 0,
            firmware_bytes: 0,
            firmware_duplicates: 0,
            busy: 0,
            lost: 0,
            battery: None,
            charging: None,
            rx_frames: 0,
            rx_bytes: 0,
            rx_gaps: 0,
            last_seq: None,
            last_topic: None,
            active_topics: BTreeSet::new(),
            opened_topics: BTreeSet::new(),
            ppg: BTreeMap::new(),
            gnss_fix: None,
            gnss_satellites: None,
            gnss_fix_rx_ms: 0,
            gnss_satellites_rx_ms: 0,
            probe_nodes: 0,
            probe_completed: 0,
            probe_opened: 0,
            probe_data_nodes: 0,
            probe_file_bytes: 0,
            probe_file_frames: 0,
            probe_replay_bytes: 0,
            probe_replay_frames: 0,
            recording: false,
            record_replaying: false,
            record_capture_id: None,
            record_frames: 0,
            record_raw_bytes: 0,
            record_stored_bytes: 0,
            record_segments: 0,
            record_duration_ms: 0,
            record_max_bytes: 0,
            record_elapsed_ms: 0,
            record_replay_bytes: 0,
            record_replay_total_bytes: 0,
            record_replay_files: 0,
            offline_records: BTreeMap::new(),
            last_status: "等待固件响应".to_string(),
            last_error: None,
        }
    }

    fn reset_capture_counters(&mut self, capture_id: Option<u32>) {
        self.capture_id = capture_id;
        self.firmware_frames = 0;
        self.firmware_bytes = 0;
        self.firmware_duplicates = 0;
        self.busy = 0;
        self.lost = 0;
        self.rx_frames = 0;
        self.rx_bytes = 0;
        self.rx_gaps = 0;
        self.last_seq = None;
        self.last_topic = None;
        self.active_topics.clear();
        self.opened_topics.clear();
        self.probing = false;
        self.probe_replaying = false;
        self.probe_nodes = 0;
        self.probe_completed = 0;
        self.probe_opened = 0;
        self.probe_data_nodes = 0;
        self.probe_file_bytes = 0;
        self.probe_file_frames = 0;
        self.probe_replay_bytes = 0;
        self.probe_replay_frames = 0;
        self.recording = false;
        self.record_replaying = false;
        self.record_capture_id = None;
        self.record_frames = 0;
        self.record_raw_bytes = 0;
        self.record_stored_bytes = 0;
        self.record_segments = 0;
        self.record_duration_ms = 0;
        self.record_max_bytes = 0;
        self.record_elapsed_ms = 0;
        self.record_replay_bytes = 0;
        self.record_replay_total_bytes = 0;
        self.record_replay_files = 0;
        self.gnss_fix = None;
        self.gnss_satellites = None;
        self.gnss_fix_rx_ms = 0;
        self.gnss_satellites_rx_ms = 0;
        for buffer in self.ppg.values_mut() {
            buffer.clear();
        }
    }
}

#[derive(Clone)]
struct PendingStart {
    addr: String,
    due_ms: u64,
}

struct State {
    devices: BTreeMap<String, DeviceStatus>,
    target_device: Option<String>,
    known_topics: BTreeMap<String, u32>,
    discovered_topics: BTreeMap<String, u32>,
    collecting_discovery: bool,
    catalog_initialized: bool,
    selected_topics: BTreeSet<String>,
    high_hz_input: String,
    low_hz_input: String,
    p1_high: bool,
    p2_high: bool,
    wave_topic: Option<String>,
    wave_channel: usize,
    wave_filtered: bool,
    settings_dirty: bool,
    root_element_id: Option<String>,
    input_focused: bool,
    interaction_until_ms: u64,
    last_render_signature: Option<u64>,
    tick_timer: Option<u64>,
    pending_start: Option<PendingStart>,
    last_pending_probe_ms: u64,
    log_file: String,
    log_bytes: u64,
    log_records: u64,
    global_last_message: String,
    offline_transfers: BTreeMap<String, OfflineTransfer>,
    offline_exports: BTreeMap<String, OfflineExportSession>,
    offline_last_export: String,
    record_duration_min: u32,
    record_max_mib: u32,
    http_export: Option<HttpExportState>,
}

impl State {
    fn new() -> Self {
        let known_topics = DEFAULT_TOPICS
            .iter()
            .map(|(name, id)| ((*name).to_string(), *id))
            .collect();
        let selected_topics = DEFAULT_SELECTED_TOPICS
            .iter()
            .filter(|name| !is_topic_blocked(name))
            .map(|name| (*name).to_string())
            .collect();
        Self {
            devices: BTreeMap::new(),
            target_device: None,
            known_topics,
            discovered_topics: BTreeMap::new(),
            collecting_discovery: false,
            catalog_initialized: false,
            selected_topics,
            high_hz_input: "100".to_string(),
            low_hz_input: "25".to_string(),
            p1_high: false,
            p2_high: false,
            wave_topic: None,
            wave_channel: 1,
            wave_filtered: true,
            settings_dirty: false,
            root_element_id: None,
            input_focused: false,
            interaction_until_ms: 0,
            last_render_signature: None,
            tick_timer: None,
            pending_start: None,
            last_pending_probe_ms: 0,
            log_file: String::new(),
            log_bytes: 0,
            log_records: 0,
            global_last_message: "插件已加载".to_string(),
            offline_transfers: BTreeMap::new(),
            offline_exports: BTreeMap::new(),
            offline_last_export: String::new(),
            record_duration_min: 30,
            record_max_mib: 8,
            http_export: None,
        }
    }
}

static STATE: OnceLock<Mutex<State>> = OnceLock::new();
static LOG_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static OFFLINE_DIR_CACHE: OnceLock<String> = OnceLock::new();
static CAPTURE_COUNTER: AtomicU32 = AtomicU32::new(1);

fn offline_dir() -> &'static str {
    OFFLINE_DIR_CACHE
        .get_or_init(|| {
            if fs::create_dir_all(OFFLINE_DIR).is_ok() {
                OFFLINE_DIR.to_string()
            } else {
                let _ = fs::create_dir_all(FALLBACK_OFFLINE_DIR);
                FALLBACK_OFFLINE_DIR.to_string()
            }
        })
        .as_str()
}

fn migrate_legacy_offline_records() {
    let destination = offline_dir();
    if destination == FALLBACK_OFFLINE_DIR {
        return;
    }
    let Ok(entries) = fs::read_dir(FALLBACK_OFFLINE_DIR) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if !safe_export_name(&name) {
            continue;
        }
        let source = entry.path();
        let target = Path::new(destination).join(&name);
        if target.exists() {
            continue;
        }
        if fs::copy(&source, &target).is_ok() {
            let _ = fs::remove_file(source);
        }
    }
}

struct Plugin;
export!(Plugin);

fn state() -> MutexGuard<'static, State> {
    STATE
        .get_or_init(|| Mutex::new(State::new()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn log_lock() -> MutexGuard<'static, ()> {
    LOG_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn make_capture_id(addr: &str) -> u32 {
    let now = unix_ms();
    let counter = CAPTURE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut value = (now as u32) ^ counter.rotate_left(7) ^ 0x811C9DC5u32;
    for byte in addr
        .bytes()
        .chain(now.to_le_bytes())
        .chain(counter.to_le_bytes())
    {
        value ^= u32::from(byte);
        value = value.wrapping_mul(16_777_619);
    }
    if value == 0u32 {
        1
    } else {
        value
    }
}

fn unique_log_file() -> String {
    let base_ms = unix_ms();
    for offset in 0..1000u64 {
        let candidate = format!("./ppg_capture_{}.bin", base_ms + offset);
        if !std::path::Path::new(&candidate).exists() {
            return candidate;
        }
    }
    format!("./ppg_capture_{}.bin", base_ms)
}

fn json_extract_string(json: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let key_pos = json.find(&needle)?;
    let after_key = &json[key_pos + needle.len()..];
    let colon_pos = after_key.find(':')?;
    let after_colon = after_key[colon_pos + 1..].trim_start();
    let mut chars = after_colon.chars();
    if chars.next()? != '"' {
        return None;
    }
    let mut output = String::new();
    let mut escaped = false;
    for ch in chars {
        if escaped {
            output.push(ch);
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '"' => return Some(output),
            other => output.push(other),
        }
    }
    None
}

fn json_extract_bool(json: &str, key: &str) -> Option<bool> {
    let needle = format!("\"{key}\"");
    let key_pos = json.find(&needle)?;
    let after_key = &json[key_pos + needle.len()..];
    let colon_pos = after_key.find(':')?;
    let value = after_key[colon_pos + 1..].trim_start();
    if value.starts_with("true") {
        Some(true)
    } else if value.starts_with("false") {
        Some(false)
    } else {
        None
    }
}

fn input_value(payload: &str) -> Option<String> {
    if let Some(value) = json_extract_string(payload, "value") {
        return Some(value);
    }
    let trimmed = payload.trim().trim_matches('"');
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn checked_value(payload: &str, fallback: bool) -> bool {
    if let Some(checked) = json_extract_bool(payload, "checked") {
        return checked;
    }
    match payload.trim().trim_matches('"') {
        "true" => true,
        "false" => false,
        _ => fallback,
    }
}

fn field_value<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("{key}=");
    let start = text.find(&needle)? + needle.len();
    let rest = &text[start..];
    rest.split_whitespace().next()
}

fn field_u64(text: &str, key: &str) -> Option<u64> {
    field_value(text, key)?.parse::<u64>().ok()
}

fn field_u32(text: &str, key: &str) -> Option<u32> {
    field_value(text, key)?.parse::<u32>().ok()
}

fn field_i32(text: &str, key: &str) -> Option<i32> {
    field_value(text, key)?.parse::<i32>().ok()
}

fn preview(text: &str) -> String {
    const LIMIT: usize = 240;
    if text.chars().count() <= LIMIT {
        return text.to_string();
    }
    let mut value: String = text.chars().take(LIMIT).collect();
    value.push('…');
    value
}

fn is_permission_error(error: &str) -> bool {
    error.to_ascii_lowercase().contains("permission")
}

fn write_status(text: &str) {
    if let Ok(mut file) = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open("./last_status.txt")
    {
        let _ = file.write_all(text.as_bytes());
        let _ = file.write_all(b"\n");
        let _ = file.flush();
    }
}

fn record_error(addr: &str, message: String) {
    let mut guard = state();
    let device = guard
        .devices
        .entry(addr.to_string())
        .or_insert_with(|| DeviceStatus::new(addr.to_string()));
    device.last_error = Some(message.clone());
    device.last_status = message.clone();
    guard.global_last_message = preview(&message);
}

fn write_capture_record(device_addr: &str, kind: u8, payload: &[u8]) {
    let device_bytes = device_addr.as_bytes();
    if device_bytes.len() > u8::MAX as usize || payload.len() > 480 {
        return;
    }
    let mut record = Vec::with_capacity(16 + device_bytes.len() + payload.len());
    record.extend_from_slice(LOG_MAGIC);
    record.push(kind);
    record.push(device_bytes.len() as u8);
    record.extend_from_slice(&(payload.len() as u16).to_le_bytes());
    record.extend_from_slice(&unix_ms().to_le_bytes());
    record.extend_from_slice(device_bytes);
    record.extend_from_slice(payload);
    let _guard = log_lock();
    let (log_file, rotated) = {
        let mut guard = state();
        if guard.log_bytes > 0 && guard.log_bytes + record.len() as u64 > MAX_LOG_BYTES {
            let next = unique_log_file();
            guard.log_file = next.clone();
            guard.log_bytes = 0;
            guard.log_records = 0;
            let _ = fs::write("./latest_capture.txt", format!("{next}\n"));
            (next, true)
        } else {
            if guard.log_file.is_empty() {
                guard.log_file = "./ppg_capture.bin".to_string();
            }
            (guard.log_file.clone(), false)
        }
    };
    if rotated {
        write_status(&format!("PLUGIN_LOG_ROTATED file={log_file}"));
    }
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&log_file) {
        let _ = file.write_all(&record);
        let _ = file.flush();
        let mut guard = state();
        guard.log_bytes += record.len() as u64;
        guard.log_records += 1;
    }
}

fn push_capture_record(
    out: &mut Vec<u8>,
    device_addr: &str,
    kind: u8,
    payload: &[u8],
    received_ms: u64,
) -> bool {
    let device_bytes = device_addr.as_bytes();
    if device_bytes.len() > u8::MAX as usize || payload.len() > u16::MAX as usize {
        return false;
    }
    out.extend_from_slice(LOG_MAGIC);
    out.push(kind);
    out.push(device_bytes.len() as u8);
    out.extend_from_slice(&(payload.len() as u16).to_le_bytes());
    out.extend_from_slice(&received_ms.to_le_bytes());
    out.extend_from_slice(device_bytes);
    out.extend_from_slice(payload);
    true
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
        if chunk.len() + item.len() > 448 && !chunk.ends_with("entries=") {
            payloads.push(chunk.into_bytes());
            chunk = format!("UORB_NODES count={} entries=", entries.len());
        }
        chunk.push_str(&item);
    }
    payloads.push(chunk.into_bytes());
    payloads.push(format!("UORB_LIST source=fs count={}", entries.len()).into_bytes());
    payloads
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
        "gnss0" => 10,
        "gnss_satellite0" => 11,
        "ots0" => 12,
        "battery_state0" => 13,
        "board_temp0" => 14,
        "screen_status0" => 15,
        "work_mode0" => 16,
        name if name.starts_with("algo_heartrate") => 17,
        "topic_data_hr0" => 18,
        "topic_data_stress0" => 19,
        "topic_data_vigor0" => 20,
        "topic_data_spo20" => 21,
        "algo_pedometer0" => 22,
        "algo_wrist_tilt0" => 23,
        "algo_off_body0" => 24,
        "algo_all_day_event0" => 25,
        name if name.starts_with("algo_") => 26,
        name if name.starts_with("topic_data_") || name.starts_with("daily_") => 27,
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
        "gnss0" => "GNSS 定位、DOP 与解算状态",
        "gnss_satellite0" => "GNSS 在视卫星 / 星座",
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
        "algo_stress0" => "禁止打开：会影响官方压力测量",
        "algo_stress1" => "压力算法结果节点",
        "algo_hrv0" | "algo_hrv1" | "algo_hrv2" => "HRV 算法节点",
        "algo_sleep0" => "睡眠算法节点",
        "algo_af0" => "房颤算法节点",
        "algo_osahs0" => "睡眠呼吸暂停算法节点",
        "algo_osahs_mem0" => "禁止打开：会干扰官方压力 / HRV 输出",
        "algo_calories0" => "热量算法节点",
        "algo_stand0" => "站立检测算法节点",
        "quick_guesture0" | "quick_guesture_snap0" => "快捷手势",
        "daily_record0" => "每日记录",
        "daily_report0" => "每日报告",
        "data_triple_loop0" => "活力三环数据",
        "gnss_clock0" => "GNSS 时钟",
        "gnss_measurement0" => "GNSS 原始测量",
        "gnss_geofence_event0" => "GNSS 地理围栏事件",
        "gps_factory0" => "GNSS 工厂测试",
        "bt_stack_state0" => "蓝牙协议栈状态",
        "a2dp_state0" => "蓝牙音频状态",
        _ => "",
    }
}

fn ordered_topics(topics: &BTreeMap<String, u32>) -> Vec<(String, u32)> {
    let mut values: Vec<(String, u32)> = topics
        .iter()
        .map(|(name, id)| (name.clone(), *id))
        .collect();
    values.sort_by(|left, right| topic_rank(&left.0).cmp(&topic_rank(&right.0)));
    values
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

fn handle_catalog_text(text: &str) -> bool {
    if text.starts_with("UORB_NODES ") {
        let entries = field_value(text, "entries")
            .map(parse_discovery_entries)
            .unwrap_or_default();
        let mut guard = state();
        if !guard.collecting_discovery {
            guard.discovered_topics.clear();
            guard.collecting_discovery = true;
        }
        for (name, id) in entries {
            guard.discovered_topics.insert(name, id);
        }
        return true;
    }
    if text.starts_with("UORB_NODE ") {
        let id = field_u32(text, "id");
        let name = field_value(text, "name").map(str::to_string);
        let mut guard = state();
        if !guard.collecting_discovery {
            guard.discovered_topics.clear();
            guard.collecting_discovery = true;
        }
        if let (Some(id), Some(name)) = (id, name) {
            guard.discovered_topics.insert(name, id);
        }
        return true;
    }
    if text.starts_with("UORB_LIST") {
        let mut guard = state();
        if !guard.discovered_topics.is_empty() {
            guard.known_topics = guard.discovered_topics.clone();
            guard.catalog_initialized = true;
            let known = guard.known_topics.clone();
            guard.selected_topics.retain(|name| {
                !is_topic_blocked(name) && known.contains_key(name)
            });
        }
        guard.collecting_discovery = false;
        return true;
    }
    false
}

fn parse_capture_text(addr: &str, text: &str) {
    let mut guard = state();
    let mut status_summary = preview(text);
    if text.starts_with("RECORD_REPLAY_START") {
        guard.offline_exports.remove(addr);
        guard.offline_transfers.remove(addr);
    }
    if text.starts_with("RECORD_REPLAY_DONE") {
        guard.offline_exports.remove(addr);
        if !guard.offline_last_export.is_empty() {
            status_summary = format!("导出完成：{}", guard.offline_last_export);
        }
    }
    guard.global_last_message = status_summary.clone();
    let device = guard
        .devices
        .entry(addr.to_string())
        .or_insert_with(|| DeviceStatus::new(addr.to_string()));
    device.last_status = status_summary.clone();

    if text.starts_with("PONG ") {
        let mode = field_value(text, "mode");
        match field_value(text, "state") {
            Some("capturing") => {
                device.running = true;
                device.stopping = false;
                device.probing = mode == Some("probe");
                device.probe_replaying = mode == Some("replay");
                device.recording = mode == Some("record");
                device.record_replaying = mode == Some("record_replay");
                device.capture_id = field_u32(text, "capture_id").or(device.capture_id);
                if device.recording || device.record_replaying {
                    device.record_capture_id = device.capture_id;
                }
            }
            Some("idle") => {
                device.running = false;
                device.stopping = false;
                device.probing = false;
                device.probe_replaying = false;
                device.recording = false;
                device.record_replaying = false;
                device.capture_id = None;
                device.active_topics.clear();
                device.opened_topics.clear();
            }
            _ => {}
        }
        device.last_error = None;
        return;
    }

    if text.starts_with("PROBE_STARTED") {
        device.running = true;
        device.stopping = false;
        device.probing = true;
        device.probe_replaying = false;
        device.capture_id = field_u32(text, "capture_id").or(device.capture_id);
        device.probe_nodes = field_u32(text, "nodes").unwrap_or(0);
        device.probe_completed = 0;
        device.probe_opened = 0;
        device.probe_data_nodes = 0;
        device.probe_file_bytes = 0;
        device.probe_file_frames = 0;
        device.probe_replay_bytes = 0;
        device.probe_replay_frames = 0;
        device.last_error = None;
        return;
    }

    if text.starts_with("PROBE_PROGRESS") {
        device.running = true;
        device.probing = true;
        device.probe_replaying = false;
        if let Some(value) = field_u32(text, "nodes") {
            device.probe_nodes = value;
        }
        if let Some(value) = field_u32(text, "completed") {
            device.probe_completed = value;
        }
        if let Some(value) = field_u32(text, "opened") {
            device.probe_opened = value;
        }
        if let Some(value) = field_u32(text, "data") {
            device.probe_data_nodes = value;
        }
        if let Some(value) = field_u64(text, "file_bytes") {
            device.probe_file_bytes = value;
        }
        if let Some(value) = field_u64(text, "frames") {
            device.probe_file_frames = value;
        }
        return;
    }

    if text.starts_with("PROBE_CAPTURE_DONE") {
        device.probing = false;
        if let Some(value) = field_u32(text, "nodes") {
            device.probe_nodes = value;
        }
        if let Some(value) = field_u32(text, "opened") {
            device.probe_opened = value;
        }
        if let Some(value) = field_u32(text, "data") {
            device.probe_data_nodes = value;
        }
        if let Some(value) = field_u64(text, "file_bytes") {
            device.probe_file_bytes = value;
        }
        if let Some(value) = field_u64(text, "frames") {
            device.probe_file_frames = value;
        }
        device.probe_completed = device.probe_nodes;
        return;
    }

    if text.starts_with("PROBE_RESULT") {
        if field_i32(text, "open_rc").is_some_and(|value| value >= 0) {
            device.probe_completed = device.probe_completed.min(device.probe_nodes);
        }
        return;
    }

    if text.starts_with("PROBE_REPLAY_START") {
        device.running = true;
        device.stopping = false;
        device.probing = false;
        device.probe_replaying = true;
        device.capture_id = field_u32(text, "capture_id").or(device.capture_id);
        if let Some(value) = field_u64(text, "file_bytes") {
            device.probe_file_bytes = value;
        }
        if let Some(value) = field_u64(text, "frames") {
            device.probe_file_frames = value;
        }
        device.probe_replay_bytes = 0;
        device.probe_replay_frames = 0;
        return;
    }

    if text.starts_with("PROBE_REPLAY_PROGRESS") {
        if let Some(value) = field_u64(text, "bytes") {
            device.probe_replay_bytes = value;
        }
        if let Some(value) = field_u64(text, "frames") {
            device.probe_replay_frames = value;
        }
        return;
    }

    if text.starts_with("PROBE_REPLAY_DONE") {
        device.running = false;
        device.stopping = false;
        device.probing = false;
        device.probe_replaying = false;
        device.active_topics.clear();
        device.opened_topics.clear();
        if let Some(value) = field_u64(text, "bytes") {
            device.probe_replay_bytes = value;
        }
        if let Some(value) = field_u64(text, "frames") {
            device.probe_replay_frames = value;
        }
        if let Some(value) = field_u64(text, "file_bytes") {
            device.probe_file_bytes = value;
        }
        return;
    }

    if text.starts_with("RECORD_STARTED") {
        device.running = true;
        device.stopping = false;
        device.recording = true;
        device.record_replaying = false;
        device.probing = false;
        device.probe_replaying = false;
        device.record_capture_id = field_u32(text, "capture_id");
        device.capture_id = device.record_capture_id;
        device.record_frames = 0;
        device.record_raw_bytes = 0;
        device.record_stored_bytes = 0;
        device.record_segments = 1;
        device.record_duration_ms = field_u32(text, "duration_ms").unwrap_or(0);
        device.record_max_bytes = field_u64(text, "max_bytes").unwrap_or(0);
        device.record_elapsed_ms = 0;
        device.last_error = None;
        return;
    }

    if text.starts_with("RECORD_PROGRESS") {
        device.running = true;
        device.recording = true;
        device.record_capture_id = field_u32(text, "capture_id").or(device.record_capture_id);
        if let Some(value) = field_u64(text, "frames") {
            device.record_frames = value;
        }
        if let Some(value) = field_u64(text, "raw_bytes") {
            device.record_raw_bytes = value;
        }
        if let Some(value) = field_u64(text, "stored_bytes") {
            device.record_stored_bytes = value;
        }
        if let Some(value) = field_u32(text, "segments") {
            device.record_segments = value;
        }
        if let Some(value) = field_u64(text, "elapsed_ms") {
            device.record_elapsed_ms = value;
        }
        return;
    }

    if text.starts_with("RECORD_DONE") {
        device.running = false;
        device.stopping = false;
        device.recording = false;
        device.record_replaying = false;
        device.record_capture_id = field_u32(text, "capture_id").or(device.record_capture_id);
        if let Some(value) = field_u64(text, "frames") {
            device.record_frames = value;
        }
        if let Some(value) = field_u64(text, "raw_bytes") {
            device.record_raw_bytes = value;
        }
        if let Some(value) = field_u64(text, "stored_bytes") {
            device.record_stored_bytes = value;
        }
        if let Some(value) = field_u32(text, "segments") {
            device.record_segments = value;
        }
        device.active_topics.clear();
        device.opened_topics.clear();
        return;
    }

    if text.starts_with("RECORD_LIST_START") {
        device.offline_records.clear();
        return;
    }

    if text.starts_with("RECORD_ITEM") {
        let Some(capture_id) = field_u32(text, "capture_id") else {
            return;
        };
        let Some(segment) = field_u32(text, "segment") else {
            return;
        };
        let group =
            device
                .offline_records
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
        let _ = segment;
        return;
    }

    if text.starts_with("RECORD_REPLAY_START") {
        device.running = true;
        device.stopping = false;
        device.record_replaying = true;
        device.recording = false;
        device.probing = false;
        device.probe_replaying = false;
        device.record_replay_bytes = 0;
        device.record_replay_files = 0;
        device.record_replay_total_bytes = field_u64(text, "bytes").unwrap_or(0);
        device.record_capture_id = field_u32(text, "capture_id").or(device.record_capture_id);
        device.capture_id = device.record_capture_id;
        return;
    }

    if text.starts_with("RECORD_REPLAY_PROGRESS") {
        if let Some(value) = field_u64(text, "bytes") {
            device.record_replay_bytes = value;
        }
        if let Some(value) = field_u64(text, "total_bytes") {
            device.record_replay_total_bytes = value;
        }
        if let Some(value) = field_u32(text, "files") {
            device.record_replay_files = value;
        }
        return;
    }

    if text.starts_with("RECORD_REPLAY_DONE") {
        device.running = false;
        device.stopping = false;
        device.record_replaying = false;
        if let Some(value) = field_u64(text, "bytes") {
            device.record_replay_bytes = value;
        }
        if let Some(value) = field_u64(text, "total_bytes") {
            device.record_replay_total_bytes = value;
        }
        if let Some(value) = field_u32(text, "files") {
            device.record_replay_files = value;
        }
        device.active_topics.clear();
        device.opened_topics.clear();
        return;
    }

    if text.starts_with("CAPTURE_ALREADY_RUNNING") {
        device.running = true;
        device.stopping = false;
        device.probing = false;
        device.probe_replaying = false;
        device.capture_id = field_u32(text, "capture_id").or(device.capture_id);
        return;
    }

    if text.starts_with("CAPTURE_STARTED") {
        device.running = true;
        device.stopping = false;
        device.probing = false;
        device.probe_replaying = false;
        device.capture_id = field_u32(text, "capture_id").or(device.capture_id);
        if let Some(topic) = field_value(text, "topic") {
            device.active_topics.insert(topic.to_string());
            device.opened_topics.insert(topic.to_string());
        }
        device.last_error = None;
        return;
    }

    if text.starts_with("CAPTURE_OPENED") {
        if let Some(opened) = field_u32(text, "opened") {
            if let Some(topic) = field_value(text, "topic") {
                if opened > 0 && device.opened_topics.is_empty() {
                    device.opened_topics.insert(topic.to_string());
                }
            }
        }
        return;
    }

    if text.starts_with("CAPTURE_PROGRESS") {
        device.running = true;
        device.capture_id = field_u32(text, "capture_id").or(device.capture_id);
        if let Some(value) = field_u64(text, "frames") {
            device.firmware_frames = value;
        }
        if let Some(value) = field_u64(text, "bytes") {
            device.firmware_bytes = value;
        }
        if let Some(value) = field_u64(text, "busy") {
            device.busy = value;
        }
        if let Some(value) = field_u64(text, "lost") {
            device.lost = value;
        }
        if let Some(value) = field_u64(text, "dup") {
            device.firmware_duplicates = value;
        }
        if let Some(value) = field_u32(text, "battery") {
            if value <= 100 {
                device.battery = Some(value);
            }
        }
        if let Some(value) = field_i32(text, "charging") {
            device.charging = Some(value);
        }
        return;
    }

    if text.starts_with("CAPTURE_PLAN_DONE") {
        device.stopping = false;
        device.probing = false;
        device.probe_replaying = false;
        if field_u32(text, "stopped").unwrap_or(0) != 0
            || field_value(text, "reason").is_some_and(|reason| reason != "duration")
        {
            device.running = false;
            device.active_topics.clear();
        }
        if let Some(value) = field_u64(text, "frames") {
            device.firmware_frames = value;
        }
        if let Some(value) = field_u64(text, "bytes") {
            device.firmware_bytes = value;
        }
        if let Some(value) = field_u64(text, "busy") {
            device.busy = value;
        }
        if let Some(value) = field_u64(text, "lost") {
            device.lost = value;
        }
        if let Some(value) = field_u64(text, "dup") {
            device.firmware_duplicates = value;
        }
        return;
    }

    if text.starts_with("CAPTURE_ERROR") || text.starts_with("ERROR ") {
        if text.contains("busy") && device.running {
            return;
        }
        let message = preview(text);
        device.running = false;
        device.stopping = false;
        device.probing = false;
        device.probe_replaying = false;
        device.capture_id = None;
        device.active_topics.clear();
        device.opened_topics.clear();
        device.last_error = Some(message.clone());
        device.last_status = message;
        return;
    }

    if text.starts_with("PPG_INTERVAL") {
        if field_value(text, "rc").is_some_and(|rc| rc != "0") {
            let message = preview(text);
            device.last_error = Some(message.clone());
            device.last_status = message;
        }
        return;
    }

    if text.starts_with("READY ") {
        device.last_error = None;
    }
}

fn handle_text_message(addr: &str, text: &str) {
    if handle_catalog_text(text) {
        return;
    }
    parse_capture_text(addr, text);
}

fn create_offline_session_paths(capture_id: u32) -> (String, String) {
    let mut timestamp = unix_ms();
    let directory = offline_dir();
    loop {
        let cap1_path = format!(
            "{}/ppg_offline_{:08x}_{}.bin",
            directory, capture_id, timestamp
        );
        let compact_path = format!(
            "{}/ppg_offline_{:08x}_{}.mpc",
            directory, capture_id, timestamp
        );
        if !std::path::Path::new(&cap1_path).exists()
            && !std::path::Path::new(&compact_path).exists()
        {
            return (cap1_path, compact_path);
        }
        timestamp = timestamp.saturating_add(1);
    }
}

fn finalize_offline_segment(addr: &str, transfer: OfflineTransfer) {
    if let Err(error) = fs::create_dir_all(offline_dir()) {
        record_error(addr, format!("创建离线导出目录失败：{error}"));
        return;
    }
    let (cap1_path, compact_path, write_catalog, known_topics) = {
        let mut guard = state();
        let needs_new = !guard
            .offline_exports
            .get(addr)
            .is_some_and(|session| session.capture_id == transfer.capture_id);
        if needs_new {
            let (cap1_path, compact_path) = create_offline_session_paths(transfer.capture_id);
            guard.offline_exports.insert(
                addr.to_string(),
                OfflineExportSession {
                    capture_id: transfer.capture_id,
                    cap1_path: cap1_path.clone(),
                    compact_path: compact_path.clone(),
                    catalog_written: false,
                },
            );
        }
        let session = guard
            .offline_exports
            .get(addr)
            .expect("offline export session");
        let cap1_path = session.cap1_path.clone();
        let compact_path = session.compact_path.clone();
        let write_catalog = !session.catalog_written;
        (
            cap1_path,
            compact_path,
            write_catalog,
            guard.known_topics.clone(),
        )
    };

    let compact_result = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&compact_path)
        .and_then(|mut file| file.write_all(&transfer.bytes));
    if let Err(error) = compact_result {
        record_error(addr, format!("保存压缩分段失败：{error}"));
        return;
    }
    let decoded = match decode_segment(&transfer.bytes) {
        Ok(decoded) => decoded,
        Err(error) => {
            let message = format!("压缩分段解析失败：{error}");
            let mut guard = state();
            guard.offline_last_export = compact_path;
            guard.global_last_message = message.clone();
            if let Some(device) = guard.devices.get_mut(addr) {
                device.last_error = Some(message.clone());
                device.last_status = message;
            }
            return;
        }
    };
    let received_ms = unix_ms();
    let mut cap1_bytes = Vec::new();
    if write_catalog {
        for payload in build_catalog_records(&known_topics) {
            if !push_capture_record(&mut cap1_bytes, addr, 1, &payload, received_ms) {
                record_error(addr, "生成离线 CAP1 目录记录失败".to_string());
                return;
            }
        }
    }
    for frame in &decoded.frames {
        if !push_capture_record(&mut cap1_bytes, addr, 2, frame, received_ms) {
            record_error(addr, "生成离线 CAP1 帧失败".to_string());
            return;
        }
    }
    if !cap1_bytes.is_empty() {
        let cap1_result = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&cap1_path)
            .and_then(|mut file| file.write_all(&cap1_bytes));
        if let Err(error) = cap1_result {
            record_error(addr, format!("写入离线 CAP1 失败：{error}"));
            return;
        }
    }
    {
        let mut guard = state();
        if let Some(session) = guard.offline_exports.get_mut(addr) {
            if session.capture_id == transfer.capture_id {
                session.catalog_written = true;
            }
        }
        guard.offline_last_export = cap1_path.clone();
        let message = if decoded.complete {
            format!(
                "已导出分段 {}/{}：{} · {} 帧 → {}",
                decoded.capture_id,
                decoded.segment,
                format_bytes(decoded.raw_bytes),
                decoded.record_count,
                cap1_path
            )
        } else {
            format!(
                "已导出尾部不完整分段 {}/{}：保留 {} 个完整帧 → {}",
                decoded.capture_id, decoded.segment, decoded.record_count, cap1_path
            )
        };
        guard.global_last_message = message.clone();
        if let Some(device) = guard.devices.get_mut(addr) {
            device.last_error = None;
            device.last_status = message;
        }
    }
}

fn handle_offline_transfer(addr: &str, bytes: &[u8]) {
    let chunk = match parse_transfer(bytes) {
        Ok(chunk) => chunk,
        Err(error) => {
            record_error(addr, error);
            return;
        }
    };
    if chunk.total_bytes as usize > 8 * 1024 * 1024 {
        record_error(addr, "离线分段超过 8 MiB 上限".to_string());
        return;
    }
    let mut completed = None;
    {
        let mut guard = state();
        if chunk.offset == 0 {
            guard.offline_transfers.insert(
                addr.to_string(),
                OfflineTransfer {
                    capture_id: chunk.capture_id,
                    segment: chunk.segment,
                    total_bytes: chunk.total_bytes,
                    bytes: Vec::new(),
                    last_seen_ms: unix_ms(),
                },
            );
        }
        let Some(transfer) = guard.offline_transfers.get_mut(addr) else {
            drop(guard);
            record_error(addr, "收到没有起始块的离线数据".to_string());
            return;
        };
        if transfer.capture_id != chunk.capture_id
            || transfer.segment != chunk.segment
            || transfer.total_bytes != chunk.total_bytes
            || transfer.bytes.len() != chunk.offset as usize
        {
            guard.offline_transfers.remove(addr);
            drop(guard);
            record_error(addr, "离线分块顺序或元数据不一致".to_string());
            return;
        }
        transfer.bytes.extend_from_slice(chunk.data);
        transfer.last_seen_ms = unix_ms();
        if chunk.last {
            if transfer.bytes.len() != transfer.total_bytes as usize {
                let expected = transfer.total_bytes;
                let actual = transfer.bytes.len();
                guard.offline_transfers.remove(addr);
                drop(guard);
                record_error(
                    addr,
                    format!("离线分段长度不完整：收到 {actual} / {expected} B"),
                );
                return;
            }
            completed = guard.offline_transfers.remove(addr);
        }
    }
    if let Some(transfer) = completed {
        finalize_offline_segment(addr, transfer);
    }
}

fn handle_binary_frame(addr: &str, bytes: &[u8]) {
    if bytes.len() < 32 || &bytes[0..4] != b"MPP1" {
        return;
    }
    let topic_id = u32::from(bytes[5]);
    let capture_id = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    let seq = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
    let payload_len = u16::from_le_bytes([bytes[24], bytes[25]]) as u64;
    let mut guard = state();
    let topic_name = guard
        .known_topics
        .iter()
        .find_map(|(name, id)| (*id == topic_id).then(|| name.clone()));
    let device = guard
        .devices
        .entry(addr.to_string())
        .or_insert_with(|| DeviceStatus::new(addr.to_string()));
    if device.capture_id != Some(capture_id) {
        device.reset_capture_counters(Some(capture_id));
    }
    device.running = true;
    device.rx_frames += 1;
    device.rx_bytes += payload_len;
    if let Some(previous) = device.last_seq {
        let delta = seq.wrapping_sub(previous);
        if delta > 1 {
            device.rx_gaps += u64::from(delta - 1);
        }
    }
    device.last_seq = Some(seq);
    if let Some(topic_name) = topic_name {
        device.last_topic = Some(topic_name.clone());
        let payload_start = 32usize;
        let payload_end = payload_start
            .saturating_add(payload_len as usize)
            .min(bytes.len());
        if payload_end > payload_start {
            let payload = &bytes[payload_start..payload_end];
            if topic_name.starts_with("ppgq") {
                let buffer = device.ppg.entry(topic_name).or_default();
                let _ = append_ppg_payload(buffer, payload);
            } else if topic_name == "gnss0" {
                if let Some(fix) = parse_gnss0(payload) {
                    device.gnss_fix = Some(fix);
                    device.gnss_fix_rx_ms = unix_ms();
                }
            } else if topic_name == "gnss_satellite0" {
                if let Some(satellites) = parse_gnss_satellites(payload) {
                    device.gnss_satellites = Some(satellites);
                    device.gnss_satellites_rx_ms = unix_ms();
                }
            }
        }
    }
}

fn ensure_tick_timer() {
    let mut guard = state();
    if guard.tick_timer.is_none() {
        guard.tick_timer = Some(timer::set_interval(TICK_INTERVAL_MS, TICK_PAYLOAD));
    }
}

async fn ensure_listening(addr: &str) -> bool {
    let (needs_listen, denied) = {
        let guard = state();
        match guard.devices.get(addr) {
            Some(device) => (!device.listening, device.permission_denied),
            None => (true, false),
        }
    };
    if denied {
        return false;
    }
    if !needs_listen {
        return true;
    }
    match host_connect::listen(addr.to_string(), MODULE_ID.to_string()).await {
        Ok(()) => {
            let mut guard = state();
            let device = guard
                .devices
                .entry(addr.to_string())
                .or_insert_with(|| DeviceStatus::new(addr.to_string()));
            device.listening = true;
            device.permission_denied = false;
            device.last_error = None;
            true
        }
        Err(error) => {
            let message = format!("监听失败：{error}");
            let permission = is_permission_error(&error);
            let mut guard = state();
            let device = guard
                .devices
                .entry(addr.to_string())
                .or_insert_with(|| DeviceStatus::new(addr.to_string()));
            device.permission_denied = permission;
            device.last_error = Some(message.clone());
            device.last_status = message.clone();
            guard.global_last_message = message;
            false
        }
    }
}

async fn send_command(addr: &str, command: &str) -> bool {
    if !ensure_listening(addr).await {
        return false;
    }
    match host_connect::send(
        addr.to_string(),
        MODULE_ID.to_string(),
        Payload::Text(command.to_string()),
    )
    .await
    {
        Ok(()) => {
            write_status(&format!(
                "PLUGIN_COMMAND_SENT device={addr} command={command}"
            ));
            true
        }
        Err(error) => {
            let message = format!("发送失败：{error}");
            record_error(addr, message);
            if is_permission_error(&error) {
                if let Some(device) = state().devices.get_mut(addr) {
                    device.permission_denied = true;
                }
            }
            false
        }
    }
}

async fn probe_device(addr: &str) {
    if !send_command(addr, "PING").await {
        return;
    }
    let should_list = state()
        .devices
        .get(addr)
        .map(|device| !device.running && !device.stopping)
        .unwrap_or(true);
    if should_list {
        let _ = send_command(addr, "LIST").await;
        let _ = send_command(addr, "RECORD_LIST").await;
    }
}

async fn refresh_pending_devices() {
    let now = unix_ms();
    let pending: Vec<String> = {
        let mut guard = state();
        if guard.last_pending_probe_ms != 0
            && now.saturating_sub(guard.last_pending_probe_ms) < 1_000
        {
            return;
        }
        guard.last_pending_probe_ms = now;
        guard
            .devices
            .iter()
            .filter(|(_, device)| !device.listening && !device.permission_denied)
            .map(|(addr, _)| addr.clone())
            .collect()
    };
    for addr in pending {
        probe_device(&addr).await;
    }
}

async fn refresh_all_devices() {
    let connected = device::get_connected_device_list().await;
    let connected_addrs: BTreeSet<String> =
        connected.iter().map(|info| info.addr.clone()).collect();
    {
        let mut guard = state();
        guard
            .devices
            .retain(|addr, _| connected_addrs.contains(addr));
        for info in connected {
            let device = guard
                .devices
                .entry(info.addr.clone())
                .or_insert_with(|| DeviceStatus::new(info.name.clone()));
            device.name = info.name;
        }
        if guard
            .target_device
            .as_ref()
            .is_none_or(|addr| !guard.devices.contains_key(addr))
        {
            guard.target_device = guard.devices.keys().next().cloned();
        }
    }
    let addresses: Vec<String> = state().devices.keys().cloned().collect();
    for addr in addresses {
        probe_device(&addr).await;
    }
}

fn parse_rate(value: &str) -> Option<u32> {
    let hz = value.trim().parse::<u32>().ok()?;
    if (1..=1000).contains(&hz) {
        Some(hz)
    } else {
        None
    }
}

fn interval_us(hz: u32) -> u32 {
    1_000_000u32 / hz.max(1)
}

fn selection_mask(guard: &State) -> Option<String> {
    if !guard.catalog_initialized {
        return None;
    }
    let mut bytes = [0u8; 32];
    for name in &guard.selected_topics {
        if is_topic_blocked(name) {
            continue;
        }
        let id = *guard.known_topics.get(name)?;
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

fn prepare_start(guard: &State, addr: &str) -> Result<(String, u32, u32, u32), String> {
    let high_hz = parse_rate(&guard.high_hz_input)
        .ok_or_else(|| "高频采样率必须在 1–1000 Hz 之间".to_string())?;
    let low_hz = parse_rate(&guard.low_hz_input)
        .ok_or_else(|| "低频采样率必须在 1–1000 Hz 之间".to_string())?;
    let mut topics: Vec<String> = guard
        .selected_topics
        .iter()
        .filter(|name| !is_topic_blocked(name))
        .cloned()
        .collect();
    if topics.is_empty() {
        return Err("至少选择一个采集节点（algo_osahs_mem0 / algo_stress0 已被禁用）".to_string());
    }
    topics.sort_by(|left, right| topic_rank(left).cmp(&topic_rank(right)));
    let capture_id = make_capture_id(addr);
    let mut command = format!(
        "START_STREAM duration_ms={} capture_id={} wake=0",
        STREAM_INTERVAL_MS, capture_id
    );
    let mut intervals = String::new();
    if guard.selected_topics.contains("ppgq0") {
        intervals.push_str(&format!(" ppgq0_interval_us={}", interval_us(high_hz)));
    }
    if guard.selected_topics.contains("ppgq1") {
        let rate = if guard.p1_high { high_hz } else { low_hz };
        intervals.push_str(&format!(" ppgq1_interval_us={}", interval_us(rate)));
    }
    if guard.selected_topics.contains("ppgq2") {
        let rate = if guard.p2_high { high_hz } else { low_hz };
        intervals.push_str(&format!(" ppgq2_interval_us={}", interval_us(rate)));
    }
    let topics_arg = format!(" topics={}", topics.join(","));
    if command.len() + topics_arg.len() + intervals.len() <= 475 {
        command.push_str(&topics_arg);
    } else if let Some(mask) = selection_mask(guard) {
        command.push_str(&format!(" select_mask={mask}"));
    } else {
        command.push_str(&topics_arg);
    }
    command.push_str(&intervals);
    Ok((command, capture_id, high_hz, low_hz))
}

fn record_duration_from_minutes(minutes: u32) -> u32 {
    if minutes == 0 {
        0
    } else {
        minutes.clamp(1, 1440) * 60_000
    }
}

fn prepare_record_start(guard: &State, addr: &str) -> Result<(String, u32, u32, u32), String> {
    let high_hz = parse_rate(&guard.high_hz_input)
        .ok_or_else(|| "高频采样率必须在 1–1000 Hz 之间".to_string())?;
    let low_hz = parse_rate(&guard.low_hz_input)
        .ok_or_else(|| "低频采样率必须在 1–1000 Hz 之间".to_string())?;
    let mut topics: Vec<String> = guard
        .selected_topics
        .iter()
        .filter(|name| !is_topic_blocked(name))
        .cloned()
        .collect();
    if topics.is_empty() {
        return Err("至少选择一个采集节点（algo_osahs_mem0 / algo_stress0 已被禁用）".to_string());
    }
    topics.sort_by(|left, right| topic_rank(left).cmp(&topic_rank(right)));
    let capture_id = make_capture_id(addr);
    let duration_ms = record_duration_from_minutes(guard.record_duration_min);
    let max_bytes = guard.record_max_mib.clamp(1, 16) * 1024 * 1024;
    let segment_bytes = 512u32 * 1024;
    let mut command = format!(
        "RECORD_START duration_ms={} max_bytes={} segment_bytes={} capture_id={} wake=0",
        duration_ms, max_bytes, segment_bytes, capture_id
    );
    let mut intervals = String::new();
    if guard.selected_topics.contains("ppgq0") {
        intervals.push_str(&format!(" ppgq0_interval_us={}", interval_us(high_hz)));
    }
    if guard.selected_topics.contains("ppgq1") {
        let rate = if guard.p1_high { high_hz } else { low_hz };
        intervals.push_str(&format!(" ppgq1_interval_us={}", interval_us(rate)));
    }
    if guard.selected_topics.contains("ppgq2") {
        let rate = if guard.p2_high { high_hz } else { low_hz };
        intervals.push_str(&format!(" ppgq2_interval_us={}", interval_us(rate)));
    }
    let topics_arg = format!(" topics={}", topics.join(","));
    if command.len() + topics_arg.len() + intervals.len() <= 475 {
        command.push_str(&topics_arg);
    } else if let Some(mask) = selection_mask(guard) {
        command.push_str(&format!(" select_mask={mask}"));
    } else {
        command.push_str(&topics_arg);
    }
    command.push_str(&intervals);
    Ok((command, capture_id, high_hz, low_hz))
}

async fn start_device(addr: &str) {
    let prepared = {
        let guard = state();
        prepare_start(&guard, addr)
    };
    let (command, capture_id, high_hz, low_hz) = match prepared {
        Ok(value) => value,
        Err(message) => {
            record_error(addr, message);
            render_current_ui(true);
            return;
        }
    };
    if !send_command(addr, &command).await {
        render_current_ui(true);
        return;
    }
    let mut guard = state();
    let last_status = {
        let device = guard
            .devices
            .entry(addr.to_string())
            .or_insert_with(|| DeviceStatus::new(addr.to_string()));
        device.reset_capture_counters(Some(capture_id));
        device.running = true;
        device.stopping = false;
        device.last_error = None;
        device.last_status = format!("已发送开始命令 capture_id={capture_id}");
        device.last_status.clone()
    };
    guard.high_hz_input = high_hz.to_string();
    guard.low_hz_input = low_hz.to_string();
    guard.settings_dirty = false;
    if guard
        .pending_start
        .as_ref()
        .is_some_and(|pending| pending.addr == addr)
    {
        guard.pending_start = None;
    }
    guard.global_last_message = last_status;
}

async fn start_record_device(addr: &str) {
    let prepared = {
        let guard = state();
        prepare_record_start(&guard, addr)
    };
    let (command, capture_id, high_hz, low_hz) = match prepared {
        Ok(value) => value,
        Err(message) => {
            record_error(addr, message);
            render_current_ui(true);
            return;
        }
    };
    if !send_command(addr, &command).await {
        render_current_ui(true);
        return;
    }
    let mut guard = state();
    let duration_ms = record_duration_from_minutes(guard.record_duration_min);
    let max_bytes = u64::from(guard.record_max_mib.clamp(1, 16)) * 1024 * 1024;
    let last_status = {
        let device = guard
            .devices
            .entry(addr.to_string())
            .or_insert_with(|| DeviceStatus::new(addr.to_string()));
        device.reset_capture_counters(Some(capture_id));
        device.running = true;
        device.stopping = false;
        device.recording = true;
        device.record_capture_id = Some(capture_id);
        device.record_duration_ms = duration_ms;
        device.record_max_bytes = max_bytes;
        device.last_error = None;
        device.last_status = format!("已发送离线记录命令 capture_id={capture_id}");
        device.last_status.clone()
    };
    guard.high_hz_input = high_hz.to_string();
    guard.low_hz_input = low_hz.to_string();
    guard.settings_dirty = false;
    guard.global_last_message = last_status;
}

async fn start_probe(addr: &str) {
    let capture_id = make_capture_id(addr);
    let command = format!(
        "PROBE_ALL duration_ms={} capture_id={} wake=0",
        PROBE_DURATION_MS, capture_id
    );
    if !send_command(addr, &command).await {
        render_current_ui(true);
        return;
    }
    let mut guard = state();
    let last_status = {
        let device = guard
            .devices
            .entry(addr.to_string())
            .or_insert_with(|| DeviceStatus::new(addr.to_string()));
        device.reset_capture_counters(Some(capture_id));
        device.running = true;
        device.stopping = false;
        device.probing = true;
        device.probe_replaying = false;
        device.last_error = None;
        device.last_status = format!("已发送全节点探测命令 capture_id={capture_id}");
        device.last_status.clone()
    };
    guard.global_last_message = last_status;
}

async fn stop_device(addr: &str, restart: bool) {
    if !send_command(addr, "STOP").await {
        render_current_ui(true);
        return;
    }
    let now = unix_ms();
    let mut guard = state();
    if let Some(device) = guard.devices.get_mut(addr) {
        device.running = false;
        device.stopping = true;
        device.stop_requested_ms = now;
        device.last_error = None;
        device.last_status = if restart {
            "正在停止，随后应用新设置".to_string()
        } else {
            "已发送 STOP，等待固件确认".to_string()
        };
        guard.global_last_message = device.last_status.clone();
    }
    if restart {
        guard.pending_start = Some(PendingStart {
            addr: addr.to_string(),
            due_ms: now + RESTART_DELAY_MS,
        });
    } else if guard
        .pending_start
        .as_ref()
        .is_some_and(|pending| pending.addr == addr)
    {
        guard.pending_start = None;
    }
}

async fn process_pending_start() {
    let addr = {
        let mut guard = state();
        let Some(pending) = guard.pending_start.clone() else {
            return;
        };
        let now = unix_ms();
        if now < pending.due_ms {
            return;
        }
        let still_stopping = guard.devices.get(&pending.addr).is_some_and(|device| {
            device.stopping && now.saturating_sub(device.stop_requested_ms) < STOP_TIMEOUT_MS
        });
        if still_stopping {
            return;
        }
        guard.pending_start = None;
        pending.addr
    };
    start_device(&addr).await;
}

fn expire_stale_stops() {
    let now = unix_ms();
    let mut guard = state();
    for device in guard.devices.values_mut() {
        if device.stopping && now.saturating_sub(device.stop_requested_ms) >= STOP_TIMEOUT_MS {
            device.stopping = false;
            device.last_status = "停止命令超时，未收到固件确认".to_string();
        }
    }
}

fn format_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.2} MiB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

fn charging_label(charging: Option<i32>) -> &'static str {
    match charging {
        Some(value) if value > 0 => "充电中",
        Some(0) => "未充电",
        Some(_) => "充电状态未知",
        None => "未知",
    }
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn text_block(content: &str, size: u32, color: &str) -> Element {
    Element::new(ElementType::P, Some(content))
        .size(size)
        .text_color(color)
        .min_width(0)
}

fn card() -> Element {
    Element::new(ElementType::Card, None)
        .flex()
        .flex_direction(FlexDirection::Column)
        .width_full()
        .bg(COLOR_CARD)
        .border(1, COLOR_BORDER)
        .radius(12)
        .padding(14)
        .gap(9)
        .min_width(0)
}

fn section_title(title: &str, subtitle: Option<&str>) -> Element {
    let mut header = Element::new(ElementType::Div, None)
        .flex()
        .flex_direction(FlexDirection::Column)
        .width_full()
        .gap(2)
        .child(text_block(title, 14, COLOR_TEXT));
    if let Some(subtitle) = subtitle {
        header = header.child(text_block(subtitle, 11, COLOR_MUTED));
    }
    header
}

fn badge(label: &str, bg: &str, color: &str) -> Element {
    Element::new(ElementType::Badge, Some(label))
        .padding(5)
        .radius(6)
        .bg(bg)
        .text_color(color)
        .size(10)
}

fn action_button(label: &str, bg: &str, color: &str, event_id: &str) -> Element {
    Element::new(ElementType::Button, Some(label))
        .flex()
        .align_center()
        .justify_center()
        .flex_grow(1.0)
        .padding(8)
        .radius(8)
        .bg(bg)
        .text_color(color)
        .size(12)
        .on(UiEvent::Click, event_id)
}

fn compact_button(label: &str, bg: &str, color: &str, event_id: &str) -> Element {
    Element::new(ElementType::Button, Some(label))
        .flex()
        .align_center()
        .justify_center()
        .padding(6)
        .radius(7)
        .bg(bg)
        .text_color(color)
        .size(11)
        .on(UiEvent::Click, event_id)
}

fn choice_row(label: &str, choices: Vec<(String, String, bool)>) -> Element {
    let mut row = Element::new(ElementType::Div, None)
        .flex()
        .flex_direction(FlexDirection::Row)
        .align_center()
        .width_full()
        .gap(5)
        .child(text_block(label, 10, COLOR_MUTED).width(30));
    for (text, event_id, active) in choices {
        let background = if active { COLOR_PRIMARY } else { COLOR_BUTTON };
        let foreground = if active { COLOR_ON_PRIMARY } else { COLOR_TEXT };
        row = row.child(compact_button(&text, background, foreground, &event_id));
    }
    row
}

fn switch_row(label: &str, checked: bool, event_id: &str) -> Element {
    Element::new(ElementType::Div, None)
        .flex()
        .flex_direction(FlexDirection::Row)
        .align_center()
        .width_full()
        .gap(6)
        .child(text_block(label, 12, COLOR_TEXT).flex_grow(1.0))
        .child(
            Element::new(ElementType::Switch, None)
                .prop("checked", if checked { "true" } else { "false" })
                .on(UiEvent::Change, event_id),
        )
}

fn input_control(label: &str, value: &str, event_id: &str) -> Element {
    Element::new(ElementType::Div, None)
        .flex()
        .flex_direction(FlexDirection::Column)
        .flex_grow(1.0)
        .gap(4)
        .child(text_block(label, 10, COLOR_MUTED))
        .child(
            Element::new(ElementType::Input, None)
                .without_default_styles()
                .prop("type", "number")
                .prop("min", "1")
                .prop("max", "1000")
                .prop("default-value", value)
                .width_full()
                .padding(8)
                .bg("#0F0F0F")
                .border(1, COLOR_BORDER)
                .radius(7)
                .text_color(COLOR_TEXT)
                .size(12)
                .on(UiEvent::Input, event_id)
                .on(UiEvent::Change, event_id),
        )
}

fn readonly_url(label: &str, value: &str) -> Element {
    Element::new(ElementType::Div, None)
        .flex()
        .flex_direction(FlexDirection::Column)
        .width_full()
        .gap(4)
        .child(text_block(label, 10, COLOR_MUTED))
        .child(
            Element::new(ElementType::Input, None)
                .without_default_styles()
                .prop("type", "text")
                .prop("readonly", "true")
                .prop("value", value)
                .prop("default-value", value)
                .width_full()
                .padding(8)
                .bg("#0F0F0F")
                .border(1, COLOR_BORDER)
                .radius(7)
                .text_color(COLOR_TEXT)
                .size(11),
        )
}

fn stat_tile(label: &str, value: &str, color: &str) -> Element {
    Element::new(ElementType::Div, None)
        .flex()
        .flex_direction(FlexDirection::Column)
        .width_full()
        .bg("#1A1A1A")
        .radius(8)
        .padding(8)
        .gap(2)
        .min_width(0)
        .child(text_block(label, 10, COLOR_MUTED))
        .child(text_block(value, 13, color))
}

fn status_badge(guard: &State, addr: Option<&str>) -> (String, String, String) {
    let Some(addr) = addr else {
        return (
            "未连接".to_string(),
            COLOR_ROW.to_string(),
            COLOR_MUTED.to_string(),
        );
    };
    let Some(device) = guard.devices.get(addr) else {
        return (
            "未连接".to_string(),
            COLOR_ROW.to_string(),
            COLOR_MUTED.to_string(),
        );
    };
    if device.permission_denied {
        return (
            "缺少权限".to_string(),
            COLOR_ERROR_BG.to_string(),
            COLOR_ERROR.to_string(),
        );
    }
    if let Some(pending) = &guard.pending_start {
        if pending.addr == addr {
            return (
                "准备重启".to_string(),
                COLOR_WARN_BG.to_string(),
                COLOR_WARN.to_string(),
            );
        }
    }
    if device.stopping {
        return (
            "正在停止".to_string(),
            COLOR_WARN_BG.to_string(),
            COLOR_WARN.to_string(),
        );
    }
    if device.record_replaying {
        return (
            "导出离线记录".to_string(),
            COLOR_WARN_BG.to_string(),
            COLOR_WARN.to_string(),
        );
    }
    if device.recording {
        return (
            "离线记录中".to_string(),
            COLOR_OK_BG.to_string(),
            COLOR_OK.to_string(),
        );
    }
    if device.probe_replaying {
        return (
            "回传探测数据".to_string(),
            COLOR_WARN_BG.to_string(),
            COLOR_WARN.to_string(),
        );
    }
    if device.probing {
        return (
            "全节点探测中".to_string(),
            COLOR_OK_BG.to_string(),
            COLOR_OK.to_string(),
        );
    }
    if device.running {
        return (
            "采样中".to_string(),
            COLOR_OK_BG.to_string(),
            COLOR_OK.to_string(),
        );
    }
    if device.last_error.is_some() {
        return (
            "异常".to_string(),
            COLOR_ERROR_BG.to_string(),
            COLOR_ERROR.to_string(),
        );
    }
    if device.listening {
        return (
            "空闲".to_string(),
            "#202020".to_string(),
            COLOR_ACCENT.to_string(),
        );
    }
    (
        "连接中".to_string(),
        COLOR_WARN_BG.to_string(),
        COLOR_WARN.to_string(),
    )
}

fn build_header(guard: &State) -> Element {
    let target = guard.target_device.as_deref();
    let (status, bg, color) = status_badge(guard, target);
    Element::new(ElementType::Grid, None)
        .width_full()
        .grid_template_columns("repeat(auto-fit, minmax(220px, 1fr))")
        .gap(8)
        .child(
            Element::new(ElementType::Div, None)
                .flex()
                .flex_direction(FlexDirection::Column)
                .gap(1)
                .child(text_block("Kairo Node 原始传感器采样", 20, COLOR_TEXT))
                .child(text_block(
                    "小米手环 10 Pro · Canopus / uORB 原始数据流",
                    11,
                    COLOR_MUTED,
                )),
        )
        .child(
            Element::new(ElementType::Div, None)
                .flex()
                .flex_direction(FlexDirection::Row)
                .align_center()
                .justify_end()
                .width_full()
                .gap(8)
                .child(badge(&status, &bg, &color))
                .child(compact_button(
                    "刷新",
                    COLOR_BUTTON,
                    COLOR_TEXT,
                    REFRESH_EVENT,
                )),
        )
}

fn build_control_card(guard: &State) -> Element {
    let mut content = card().child(section_title("设备与控制", None));
    if guard.devices.is_empty() {
        content = content.child(text_block(
            "当前没有已连接的设备。请先在 AstroBox 连接手环。",
            12,
            COLOR_MUTED,
        ));
        return content;
    }
    for (addr, device) in &guard.devices {
        let selected = guard.target_device.as_deref() == Some(addr.as_str());
        let (status, status_bg, status_color) = status_badge(guard, Some(addr));
        let button_event = format!("{DEVICE_PREFIX}{addr}");
        let mut row = Element::new(ElementType::Div, None)
            .flex()
            .flex_direction(FlexDirection::Row)
            .align_center()
            .width_full()
            .gap(8)
            .bg(COLOR_ROW)
            .radius(8)
            .padding(8)
            .child(
                Element::new(ElementType::Div, None)
                    .flex()
                    .flex_direction(FlexDirection::Column)
                    .flex_grow(1.0)
                    .gap(1)
                    .child(text_block(&device.name, 12, COLOR_TEXT))
                    .child(text_block(addr, 10, COLOR_MUTED)),
            )
            .child(badge(&status, &status_bg, &status_color));
        if selected {
            row = row.child(text_block("当前", 10, COLOR_MUTED));
        } else {
            row = row.child(compact_button(
                "选择",
                COLOR_BUTTON,
                COLOR_TEXT,
                &button_event,
            ));
        }
        content = content.child(row);
    }

    let target = guard.target_device.as_deref();
    let device = target.and_then(|addr| guard.devices.get(addr));
    let running = device.is_some_and(|device| device.running);
    let stopping = device.is_some_and(|device| device.stopping);
    let probe_running = device.is_some_and(|device| {
        device.probing || device.probe_replaying || device.recording || device.record_replaying
    });
    let mut controls = Element::new(ElementType::Div, None)
        .flex()
        .flex_direction(FlexDirection::Row)
        .width_full()
        .gap(8);
    if stopping {
        controls = controls.child(text_block("正在等待固件结束当前采样…", 12, COLOR_WARN));
    } else if running {
        if guard.settings_dirty && !probe_running {
            controls = controls.child(action_button(
                "应用并重启",
                COLOR_PRIMARY,
                COLOR_ON_PRIMARY,
                APPLY_EVENT,
            ));
        }
        controls = controls.child(action_button(
            if device.is_some_and(|device| device.recording) {
                "停止记录"
            } else if device.is_some_and(|device| device.record_replaying) {
                "停止导出"
            } else if probe_running {
                "停止探测"
            } else {
                "停止采样"
            },
            COLOR_DANGER,
            COLOR_ERROR,
            STOP_EVENT,
        ));
    } else {
        controls = controls.child(action_button(
            "开始采样",
            COLOR_PRIMARY,
            COLOR_ON_PRIMARY,
            START_EVENT,
        ));
        controls = controls.child(action_button(
            "全节点探测",
            COLOR_BUTTON,
            COLOR_TEXT,
            PROBE_EVENT,
        ));
        controls = controls.child(action_button(
            "离线记录",
            COLOR_BUTTON,
            COLOR_TEXT,
            RECORD_START_EVENT,
        ));
    }
    content = content.child(controls);
    if device.is_some_and(|device| device.recording) {
        content = content.child(text_block(
            "数据按 512 KiB 分段压缩写入手环，停止后可在下方导出。",
            10,
            COLOR_MUTED,
        ));
    } else if device.is_some_and(|device| device.record_replaying) {
        content = content.child(text_block(
            "正在把压缩分段回传到 AstroBox 应用目录并生成 CAP1。",
            10,
            COLOR_MUTED,
        ));
    } else if probe_running {
        content = content.child(text_block(
            "本地抓取 2 分钟后自动回传；期间可以走动，等状态变为空闲即可。",
            10,
            COLOR_MUTED,
        ));
    } else if running && guard.settings_dirty {
        content = content.child(text_block("设置已修改，应用后生效。", 10, COLOR_WARN));
    } else if running {
        content = content.child(text_block("采样进行中。", 10, COLOR_MUTED));
    }
    content
}

fn resolve_wave_topic(guard: &State, device: Option<&DeviceStatus>) -> String {
    if let Some(topic) = &guard.wave_topic {
        return topic.clone();
    }
    if let Some(device) = device {
        for name in ["ppgq0", "ppgq1", "ppgq2", "ppgq3"] {
            if device
                .ppg
                .get(name)
                .is_some_and(|buffer| !buffer.samples.is_empty())
            {
                return name.to_string();
            }
        }
    }
    "ppgq0".to_string()
}

fn build_waveform_card(guard: &State) -> Element {
    let device = guard
        .target_device
        .as_deref()
        .and_then(|addr| guard.devices.get(addr));
    let topic = resolve_wave_topic(guard, device);
    let trace = device
        .and_then(|device| device.ppg.get(&topic))
        .map(|buffer| build_waveform(buffer, guard.wave_channel, PPG_WINDOW_SECONDS))
        .unwrap_or_else(Waveform::default);
    let svg = build_waveform_svg(&trace, &topic, guard.wave_channel, guard.wave_filtered);
    let topic_choices = ["ppgq0", "ppgq1", "ppgq2", "ppgq3"]
        .iter()
        .map(|name| {
            (
                (*name).to_string(),
                format!("{WAVE_TOPIC_PREFIX}{name}"),
                topic == *name,
            )
        })
        .collect();
    let channel_choices = (0..4usize)
        .map(|channel| {
            (
                format!("Ch{channel}"),
                format!("{WAVE_CHANNEL_PREFIX}{channel}"),
                guard.wave_channel == channel,
            )
        })
        .collect();
    let mode_choices = vec![
        (
            "带通 0.5–8 Hz".to_string(),
            WAVE_FILTERED_EVENT.to_string(),
            guard.wave_filtered,
        ),
        (
            "原始 ADC".to_string(),
            WAVE_RAW_EVENT.to_string(),
            !guard.wave_filtered,
        ),
    ];
    let status = if trace.window_samples == 0 {
        format!("等待 {topic} · Ch{}", guard.wave_channel)
    } else {
        let rate = if trace.sample_rate_hz > 0.0 {
            format!("{:.1} Hz", trace.sample_rate_hz)
        } else {
            "— Hz".to_string()
        };
        format!(
            "{rate} · {} 点 · {:.1} s",
            trace.window_samples,
            trace.span_seconds()
        )
    };
    let chart = Element::new(ElementType::Svg, Some(svg.as_str()))
        .without_default_styles()
        .width_full();
    let controls = Element::new(ElementType::Grid, None)
        .width_full()
        .grid_template_columns("repeat(auto-fit, minmax(170px, 1fr))")
        .gap(8)
        .child(choice_row("节点", topic_choices))
        .child(choice_row("通道", channel_choices))
        .child(choice_row("显示", mode_choices));
    card()
        .child(
            Element::new(ElementType::Div, None)
                .flex()
                .flex_direction(FlexDirection::Row)
                .align_center()
                .width_full()
                .gap(8)
                .child(text_block("PPG 实时波形", 14, COLOR_TEXT).flex_grow(1.0))
                .child(text_block(&status, 10, COLOR_MUTED)),
        )
        .child(controls)
        .child(chart)
}

fn gnss_fresh(now_ms: u64, received_ms: u64) -> bool {
    received_ms > 0 && now_ms.saturating_sub(received_ms) <= 5_000
}

fn format_dop(fix: Option<GnssFix>) -> String {
    let Some(fix) = fix else {
        return "—".to_string();
    };
    if fix.hdop.is_none() && fix.pdop.is_none() && fix.vdop.is_none() {
        "—".to_string()
    } else {
        format!(
            "{} / {} / {}",
            fix.hdop
                .map(|value| format!("{value:.1}"))
                .unwrap_or_else(|| "—".to_string()),
            fix.pdop
                .map(|value| format!("{value:.1}"))
                .unwrap_or_else(|| "—".to_string()),
            fix.vdop
                .map(|value| format!("{value:.1}"))
                .unwrap_or_else(|| "—".to_string())
        )
    }
}

fn format_speed_course(fix: Option<GnssFix>) -> String {
    let Some(fix) = fix else {
        return "—".to_string();
    };
    match (fix.speed_mps, fix.course_deg) {
        (Some(speed), Some(course)) => format!("{speed:.2} m/s · {course:.0}°"),
        (Some(speed), None) => format!("{speed:.2} m/s"),
        (None, Some(course)) => format!("航向 {course:.0}°"),
        (None, None) => "—".to_string(),
    }
}

fn build_gnss_card(guard: &State) -> Element {
    let now = unix_ms();
    let Some(device) = guard
        .target_device
        .as_deref()
        .and_then(|addr| guard.devices.get(addr))
    else {
        return card()
            .child(section_title("GNSS 定位", None))
            .child(text_block("暂无设备", 12, COLOR_MUTED));
    };

    let fix_fresh = gnss_fresh(now, device.gnss_fix_rx_ms);
    let satellites_fresh = gnss_fresh(now, device.gnss_satellites_rx_ms);
    let fix = fix_fresh.then_some(device.gnss_fix).flatten();
    let satellites = satellites_fresh.then_some(device.gnss_satellites).flatten();
    let last_rx_ms = device.gnss_fix_rx_ms.max(device.gnss_satellites_rx_ms);

    let (mut fix_label, fix_bg, fix_color) = if let Some(fix) = fix {
        match fix.fix_mode() {
            FixMode::Fix3d => ("3D 定位".to_string(), COLOR_OK_BG, COLOR_OK),
            FixMode::Fix2d => ("2D 定位".to_string(), COLOR_OK_BG, COLOR_OK),
            FixMode::None => ("搜星中".to_string(), COLOR_WARN_BG, COLOR_WARN),
        }
    } else if satellites.is_some_and(|satellites| satellites.total > 0) {
        ("搜星中".to_string(), COLOR_WARN_BG, COLOR_WARN)
    } else if last_rx_ms == 0 {
        if device.running {
            ("等待 GNSS".to_string(), COLOR_WARN_BG, COLOR_WARN)
        } else {
            ("未采集".to_string(), COLOR_ROW, COLOR_MUTED)
        }
    } else {
        ("数据过期".to_string(), COLOR_WARN_BG, COLOR_WARN)
    };
    if !device.running && last_rx_ms > 0 && gnss_fresh(now, last_rx_ms) {
        fix_label = format!("上次：{fix_label}");
    }

    let update_label = if last_rx_ms == 0 {
        "尚无数据".to_string()
    } else {
        let age = now.saturating_sub(last_rx_ms) / 1_000;
        if age <= 5 {
            format!("更新 {age} s 前")
        } else {
            format!("停更 {age} s")
        }
    };

    let satellite_value = match (
        fix.map(|fix| fix.satellites_used),
        satellites.map(|satellites| satellites.total),
    ) {
        (Some(used), Some(visible)) => format!("{used} / {visible}"),
        (Some(used), None) => format!("{used} / —"),
        (None, Some(visible)) => format!("— / {visible}"),
        (None, None) => "—".to_string(),
    };
    let latitude = fix
        .and_then(|fix| fix.latitude)
        .map(|value| format!("{value:.6}"))
        .unwrap_or_else(|| "—".to_string());
    let longitude = fix
        .and_then(|fix| fix.longitude)
        .map(|value| format!("{value:.6}"))
        .unwrap_or_else(|| "—".to_string());
    let altitude = fix
        .and_then(|fix| fix.altitude_m)
        .map(|value| format!("{value:.1} m"))
        .unwrap_or_else(|| "—".to_string());
    let dop = format_dop(fix);
    let speed_course = format_speed_course(fix);

    let metrics = Element::new(ElementType::Grid, None)
        .width_full()
        .grid_template_columns("1fr 1fr")
        .gap(7)
        .child(stat_tile(
            "解算卫星 / 在视卫星",
            &satellite_value,
            COLOR_ACCENT,
        ))
        .child(stat_tile("DOP（H / P / V）", &dop, COLOR_TEXT))
        .child(stat_tile("纬度", &latitude, COLOR_TEXT))
        .child(stat_tile("经度", &longitude, COLOR_TEXT))
        .child(stat_tile("海拔", &altitude, COLOR_TEXT))
        .child(stat_tile("速度 / 航向", &speed_course, COLOR_TEXT));

    let constellation_grid = Element::new(ElementType::Grid, None)
        .width_full()
        .grid_template_columns("1fr 1fr")
        .gap(7)
        .child(stat_tile(
            "GPS",
            &satellites
                .map(|value| value.gps.to_string())
                .unwrap_or_else(|| "—".to_string()),
            COLOR_TEXT,
        ))
        .child(stat_tile(
            "GLONASS",
            &satellites
                .map(|value| value.glonass.to_string())
                .unwrap_or_else(|| "—".to_string()),
            COLOR_TEXT,
        ))
        .child(stat_tile(
            "北斗",
            &satellites
                .map(|value| value.beidou.to_string())
                .unwrap_or_else(|| "—".to_string()),
            COLOR_TEXT,
        ))
        .child(stat_tile(
            "Galileo",
            &satellites
                .map(|value| value.galileo.to_string())
                .unwrap_or_else(|| "—".to_string()),
            COLOR_TEXT,
        ));

    let note = if last_rx_ms == 0 && device.running {
        "没有收到 GNSS 帧：确认 gnss0 / gnss_satellite0 已选中并重新开始采样。".to_string()
    } else {
        "在视数来自 gnss_satellite0；坐标与 DOP 来自 gnss0；约 1 Hz 更新。".to_string()
    };

    let status_column = Element::new(ElementType::Div, None)
        .flex()
        .flex_direction(FlexDirection::Column)
        .align_end()
        .gap(3)
        .child(badge(&fix_label, fix_bg, fix_color))
        .child(text_block(&update_label, 10, COLOR_MUTED));

    card()
        .child(
            Element::new(ElementType::Div, None)
                .flex()
                .flex_direction(FlexDirection::Row)
                .align_center()
                .width_full()
                .gap(8)
                .child(
                    Element::new(ElementType::Div, None)
                        .flex()
                        .flex_direction(FlexDirection::Column)
                        .flex_grow(1.0)
                        .gap(1)
                        .child(text_block("GNSS 实时定位", 14, COLOR_TEXT))
                        .child(text_block("gnss0 / gnss_satellite0", 10, COLOR_MUTED)),
                )
                .child(status_column),
        )
        .child(metrics)
        .child(constellation_grid)
        .child(text_block(&note, 10, COLOR_MUTED))
}

fn build_topic_card(guard: &State) -> Element {
    let topics = ordered_topics(&guard.known_topics);
    let selected_visible = guard
        .selected_topics
        .iter()
        .filter(|name| guard.known_topics.contains_key(*name))
        .count();
    let header = Element::new(ElementType::Div, None)
        .flex()
        .flex_direction(FlexDirection::Row)
        .align_center()
        .width_full()
        .gap(6)
        .child(
            Element::new(ElementType::Div, None)
                .flex()
                .flex_direction(FlexDirection::Column)
                .flex_grow(1.0)
                .gap(1)
                .child(text_block("采集节点", 14, COLOR_TEXT))
                .child(text_block(
                    &format!(
                        "已选 {selected_visible} / {} · {}",
                        topics.len(),
                        if guard.catalog_initialized {
                            "固件列表"
                        } else {
                            "常用节点"
                        }
                    ),
                    10,
                    COLOR_MUTED,
                )),
        )
        .child(compact_button(
            "默认",
            COLOR_BUTTON,
            COLOR_TEXT,
            DEFAULT_SELECTION_EVENT,
        ))
        .child(compact_button(
            "全选",
            COLOR_BUTTON,
            COLOR_TEXT,
            SELECT_ALL_EVENT,
        ))
        .child(compact_button(
            "清空",
            COLOR_BUTTON,
            COLOR_TEXT,
            CLEAR_SELECTION_EVENT,
        ));
    let mut grid = Element::new(ElementType::Grid, None)
        .width_full()
        .grid_template_columns("repeat(auto-fit, minmax(160px, 1fr))")
        .gap(7);
    for (name, id) in topics {
        let blocked = is_topic_blocked(&name);
        let checked = !blocked && guard.selected_topics.contains(&name);
        let event_id = format!("{TOPIC_PREFIX}{name}");
        let title = if id == 0 {
            name.clone()
        } else {
            format!("{name}  #{id}")
        };
        let description = topic_description(&name);
        let mut label = Element::new(ElementType::Div, None)
            .flex()
            .flex_direction(FlexDirection::Column)
            .flex_grow(1.0)
            .gap(1)
            .child(text_block(
                &title,
                12,
                if blocked { COLOR_ERROR } else { COLOR_TEXT },
            ));
        if !description.is_empty() {
            label = label.child(text_block(
                description,
                10,
                if blocked { COLOR_ERROR } else { COLOR_MUTED },
            ));
        }
        let control = if blocked {
            Element::new(ElementType::Div, None)
                .child(text_block("禁止打开", 10, COLOR_ERROR))
        } else {
            Element::new(ElementType::Switch, None)
                .prop("checked", if checked { "true" } else { "false" })
                .on(UiEvent::Change, &event_id)
        };
        grid = grid.child(
            Element::new(ElementType::Div, None)
                .flex()
                .flex_direction(FlexDirection::Row)
                .align_center()
                .width_full()
                .gap(6)
                .bg(if blocked { COLOR_ERROR_BG } else { COLOR_ROW })
                .radius(8)
                .padding(7)
                .child(label)
                .child(control),
        );
    }
    card().child(header).child(grid)
}

fn build_rate_card(guard: &State) -> Element {
    let inputs = Element::new(ElementType::Div, None)
        .flex()
        .flex_direction(FlexDirection::Row)
        .width_full()
        .gap(8)
        .child(input_control(
            "高频 Hz",
            &guard.high_hz_input,
            HIGH_RATE_EVENT,
        ))
        .child(input_control(
            "低频 Hz",
            &guard.low_hz_input,
            LOW_RATE_EVENT,
        ));
    let switches = Element::new(ElementType::Grid, None)
        .width_full()
        .grid_template_columns("1fr 1fr")
        .gap(8)
        .child(switch_row("P1 · ppgq1", guard.p1_high, P1_EVENT))
        .child(switch_row("P2 · ppgq2", guard.p2_high, P2_EVENT));
    card()
        .child(section_title("PPG 采样率", None))
        .child(inputs)
        .child(switches)
        .child(text_block(
            "1–1000 Hz · Q0 固定高频 · 修改后重新开始采样生效",
            10,
            COLOR_MUTED,
        ))
}

fn build_offline_card(guard: &State) -> Element {
    let Some(addr) = guard.target_device.as_deref() else {
        return card()
            .child(section_title("离线记录", None))
            .child(text_block("暂无设备", 12, COLOR_MUTED));
    };
    let Some(device) = guard.devices.get(addr) else {
        return card()
            .child(section_title("离线记录", None))
            .child(text_block("暂无设备", 12, COLOR_MUTED));
    };
    let mut content = card().child(section_title(
        "离线记录",
        Some("MPR1 压缩分段 · 手环私有目录"),
    ));
    if device.recording {
        let ratio = if device.record_raw_bytes > 0 {
            device.record_stored_bytes as f64 / device.record_raw_bytes as f64
        } else {
            0.0
        };
        let duration_label = if device.record_duration_ms == 0 {
            "无限时长".to_string()
        } else {
            format!("{} 分钟", device.record_duration_ms / 60_000)
        };
        content = content.child(text_block(
            &format!(
                "记录中（{}）· {} 帧 · 原始 {} → 存储 {}（{:.0}%）· {} 段",
                duration_label,
                device.record_frames,
                format_bytes(device.record_raw_bytes),
                format_bytes(device.record_stored_bytes),
                ratio * 100.0,
                device.record_segments
            ),
            11,
            COLOR_OK,
        ));
    } else if device.record_replaying {
        let percent = if device.record_replay_total_bytes > 0 {
            device.record_replay_bytes as f64 / device.record_replay_total_bytes as f64 * 100.0
        } else {
            0.0
        };
        content = content.child(text_block(
            &format!(
                "导出中 · {} / {}（{:.0}%）· {} 个分段",
                format_bytes(device.record_replay_bytes),
                format_bytes(device.record_replay_total_bytes),
                percent,
                device.record_replay_files
            ),
            11,
            COLOR_WARN,
        ));
    }

    let duration_choices = [0u32, 5, 15, 30, 60]
        .into_iter()
        .map(|minutes| {
            (
                if minutes == 0 {
                    "无限".to_string()
                } else {
                    format!("{minutes} 分钟")
                },
                format!("{RECORD_MINUTES_PREFIX}{minutes}"),
                guard.record_duration_min == minutes,
            )
        })
        .collect();
    let capacity_choices = [4u32, 8, 16]
        .into_iter()
        .map(|mib| {
            (
                format!("{mib} MiB"),
                format!("{RECORD_CAPACITY_PREFIX}{mib}"),
                guard.record_max_mib == mib,
            )
        })
        .collect();
    content = content
        .child(choice_row("时长", duration_choices))
        .child(choice_row("容量", capacity_choices));

    if device.recording || device.record_replaying {
        content = content.child(text_block(
            "当前任务结束后可再次操作；记录完成会自动列出手环内文件。",
            10,
            COLOR_MUTED,
        ));
    } else if device.running {
        content = content.child(text_block(
            "先停止当前采样或探测，再启动离线记录。",
            10,
            COLOR_WARN,
        ));
    } else {
        content = content.child(
            Element::new(ElementType::Div, None)
                .flex()
                .flex_direction(FlexDirection::Row)
                .width_full()
                .gap(7)
                .child(action_button(
                    "开始离线记录",
                    COLOR_PRIMARY,
                    COLOR_ON_PRIMARY,
                    RECORD_START_EVENT,
                ))
                .child(action_button(
                    "刷新列表",
                    COLOR_BUTTON,
                    COLOR_TEXT,
                    RECORD_LIST_EVENT,
                )),
        );
    }

    let mut groups: Vec<&OfflineRecordGroup> = device.offline_records.values().collect();
    groups.sort_by(|left, right| right.capture_id.cmp(&left.capture_id));
    if groups.is_empty() {
        content = content.child(text_block("手环内暂无离线记录", 11, COLOR_MUTED));
    } else {
        content = content.child(section_title("手环内记录", None));
        for group in groups.into_iter().take(8) {
            let complete = group.segments > 0 && group.complete_segments == group.segments;
            let (badge_text, badge_bg, badge_color) = if complete {
                ("完整", COLOR_OK_BG, COLOR_OK)
            } else {
                ("部分", COLOR_WARN_BG, COLOR_WARN)
            };
            let export_event = format!("{RECORD_EXPORT_PREFIX}{addr}:{}", group.capture_id);
            let delete_event = format!("{RECORD_DELETE_PREFIX}{addr}:{}", group.capture_id);
            content = content.child(
                Element::new(ElementType::Div, None)
                    .flex()
                    .flex_direction(FlexDirection::Row)
                    .align_center()
                    .width_full()
                    .gap(6)
                    .bg(COLOR_ROW)
                    .radius(8)
                    .padding(7)
                    .child(
                        Element::new(ElementType::Div, None)
                            .flex()
                            .flex_direction(FlexDirection::Column)
                            .flex_grow(1.0)
                            .gap(1)
                            .child(text_block(
                                &format!("Capture {}", group.capture_id),
                                11,
                                COLOR_TEXT,
                            ))
                            .child(text_block(
                                &format!(
                                    "{} · {} 段 · {} 帧",
                                    format_bytes(group.bytes),
                                    group.segments,
                                    group.records
                                ),
                                10,
                                COLOR_MUTED,
                            )),
                    )
                    .child(badge(badge_text, badge_bg, badge_color))
                    .child(compact_button(
                        "导出",
                        COLOR_BUTTON,
                        COLOR_TEXT,
                        &export_event,
                    ))
                    .child(compact_button(
                        "删除",
                        COLOR_DANGER,
                        COLOR_ERROR,
                        &delete_event,
                    )),
            );
        }
        if device.offline_records.len() > 8 {
            content = content.child(text_block("仅显示最近 8 条记录", 10, COLOR_MUTED));
        }
    }
    if !guard.offline_last_export.is_empty() {
        content = content.child(text_block(
            &format!("最近导出：{}", guard.offline_last_export),
            10,
            COLOR_OK,
        ));
    }
    content
}

fn build_http_export_card(guard: &State) -> Element {
    let mut content = card().child(section_title("HTTP 导出", Some("临时下载链接 · 随机令牌")));
    if let Some(export) = &guard.http_export {
        let local_url = format!("http://127.0.0.1:{}/{}/", export.port, export.token);
        content = content
            .child(text_block(
                "已开启 · 停止 HTTP 导出或重启插件后链接立即失效",
                11,
                COLOR_OK,
            ))
            .child(readonly_url("手机本机浏览器", &local_url));
        if export.lan {
            let lan_url = if is_wildcard_host(&export.host) {
                format!("http://<手机局域网IP>:{}/{}/", export.port, export.token)
            } else {
                let host = export.host.trim();
                let host = if host.contains(':') && !host.starts_with('[') {
                    format!("[{host}]")
                } else {
                    host.to_string()
                };
                format!("http://{host}:{}/{}/", export.port, export.token)
            };
            content = content
                .child(readonly_url("局域网浏览器", &lan_url))
                .child(text_block(
                    "电脑访问时，把 <手机局域网IP> 换成手机当前 Wi-Fi IP。长按地址栏可复制链接。",
                    10,
                    COLOR_MUTED,
                ));
        } else {
            content = content.child(text_block(
                "未获得局域网权限，当前只允许手机本机访问；授权后重启插件可开启局域网下载。",
                10,
                COLOR_WARN,
            ));
        }
        content = content.child(action_button(
            "停止 HTTP 导出",
            COLOR_DANGER,
            COLOR_ERROR,
            HTTP_STOP_EVENT,
        ));
    } else {
        content = content
            .child(text_block(
                &format!("离线文件目录：{}", offline_dir()),
                10,
                COLOR_MUTED,
            ))
            .child(action_button(
                "开启 HTTP 导出",
                COLOR_PRIMARY,
                COLOR_ON_PRIMARY,
                HTTP_START_EVENT,
            ))
            .child(text_block(
                "只提供 .mpc 和 .bin 下载；链接包含随机令牌，不暴露其他文件。",
                10,
                COLOR_MUTED,
            ));
    }
    content
}

fn build_dashboard(guard: &State) -> Element {
    let Some(addr) = guard.target_device.as_deref() else {
        return card().child(section_title("状态", None)).child(text_block(
            "暂无设备",
            12,
            COLOR_MUTED,
        ));
    };
    let Some(device) = guard.devices.get(addr) else {
        return card().child(section_title("状态", None)).child(text_block(
            "暂无设备",
            12,
            COLOR_MUTED,
        ));
    };
    let (status, _, status_color) = status_badge(guard, Some(addr));
    let capture_id = device
        .capture_id
        .map(|value| value.to_string())
        .unwrap_or_else(|| "—".to_string());
    let battery = device
        .battery
        .map(|value| format!("{value}% · {}", charging_label(device.charging)))
        .unwrap_or_else(|| charging_label(device.charging).to_string());
    let active_count = if device.active_topics.is_empty() {
        device.opened_topics.len()
    } else {
        device.active_topics.len()
    };
    let topic_summary = if device.recording {
        format!(
            "离线记录：{} 帧 · 原始 {} → 存储 {} · {} 段",
            device.record_frames,
            format_bytes(device.record_raw_bytes),
            format_bytes(device.record_stored_bytes),
            device.record_segments
        )
    } else if device.record_replaying {
        format!(
            "导出离线记录：{} / {} · {} 个分段",
            format_bytes(device.record_replay_bytes),
            format_bytes(device.record_replay_total_bytes),
            device.record_replay_files
        )
    } else if device.probing {
        format!(
            "全节点探测：{}/{} · 可打开 {} · 有数据 {} · 本地 {}",
            device.probe_completed,
            device.probe_nodes,
            device.probe_opened,
            device.probe_data_nodes,
            format_bytes(device.probe_file_bytes)
        )
    } else if device.probe_replaying {
        format!(
            "回传本地探测文件：{} / {} · {} 帧",
            format_bytes(device.probe_replay_bytes),
            format_bytes(device.probe_file_bytes),
            device.probe_replay_frames
        )
    } else if device.probe_nodes > 0 {
        format!(
            "最近探测：{} 节点 · 可打开 {} · 有数据 {} · 文件 {}",
            device.probe_nodes,
            device.probe_opened,
            device.probe_data_nodes,
            format_bytes(device.probe_file_bytes)
        )
    } else {
        match &device.last_topic {
            Some(topic) => format!("最近帧：{topic} · 活跃节点 {active_count}"),
            None => format!("等待首帧 · 已打开节点 {active_count}"),
        }
    };
    let grid = Element::new(ElementType::Grid, None)
        .width_full()
        .grid_template_columns("1fr 1fr")
        .gap(7)
        .child(stat_tile("状态", &status, &status_color))
        .child(stat_tile("Capture", &capture_id, COLOR_TEXT))
        .child(stat_tile(
            "固件帧",
            &device.firmware_frames.to_string(),
            COLOR_TEXT,
        ))
        .child(stat_tile(
            "固件量",
            &format_bytes(device.firmware_bytes),
            COLOR_TEXT,
        ))
        .child(stat_tile(
            "插件帧",
            &device.rx_frames.to_string(),
            COLOR_ACCENT,
        ))
        .child(stat_tile(
            "插件量",
            &format_bytes(device.rx_bytes),
            COLOR_ACCENT,
        ))
        .child(stat_tile(
            "背压 / 丢帧 / 去重",
            &format!(
                "{} / {} / {}",
                device.busy, device.lost, device.firmware_duplicates
            ),
            if device.lost == 0 && device.busy == 0 {
                COLOR_OK
            } else {
                COLOR_WARN
            },
        ))
        .child(stat_tile(
            "序号缺口",
            &device.rx_gaps.to_string(),
            if device.rx_gaps == 0 {
                COLOR_OK
            } else {
                COLOR_WARN
            },
        ));
    let log_name = if guard.log_file.is_empty() {
        "—"
    } else {
        file_name(&guard.log_file)
    };
    let mut content = card()
        .child(section_title("状态", None))
        .child(grid)
        .child(text_block(&topic_summary, 10, COLOR_MUTED))
        .child(text_block(
            &format!(
                "电量 {} · {} · {} 条 / {}",
                battery,
                log_name,
                guard.log_records,
                format_bytes(guard.log_bytes)
            ),
            10,
            COLOR_MUTED,
        ))
        .child(
            Element::new(ElementType::P, Some(&guard.global_last_message))
                .size(10)
                .text_color(COLOR_MUTED)
                .width_full()
                .bg("#101010")
                .radius(7)
                .padding(7),
        );
    if let Some(error) = &device.last_error {
        content = content.child(
            Element::new(ElementType::P, Some(error))
                .size(10)
                .text_color(COLOR_ERROR)
                .width_full()
                .bg(COLOR_ERROR_BG)
                .radius(7)
                .padding(7),
        );
    }
    content
}

fn build_page(guard: &State) -> Element {
    let primary = Element::new(ElementType::Div, None)
        .flex()
        .flex_direction(FlexDirection::Column)
        .width_full()
        .min_width(0)
        .gap(12)
        .child(build_gnss_card(guard))
        .child(build_waveform_card(guard))
        .child(build_topic_card(guard));
    let sidebar = Element::new(ElementType::Div, None)
        .flex()
        .flex_direction(FlexDirection::Column)
        .width_full()
        .min_width(0)
        .gap(12)
        .child(build_control_card(guard))
        .child(build_offline_card(guard))
        .child(build_http_export_card(guard))
        .child(build_dashboard(guard))
        .child(build_rate_card(guard));
    let workspace = Element::new(ElementType::Grid, None)
        .width_full()
        .grid_template_columns("repeat(auto-fit, minmax(280px, 1fr))")
        .gap(12)
        .child(primary)
        .child(sidebar);
    Element::new(ElementType::Div, None)
        .flex()
        .flex_direction(FlexDirection::Column)
        .width_full()
        .padding(18)
        .gap(12)
        .bg(COLOR_BG)
        .text_color(COLOR_TEXT)
        .child(build_header(guard))
        .child(workspace)
}

fn ui_signature(guard: &State) -> u64 {
    let mut hasher = DefaultHasher::new();
    let now_ms = unix_ms();
    guard.target_device.hash(&mut hasher);
    guard.known_topics.hash(&mut hasher);
    guard.catalog_initialized.hash(&mut hasher);
    guard.collecting_discovery.hash(&mut hasher);
    guard.selected_topics.hash(&mut hasher);
    guard.high_hz_input.hash(&mut hasher);
    guard.low_hz_input.hash(&mut hasher);
    guard.p1_high.hash(&mut hasher);
    guard.p2_high.hash(&mut hasher);
    guard.wave_topic.hash(&mut hasher);
    guard.wave_channel.hash(&mut hasher);
    guard.wave_filtered.hash(&mut hasher);
    guard.settings_dirty.hash(&mut hasher);
    guard
        .pending_start
        .as_ref()
        .map(|pending| pending.addr.as_str())
        .hash(&mut hasher);
    guard.log_file.hash(&mut hasher);
    guard.log_bytes.hash(&mut hasher);
    guard.log_records.hash(&mut hasher);
    guard.global_last_message.hash(&mut hasher);
    guard.offline_last_export.hash(&mut hasher);
    guard.record_duration_min.hash(&mut hasher);
    guard.record_max_mib.hash(&mut hasher);
    guard
        .http_export
        .as_ref()
        .map(|export| {
            (
                export.server_id,
                export.host.as_str(),
                export.port,
                export.token.as_str(),
                export.lan,
            )
        })
        .hash(&mut hasher);
    for (addr, device) in &guard.devices {
        addr.hash(&mut hasher);
        device.name.hash(&mut hasher);
        device.listening.hash(&mut hasher);
        device.permission_denied.hash(&mut hasher);
        device.running.hash(&mut hasher);
        device.probing.hash(&mut hasher);
        device.probe_replaying.hash(&mut hasher);
        device.stopping.hash(&mut hasher);
        device.capture_id.hash(&mut hasher);
        device.firmware_frames.hash(&mut hasher);
        device.firmware_bytes.hash(&mut hasher);
        device.firmware_duplicates.hash(&mut hasher);
        device.busy.hash(&mut hasher);
        device.lost.hash(&mut hasher);
        device.battery.hash(&mut hasher);
        device.charging.hash(&mut hasher);
        device.rx_frames.hash(&mut hasher);
        device.rx_bytes.hash(&mut hasher);
        device.rx_gaps.hash(&mut hasher);
        device.last_topic.hash(&mut hasher);
        device.active_topics.hash(&mut hasher);
        device.opened_topics.hash(&mut hasher);
        for (name, buffer) in &device.ppg {
            name.hash(&mut hasher);
            buffer.revision.hash(&mut hasher);
        }
        device.gnss_fix_rx_ms.hash(&mut hasher);
        device.gnss_satellites_rx_ms.hash(&mut hasher);
        device.probe_nodes.hash(&mut hasher);
        device.probe_completed.hash(&mut hasher);
        device.probe_opened.hash(&mut hasher);
        device.probe_data_nodes.hash(&mut hasher);
        device.probe_file_bytes.hash(&mut hasher);
        device.probe_file_frames.hash(&mut hasher);
        device.probe_replay_bytes.hash(&mut hasher);
        device.probe_replay_frames.hash(&mut hasher);
        device.recording.hash(&mut hasher);
        device.record_replaying.hash(&mut hasher);
        device.record_capture_id.hash(&mut hasher);
        device.record_frames.hash(&mut hasher);
        device.record_raw_bytes.hash(&mut hasher);
        device.record_stored_bytes.hash(&mut hasher);
        device.record_segments.hash(&mut hasher);
        device.record_duration_ms.hash(&mut hasher);
        device.record_max_bytes.hash(&mut hasher);
        device.record_elapsed_ms.hash(&mut hasher);
        device.record_replay_bytes.hash(&mut hasher);
        device.record_replay_total_bytes.hash(&mut hasher);
        device.record_replay_files.hash(&mut hasher);
        for (capture_id, group) in &device.offline_records {
            capture_id.hash(&mut hasher);
            group.bytes.hash(&mut hasher);
            group.records.hash(&mut hasher);
            group.segments.hash(&mut hasher);
            group.complete_segments.hash(&mut hasher);
        }
        match &device.gnss_fix {
            Some(fix) => {
                true.hash(&mut hasher);
                fix.hash_into(&mut hasher);
            }
            None => false.hash(&mut hasher),
        }
        device.gnss_satellites.hash(&mut hasher);
        let last_gnss_rx_ms = device.gnss_fix_rx_ms.max(device.gnss_satellites_rx_ms);
        if last_gnss_rx_ms > 0 {
            ((now_ms.saturating_sub(last_gnss_rx_ms)) / 1_000).hash(&mut hasher);
        }
        device.last_status.hash(&mut hasher);
        device.last_error.hash(&mut hasher);
    }
    hasher.finish()
}

fn render_current_ui(force: bool) {
    let (root, page, signature) = {
        let guard = state();
        if !force {
            if guard.input_focused || unix_ms() < guard.interaction_until_ms {
                return;
            }
            let signature = ui_signature(&guard);
            if guard.last_render_signature == Some(signature) {
                return;
            }
        }
        let Some(root) = guard.root_element_id.clone() else {
            return;
        };
        let signature = ui_signature(&guard);
        (root, build_page(&guard), signature)
    };
    ui::render(&root, page);
    state().last_render_signature = Some(signature);
}

fn set_selection_defaults() {
    let mut guard = state();
    let known = guard.known_topics.clone();
    let defaults: BTreeSet<String> = DEFAULT_SELECTED_TOPICS
        .iter()
        .filter(|name| !is_topic_blocked(name) && known.contains_key(**name))
        .map(|name| (*name).to_string())
        .collect();
    if defaults.is_empty() {
        guard.selected_topics = known
            .keys()
            .filter(|name| !is_topic_blocked(name))
            .take(8)
            .cloned()
            .collect();
    } else {
        guard.selected_topics = defaults;
    }
    guard.settings_dirty = true;
}

async fn start_http_export() {
    if state().http_export.is_some() {
        return;
    }
    let token = make_token();
    let (info, lan) = match http_server::start(ServerOptions {
        port: 0,
        bind_all_interfaces: true,
    })
    .await
    {
        Ok(info) => (info, true),
        Err(_) => match http_server::start(ServerOptions {
            port: 0,
            bind_all_interfaces: false,
        })
        .await
        {
            Ok(info) => (info, false),
            Err(error) => {
                state().global_last_message = format!("HTTP 导出启动失败：{error}");
                return;
            }
        },
    };
    {
        let mut guard = state();
        guard.global_last_message = if lan {
            "HTTP 导出已开启（本机与局域网）".to_string()
        } else {
            "HTTP 导出已开启（仅手机本机）".to_string()
        };
        guard.http_export = Some(HttpExportState {
            server_id: info.id,
            host: info.host,
            port: info.port,
            token,
            lan,
        });
    }
}

async fn stop_http_export() {
    let server = state().http_export.take();
    let Some(server) = server else {
        return;
    };
    let result = http_server::stop(server.server_id).await;
    state().global_last_message = match result {
        Ok(()) => "HTTP 导出已停止".to_string(),
        Err(error) => format!("HTTP 导出已关闭，宿主返回：{error}"),
    };
}

fn http_response(
    status: u16,
    content_type: &str,
    mut headers: Vec<Header>,
    body: Vec<u8>,
    head_only: bool,
) -> Response {
    headers.push(Header {
        name: "content-type".to_string(),
        value: content_type.to_string(),
    });
    headers.push(Header {
        name: "content-length".to_string(),
        value: body.len().to_string(),
    });
    headers.push(Header {
        name: "cache-control".to_string(),
        value: "no-store".to_string(),
    });
    headers.push(Header {
        name: "x-content-type-options".to_string(),
        value: "nosniff".to_string(),
    });
    Response {
        status,
        headers,
        body: if head_only { Vec::new() } else { body },
    }
}

fn http_error_response(status: u16, message: &str, head_only: bool) -> Response {
    http_response(
        status,
        "text/plain; charset=utf-8",
        Vec::new(),
        format!("{message}\n").into_bytes(),
        head_only,
    )
}

fn handle_http_request(server_id: u32, request: Request) -> Response {
    let method = request.method.to_ascii_uppercase();
    let head_only = method == "HEAD";
    if method != "GET" && !head_only {
        return http_response(
            405,
            "text/plain; charset=utf-8",
            vec![Header {
                name: "allow".to_string(),
                value: "GET, HEAD".to_string(),
            }],
            b"Method Not Allowed\n".to_vec(),
            false,
        );
    }
    let export = {
        let guard = state();
        guard
            .http_export
            .as_ref()
            .filter(|export| export.server_id == server_id)
            .cloned()
    };
    let Some(export) = export else {
        return http_error_response(404, "Not Found", head_only);
    };
    match parse_route(&request.path, &export.token) {
        Route::Index => {
            let directory = offline_dir();
            let files = list_export_files(directory);
            let html = build_index_html(&export.token, directory, &files).into_bytes();
            http_response(
                200,
                "text/html; charset=utf-8",
                vec![
                    Header {
                        name: "referrer-policy".to_string(),
                        value: "no-referrer".to_string(),
                    },
                    Header {
                        name: "content-security-policy".to_string(),
                        value: "default-src 'none'; style-src 'unsafe-inline'".to_string(),
                    },
                ],
                html,
                head_only,
            )
        }
        Route::Download(name) => match load_export_file(offline_dir(), &name) {
            Ok(body) => http_response(
                200,
                "application/octet-stream",
                vec![Header {
                    name: "content-disposition".to_string(),
                    value: format!("attachment; filename=\"{name}\""),
                }],
                body,
                head_only,
            ),
            Err(FileError::NotFound) | Err(FileError::InvalidName) => {
                http_error_response(404, "Not Found", head_only)
            }
            Err(FileError::TooLarge) => http_error_response(413, "File Too Large", head_only),
            Err(FileError::Io(error)) => {
                http_error_response(500, &format!("Internal Error: {error}"), head_only)
            }
        },
        Route::Denied => http_error_response(404, "Not Found", head_only),
    }
}

async fn handle_ui_action(event_type: UiEvent, event_id: &str, payload: &str) {
    {
        let mut guard = state();
        guard.interaction_until_ms = unix_ms() + INTERACTION_GRACE_MS;
    }
    match event_type {
        UiEvent::Focus if event_id == HIGH_RATE_EVENT || event_id == LOW_RATE_EVENT => {
            state().input_focused = true;
            return;
        }
        UiEvent::Blur if event_id == HIGH_RATE_EVENT || event_id == LOW_RATE_EVENT => {
            let mut guard = state();
            guard.input_focused = false;
            guard.interaction_until_ms = unix_ms() + INTERACTION_GRACE_MS;
            return;
        }
        _ => {}
    }

    if matches!(event_type, UiEvent::Input | UiEvent::Change)
        && (event_id == HIGH_RATE_EVENT || event_id == LOW_RATE_EVENT)
    {
        if let Some(value) = input_value(payload) {
            let digits: String = value
                .chars()
                .filter(|ch| ch.is_ascii_digit())
                .take(4)
                .collect();
            let mut guard = state();
            if event_id == HIGH_RATE_EVENT {
                guard.high_hz_input = digits;
            } else {
                guard.low_hz_input = digits;
            }
            guard.settings_dirty = true;
        }
        return;
    }

    if matches!(event_type, UiEvent::Change | UiEvent::Click) {
        if let Some(topic) = event_id.strip_prefix(TOPIC_PREFIX) {
            let mut guard = state();
            if is_topic_blocked(topic) {
                guard.selected_topics.remove(topic);
                guard.settings_dirty = true;
                return;
            }
            let current = guard.selected_topics.contains(topic);
            let checked = checked_value(payload, !current);
            if checked {
                guard.selected_topics.insert(topic.to_string());
            } else {
                guard.selected_topics.remove(topic);
            }
            guard.settings_dirty = true;
            return;
        }
        if event_id == P1_EVENT || event_id == P2_EVENT {
            let mut guard = state();
            if event_id == P1_EVENT {
                let current = guard.p1_high;
                guard.p1_high = checked_value(payload, !current);
            } else {
                let current = guard.p2_high;
                guard.p2_high = checked_value(payload, !current);
            }
            guard.settings_dirty = true;
            return;
        }
    }

    if event_type != UiEvent::Click {
        return;
    }

    if event_id == REFRESH_EVENT {
        refresh_all_devices().await;
    } else if event_id == HTTP_START_EVENT {
        start_http_export().await;
    } else if event_id == HTTP_STOP_EVENT {
        stop_http_export().await;
    } else if event_id == START_EVENT {
        let addr = state().target_device.clone();
        if let Some(addr) = addr {
            start_device(&addr).await;
        }
    } else if event_id == PROBE_EVENT {
        let addr = state().target_device.clone();
        if let Some(addr) = addr {
            start_probe(&addr).await;
        }
    } else if event_id == RECORD_START_EVENT {
        let addr = state().target_device.clone();
        if let Some(addr) = addr {
            start_record_device(&addr).await;
        }
    } else if event_id == RECORD_LIST_EVENT {
        let addr = state().target_device.clone();
        if let Some(addr) = addr {
            let _ = send_command(&addr, "RECORD_LIST").await;
        }
    } else if event_id == STOP_EVENT {
        let addr = state().target_device.clone();
        if let Some(addr) = addr {
            stop_device(&addr, false).await;
        }
    } else if event_id == APPLY_EVENT {
        let (addr, running) = {
            let guard = state();
            let addr = guard.target_device.clone();
            let running = addr
                .as_ref()
                .and_then(|addr| guard.devices.get(addr))
                .is_some_and(|device| device.running);
            (addr, running)
        };
        if let Some(addr) = addr {
            if running {
                stop_device(&addr, true).await;
            } else {
                start_device(&addr).await;
            }
        }
    } else if event_id == DEFAULT_SELECTION_EVENT {
        set_selection_defaults();
    } else if event_id == SELECT_ALL_EVENT {
        let mut guard = state();
        guard.selected_topics = guard
            .known_topics
            .keys()
            .filter(|name| !is_topic_blocked(name))
            .cloned()
            .collect();
        guard.settings_dirty = true;
    } else if event_id == CLEAR_SELECTION_EVENT {
        let mut guard = state();
        guard.selected_topics.clear();
        guard.settings_dirty = true;
    } else if let Some(topic) = event_id.strip_prefix(WAVE_TOPIC_PREFIX) {
        state().wave_topic = Some(topic.to_string());
    } else if let Some(channel) = event_id.strip_prefix(WAVE_CHANNEL_PREFIX) {
        if let Ok(channel) = channel.parse::<usize>() {
            if channel < 4 {
                state().wave_channel = channel;
            }
        }
    } else if event_id == WAVE_FILTERED_EVENT {
        state().wave_filtered = true;
    } else if event_id == WAVE_RAW_EVENT {
        state().wave_filtered = false;
    } else if let Some(value) = event_id.strip_prefix(RECORD_MINUTES_PREFIX) {
        if let Ok(minutes) = value.parse::<u32>() {
            state().record_duration_min = minutes.min(1440);
        }
    } else if let Some(value) = event_id.strip_prefix(RECORD_CAPACITY_PREFIX) {
        if let Ok(mib) = value.parse::<u32>() {
            state().record_max_mib = mib.clamp(1, 16);
        }
    } else if let Some(rest) = event_id.strip_prefix(RECORD_EXPORT_PREFIX) {
        if let Some((addr, value)) = rest.rsplit_once(':') {
            if let Ok(capture_id) = value.parse::<u32>() {
                let command = format!("RECORD_REPLAY capture_id={capture_id}");
                let _ = send_command(addr, &command).await;
            }
        }
    } else if let Some(rest) = event_id.strip_prefix(RECORD_DELETE_PREFIX) {
        if let Some((addr, value)) = rest.rsplit_once(':') {
            if let Ok(capture_id) = value.parse::<u32>() {
                let command = format!("RECORD_DELETE capture_id={capture_id}");
                let _ = send_command(addr, &command).await;
            }
        }
    } else if let Some(addr) = event_id.strip_prefix(DEVICE_PREFIX) {
        let mut guard = state();
        if guard.devices.contains_key(addr) {
            guard.target_device = Some(addr.to_string());
        }
    }
    render_current_ui(true);
}

async fn handle_device_action(payload: &str) {
    let action = json_extract_string(payload, "action");
    let Some(addr) = json_extract_string(payload, "addr") else {
        return;
    };
    match action.as_deref() {
        Some("connected") => {
            let name = json_extract_string(payload, "name").unwrap_or_else(|| addr.clone());
            {
                let mut guard = state();
                let device = guard
                    .devices
                    .entry(addr.clone())
                    .or_insert_with(|| DeviceStatus::new(name.clone()));
                device.name = name;
                if guard.target_device.is_none() {
                    guard.target_device = Some(addr.clone());
                }
            }
            probe_device(&addr).await;
        }
        Some("disconnected") => {
            let mut guard = state();
            guard.devices.remove(&addr);
            guard.offline_transfers.remove(&addr);
            guard.offline_exports.remove(&addr);
            if guard.target_device.as_deref() == Some(addr.as_str()) {
                guard.target_device = guard.devices.keys().next().cloned();
            }
            if guard
                .pending_start
                .as_ref()
                .is_some_and(|pending| pending.addr == addr)
            {
                guard.pending_start = None;
            }
        }
        _ => {}
    }
    render_current_ui(true);
}

impl lifecycle::Guest for Plugin {
    async fn on_load() {
        let _ = offline_dir();
        migrate_legacy_offline_records();
        let log_file = unique_log_file();
        {
            let mut guard = state();
            guard.log_file = log_file.clone();
            guard.log_bytes = 0;
            guard.log_records = 0;
        }
        let _ = fs::write("./latest_capture.txt", format!("{log_file}\n"));
        ensure_tick_timer();
        write_status(&format!("PLUGIN_LOADED capture_file={log_file}"));
        refresh_all_devices().await;
        render_current_ui(true);
    }
}

impl event::Guest for Plugin {
    async fn on_event(event_type: event::EventType, payload: String) -> String {
        match event_type {
            event::EventType::Timer => {
                let inner = json_extract_string(&payload, "payload").unwrap_or(payload);
                if inner == TICK_PAYLOAD {
                    refresh_pending_devices().await;
                    process_pending_start().await;
                    expire_stale_stops();
                    render_current_ui(false);
                }
            }
            event::EventType::DeviceAction => {
                handle_device_action(&payload).await;
            }
            _ => {}
        }
        String::new()
    }

    async fn on_ui_event(event_id: String, event: UiEvent, payload: String) -> String {
        handle_ui_action(event, &event_id, &payload).await;
        String::new()
    }

    async fn on_ui_render(element_id: String) {
        {
            let mut guard = state();
            guard.root_element_id = Some(element_id);
            guard.input_focused = false;
        }
        ensure_tick_timer();
        render_current_ui(true);
    }

    async fn on_card_render(_card_id: String) {}
}

impl plugin_connect::Guest for Plugin {
    async fn on_message(device_addr: String, module: String, payload: Payload) {
        if module != MODULE_ID {
            return;
        }
        match payload {
            Payload::Text(text) => {
                write_capture_record(&device_addr, 1, text.as_bytes());
                write_status(&text);
                handle_text_message(&device_addr, &text);
            }
            Payload::Binary(bytes) => {
                if bytes.starts_with(b"MRT1") {
                    handle_offline_transfer(&device_addr, &bytes);
                } else {
                    handle_binary_frame(&device_addr, &bytes);
                    write_capture_record(&device_addr, 2, &bytes);
                }
            }
        }
    }
}

impl http::Guest for Plugin {
    async fn handle(server_id: u32, request: Request) -> Response {
        handle_http_request(server_id, request)
    }
}

#[cfg(test)]
mod tests {
    use super::record_duration_from_minutes;

    #[test]
    fn zero_minutes_means_unlimited_record_duration() {
        assert_eq!(record_duration_from_minutes(0), 0);
        assert_eq!(record_duration_from_minutes(5), 300_000);
        assert_eq!(record_duration_from_minutes(1440), 86_400_000);
    }
}
