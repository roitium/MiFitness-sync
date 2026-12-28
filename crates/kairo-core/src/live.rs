//! Decoders for the current value of confirmed uORB telemetry topics.
//!
//! These payload decoders are intentionally narrow: a topic is only decoded
//! when its layout has been verified against the firmware documentation and
//! real captures. Unknown or experimental topics are ignored rather than
//! guessed at.

use serde::Serialize;

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HeartRateSummary {
    pub source_ts: i64,
    pub latest_bpm: Option<u32>,
    pub max_bpm: Option<u32>,
    pub min_bpm: Option<u32>,
    pub ui_zone: u8,
    pub extreme_count: u16,
    pub anaerobic_count: u16,
    pub aerobic_count: u16,
    pub fat_burn_count: u16,
    pub warm_up_count: u16,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StressSummary {
    pub source_ts: i64,
    pub score: u32,
    pub level: u8,
    pub severe_count: u16,
    pub moderate_count: u16,
    pub mild_count: u16,
    pub relaxed_count: u16,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VitalitySnapshot {
    pub day_start_ts: Option<i64>,
    pub low_score: f32,
    pub moderate_score: f32,
    pub high_score: f32,
    pub seven_day_score: f32,
    pub today_score: f32,
    pub advice_minutes: u16,
    pub target_stage: u8,
    pub low_minutes: f32,
    pub moderate_minutes: f32,
    pub high_minutes: f32,
    pub update_flag: u8,
    pub reset_flag: u8,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SleepReportSnapshot {
    pub report_flag: u8,
    pub sleep_duration_sec: u32,
    pub sleep_start_ts: i64,
    pub sleep_end_ts: i64,
    pub in_bed_minutes: u16,
    pub sleep_latency_minutes: u16,
    pub efficiency_pct: u8,
    pub on_bed_ts: i64,
    pub off_bed_ts: i64,
    pub light_minutes: u16,
    pub rem_minutes: u16,
    pub deep_minutes: u16,
}

impl SleepReportSnapshot {
    pub fn parse(record: &[u8]) -> Option<Self> {
        if record.len() != 64 || record[0] != 1 || record[30] > 100 {
            return None;
        }
        let sleep_start_ts = i64::from(read_u32(record, 16)) * 1000;
        let sleep_end_ts = i64::from(read_u32(record, 20)) * 1000;
        let on_bed_ts = unix_u64_seconds_ms(read_u64(record, 32))?;
        let off_bed_ts = unix_u64_seconds_ms(read_u64(record, 40))?;
        if !(on_bed_ts <= sleep_start_ts && sleep_start_ts < sleep_end_ts && sleep_end_ts <= off_bed_ts)
            || !(crate::sleep::UNIX_MIN_MS as i64..=crate::sleep::UNIX_MAX_MS as i64).contains(&on_bed_ts)
            || off_bed_ts > crate::sleep::UNIX_MAX_MS as i64
        {
            return None;
        }
        Some(Self {
            report_flag: record[8],
            sleep_duration_sec: read_u32(record, 12),
            sleep_start_ts,
            sleep_end_ts,
            in_bed_minutes: read_u16(record, 26),
            sleep_latency_minutes: read_u16(record, 28),
            efficiency_pct: record[30],
            on_bed_ts,
            off_bed_ts,
            light_minutes: read_u16(record, 50),
            rem_minutes: read_u16(record, 52),
            deep_minutes: read_u16(record, 54),
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HrvNightSnapshot {
    pub status: u8,
    pub source_ts: Option<i64>,
    pub average_ms: Option<u16>,
    pub std_slot_ms: Option<u16>,
    pub median_ms: Option<u16>,
    pub p10_ms: Option<u16>,
    pub p90_ms: Option<u16>,
    pub min_ms: Option<u16>,
    pub max_ms: Option<u16>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HrvBaselineSnapshot {
    pub status: u8,
    pub lower_ms: Option<u16>,
    pub upper_ms: Option<u16>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AfSnapshot {
    pub event: u8,
    pub monitoring: Option<bool>,
    pub published_ts: Option<i64>,
    pub start_ts: Option<i64>,
    pub end_ts: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OsahsSnapshot {
    pub event: u8,
    pub init_ts: Option<i64>,
    pub complete_flag: Option<u8>,
    pub sleep_start_ts: Option<i64>,
    pub wake_ts: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActigraphySnapshot {
    pub source_ts_ns: u64,
    pub light: Option<u32>,
    pub motion: Option<u32>,
    pub valid: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WristTiltSnapshot {
    pub source_ts: i64,
    pub code: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BatteryStateSnapshot {
    pub source_ts: Option<i64>,
    pub state: i32,
    pub online: i32,
    pub level_pct: Option<u32>,
    pub current_raw: i32,
    pub voltage_uv: Option<i32>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PedometerSnapshot {
    pub source_ts_us: Option<u64>,
    pub primary_count: u32,
    pub second_count: u32,
    pub primary_delta: u16,
    pub second_delta: u16,
    pub cadence_spm: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DailyReportSnapshot {
    pub minute_ts: i64,
    pub steps: u32,
    pub active_calories_kcal: u16,
    pub current_hr_bpm: Option<u8>,
    pub resting_hr_bpm: Option<u8>,
    pub max_hr_ts: Option<i64>,
    pub min_hr_ts: Option<i64>,
    pub max_hr_bpm: Option<u8>,
    pub min_hr_bpm: Option<u8>,
    pub avg_hr_bpm: Option<u8>,
    pub avg_stress: Option<u8>,
    pub max_stress: Option<u8>,
    pub min_stress: Option<u8>,
    pub stand_bitmap: u32,
    pub total_calories_kcal: u16,
    pub current_spo2_pct: Option<u8>,
    pub avg_spo2_pct: Option<u8>,
    pub max_spo2_ts: Option<i64>,
    pub min_spo2_ts: Option<i64>,
    pub max_spo2_pct: Option<u8>,
    pub min_spo2_pct: Option<u8>,
    pub training_day_raw: u16,
    pub training_week_raw: u16,
    pub training_advance_raw: u8,
    pub low_vitality_score: u8,
    pub moderate_vitality_score: u8,
    pub high_vitality_score: u8,
    pub seven_day_vitality_score: u16,
    pub vitality_advice_flag: u8,
    pub vitality_advice_minutes: u8,
    pub low_activity_minutes: u8,
    pub moderate_activity_minutes: u8,
    pub high_activity_minutes: u8,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveMetricsSnapshot {
    pub worn: Option<bool>,
    pub worn_source_ts: Option<i64>,
    pub activity: Option<String>,
    pub cadence_spm: Option<u32>,
    pub sleep_state: Option<String>,
    pub sleep_event: Option<u8>,
    pub sleep_event_ts: Option<i64>,
    pub sleep_onset_ts: Option<i64>,
    pub sleep_record_stop_ts: Option<i64>,
    pub sleep_light_wake_detected: Option<bool>,
    pub sleep_report: Option<SleepReportSnapshot>,
    pub hr_bpm: Option<u32>,
    pub hr_zone: Option<u32>,
    pub hr_zone_upper_bpm: Option<u32>,
    pub hr_zone_lower_bpm: Option<u32>,
    pub hr_source_ts: Option<i64>,
    pub hr_summary: Option<HeartRateSummary>,
    pub stress_score: Option<u32>,
    pub stress_status: Option<String>,
    pub stress_source_ts: Option<i64>,
    pub stress_summary: Option<StressSummary>,
    pub vitality_score: Option<u32>,
    pub vitality: Option<VitalitySnapshot>,
    pub spo2_pct: Option<u32>,
    pub spo2_source_ts: Option<i64>,
    pub hrv_ms: Option<u32>,
    pub hrv_status: Option<String>,
    pub hrv_source_ts: Option<i64>,
    pub hrv_cycle_status: Option<u8>,
    pub hrv_night: Option<HrvNightSnapshot>,
    pub hrv_baseline: Option<HrvBaselineSnapshot>,
    pub af: Option<AfSnapshot>,
    pub osahs: Option<OsahsSnapshot>,
    pub actigraphy: Option<ActigraphySnapshot>,
    pub wrist_tilt: Option<WristTiltSnapshot>,
    pub daily_report: Option<DailyReportSnapshot>,
    pub battery_state: Option<BatteryStateSnapshot>,
    pub pedometer: Option<PedometerSnapshot>,
    pub vigor_source_ts: Option<i64>,
    pub temp_board_c: Option<f64>,
    pub temp_bat_c: Option<f64>,
    pub steps: Option<u32>,
    pub distance_m: Option<f64>,
    pub calories_kcal: Option<f64>,
    pub exercise_min: Option<u32>,
    pub stand_count: Option<u16>,
}

/// `algo_pedometer0` only emits records while steps occur. A longer silence
/// means the wearer stopped walking and the last cadence must not stick.
pub const PEDOMETER_STALE_AFTER_MS: u64 = 5_000;

/// Returns whether a pedometer payload contains at least one valid record.
pub fn has_valid_pedometer_record(payload: &[u8]) -> bool {
    !payload.is_empty()
        && payload.len() % 32 == 0
        && payload
            .chunks_exact(32)
            .any(|record| read_u32(record, 20) <= 300)
}

/// Falls back to idle when the pedometer frame stream has stopped.
pub fn mark_activity_idle(state: &mut LiveMetricsSnapshot) -> bool {
    let before = state.clone();
    state.cadence_spm = Some(0);
    state.activity = Some(activity_from_cadence(0).to_owned());
    *state != before
}

/// Activity buckets derived from the current pedometer cadence:
/// 0 spm = idle, 1..=100 spm = walking, >100 spm = active.
fn activity_from_cadence(cadence_spm: u32) -> &'static str {
    if cadence_spm == 0 {
        "idle"
    } else if cadence_spm <= 100 {
        "walking"
    } else {
        "active"
    }
}

/// Applies a complete MPP1 payload for `topic`, returning whether any decoded
/// value changed. Unknown topics and malformed lengths are ignored.
pub fn apply_live_payload(state: &mut LiveMetricsSnapshot, topic: &str, payload: &[u8]) -> bool {
    let before = state.clone();
    if topic.starts_with("algo_heartrate") {
        apply_algo_heartrate(state, payload);
    } else {
        match topic {
            "topic_data_hr0" => apply_topic_data_hr_summary(state, payload),
            "topic_data_spo20" => apply_topic_data_spo2(state, payload),
            "algo_stress1" => apply_algo_stress1(state, payload),
            "topic_data_stress0" => apply_topic_data_stress(state, payload),
            "algo_vitality0" => apply_algo_vitality(state, payload),
            "algo_sleep0" => apply_algo_sleep(state, payload),
            "algo_hrv1" => apply_algo_hrv(state, payload),
            "algo_af0" => apply_algo_af(state, payload),
            "algo_osahs0" => apply_algo_osahs(state, payload),
            "algo_actigraphy0" => apply_algo_actigraphy(state, payload),
            "algo_wrist_tilt0" => apply_algo_wrist_tilt(state, payload),
            "daily_report0" => apply_daily_report(state, payload),
            "topic_data_vigor0" => apply_topic_data_vigor(state, payload),
            "battery_state0" => apply_battery_state(state, payload),
            "board_temp0" => {
                if payload.len() % 32 == 0 {
                    for record in payload.chunks_exact(32) {
                        let value = read_f32(record, 16);
                        if value.is_finite() && (-50.0..=150.0).contains(&value) {
                            state.temp_board_c = Some(f64::from(value));
                        }
                    }
                }
            }
            "algo_off_body0" => {
                apply_algo_off_body(state, payload);
            }
            "algo_pedometer0" => apply_algo_pedometer(state, payload),
            _ => return false,
        }
    }
    *state != before
}

fn apply_algo_heartrate(state: &mut LiveMetricsSnapshot, payload: &[u8]) {
    if payload.len() % 24 != 0 {
        return;
    }
    for record in payload.chunks_exact(24) {
        let bpm = read_u32(record, 8);
        if !(1..=250).contains(&bpm) {
            continue;
        }
        let Some(ts_ms) = unix_u64_microseconds_ms(read_u64(record, 0)) else {
            continue;
        };
        if !timestamp_allows(state.hr_source_ts, Some(ts_ms)) {
            continue;
        }
        state.hr_bpm = Some(bpm);
        state.hr_zone = Some(read_u32(record, 12));
        state.hr_zone_upper_bpm = Some(read_u32(record, 16));
        state.hr_zone_lower_bpm = Some(read_u32(record, 20));
        state.hr_source_ts = Some(ts_ms);
    }
}

fn apply_topic_data_hr_summary(state: &mut LiveMetricsSnapshot, payload: &[u8]) {
    if payload.len() % 28 != 0 {
        return;
    }
    for record in payload.chunks_exact(28) {
        let timestamp = read_u32(record, 0)
            .max(read_u32(record, 4))
            .max(read_u32(record, 8));
        let Some(source_ts) = unix_u32_seconds_ms(timestamp) else {
            continue;
        };
        if state
            .hr_summary
            .as_ref()
            .is_some_and(|summary| source_ts < summary.source_ts)
        {
            continue;
        }
        state.hr_summary = Some(HeartRateSummary {
            source_ts,
            latest_bpm: bpm_u8(record[12]).map(u32::from),
            max_bpm: bpm_u8(record[13]).map(u32::from),
            min_bpm: bpm_u8(record[14]).map(u32::from),
            ui_zone: record[15],
            extreme_count: read_u16(record, 16),
            anaerobic_count: read_u16(record, 18),
            aerobic_count: read_u16(record, 20),
            fat_burn_count: read_u16(record, 22),
            warm_up_count: read_u16(record, 24),
        });
    }
}

fn apply_topic_data_spo2(state: &mut LiveMetricsSnapshot, payload: &[u8]) {
    if payload.len() % 8 != 0 {
        return;
    }
    for record in payload.chunks_exact(8) {
        let pct = u32::from(record[4]);
        if !(1..=100).contains(&pct) {
            continue;
        }
        let Some(ts_ms) = unix_u32_seconds_ms(read_u32(record, 0)) else {
            continue;
        };
        if !timestamp_allows(state.spo2_source_ts, Some(ts_ms)) {
            continue;
        }
        state.spo2_pct = Some(pct);
        state.spo2_source_ts = Some(ts_ms);
    }
}

fn apply_algo_stress1(state: &mut LiveMetricsSnapshot, payload: &[u8]) {
    if payload.len() % 16 != 0 {
        return;
    }
    for record in payload.chunks_exact(16) {
        let score = u32::from(record[8]);
        if record[9] != 0 || !(1..=100).contains(&score) {
            continue;
        }
        let Some(ts_ms) = unix_u64_microseconds_ms(read_u64(record, 0)) else {
            continue;
        };
        if !timestamp_allows(state.stress_source_ts, Some(ts_ms)) {
            continue;
        }
        state.stress_status = Some("valid".to_owned());
        state.stress_score = Some(score);
        state.stress_source_ts = Some(ts_ms);
    }
}

fn apply_topic_data_stress(state: &mut LiveMetricsSnapshot, payload: &[u8]) {
    if payload.len() % 16 != 0 {
        return;
    }
    for record in payload.chunks_exact(16) {
        let timestamp = read_u32(record, 0);
        let score = u32::from(record[4]);
        let level = record[5];
        if timestamp == 0 && score == 0 && level == 3 {
            state.stress_status = Some("no_data".to_owned());
            state.stress_score = None;
            state.stress_source_ts = None;
            state.stress_summary = None;
            continue;
        }
        if timestamp == 0 || !(1..=100).contains(&score) || !stress_level_matches(level, score) {
            continue;
        }
        let ts_ms = i64::from(timestamp) * 1000;
        if timestamp_allows(state.stress_source_ts, Some(ts_ms)) {
            state.stress_status = Some("valid".to_owned());
            state.stress_score = Some(score);
            state.stress_source_ts = Some(ts_ms);
        }
        if state
            .stress_summary
            .as_ref()
            .is_none_or(|summary| ts_ms >= summary.source_ts)
        {
            state.stress_summary = Some(StressSummary {
                source_ts: ts_ms,
                score,
                level,
                severe_count: read_u16(record, 6),
                moderate_count: read_u16(record, 8),
                mild_count: read_u16(record, 10),
                relaxed_count: read_u16(record, 12),
            });
        }
    }
}

fn apply_algo_vitality(state: &mut LiveMetricsSnapshot, payload: &[u8]) {
    if payload.len() % 56 != 0 {
        return;
    }
    for record in payload.chunks_exact(56) {
        let low_score = read_f32(record, 8);
        let moderate_score = read_f32(record, 12);
        let high_score = read_f32(record, 16);
        let seven_day_score = read_f32(record, 20);
        let today_score = read_f32(record, 24);
        let low_minutes = read_f32(record, 32);
        let moderate_minutes = read_f32(record, 36);
        let high_minutes = read_f32(record, 40);
        let advice_minutes = read_u16(record, 28);
        let target_stage = record[30];
        let scores_valid = [low_score, moderate_score, high_score, seven_day_score, today_score]
            .into_iter()
            .all(|value| finite_in_range(value, 0.0, 1000.0));
        let minutes_valid = [low_minutes, moderate_minutes, high_minutes]
            .into_iter()
            .all(|value| finite_in_range(value, 0.0, 1440.0));
        if !scores_valid
            || !minutes_valid
            || advice_minutes > 1440
            || target_stage > 3
        {
            continue;
        }
        state.vitality_score = Some(seven_day_score.round() as u32);
        state.vitality = Some(VitalitySnapshot {
            day_start_ts: unix_u64_seconds_ms(read_u64(record, 0)),
            low_score,
            moderate_score,
            high_score,
            seven_day_score,
            today_score,
            advice_minutes,
            target_stage,
            low_minutes,
            moderate_minutes,
            high_minutes,
            update_flag: record[44],
            reset_flag: record[53],
        });
    }
}

fn apply_algo_sleep(state: &mut LiveMetricsSnapshot, payload: &[u8]) {
    if payload.len() % 64 != 0 {
        return;
    }
    let mut timed_records = Vec::new();
    for (index, record) in payload.chunks_exact(64).enumerate() {
        let code = record[0];
        if code == 1 {
            if let Some(report) = SleepReportSnapshot::parse(record) {
                if state.sleep_report.as_ref().is_none_or(|previous| report.sleep_end_ts >= previous.sleep_end_ts) {
                    state.sleep_report = Some(report);
                }
            }
            continue;
        }
        if code == 6 {
            state.sleep_light_wake_detected = Some(true);
            continue;
        }
        if !matches!(code, 0 | 2 | 3 | 4 | 5) {
            continue;
        }
        let timestamp = read_u32(record, 8);
        if timestamp == 0 {
            continue;
        }
        timed_records.push((timestamp, index, code));
    }
    timed_records.sort_unstable_by_key(|(timestamp, index, _)| (*timestamp, *index));
    for (timestamp, _, code) in timed_records {
        let ts_ms = i64::from(timestamp) * 1000;
        match code {
            0 => {
                if state.sleep_onset_ts.is_none_or(|previous| ts_ms >= previous) {
                    state.sleep_onset_ts = Some(ts_ms);
                }
                if state.sleep_event_ts.is_none_or(|previous| ts_ms >= previous) {
                    state.sleep_event = Some(0);
                    state.sleep_event_ts = Some(ts_ms);
                    state.sleep_state = Some("asleep".to_owned());
                }
            }
            2 => {
                if state
                    .sleep_record_stop_ts
                    .is_none_or(|previous| ts_ms >= previous)
                {
                    state.sleep_record_stop_ts = Some(ts_ms);
                }
                if state.sleep_event_ts.is_none_or(|previous| ts_ms >= previous) {
                    state.sleep_event = Some(2);
                    state.sleep_event_ts = Some(ts_ms);
                }
            }
            3 | 5 => {
                if state.sleep_event_ts.is_none_or(|previous| ts_ms >= previous) {
                    state.sleep_event = Some(code);
                    state.sleep_event_ts = Some(ts_ms);
                    state.sleep_state = Some("asleep".to_owned());
                }
            }
            4 => {
                if state.sleep_event_ts.is_none_or(|previous| ts_ms >= previous) {
                    state.sleep_event = Some(4);
                    state.sleep_event_ts = Some(ts_ms);
                    state.sleep_state = Some("awake".to_owned());
                }
            }
            _ => {}
        }
    }
}

fn apply_algo_hrv(state: &mut LiveMetricsSnapshot, payload: &[u8]) {
    if payload.len() % 56 != 0 {
        return;
    }
    for record in payload.chunks_exact(56) {
        let cycle_status = record[0];
        let cycle_ts = unix_u64_seconds_ms(read_u64(record, 8));
        match cycle_status {
            10 => {
                let rmssd = read_u16(record, 2);
                if let Some(ts_ms) = cycle_ts {
                    if (3..=300).contains(&rmssd)
                        && timestamp_allows(state.hrv_source_ts, Some(ts_ms))
                    {
                        state.hrv_cycle_status = Some(10);
                        state.hrv_status = Some("valid".to_owned());
                        state.hrv_ms = Some(u32::from(rmssd));
                        state.hrv_source_ts = Some(ts_ms);
                    }
                }
            }
            100 => {
                if let Some(ts_ms) = cycle_ts {
                    if timestamp_allows(state.hrv_source_ts, Some(ts_ms)) {
                        state.hrv_cycle_status = Some(100);
                        state.hrv_status = Some("no_data".to_owned());
                        state.hrv_ms = None;
                        state.hrv_source_ts = Some(ts_ms);
                    }
                }
            }
            _ => {}
        }

        let night_status = record[16];
        let night_ts = unix_u64_seconds_ms(read_u64(record, 32));
        let previous_night_ts = state.hrv_night.as_ref().and_then(|night| night.source_ts);
        match night_status {
            30 => {
                if let Some(ts_ms) = night_ts {
                    if timestamp_allows(previous_night_ts, Some(ts_ms)) {
                        let std_slot_ms = read_u16(record, 20);
                        state.hrv_night = Some(HrvNightSnapshot {
                            status: 30,
                            source_ts: Some(ts_ms),
                            average_ms: hrv_rmssd(read_u16(record, 18)),
                            std_slot_ms: (1..=300)
                                .contains(&std_slot_ms)
                                .then_some(std_slot_ms),
                            median_ms: hrv_rmssd(read_u16(record, 22)),
                            p10_ms: hrv_rmssd(read_u16(record, 24)),
                            p90_ms: hrv_rmssd(read_u16(record, 26)),
                            min_ms: hrv_rmssd(read_u16(record, 40)),
                            max_ms: hrv_rmssd(read_u16(record, 42)),
                        });
                    }
                }
            }
            31 => {
                state.hrv_night = Some(HrvNightSnapshot {
                    status: 31,
                    source_ts: night_ts,
                    ..HrvNightSnapshot::default()
                });
            }
            _ => {}
        }

        match record[48] {
            50 => {
                let upper = read_u16(record, 50);
                let lower = read_u16(record, 52);
                if (1..=1000).contains(&upper) && (1..=1000).contains(&lower) {
                    state.hrv_baseline = Some(HrvBaselineSnapshot {
                        status: 50,
                        lower_ms: Some(lower),
                        upper_ms: Some(upper),
                    });
                }
            }
            status @ (51 | 52) => {
                state.hrv_baseline = Some(HrvBaselineSnapshot {
                    status,
                    lower_ms: None,
                    upper_ms: None,
                });
            }
            _ => {}
        }
    }
}

fn apply_algo_af(state: &mut LiveMetricsSnapshot, payload: &[u8]) {
    if payload.len() % 32 != 0 {
        return;
    }
    for record in payload.chunks_exact(32) {
        let event = record[24];
        match event {
            0 => {
                let published_ts = unix_u64_microseconds_ms(read_u64(record, 0));
                let start_ts = unix_u64_microseconds_ms(read_u64(record, 8));
                let end_ts = unix_u64_microseconds_ms(read_u64(record, 16));
                let (Some(published_ts), Some(start_ts), Some(end_ts)) =
                    (published_ts, start_ts, end_ts)
                else {
                    continue;
                };
                if end_ts < start_ts {
                    continue;
                }
                let monitoring = state.af.as_ref().and_then(|af| af.monitoring);
                if state
                    .af
                    .as_ref()
                    .and_then(|af| af.published_ts)
                    .is_none_or(|previous| published_ts >= previous)
                {
                    state.af = Some(AfSnapshot {
                        event: 0,
                        monitoring,
                        published_ts: Some(published_ts),
                        start_ts: Some(start_ts),
                        end_ts: Some(end_ts),
                    });
                }
            }
            1 | 2 => {
                let previous = state.af.clone().unwrap_or_default();
                state.af = Some(AfSnapshot {
                    event,
                    monitoring: Some(event == 1),
                    ..previous
                });
            }
            _ => {}
        }
    }
}

fn apply_algo_osahs(state: &mut LiveMetricsSnapshot, payload: &[u8]) {
    if payload.len() % 24 != 0 {
        return;
    }
    for record in payload.chunks_exact(24) {
        match record[0] {
            0 => {
                let first = unix_u32_seconds_ms(read_u32(record, 4));
                let second = unix_u32_seconds_ms(read_u32(record, 12));
                if let (Some(first), Some(second)) = (first, second) {
                    if first != second {
                        continue;
                    }
                    state.osahs = Some(OsahsSnapshot {
                        event: 0,
                        init_ts: Some(first),
                        complete_flag: None,
                        sleep_start_ts: None,
                        wake_ts: None,
                    });
                }
            }
            2 => {
                let flag = record[4];
                let sleep_start_ts = unix_u32_seconds_ms(read_u32(record, 12));
                let wake_ts = unix_u32_seconds_ms(read_u32(record, 16));
                let (Some(sleep_start_ts), Some(wake_ts)) = (sleep_start_ts, wake_ts) else {
                    continue;
                };
                if flag > 1
                    || wake_ts < sleep_start_ts
                    || state
                        .osahs
                        .as_ref()
                        .and_then(|osahs| osahs.wake_ts)
                        .is_some_and(|previous| wake_ts < previous)
                {
                    continue;
                }
                state.osahs = Some(OsahsSnapshot {
                    event: 2,
                    init_ts: None,
                    complete_flag: Some(flag),
                    sleep_start_ts: Some(sleep_start_ts),
                    wake_ts: Some(wake_ts),
                });
            }
            4 if record[4] == 1 => {
                let previous = state.osahs.clone().unwrap_or_default();
                state.osahs = Some(OsahsSnapshot {
                    event: 4,
                    init_ts: None,
                    complete_flag: Some(1),
                    sleep_start_ts: previous.sleep_start_ts,
                    wake_ts: previous.wake_ts,
                });
            }
            _ => {}
        }
    }
}

fn apply_algo_actigraphy(state: &mut LiveMetricsSnapshot, payload: &[u8]) {
    if payload.len() % 16 != 0 {
        return;
    }
    for record in payload.chunks_exact(16) {
        let source_ts_ns = read_u64(record, 0);
        if source_ts_ns == 0
            || state
                .actigraphy
                .as_ref()
                .is_some_and(|previous| source_ts_ns < previous.source_ts_ns)
        {
            continue;
        }
        let light_raw = read_u16(record, 8);
        let motion_raw = read_u16(record, 10);
        let light = (light_raw != 0xffff).then_some(u32::from(light_raw));
        let motion = (motion_raw != 0xffff).then_some(u32::from(motion_raw));
        let valid = record[12] == 1 && (light.is_some() || motion.is_some());
        state.actigraphy = Some(ActigraphySnapshot {
            source_ts_ns,
            light,
            motion,
            valid,
        });
    }
}

fn apply_algo_wrist_tilt(state: &mut LiveMetricsSnapshot, payload: &[u8]) {
    if payload.len() % 16 != 0 {
        return;
    }
    for record in payload.chunks_exact(16) {
        let code = read_u32(record, 8);
        if !(0..=2).contains(&code) {
            continue;
        }
        let Some(source_ts) = unix_u64_microseconds_ms(read_u64(record, 0)) else {
            continue;
        };
        if state
            .wrist_tilt
            .as_ref()
            .is_some_and(|previous| source_ts < previous.source_ts)
        {
            continue;
        }
        state.wrist_tilt = Some(WristTiltSnapshot { source_ts, code });
    }
}

fn apply_daily_report(state: &mut LiveMetricsSnapshot, payload: &[u8]) {
    if payload.len() % 64 != 0 {
        return;
    }
    for record in payload.chunks_exact(64) {
        let Some(minute_ts) = unix_u32_seconds_ms(read_u32(record, 0)) else {
            continue;
        };
        if state
            .daily_report
            .as_ref()
            .is_some_and(|previous| minute_ts < previous.minute_ts)
        {
            continue;
        }
        let stand_bitmap = u32::from(record[26])
            | (u32::from(record[27]) << 8)
            | (u32::from(record[28]) << 16);
        state.daily_report = Some(DailyReportSnapshot {
            minute_ts,
            steps: read_u32(record, 4),
            active_calories_kcal: read_u16(record, 8),
            current_hr_bpm: bpm_u8(record[10]),
            resting_hr_bpm: bpm_u8(record[11]),
            max_hr_ts: unix_u32_seconds_ms(read_u32(record, 12)),
            min_hr_ts: unix_u32_seconds_ms(read_u32(record, 16)),
            max_hr_bpm: bpm_u8(record[20]),
            min_hr_bpm: bpm_u8(record[21]),
            avg_hr_bpm: bpm_u8(record[22]),
            avg_stress: stress_u8(record[23]),
            max_stress: stress_u8(record[24]),
            min_stress: stress_u8(record[25]),
            stand_bitmap,
            total_calories_kcal: read_u16(record, 30),
            current_spo2_pct: percent_u8(record[34]),
            avg_spo2_pct: percent_u8(record[35]),
            max_spo2_ts: unix_u32_seconds_ms(read_u32(record, 36)),
            min_spo2_ts: unix_u32_seconds_ms(read_u32(record, 40)),
            max_spo2_pct: percent_u8(record[44]),
            min_spo2_pct: percent_u8(record[45]),
            training_day_raw: read_u16(record, 46),
            training_week_raw: read_u16(record, 48),
            training_advance_raw: record[50],
            low_vitality_score: record[51],
            moderate_vitality_score: record[52],
            high_vitality_score: record[53],
            seven_day_vitality_score: read_u16(record, 54),
            vitality_advice_flag: record[56],
            vitality_advice_minutes: record[57],
            low_activity_minutes: record[58],
            moderate_activity_minutes: record[59],
            high_activity_minutes: record[60],
        });
    }
}

fn apply_topic_data_vigor(state: &mut LiveMetricsSnapshot, payload: &[u8]) {
    if payload.len() % 24 != 0 {
        return;
    }
    for record in payload.chunks_exact(24) {
        let source_ts = unix_u64_microseconds_ms(read_u64(record, 0));
        if !timestamp_allows(state.vigor_source_ts, source_ts) {
            continue;
        }
        let steps = read_u32(record, 8);
        let distance = read_f32(record, 12);
        let calories = read_f32(record, 16);
        let exercise = u32::from(read_u16(record, 20));
        let stand = read_u16(record, 22);
        if steps > 1_000_000
            || exercise > 1_440
            || !finite_in_range(distance, 0.0, f32::MAX)
            || !finite_in_range(calories, 0.0, f32::MAX)
        {
            continue;
        }
        state.steps = Some(steps);
        state.distance_m = Some((f64::from(distance) * 10.0).round() / 10.0);
        state.calories_kcal = Some((f64::from(calories) * 10.0).round() / 10.0);
        state.exercise_min = Some(exercise);
        state.stand_count = Some(stand);
        state.vigor_source_ts = source_ts;
    }
}

fn apply_battery_state(state: &mut LiveMetricsSnapshot, payload: &[u8]) {
    if payload.len() % 32 != 0 {
        return;
    }
    for record in payload.chunks_exact(32) {
        let source_ts = unix_u64_microseconds_ms(read_u64(record, 0));
        let previous_ts = state
            .battery_state
            .as_ref()
            .and_then(|battery| battery.source_ts);
        if !timestamp_allows(previous_ts, source_ts) {
            continue;
        }
        let temperature_raw = read_i32(record, 20);
        if (-500..=1000).contains(&temperature_raw) {
            state.temp_bat_c = Some(f64::from(temperature_raw) / 10.0);
        }
        let level = read_i32(record, 16);
        let voltage = read_i32(record, 28);
        state.battery_state = Some(BatteryStateSnapshot {
            source_ts,
            state: read_i32(record, 8),
            online: read_i32(record, 12),
            level_pct: (0..=100).contains(&level).then_some(level as u32),
            current_raw: read_i32(record, 24),
            voltage_uv: (voltage > 0).then_some(voltage),
        });
    }
}

fn apply_algo_off_body(state: &mut LiveMetricsSnapshot, payload: &[u8]) {
    if payload.len() % 16 != 0 {
        return;
    }
    for record in payload.chunks_exact(16) {
        let timestamp = read_u64(record, 0);
        let source_ts = if timestamp > 0 {
            i64::try_from(timestamp).ok()
        } else {
            None
        };
        if !timestamp_allows(state.worn_source_ts, source_ts) {
            continue;
        }
        state.worn = Some((record[8] & 1) == 1);
        state.worn_source_ts = source_ts;
    }
}

fn apply_algo_pedometer(state: &mut LiveMetricsSnapshot, payload: &[u8]) {
    if payload.len() % 32 != 0 {
        return;
    }
    for record in payload.chunks_exact(32) {
        let timestamp = read_u64(record, 0);
        let source_ts_us = (timestamp > 0).then_some(timestamp);
        let previous_ts = state
            .pedometer
            .as_ref()
            .and_then(|pedometer| pedometer.source_ts_us);
        if !timestamp_allows(previous_ts, source_ts_us) {
            continue;
        }
        let cadence = read_u32(record, 20);
        state.pedometer = Some(PedometerSnapshot {
            source_ts_us,
            primary_count: read_u32(record, 8),
            second_count: read_u32(record, 12),
            primary_delta: read_u16(record, 16),
            second_delta: read_u16(record, 18),
            cadence_spm: cadence,
        });
        if cadence <= 300 {
            state.cadence_spm = Some(cadence);
            state.activity = Some(activity_from_cadence(cadence).to_owned());
        }
    }
}

fn stress_level_matches(level: u8, score: u32) -> bool {
    match level {
        0 => (81..=100).contains(&score),
        1 => (51..=80).contains(&score),
        2 => (26..=50).contains(&score),
        3 => (1..=25).contains(&score),
        _ => false,
    }
}

fn bpm_u8(value: u8) -> Option<u8> {
    (1..=250).contains(&value).then_some(value)
}

fn percent_u8(value: u8) -> Option<u8> {
    (1..=100).contains(&value).then_some(value)
}

fn stress_u8(value: u8) -> Option<u8> {
    (1..=100).contains(&value).then_some(value)
}

fn hrv_rmssd(value: u16) -> Option<u16> {
    (3..=300).contains(&value).then_some(value)
}

fn finite_in_range(value: f32, min: f32, max: f32) -> bool {
    value.is_finite() && value >= min && value <= max
}

fn timestamp_allows<T: Ord + Copy>(previous: Option<T>, incoming: Option<T>) -> bool {
    match (previous, incoming) {
        (Some(previous), Some(incoming)) => incoming >= previous,
        (Some(_), None) => false,
        (None, _) => true,
    }
}

fn unix_u32_seconds_ms(timestamp: u32) -> Option<i64> {
    (timestamp != 0).then(|| i64::from(timestamp) * 1000)
}

fn unix_u64_seconds_ms(timestamp: u64) -> Option<i64> {
    if timestamp == 0 {
        return None;
    }
    timestamp.checked_mul(1000).and_then(|ms| i64::try_from(ms).ok())
}

fn unix_u64_microseconds_ms(timestamp: u64) -> Option<i64> {
    (timestamp != 0)
        .then(|| i64::try_from(timestamp / 1000).ok())
        .flatten()
}

fn read_u16(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}

fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

fn read_u64(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
        bytes[offset + 4],
        bytes[offset + 5],
        bytes[offset + 6],
        bytes[offset + 7],
    ])
}

fn read_i32(bytes: &[u8], offset: usize) -> i32 {
    i32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

fn read_f32(bytes: &[u8], offset: usize) -> f32 {
    f32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put_u16(bytes: &mut [u8], offset: usize, value: u16) {
        bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
    }

    fn put_u32(bytes: &mut [u8], offset: usize, value: u32) {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn put_u64(bytes: &mut [u8], offset: usize, value: u64) {
        bytes[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
    }

    fn put_i32(bytes: &mut [u8], offset: usize, value: i32) {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn put_f32(bytes: &mut [u8], offset: usize, value: f32) {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    #[test]
    fn decodes_confirmed_heart_rate_records_and_uses_latest() {
        let mut state = LiveMetricsSnapshot::default();
        let mut payload = vec![0u8; 48];
        put_u64(&mut payload, 0, 1_000_000);
        put_u32(&mut payload, 8, 72);
        put_u32(&mut payload, 12, 2);
        put_u64(&mut payload, 24, 2_000_000);
        put_u32(&mut payload, 24 + 8, 88);
        put_u32(&mut payload, 24 + 12, 3);
        assert!(apply_live_payload(
            &mut state,
            "algo_heartrate3",
            &payload
        ));
        assert_eq!(state.hr_bpm, Some(88));
        assert_eq!(state.hr_zone, Some(3));
        assert_eq!(state.hr_source_ts, Some(2_000));
        // Duplicate broadcast from another numbered topic is a no-op.
        assert!(!apply_live_payload(
            &mut state,
            "algo_heartrate4",
            &payload
        ));

        // Same BPM with a newer measurement timestamp must refresh the snapshot.
        let mut newer = vec![0u8; 24];
        put_u64(&mut newer, 0, 3_000_000);
        put_u32(&mut newer, 8, 88);
        put_u32(&mut newer, 12, 3);
        assert!(apply_live_payload(&mut state, "algo_heartrate4", &newer));
        assert_eq!(state.hr_bpm, Some(88));
        assert_eq!(state.hr_source_ts, Some(3_000));

        // Older replayed frames are ignored.
        let mut older = vec![0u8; 24];
        put_u64(&mut older, 0, 1_500_000);
        put_u32(&mut older, 8, 70);
        put_u32(&mut older, 12, 1);
        assert!(!apply_live_payload(&mut state, "algo_heartrate5", &older));
        assert_eq!(state.hr_bpm, Some(88));
        assert_eq!(state.hr_zone, Some(3));
        assert_eq!(state.hr_source_ts, Some(3_000));

        // Zero timestamp records are ignored.
        let mut zero = vec![0u8; 24];
        put_u32(&mut zero, 8, 70);
        assert!(!apply_live_payload(&mut state, "algo_heartrate0", &zero));
        assert_eq!(state.hr_bpm, Some(88));
    }

    #[test]
    fn decodes_vigor_and_sensor_values() {
        let mut state = LiveMetricsSnapshot::default();

        let mut vigor = vec![0u8; 24];
        put_u32(&mut vigor, 8, 7_036);
        put_f32(&mut vigor, 12, 4_599.3);
        put_f32(&mut vigor, 16, 494.0);
        put_u16(&mut vigor, 20, 54);
        put_u16(&mut vigor, 22, 11);
        assert!(apply_live_payload(&mut state, "topic_data_vigor0", &vigor));
        assert_eq!(state.steps, Some(7_036));
        assert!((state.distance_m.unwrap() - 4_599.3).abs() < 0.01);
        assert_eq!(state.calories_kcal, Some(494.0));
        assert_eq!(state.exercise_min, Some(54));
        assert_eq!(state.stand_count, Some(11));

        let mut spo2 = vec![0u8; 8];
        put_u32(&mut spo2, 0, 1_700_871_860);
        put_u32(&mut spo2, 4, 94);
        assert!(apply_live_payload(&mut state, "topic_data_spo20", &spo2));
        assert_eq!(state.spo2_pct, Some(94));
        assert_eq!(state.spo2_source_ts, Some(1_700_871_860_000));

        let mut stress = vec![0u8; 16];
        put_u32(&mut stress, 0, 1_700_871_860);
        stress[4] = 36;
        stress[5] = 2;
        put_u16(&mut stress, 6, 1);
        put_u16(&mut stress, 8, 2);
        put_u16(&mut stress, 10, 47);
        put_u16(&mut stress, 12, 19);
        assert!(apply_live_payload(&mut state, "topic_data_stress0", &stress));
        assert_eq!(state.stress_status.as_deref(), Some("valid"));
        assert_eq!(state.stress_score, Some(36));
        assert_eq!(state.stress_source_ts, Some(1_700_871_860_000));
        let summary = state.stress_summary.as_ref().unwrap();
        assert_eq!(summary.level, 2);
        assert_eq!(summary.mild_count, 47);
        assert_eq!(summary.relaxed_count, 19);

        let mut vitality = vec![0u8; 56];
        put_f32(&mut vitality, 20, 36.0);
        assert!(apply_live_payload(&mut state, "algo_vitality0", &vitality));
        assert_eq!(state.vitality_score, Some(36));

        let mut battery = vec![0u8; 32];
        put_i32(&mut battery, 8, 1);
        put_i32(&mut battery, 12, 1);
        put_i32(&mut battery, 16, 53);
        put_i32(&mut battery, 20, 279);
        put_i32(&mut battery, 28, 3_924_900);
        assert!(apply_live_payload(&mut state, "battery_state0", &battery));
        assert_eq!(state.temp_bat_c, Some(27.9));
        let battery_state = state.battery_state.as_ref().unwrap();
        assert_eq!(battery_state.state, 1);
        assert_eq!(battery_state.online, 1);
        assert_eq!(battery_state.level_pct, Some(53));
        assert_eq!(battery_state.voltage_uv, Some(3_924_900));

        let mut board = vec![0u8; 32];
        put_f32(&mut board, 16, 29.5);
        assert!(apply_live_payload(&mut state, "board_temp0", &board));
        assert_eq!(state.temp_board_c, Some(29.5));

        let mut off_body = vec![0u8; 16];
        put_u32(&mut off_body, 8, 3);
        assert!(apply_live_payload(&mut state, "algo_off_body0", &off_body));
        assert_eq!(state.worn, Some(true));

        let mut pedometer = vec![0u8; 32];
        put_u32(&mut pedometer, 8, 17);
        put_u32(&mut pedometer, 12, 18);
        put_u16(&mut pedometer, 16, 1);
        put_u16(&mut pedometer, 18, 2);
        put_u32(&mut pedometer, 20, 60);
        assert!(apply_live_payload(
            &mut state,
            "algo_pedometer0",
            &pedometer
        ));
        assert_eq!(state.cadence_spm, Some(60));
        assert_eq!(state.activity.as_deref(), Some("walking"));
        let pedometer = state.pedometer.as_ref().unwrap();
        assert_eq!(pedometer.primary_count, 17);
        assert_eq!(pedometer.second_count, 18);
        assert_eq!(pedometer.primary_delta, 1);
        assert_eq!(pedometer.second_delta, 2);
        assert_eq!(pedometer.cadence_spm, 60);
    }

    #[test]
    fn derives_activity_from_cadence_and_handles_sleep_onset() {
        let mut state = LiveMetricsSnapshot::default();
        let mut pedometer = vec![0u8; 32];
        put_u32(&mut pedometer, 20, 0);
        assert!(apply_live_payload(
            &mut state,
            "algo_pedometer0",
            &pedometer
        ));
        assert_eq!(state.activity.as_deref(), Some("idle"));
        put_u32(&mut pedometer, 20, 145);
        assert!(apply_live_payload(
            &mut state,
            "algo_pedometer0",
            &pedometer
        ));
        assert_eq!(state.activity.as_deref(), Some("active"));

        let mut invalid = vec![0u8; 31];
        assert!(!has_valid_pedometer_record(&invalid));
        invalid = vec![0u8; 32];
        put_u32(&mut invalid, 20, 301);
        assert!(!has_valid_pedometer_record(&invalid));
        put_u32(&mut invalid, 20, 145);
        assert!(has_valid_pedometer_record(&invalid));

        assert!(mark_activity_idle(&mut state));
        assert_eq!(state.cadence_spm, Some(0));
        assert_eq!(state.activity.as_deref(), Some("idle"));
        assert!(!mark_activity_idle(&mut state));

        // Synthetic 192-byte algo_sleep0 frame with three events
        // (types 0/3/5); timestamps are arbitrary fixed test values.
        let mut sleep = vec![0u8; 192];
        put_u32(&mut sleep, 8, 1_700_871_860);
        put_u32(&mut sleep, 64, 3);
        put_u32(&mut sleep, 64 + 8, 1_700_872_400);
        put_u32(&mut sleep, 128, 5);
        put_u32(&mut sleep, 128 + 8, 1_700_872_400);
        assert!(apply_live_payload(&mut state, "algo_sleep0", &sleep));
        assert_eq!(state.sleep_state.as_deref(), Some("asleep"));
        assert_eq!(state.sleep_event, Some(5));
        assert_eq!(state.sleep_event_ts, Some(1_700_872_400_000));
        assert_eq!(state.sleep_onset_ts, Some(1_700_871_860_000));
    }

    #[test]
    fn stress_no_data_and_level_ranges_do_not_fabricate_values() {
        let mut state = LiveMetricsSnapshot::default();
        let mut stress = vec![0u8; 16];
        stress[5] = 3;
        assert!(apply_live_payload(&mut state, "topic_data_stress0", &stress));
        assert_eq!(state.stress_status.as_deref(), Some("no_data"));
        assert_eq!(state.stress_score, None);
        assert_eq!(state.stress_summary, None);

        // Level 2 with timestamp 0, an out-of-range score, or a mismatched
        // score range is ignored.
        stress[5] = 2;
        stress[4] = 36;
        assert!(!apply_live_payload(&mut state, "topic_data_stress0", &stress));
        put_u32(&mut stress, 0, 1_700_871_860);
        stress[4] = 101;
        assert!(!apply_live_payload(&mut state, "topic_data_stress0", &stress));
        stress[4] = 25;
        assert!(!apply_live_payload(&mut state, "topic_data_stress0", &stress));

        // Level 3 with a valid timestamp and 1..25 is a real relaxed result.
        stress[4] = 17;
        stress[5] = 3;
        put_u16(&mut stress, 12, 45);
        assert!(apply_live_payload(&mut state, "topic_data_stress0", &stress));
        assert_eq!(state.stress_status.as_deref(), Some("valid"));
        assert_eq!(state.stress_score, Some(17));
        assert_eq!(state.stress_summary.as_ref().unwrap().level, 3);
        assert_eq!(state.stress_summary.as_ref().unwrap().relaxed_count, 45);
        assert_eq!(state.stress_source_ts, Some(1_700_871_860_000));

        // All four level ranges are accepted when consistent with the score.
        for (level, score) in [(0, 81), (1, 51), (2, 26), (3, 25)] {
            stress[4] = score;
            stress[5] = level;
            put_u32(&mut stress, 0, 1_700_872_000 + u32::from(level));
            assert!(apply_live_payload(&mut state, "topic_data_stress0", &stress));
            assert_eq!(state.stress_score, Some(u32::from(score)));
            assert_eq!(state.stress_summary.as_ref().unwrap().level, level);
        }
    }

    #[test]
    fn ignores_unknown_truncated_and_out_of_range_values() {
        let mut state = LiveMetricsSnapshot::default();
        assert!(!apply_live_payload(&mut state, "algo_sleep0", &[0; 64]));
        assert!(!apply_live_payload(
            &mut state,
            "algo_heartrate0",
            &[0; 23]
        ));
        let mut spo2 = vec![0u8; 8];
        put_u32(&mut spo2, 4, 0);
        assert!(!apply_live_payload(&mut state, "topic_data_spo20", &spo2));
        assert_eq!(state, LiveMetricsSnapshot::default());
    }

    #[test]
    fn refreshes_source_timestamps_for_unchanged_values_and_decodes_algo_stress1() {
        let mut state = LiveMetricsSnapshot::default();

        let mut spo2 = vec![0u8; 8];
        put_u32(&mut spo2, 0, 1_700_876_180);
        put_u32(&mut spo2, 4, 98);
        assert!(apply_live_payload(&mut state, "topic_data_spo20", &spo2));
        assert_eq!(state.spo2_source_ts, Some(1_700_876_180_000));
        assert!(!apply_live_payload(&mut state, "topic_data_spo20", &spo2));

        // The same reading with a newer measurement timestamp must refresh.
        put_u32(&mut spo2, 0, 1_700_876_810);
        assert!(apply_live_payload(&mut state, "topic_data_spo20", &spo2));
        assert_eq!(state.spo2_pct, Some(98));
        assert_eq!(state.spo2_source_ts, Some(1_700_876_810_000));

        // Out-of-order older records and timestamp 0 are ignored.
        put_u32(&mut spo2, 0, 1_700_876_700);
        assert!(!apply_live_payload(&mut state, "topic_data_spo20", &spo2));
        put_u32(&mut spo2, 0, 0);
        assert!(!apply_live_payload(&mut state, "topic_data_spo20", &spo2));
        assert_eq!(state.spo2_source_ts, Some(1_700_876_810_000));

        // algo_stress1: microsecond timestamp, score byte 8, valid status 0.
        let mut algo_stress = vec![0u8; 16];
        put_u64(&mut algo_stress, 0, 1_700_876_963_000_000);
        algo_stress[8] = 36;
        algo_stress[9] = 0;
        assert!(apply_live_payload(&mut state, "algo_stress1", &algo_stress));
        assert_eq!(state.stress_status.as_deref(), Some("valid"));
        assert_eq!(state.stress_score, Some(36));
        assert_eq!(state.stress_source_ts, Some(1_700_876_963_000));
        assert!(!apply_live_payload(&mut state, "algo_stress1", &algo_stress));

        // A newer automatic result with the same score refreshes its timestamp.
        put_u64(
            &mut algo_stress,
            0,
            1_700_877_555_000_000,
        );
        assert!(apply_live_payload(&mut state, "algo_stress1", &algo_stress));
        assert_eq!(state.stress_score, Some(36));
        assert_eq!(state.stress_source_ts, Some(1_700_877_555_000));

        // Invalid status, zero timestamp, and score > 100 are ignored.
        put_u64(&mut algo_stress, 0, 1_700_878_000_000_000);
        algo_stress[9] = 0x08;
        assert!(!apply_live_payload(&mut state, "algo_stress1", &algo_stress));
        algo_stress[9] = 0;
        algo_stress[8] = 101;
        assert!(!apply_live_payload(&mut state, "algo_stress1", &algo_stress));
        put_u64(&mut algo_stress, 0, 0);
        algo_stress[8] = 42;
        assert!(!apply_live_payload(&mut state, "algo_stress1", &algo_stress));
        assert_eq!(state.stress_source_ts, Some(1_700_877_555_000));

        // Manual topic_data_stress0 result newer than algo_stress1 also wins.
        let mut stress = vec![0u8; 16];
        put_u32(&mut stress, 0, 1_700_878_000);
        stress[4] = 42;
        stress[5] = 2;
        assert!(apply_live_payload(&mut state, "topic_data_stress0", &stress));
        assert_eq!(state.stress_score, Some(42));
        assert_eq!(state.stress_source_ts, Some(1_700_878_000_000));

        // An older topic_data_stress0 record cannot roll stress back.
        put_u32(&mut stress, 0, 1_700_877_000);
        stress[4] = 30;
        assert!(!apply_live_payload(&mut state, "topic_data_stress0", &stress));
        assert_eq!(state.stress_score, Some(42));
    }

    #[test]
    fn decodes_heart_rate_summary_and_hrv_blocks() {
        let mut state = LiveMetricsSnapshot::default();
        let mut hr_summary = vec![0u8; 28];
        put_u32(&mut hr_summary, 0, 1_700_834_480);
        put_u32(&mut hr_summary, 4, 1_700_834_480);
        put_u32(&mut hr_summary, 8, 1_700_834_480);
        hr_summary[12] = 86;
        hr_summary[13] = 117;
        hr_summary[14] = 53;
        hr_summary[15] = 4;
        for (offset, value) in [(16, 1), (18, 2), (20, 3), (22, 4), (24, 5)] {
            put_u16(&mut hr_summary, offset, value);
        }
        assert!(apply_live_payload(
            &mut state,
            "topic_data_hr0",
            &hr_summary
        ));
        let summary = state.hr_summary.as_ref().unwrap();
        assert_eq!(summary.source_ts, 1_700_834_480_000);
        assert_eq!(summary.latest_bpm, Some(86));
        assert_eq!(summary.max_bpm, Some(117));
        assert_eq!(summary.min_bpm, Some(53));
        assert_eq!(summary.ui_zone, 4);
        assert_eq!(summary.warm_up_count, 5);

        let mut older_summary = hr_summary.clone();
        put_u32(&mut older_summary, 0, 1_700_834_000);
        put_u32(&mut older_summary, 4, 1_700_834_000);
        put_u32(&mut older_summary, 8, 1_700_834_000);
        older_summary[12] = 80;
        assert!(!apply_live_payload(
            &mut state,
            "topic_data_hr0",
            &older_summary
        ));
        assert_eq!(
            state.hr_summary.as_ref().unwrap().source_ts,
            1_700_834_480_000
        );

        let mut hrv = vec![0u8; 56];
        hrv[0] = 10;
        put_u16(&mut hrv, 2, 56);
        put_u64(&mut hrv, 8, 1_700_850_860);
        hrv[16] = 30;
        put_u16(&mut hrv, 18, 51);
        put_u16(&mut hrv, 20, 7);
        put_u16(&mut hrv, 22, 52);
        put_u16(&mut hrv, 24, 40);
        put_u16(&mut hrv, 26, 65);
        put_u64(&mut hrv, 32, 1_700_854_000);
        put_u16(&mut hrv, 40, 42);
        put_u16(&mut hrv, 42, 68);
        hrv[48] = 50;
        put_u16(&mut hrv, 50, 80);
        put_u16(&mut hrv, 52, 40);
        assert!(apply_live_payload(&mut state, "algo_hrv1", &hrv));
        assert_eq!(state.hrv_cycle_status, Some(10));
        assert_eq!(state.hrv_status.as_deref(), Some("valid"));
        assert_eq!(state.hrv_ms, Some(56));
        assert_eq!(state.hrv_source_ts, Some(1_700_850_860_000));
        let night = state.hrv_night.as_ref().unwrap();
        assert_eq!(night.status, 30);
        assert_eq!(night.average_ms, Some(51));
        assert_eq!(night.std_slot_ms, Some(7));
        assert_eq!(night.median_ms, Some(52));
        assert_eq!(night.p10_ms, Some(40));
        assert_eq!(night.p90_ms, Some(65));
        assert_eq!(night.min_ms, Some(42));
        assert_eq!(night.max_ms, Some(68));
        assert_eq!(night.source_ts, Some(1_700_854_000_000));
        let baseline = state.hrv_baseline.as_ref().unwrap();
        assert_eq!(baseline.status, 50);
        assert_eq!(baseline.lower_ms, Some(40));
        assert_eq!(baseline.upper_ms, Some(80));

        let mut no_result = vec![0u8; 56];
        no_result[0] = 100;
        put_u64(&mut no_result, 8, 1_700_840_000);
        assert!(!apply_live_payload(&mut state, "algo_hrv1", &no_result));
        assert_eq!(state.hrv_ms, Some(56));

        put_u64(&mut no_result, 8, 1_700_860_000);
        assert!(apply_live_payload(&mut state, "algo_hrv1", &no_result));
        assert_eq!(state.hrv_cycle_status, Some(100));
        assert_eq!(state.hrv_status.as_deref(), Some("no_data"));
        assert_eq!(state.hrv_ms, None);

        let mut invalid_rmssd = vec![0u8; 56];
        invalid_rmssd[0] = 10;
        put_u16(&mut invalid_rmssd, 2, 2);
        put_u64(&mut invalid_rmssd, 8, 1_700_870_000);
        assert!(!apply_live_payload(
            &mut state,
            "algo_hrv1",
            &invalid_rmssd
        ));
        assert_eq!(state.hrv_cycle_status, Some(100));

        let mut insufficient = vec![0u8; 56];
        insufficient[16] = 31;
        insufficient[48] = 51;
        assert!(apply_live_payload(&mut state, "algo_hrv1", &insufficient));
        assert_eq!(state.hrv_night.as_ref().unwrap().status, 31);
        assert_eq!(state.hrv_night.as_ref().unwrap().average_ms, None);
        assert_eq!(state.hrv_baseline.as_ref().unwrap().status, 51);
        assert_eq!(state.hrv_baseline.as_ref().unwrap().lower_ms, None);
    }

    #[test]
    fn decodes_vitality_advice_and_activity_minutes() {
        let mut state = LiveMetricsSnapshot::default();
        let mut vitality = vec![0u8; 56];
        put_u64(&mut vitality, 0, 1_700_830_400);
        put_f32(&mut vitality, 8, 5.0);
        put_f32(&mut vitality, 12, 10.0);
        put_f32(&mut vitality, 16, 15.0);
        put_f32(&mut vitality, 20, 36.0);
        put_f32(&mut vitality, 24, 2.0);
        put_u16(&mut vitality, 28, 22);
        vitality[30] = 2;
        put_f32(&mut vitality, 32, 4.0);
        put_f32(&mut vitality, 36, 1.0);
        put_f32(&mut vitality, 40, 0.0);
        vitality[44] = 1;
        vitality[53] = 1;
        assert!(apply_live_payload(&mut state, "algo_vitality0", &vitality));
        assert_eq!(state.vitality_score, Some(36));
        let snapshot = state.vitality.as_ref().unwrap();
        assert_eq!(snapshot.day_start_ts, Some(1_700_830_400_000));
        assert_eq!(snapshot.low_score, 5.0);
        assert_eq!(snapshot.moderate_score, 10.0);
        assert_eq!(snapshot.high_score, 15.0);
        assert_eq!(snapshot.seven_day_score, 36.0);
        assert_eq!(snapshot.today_score, 2.0);
        assert_eq!(snapshot.advice_minutes, 22);
        assert_eq!(snapshot.target_stage, 2);
        assert_eq!(snapshot.low_minutes, 4.0);
        assert_eq!(snapshot.moderate_minutes, 1.0);
        assert_eq!(snapshot.high_minutes, 0.0);
        assert_eq!(snapshot.update_flag, 1);
        assert_eq!(snapshot.reset_flag, 1);

        vitality[30] = 4;
        assert!(!apply_live_payload(&mut state, "algo_vitality0", &vitality));
        assert_eq!(state.vitality.as_ref().unwrap().target_stage, 2);
    }

    #[test]
    fn sleep_events_sort_by_payload_time_and_keep_smart_wake_separate() {
        let mut state = LiveMetricsSnapshot::default();
        let mut sleep = vec![0u8; 128];
        sleep[0] = 3;
        put_u32(&mut sleep, 8, 1_700_872_400);
        put_u32(&mut sleep, 64 + 8, 1_700_871_860);
        assert!(apply_live_payload(&mut state, "algo_sleep0", &sleep));
        assert_eq!(state.sleep_state.as_deref(), Some("asleep"));
        assert_eq!(state.sleep_event, Some(3));
        assert_eq!(state.sleep_event_ts, Some(1_700_872_400_000));
        assert_eq!(state.sleep_onset_ts, Some(1_700_871_860_000));

        let mut wake = vec![0u8; 64];
        wake[0] = 4;
        put_u32(&mut wake, 8, 1_700_872_500);
        assert!(apply_live_payload(&mut state, "algo_sleep0", &wake));
        assert_eq!(state.sleep_state.as_deref(), Some("awake"));
        assert_eq!(state.sleep_event, Some(4));

        let mut stop = vec![0u8; 64];
        stop[0] = 2;
        put_u32(&mut stop, 8, 1_700_872_600);
        assert!(apply_live_payload(&mut state, "algo_sleep0", &stop));
        assert_eq!(state.sleep_event, Some(2));
        assert_eq!(state.sleep_record_stop_ts, Some(1_700_872_600_000));
        assert_eq!(state.sleep_state.as_deref(), Some("awake"));

        let mut smart_wake = vec![0u8; 64];
        smart_wake[0] = 6;
        assert!(apply_live_payload(
            &mut state,
            "algo_sleep0",
            &smart_wake
        ));
        assert_eq!(state.sleep_light_wake_detected, Some(true));
        assert_eq!(state.sleep_event, Some(2));

        let mut extended = vec![0u8; 64];
        extended[0] = 1;
        assert!(!apply_live_payload(&mut state, "algo_sleep0", &extended));

        let mut old_onset = vec![0u8; 64];
        put_u32(&mut old_onset, 8, 1_700_871_000);
        assert!(!apply_live_payload(
            &mut state,
            "algo_sleep0",
            &old_onset
        ));
    }

    #[test]
    fn decodes_af_and_osahs_event_variants() {
        let mut state = LiveMetricsSnapshot::default();
        let mut af = vec![0u8; 32];
        put_u64(&mut af, 0, 2_000_000);
        put_u64(&mut af, 8, 1_000_000);
        put_u64(&mut af, 16, 1_500_000);
        assert!(apply_live_payload(&mut state, "algo_af0", &af));
        let snapshot = state.af.as_ref().unwrap();
        assert_eq!(snapshot.event, 0);
        assert_eq!(snapshot.published_ts, Some(2_000));
        assert_eq!(snapshot.start_ts, Some(1_000));
        assert_eq!(snapshot.end_ts, Some(1_500));

        let mut monitoring = vec![0u8; 32];
        monitoring[24] = 1;
        assert!(apply_live_payload(&mut state, "algo_af0", &monitoring));
        assert_eq!(state.af.as_ref().unwrap().event, 1);
        assert_eq!(state.af.as_ref().unwrap().monitoring, Some(true));
        assert_eq!(state.af.as_ref().unwrap().start_ts, Some(1_000));
        monitoring[24] = 2;
        assert!(apply_live_payload(&mut state, "algo_af0", &monitoring));
        assert_eq!(state.af.as_ref().unwrap().monitoring, Some(false));

        let mut reversed_af = af.clone();
        put_u64(&mut reversed_af, 0, 3_000_000);
        put_u64(&mut reversed_af, 8, 2_000_000);
        put_u64(&mut reversed_af, 16, 1_000_000);
        assert!(!apply_live_payload(&mut state, "algo_af0", &reversed_af));

        let mut init = vec![0u8; 24];
        put_u32(&mut init, 4, 1_701_003_058);
        put_u32(&mut init, 12, 1_701_003_058);
        assert!(apply_live_payload(&mut state, "algo_osahs0", &init));
        assert_eq!(state.osahs.as_ref().unwrap().event, 0);
        assert_eq!(
            state.osahs.as_ref().unwrap().init_ts,
            Some(1_701_003_058_000)
        );

        let mut complete = vec![0u8; 24];
        complete[0] = 2;
        complete[4] = 1;
        put_u32(&mut complete, 12, 1_701_000_000);
        put_u32(&mut complete, 16, 1_701_007_200);
        assert!(apply_live_payload(&mut state, "algo_osahs0", &complete));
        let snapshot = state.osahs.as_ref().unwrap();
        assert_eq!(snapshot.event, 2);
        assert_eq!(snapshot.complete_flag, Some(1));
        assert_eq!(snapshot.sleep_start_ts, Some(1_701_000_000_000));
        assert_eq!(snapshot.wake_ts, Some(1_701_007_200_000));

        let mut pushed = vec![0u8; 24];
        pushed[0] = 4;
        pushed[4] = 1;
        assert!(apply_live_payload(&mut state, "algo_osahs0", &pushed));
        assert_eq!(state.osahs.as_ref().unwrap().event, 4);
        assert_eq!(
            state.osahs.as_ref().unwrap().sleep_start_ts,
            Some(1_701_000_000_000)
        );

        let mut invalid_complete = complete.clone();
        put_u32(&mut invalid_complete, 12, 1_701_007_300);
        put_u32(&mut invalid_complete, 16, 1_701_007_200);
        assert!(!apply_live_payload(
            &mut state,
            "algo_osahs0",
            &invalid_complete
        ));
    }

    #[test]
    fn decodes_actigraphy_wrist_tilt_and_daily_report() {
        let mut state = LiveMetricsSnapshot::default();
        let mut actigraphy = vec![0u8; 16];
        put_u64(&mut actigraphy, 0, 1_700_000_000_123_456_789);
        put_u16(&mut actigraphy, 8, 0xffff);
        put_u16(&mut actigraphy, 10, 120);
        actigraphy[12] = 1;
        assert!(apply_live_payload(
            &mut state,
            "algo_actigraphy0",
            &actigraphy
        ));
        let snapshot = state.actigraphy.as_ref().unwrap();
        assert_eq!(snapshot.source_ts_ns, 1_700_000_000_123_456_789);
        assert_eq!(snapshot.light, None);
        assert_eq!(snapshot.motion, Some(120));
        assert!(snapshot.valid);

        let mut invalid_actigraphy = actigraphy.clone();
        put_u64(&mut invalid_actigraphy, 0, 1_700_000_001_000_000_000);
        put_u16(&mut invalid_actigraphy, 10, 0xffff);
        invalid_actigraphy[12] = 1;
        assert!(apply_live_payload(
            &mut state,
            "algo_actigraphy0",
            &invalid_actigraphy
        ));
        assert_eq!(state.actigraphy.as_ref().unwrap().light, None);
        assert_eq!(state.actigraphy.as_ref().unwrap().motion, None);
        assert!(!state.actigraphy.as_ref().unwrap().valid);
        let mut older_actigraphy = actigraphy.clone();
        put_u64(&mut older_actigraphy, 0, 1_600_000_000_000_000_000);
        assert!(!apply_live_payload(
            &mut state,
            "algo_actigraphy0",
            &older_actigraphy
        ));

        let mut tilt = vec![0u8; 16];
        put_u64(&mut tilt, 0, 1_700_834_570_325_000);
        put_u32(&mut tilt, 8, 1);
        assert!(apply_live_payload(&mut state, "algo_wrist_tilt0", &tilt));
        assert_eq!(state.wrist_tilt.as_ref().unwrap().code, 1);
        assert_eq!(
            state.wrist_tilt.as_ref().unwrap().source_ts,
            1_700_834_570_325
        );
        let mut older_tilt = tilt.clone();
        put_u64(&mut older_tilt, 0, 1_700_834_570_000_000);
        put_u32(&mut older_tilt, 8, 2);
        assert!(!apply_live_payload(
            &mut state,
            "algo_wrist_tilt0",
            &older_tilt
        ));
        put_u64(&mut tilt, 0, 1_700_834_571_000_000);
        put_u32(&mut tilt, 8, 2);
        assert!(apply_live_payload(&mut state, "algo_wrist_tilt0", &tilt));
        assert_eq!(state.wrist_tilt.as_ref().unwrap().code, 2);

        let mut report = vec![0u8; 64];
        put_u32(&mut report, 0, 1_700_834_480);
        put_u32(&mut report, 4, 2_977);
        put_u16(&mut report, 8, 174);
        report[10] = 98;
        report[11] = 54;
        put_u32(&mut report, 12, 1_700_834_000);
        put_u32(&mut report, 16, 1_700_834_100);
        report[20] = 112;
        report[21] = 53;
        report[22] = 72;
        report[23] = 21;
        report[24] = 45;
        report[25] = 5;
        report[26] = 0x80;
        report[27] = 0x1e;
        report[28] = 0x00;
        put_u16(&mut report, 30, 174);
        report[34] = 96;
        report[35] = 95;
        put_u32(&mut report, 36, 1_700_834_200);
        put_u32(&mut report, 40, 1_700_834_300);
        report[44] = 98;
        report[45] = 89;
        put_u16(&mut report, 46, 1);
        put_u16(&mut report, 48, 2);
        report[50] = 3;
        report[51] = 1;
        report[52] = 2;
        report[53] = 3;
        put_u16(&mut report, 54, 36);
        report[56] = 1;
        report[57] = 22;
        report[58] = 4;
        report[59] = 1;
        assert!(apply_live_payload(&mut state, "daily_report0", &report));
        let snapshot = state.daily_report.as_ref().unwrap();
        assert_eq!(snapshot.minute_ts, 1_700_834_480_000);
        assert_eq!(snapshot.steps, 2_977);
        assert_eq!(snapshot.active_calories_kcal, 174);
        assert_eq!(snapshot.current_hr_bpm, Some(98));
        assert_eq!(snapshot.resting_hr_bpm, Some(54));
        assert_eq!(snapshot.max_hr_bpm, Some(112));
        assert_eq!(snapshot.min_hr_bpm, Some(53));
        assert_eq!(snapshot.avg_hr_bpm, Some(72));
        assert_eq!(snapshot.avg_stress, Some(21));
        assert_eq!(snapshot.max_stress, Some(45));
        assert_eq!(snapshot.min_stress, Some(5));
        assert_eq!(snapshot.stand_bitmap, 7_808);
        assert_eq!(snapshot.total_calories_kcal, 174);
        assert_eq!(snapshot.current_spo2_pct, Some(96));
        assert_eq!(snapshot.avg_spo2_pct, Some(95));
        assert_eq!(snapshot.max_spo2_pct, Some(98));
        assert_eq!(snapshot.min_spo2_pct, Some(89));
        assert_eq!(snapshot.training_day_raw, 1);
        assert_eq!(snapshot.training_week_raw, 2);
        assert_eq!(snapshot.training_advance_raw, 3);
        assert_eq!(snapshot.seven_day_vitality_score, 36);
        assert_eq!(snapshot.vitality_advice_minutes, 22);
        assert_eq!(snapshot.low_activity_minutes, 4);
        assert_eq!(snapshot.moderate_activity_minutes, 1);

        let mut older_report = report.clone();
        put_u32(&mut older_report, 0, 1_700_834_420);
        assert!(!apply_live_payload(
            &mut state,
            "daily_report0",
            &older_report
        ));

        put_u32(&mut report, 0, 1_700_834_540);
        report[21] = 0xff;
        report[25] = 0xff;
        report[45] = 0;
        assert!(apply_live_payload(&mut state, "daily_report0", &report));
        let snapshot = state.daily_report.as_ref().unwrap();
        assert_eq!(snapshot.min_hr_bpm, None);
        assert_eq!(snapshot.min_stress, None);
        assert_eq!(snapshot.min_spo2_pct, None);
    }
}
