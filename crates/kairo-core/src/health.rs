//! Low-frequency health records for the durable relay outbox.
use crate::live::{apply_live_payload, LiveMetricsSnapshot};
use crate::mpp1::Mpp1Frame;
use crate::sleep::{FinalSleepSession, StageRecord};
use serde::Serialize;
use serde_json::{json, Value};

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthRecord {
    pub capture_id: u32,
    pub frame_seq: u32,
    pub record_index: usize,
    pub kind: &'static str,
    pub source_ts: Option<i64>,
    pub data: Value,
}

impl HealthRecord {
    fn new(frame: &Mpp1Frame<'_>, index: usize, kind: &'static str, source_ts: Option<i64>, data: Value) -> Self {
        Self { capture_id: frame.capture_id, frame_seq: frame.sequence, record_index: index, kind, source_ts, data }
    }

    pub fn stage(frame: &Mpp1Frame<'_>, index: usize, record: &StageRecord) -> Self {
        match record {
            StageRecord::Stage { session_id, slot_index, slot_start_unix_ms, observed_unix_ms, stage, backfill, sequence } => Self::new(
                frame, index, "sleep_stage", Some(*observed_unix_ms as i64),
                json!({"sessionId": session_id.to_string(), "sequence": sequence, "active": true,
                    "slotIndex": slot_index, "slotStartTs": slot_start_unix_ms, "observedTs": observed_unix_ms,
                    "stage": stage, "backfill": backfill}),
            ),
            StageRecord::SessionEnd { session_id, observed_unix_ms, sequence } => Self::new(
                frame, index, "sleep_stage", Some(*observed_unix_ms as i64),
                json!({"sessionId": session_id.to_string(), "sequence": sequence, "active": false, "observedTs": observed_unix_ms}),
            ),
        }
    }

    pub fn final_sleep(frame: &Mpp1Frame<'_>, index: usize, session: &FinalSleepSession) -> Self {
        let mut data = json!(session);
        data["sessionId"] = json!(session.session_id.to_string());
        Self::new(frame, index, "sleep_summary", Some(session.end_unix_ms as i64), data)
    }

    pub fn ordinary(frame: &Mpp1Frame<'_>, topic: &str) -> Vec<Self> {
        let size = match topic {
            "algo_sleep0" => 64,
            "algo_hrv1" => 56,
            _ => return Vec::new(),
        };
        if frame.payload.len() % size != 0 { return Vec::new(); }
        let mut records = Vec::new();
        for (index, raw) in frame.payload.chunks_exact(size).enumerate() {
            // Individual records retain every observation in batched payloads and offline replay.
            let mut live = LiveMetricsSnapshot::default();
            apply_live_payload(&mut live, topic, raw);
            if let Some(report) = &live.sleep_report {
                records.push(Self::new(frame, index, "sleep_report", Some(report.sleep_end_ts), json!(report)));
            }
            if let Some(event) = live.sleep_event {
                records.push(Self::new(frame, index, "sleep_state", live.sleep_event_ts,
                    json!({"event": event, "state": live.sleep_state})));
            } else if live.sleep_light_wake_detected == Some(true) {
                records.push(Self::new(frame, index, "sleep_state", None, json!({"event": 6})));
            }
            if let Some(status) = live.hrv_cycle_status {
                records.push(Self::new(frame, index, "hrv_cycle", live.hrv_source_ts,
                    json!({"status": status, "rmssdMs": live.hrv_ms})));
            }
            if let Some(night) = &live.hrv_night {
                records.push(Self::new(frame, index, "hrv_night", night.source_ts, json!(night)));
            }
            if let Some(baseline) = &live.hrv_baseline {
                let source_ts = live.hrv_night.as_ref().and_then(|night| night.source_ts).or(live.hrv_source_ts);
                records.push(Self::new(frame, index, "hrv_baseline", source_ts, json!(baseline)));
            }
        }
        records
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synthetic_report_and_hrv_night_are_separate_health_records() {
        let report = [
            0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x8c, 0x55, 0x00, 0x00,
            0xe8, 0xf4, 0x53, 0x65, 0xf8, 0x4d, 0x54, 0x65, 0x00, 0x00, 0x90, 0x01, 0x0f, 0x00, 0x5c, 0x00,
            0x20, 0xf4, 0x53, 0x65, 0x00, 0x00, 0x00, 0x00, 0x24, 0x4f, 0x54, 0x65, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0xfa, 0x00, 0x37, 0x00, 0x3c, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        ];
        let mut frame = Mpp1Frame { topic_id: 46, flags: 0, capture_id: 0x01020304, sequence: 7, device_ms: 123456, payload: &report };
        let records = HealthRecord::ordinary(&frame, "algo_sleep0");
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].kind, "sleep_report");
        assert_eq!(records[0].source_ts, Some(1700023800000));
        assert_eq!(records[0].data["inBedMinutes"], 400);
        assert_eq!(records[0].data["sleepLatencyMinutes"], 15);
        assert_eq!(records[0].data["efficiencyPct"], 92);
        assert_eq!(records[0].data["lightMinutes"], 250);
        assert_eq!(records[0].data["deepMinutes"], 60);
        assert_eq!(records[0].data["remMinutes"], 55);

        let night = [
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x1e, 0x00, 0x37, 0x00, 0x00, 0x00, 0x3a, 0x00, 0x28, 0x00, 0x4b, 0x00, 0x1e, 0x00, 0x00, 0x00,
            0x20, 0x3f, 0x54, 0x65, 0x00, 0x00, 0x00, 0x00, 0x28, 0x00, 0x2a, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x32, 0x00, 0x50, 0x00, 0x32, 0x00, 0x00, 0x00,
        ];
        frame.topic_id = 39;
        frame.sequence = 8;
        frame.payload = &night;
        let records = HealthRecord::ordinary(&frame, "algo_hrv1");
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].kind, "hrv_night");
        assert_eq!(records[0].data["averageMs"], 55);
        assert!(records[0].data["stdSlotMs"].is_null());
        assert_eq!(records[1].kind, "hrv_baseline");
        assert_eq!(records[1].data["lowerMs"], 50);
        assert_eq!(records[1].data["upperMs"], 80);
    }
}
