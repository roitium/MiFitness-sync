//! Wire protocol shared with the relay server and other Kairo Node clients.
//!
//! Keep this independent from Android and from the WebSocket transport so it
//! can be reused by a desktop CLI, an iOS bridge or tests.

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

// Ordinary telemetry fields. Sleep and HRV are submitted via health.capture.
pub const STATE_FIELDS: &[&str] = &[
    "worn",
    "activity",
    "cadence_spm",
    "battery_pct",
    "charging",
    "mode",
];

pub const METRIC_FIELDS: &[&str] = &[
    "hr_bpm",
    "hr_zone",
    "stress_score",
    "stress_status",
    "vitality_score",
    "spo2_pct",
    "temp_board_c",
    "temp_bat_c",
    "daily_summary",
];

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeviceMeta {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub display_name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub firmware: String,
}

impl DeviceMeta {
    pub fn is_empty(&self) -> bool {
        self.display_name.is_empty() && self.model.is_empty() && self.firmware.is_empty()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct FieldValue {
    pub value: Value,
    #[serde(default)]
    pub source: String,
    pub source_ts: i64,
    pub observed_at: i64,
    pub changed_at: i64,
    #[serde(default)]
    pub stale: bool,
}

impl FieldValue {
    pub fn new(value: Value, source: impl Into<String>, source_ts: i64, now_ms: i64) -> Self {
        Self {
            value,
            source: source.into(),
            source_ts,
            observed_at: now_ms,
            changed_at: now_ms,
            stale: false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct UplinkMessage {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub session_id: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub seq: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_ts: Option<i64>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub stale: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<DeviceMeta>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub state: BTreeMap<String, FieldValue>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub metrics: BTreeMap<String, FieldValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cmd_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ok: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rtt_ms: Option<i64>,
}

impl UplinkMessage {
    pub fn is_telemetry(&self) -> bool {
        matches!(self.kind.as_str(), "snapshot" | "update" | "keepalive")
    }

    pub fn is_sample(&self) -> bool {
        matches!(self.kind.as_str(), "snapshot" | "update")
    }
}

fn is_zero(value: &i64) -> bool {
    *value == 0
}

fn is_false(value: &bool) -> bool {
    !*value
}

pub fn validate_field_value(group: &str, name: &str, value: &Value) -> Result<()> {
    let is_state = group == "state";
    let allowed = if is_state {
        STATE_FIELDS.contains(&name)
    } else if group == "metrics" {
        METRIC_FIELDS.contains(&name)
    } else {
        bail!("unsupported field group {group}");
    };
    if !allowed {
        bail!("unknown {group} field {name:?}");
    }
    match (group, name) {
        ("state", "worn") | ("state", "charging") => {
            if !value.is_boolean() {
                bail!("{group}.{name} must be a boolean");
            }
        }
        ("state", "activity") => {
            let text = value
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("state.activity must be a string"))?;
            if !matches!(text, "idle" | "walking" | "active") {
                bail!("state.activity must be one of idle, walking, active");
            }
        }
        ("state", "mode") => {
            let text = value
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("state.mode must be a string"))?;
            if !matches!(text, "eco" | "balanced" | "workout" | "gesture_high_res") {
                bail!("state.mode is not a known mode");
            }
        }
        ("metrics", "stress_status") => {
            require_string(value, "metrics.stress_status")?;
        }
        ("metrics", "daily_summary") => validate_daily_summary(value)?,
        _ => {
            let number = value
                .as_f64()
                .filter(|number| number.is_finite())
                .ok_or_else(|| anyhow::anyhow!("{group}.{name} must be a finite number"))?;
            let _ = number;
        }
    }
    Ok(())
}

fn require_string(value: &Value, label: &str) -> Result<()> {
    if value.is_string() {
        Ok(())
    } else {
        bail!("{label} must be a string")
    }
}

fn validate_daily_summary(value: &Value) -> Result<()> {
    let object = value
        .as_object()
        .ok_or_else(|| anyhow::anyhow!("metrics.daily_summary must be an object"))?;
    let date = object
        .get("local_date")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow::anyhow!("daily_summary.local_date is required"))?;
    let bytes = date.as_bytes();
    if bytes.len() != 10
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || !bytes
            .iter()
            .enumerate()
            .all(|(index, byte)| index == 4 || index == 7 || byte.is_ascii_digit())
    {
        bail!("daily_summary.local_date must be YYYY-MM-DD");
    }
    let month: u32 = date[5..7].parse().unwrap_or(0);
    let day: u32 = date[8..10].parse().unwrap_or(0);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        bail!("daily_summary.local_date is not a valid calendar date");
    }
    if let Some(offset) = object.get("tz_offset_min") {
        let offset = offset
            .as_f64()
            .filter(|value| value.is_finite())
            .ok_or_else(|| anyhow::anyhow!("daily_summary.tz_offset_min must be a number"))?;
        if !(-840.0..=840.0).contains(&offset) {
            bail!("daily_summary.tz_offset_min is out of range");
        }
    }
    if let Some(ts) = object.get("source_ts") {
        let ts = ts
            .as_i64()
            .ok_or_else(|| anyhow::anyhow!("daily_summary.source_ts must be an integer"))?;
        if ts < 0 {
            bail!("daily_summary.source_ts must be non-negative");
        }
    }
    for key in [
        "steps",
        "distance_m",
        "calories_kcal",
        "exercise_minutes",
        "stand_count",
        "hr_max_today",
        "hr_min_today",
        "hr_resting_today",
    ] {
        if let Some(field) = object.get(key) {
            let number = field
                .as_f64()
                .filter(|value| value.is_finite())
                .ok_or_else(|| anyhow::anyhow!("daily_summary.{key} must be a number"))?;
            if number < 0.0 {
                bail!("daily_summary.{key} must be non-negative");
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn telemetry_serializes_only_present_fields() {
        let mut state = BTreeMap::new();
        state.insert(
            "battery_pct".to_owned(),
            FieldValue::new(json!(82), "android", 1000, 1000),
        );
        let message = UplinkMessage {
            kind: "snapshot".to_owned(),
            session_id: "s".to_owned(),
            seq: 1,
            source_ts: Some(1000),
            stale: false,
            source: Some("android".to_owned()),
            device: None,
            state,
            metrics: BTreeMap::new(),
            name: None,
            data: None,
            cmd_id: None,
            ok: None,
            error: None,
            rtt_ms: None,
        };
        let value = serde_json::to_value(&message).unwrap();
        assert_eq!(value["type"], "snapshot");
        assert_eq!(value["seq"], 1);
        assert_eq!(value["state"]["battery_pct"]["value"], 82);
        assert!(value.get("metrics").is_none());
        assert!(value.get("name").is_none());
        assert_eq!(value["state"]["battery_pct"]["stale"], false);
    }

    #[test]
    fn validates_whitelisted_fields() {
        validate_field_value("state", "battery_pct", &json!(42)).unwrap();
        validate_field_value("state", "charging", &json!(true)).unwrap();
        validate_field_value("state", "activity", &json!("walking")).unwrap();
        assert!(validate_field_value("state", "battery_pct", &json!("42")).is_err());
        assert!(validate_field_value("state", "activity", &json!("run")).is_err());
        assert!(validate_field_value("state", "unknown", &json!(1)).is_err());
        validate_field_value("metrics", "hr_bpm", &json!(72)).unwrap();
        assert!(validate_field_value("state", "sleep_state", &json!("asleep")).is_err());
        assert!(validate_field_value("metrics", "hrv_ms", &json!(56)).is_err());
        validate_field_value(
            "metrics",
            "daily_summary",
            &json!({
                "local_date": "2026-12-21",
                "steps": 7036,
                "hr_max_today": 112,
                "hr_min_today": 53,
                "hr_resting_today": 54,
                "source_ts": 1000
            }),
        )
        .unwrap();
        assert!(validate_field_value(
            "metrics",
            "daily_summary",
            &json!({"local_date": "2026-13-21"})
        )
        .is_err());
        assert!(validate_field_value(
            "metrics",
            "daily_summary",
            &json!({"local_date": "2026-12-21", "hr_resting_today": -1})
        )
        .is_err());
    }

    #[test]
    fn event_serializes_data_object() {
        let message = UplinkMessage {
            kind: "event".to_owned(),
            session_id: "s".to_owned(),
            seq: 1,
            source_ts: Some(1000),
            stale: false,
            source: Some("android".to_owned()),
            device: None,
            state: BTreeMap::new(),
            metrics: BTreeMap::new(),
            name: Some("ble_connected".to_owned()),
            data: Some(json!({"transport": "ble"})),
            cmd_id: None,
            ok: None,
            error: None,
            rtt_ms: None,
        };
        let value = serde_json::to_value(&message).unwrap();
        assert_eq!(value["type"], "event");
        assert_eq!(value["name"], "ble_connected");
        assert_eq!(value["data"]["transport"], "ble");
    }
}
