//! Device capability layer: semantic actions encoded into `kairo_probe`
//! CanopusConnect device commands, with reply parsing and action history.
//!
//! The phone relay, Android UI and any future client share this module so the
//! wire text format of the watch module never leaks into client code.

use crate::custom_ui::{
    self, build_delete_frame, build_fill_frames, build_open_frame, build_store_frames,
    document_uses_color_fields, document_uses_state_bindings, kui_error_name, parse_reply,
    prepare_ui_document,
    prepare_ui_fill, UI_MAX_PERSIST_SLOTS, UI_MAX_VOLATILE_SLOTS,
};
use serde::Serialize;
use serde_json::{json, Map, Value};
use std::collections::VecDeque;

pub const DEVICE_MODULE_ID: &str = "kairo_probe";
pub const DEVICE_REPLY_TIMEOUT_MS: u64 = 12_000;
const RESULT_HISTORY_LIMIT: usize = 24;

fn is_true(value: &bool) -> bool {
    *value
}

#[allow(dead_code)]
fn default_true() -> bool {
    true
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn default_notify_source() -> String {
    "kairo".to_string()
}

#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DeviceEvent {
    pub sequence: u64,
    pub kind: String,
    pub notification_id: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action_id: Option<String>,
    pub at_ms: i64,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DeviceCapabilities {
    pub known: bool,
    pub haptics: bool,
    pub patterns: bool,
    pub presets: bool,
    pub cancel_haptics: bool,
    pub notifications: bool,
    pub notification_icons: bool,
    pub notification_events: bool,
    pub notification_actions: bool,
    pub ui: bool,
    pub ui_templates: usize,
    pub ui_max_bytes: usize,
    pub ui_volatile: usize,
    pub ui_fill: bool,
    pub ui_fill_max_bytes: usize,
    pub ui_state: bool,
    pub ui_color: bool,
    pub display: bool,
    pub brightness: bool,
    pub wake: bool,
    pub wakelock: bool,
    pub system: bool,
    pub max_vibrate_ms: u32,
    pub max_pattern_steps: usize,
    pub title_max_bytes: usize,
    pub body_max_bytes: usize,
    pub source_max_bytes: usize,
    pub action_label_max_bytes: usize,
}

impl Default for DeviceCapabilities {
    fn default() -> Self {
        Self {
            known: false,
            haptics: false,
            patterns: false,
            presets: false,
            cancel_haptics: false,
            notifications: false,
            notification_icons: false,
            notification_events: false,
            notification_actions: false,
            ui: false,
            ui_templates: 0,
            ui_max_bytes: custom_ui::UI_DOC_MAX,
            ui_volatile: 0,
            ui_fill: false,
            ui_fill_max_bytes: custom_ui::UI_FILL_MAX,
            ui_state: false,
            ui_color: false,
            display: false,
            brightness: false,
            wake: false,
            wakelock: false,
            system: false,
            max_vibrate_ms: 5000,
            max_pattern_steps: 16,
            title_max_bytes: 63,
            body_max_bytes: 255,
            source_max_bytes: 63,
            action_label_max_bytes: 23,
        }
    }
}

#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DeviceAction {
    Vibrate {
        #[serde(skip_serializing_if = "Option::is_none")]
        duration_ms: Option<u32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pattern: Option<Vec<u32>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        preset: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        cancel: bool,
    },
    Notify {
        title: String,
        body: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        icon: Option<String>,
        #[serde(default = "default_notify_source")]
        source: String,
        #[serde(default = "default_true", skip_serializing_if = "is_true")]
        vibrate: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        preset: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pattern: Option<Vec<u32>>,
        #[serde(default, skip_serializing_if = "is_false")]
        reminder: bool,
        #[serde(default, skip_serializing_if = "is_false")]
        events: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        action_label: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        action_id: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        ui: Option<u8>,
    },
    UiStore {
        id: u8,
        #[serde(default = "default_true")]
        persist: bool,
        document: Value,
    },
    UiDelete {
        id: u8,
    },
    UiOpen {
        id: u8,
    },
    UiFill {
        id: u8,
        values: Value,
    },
    Brightness {
        percent: u32,
    },
    DisplayWake,
    Wakelock {
        acquire: bool,
    },
    DisplayInfo,
    SystemInfo,
    DeviceCaps,
}

impl DeviceAction {
    /// Parse and validate an action JSON object. Unknown `type` values and
    /// malformed fields are rejected before anything is sent to the watch.
    pub fn parse(value: &Value) -> Result<Self, String> {
        let object = value
            .as_object()
            .ok_or_else(|| "device action must be a JSON object".to_string())?;
        let kind = object
            .get("type")
            .and_then(Value::as_str)
            .ok_or_else(|| "device action requires a string type".to_string())?;
        match kind {
            "vibrate" | "haptic" => Self::parse_vibrate(object),
            "notify" | "notification" => Self::parse_notify(object),
            "ui_store" | "ui_upload" | "ui_save" => Self::parse_ui_store(object),
            "ui_delete" | "ui_remove" => {
                only_keys(object, &["type", "id"])?;
                let id = parse_ui_id(require_u32(object, "id")?)?;
                Ok(Self::UiDelete { id })
            }
            "ui_open" | "ui_show" => {
                only_keys(object, &["type", "id"])?;
                let id = parse_ui_id(require_u32(object, "id")?)?;
                Ok(Self::UiOpen { id })
            }
            "ui_fill" | "ui_fill_put" => {
                only_keys(object, &["type", "id", "values"])?;
                let id = parse_ui_id(require_u32(object, "id")?)?;
                let values = object
                    .get("values")
                    .ok_or_else(|| "ui_fill requires values".to_string())?;
                let prepared = prepare_ui_fill(id, values)?;
                let values = serde_json::from_str::<Value>(&prepared.json)
                    .map_err(|error| format!("ui_fill.values normalization failed: {error}"))?;
                Ok(Self::UiFill { id, values })
            }
            "brightness" | "display_brightness" | "set_brightness" => {
                only_keys(object, &["type", "percent"])?;
                let percent = require_u32(object, "percent")?;
                if percent > 100 {
                    return Err("brightness.percent must be between 0 and 100".to_string());
                }
                Ok(Self::Brightness { percent })
            }
            "display_wake" | "wake" | "wake_screen" => {
                only_keys(object, &["type"])?;
                Ok(Self::DisplayWake)
            }
            "wakelock" => {
                only_keys(object, &["type", "acquire", "operation"])?;
                let acquire = if let Some(value) = object.get("acquire") {
                    value
                        .as_bool()
                        .ok_or_else(|| "wakelock.acquire must be a boolean".to_string())?
                } else if let Some(operation) = object.get("operation").and_then(Value::as_str) {
                    match operation {
                        "acquire" => true,
                        "release" => false,
                        _ => {
                            return Err(
                                "wakelock.operation must be acquire or release".to_string()
                            )
                        }
                    }
                } else {
                    return Err("wakelock requires acquire or operation".to_string());
                };
                Ok(Self::Wakelock { acquire })
            }
            "display_info" | "display_state" | "display_status" => {
                only_keys(object, &["type"])?;
                Ok(Self::DisplayInfo)
            }
            "system_info" | "device_info" | "sysinfo" => {
                only_keys(object, &["type"])?;
                Ok(Self::SystemInfo)
            }
            "device_caps" | "caps" => {
                only_keys(object, &["type"])?;
                Ok(Self::DeviceCaps)
            }
            other => Err(format!("unsupported device action type {other:?}")),
        }
    }

    fn parse_vibrate(object: &Map<String, Value>) -> Result<Self, String> {
        only_keys(
            object,
            &["type", "duration_ms", "pattern", "preset", "cancel"],
        )?;
        let duration_ms = optional_u32(object, "duration_ms")?;
        let pattern = match object.get("pattern") {
            None | Some(Value::Null) => None,
            Some(value) => {
                let array = value
                    .as_array()
                    .ok_or_else(|| "vibrate.pattern must be an array of milliseconds".to_string())?;
                if array.is_empty() || array.len() > 16 {
                    return Err("vibrate.pattern must contain 1 to 16 steps".to_string());
                }
                let mut steps = Vec::with_capacity(array.len());
                for item in array {
                    let step = item
                        .as_u64()
                        .filter(|step| (1..=5000).contains(step))
                        .ok_or_else(|| {
                            "each vibrate.pattern step must be an integer between 1 and 5000 ms"
                                .to_string()
                        })?;
                    steps.push(step as u32);
                }
                Some(steps)
            }
        };
        let preset = match object.get("preset") {
            None | Some(Value::Null) => None,
            Some(value) => {
                let name = value
                    .as_str()
                    .ok_or_else(|| "vibrate.preset must be a string".to_string())?;
                if !matches!(name, "click" | "double_click" | "heavy" | "alert" | "tick") {
                    return Err(
                        "vibrate.preset must be one of click, double_click, heavy, alert, tick"
                            .to_string(),
                    );
                }
                Some(name.to_string())
            }
        };
        let cancel = match object.get("cancel") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(value)) => *value,
            Some(_) => return Err("vibrate.cancel must be a boolean".to_string()),
        };
        let modes = [
            duration_ms.is_some(),
            pattern.is_some(),
            preset.is_some(),
            cancel,
        ]
        .iter()
        .filter(|set| **set)
        .count();
        if modes != 1 {
            return Err(
                "vibrate requires exactly one of duration_ms, pattern, preset, or cancel=true"
                    .to_string(),
            );
        }
        if let Some(ms) = duration_ms {
            if !(1..=5000).contains(&ms) {
                return Err("vibrate.duration_ms must be between 1 and 5000".to_string());
            }
        }
        Ok(Self::Vibrate {
            duration_ms,
            pattern,
            preset,
            cancel,
        })
    }

    fn parse_notify(object: &Map<String, Value>) -> Result<Self, String> {
        only_keys(
            object,
            &[
                "type",
                "title",
                "body",
                "icon",
                "source",
                "vibrate",
                "preset",
                "pattern",
                "reminder",
                "events",
                "action_label",
                "action_id",
                "ui",
            ],
        )?;
        let title = optional_text(object, "title")?.unwrap_or_default();
        let body = optional_text(object, "body")?.unwrap_or_default();
        if title.trim().is_empty() && body.trim().is_empty() {
            return Err("notify requires a non-empty title or body".to_string());
        }
        let icon = match object.get("icon") {
            None | Some(Value::Null) => None,
            Some(value) => {
                let path = value
                    .as_str()
                    .ok_or_else(|| "notify.icon must be a string".to_string())?
                    .trim();
                if path.is_empty() {
                    None
                } else {
                    if !path.starts_with('/') {
                        return Err(
                            "notify.icon must be an absolute path on the watch".to_string()
                        );
                    }
                    if path.len() > 160 {
                        return Err("notify.icon path must be at most 160 bytes".to_string());
                    }
                    Some(path.to_string())
                }
            }
        };
        let vibrate = match object.get("vibrate") {
            None | Some(Value::Null) => true,
            Some(Value::Bool(value)) => *value,
            Some(_) => return Err("notify.vibrate must be a boolean".to_string()),
        };
        let preset = match object.get("preset") {
            None | Some(Value::Null) => None,
            Some(value) => {
                let name = value
                    .as_str()
                    .ok_or_else(|| "notify.preset must be a string".to_string())?;
                if !matches!(name, "click" | "double_click" | "heavy" | "alert" | "tick") {
                    return Err(
                        "notify.preset must be one of click, double_click, heavy, alert, tick"
                            .to_string(),
                    );
                }
                Some(name.to_string())
            }
        };
        let pattern = match object.get("pattern") {
            None | Some(Value::Null) => None,
            Some(value) => {
                let array = value
                    .as_array()
                    .ok_or_else(|| "notify.pattern must be an array of milliseconds".to_string())?;
                if array.is_empty() || array.len() > 16 {
                    return Err("notify.pattern must contain 1 to 16 steps".to_string());
                }
                let mut steps = Vec::with_capacity(array.len());
                for item in array {
                    let step = item
                        .as_u64()
                        .filter(|step| (1..=5000).contains(step))
                        .ok_or_else(|| {
                            "each notify.pattern step must be an integer between 1 and 5000 ms"
                                .to_string()
                        })?;
                    steps.push(step as u32);
                }
                Some(steps)
            }
        };
        if preset.is_some() && pattern.is_some() {
            return Err("notify cannot set both preset and pattern".to_string());
        }
        if !vibrate && (preset.is_some() || pattern.is_some()) {
            return Err("notify.preset/pattern require vibrate=true".to_string());
        }
        let source = optional_text(object, "source")?.unwrap_or_else(default_notify_source);
        let source = source.trim();
        if source.is_empty() {
            return Err("notify.source must not be empty".to_string());
        }
        if source.len() > 63 {
            return Err("notify.source must be at most 63 bytes".to_string());
        }
        let boolean = |key: &str| -> Result<bool, String> {
            match object.get(key) {
                None | Some(Value::Null) => Ok(false),
                Some(Value::Bool(value)) => Ok(*value),
                Some(_) => Err(format!("notify.{key} must be a boolean")),
            }
        };
        let reminder = boolean("reminder")?;
        let events = boolean("events")?;
        let action_label = match object.get("action_label") {
            None | Some(Value::Null) => None,
            Some(Value::String(value)) => {
                let value = value.trim();
                if value.is_empty() {
                    None
                } else {
                    if value.len() > 23 {
                        return Err("notify.action_label must be at most 23 bytes".to_string());
                    }
                    Some(value.to_string())
                }
            }
            Some(_) => return Err("notify.action_label must be a string".to_string()),
        };
        let mut action_id = match object.get("action_id") {
            None | Some(Value::Null) => None,
            Some(Value::String(value)) => {
                let value = value.trim();
                if value.is_empty() {
                    None
                } else {
                    Some(value.to_string())
                }
            }
            Some(Value::Number(value)) => value.as_u64().map(|number| number.to_string()),
            Some(_) => return Err("notify.action_id must be a decimal string or integer".to_string()),
        };
        if let Some(value) = &action_id {
            if value.parse::<u32>().is_err() {
                return Err("notify.action_id must be an unsigned 32-bit decimal value".to_string());
            }
        }
        if events {
            if action_label.is_none() {
                return Err("notify.events requires a non-empty action_label".to_string());
            }
            if action_id.is_none() {
                action_id = Some("1".to_string());
            }
        } else if action_label.is_some() || action_id.is_some() {
            return Err("notify.action_label/action_id require events=true".to_string());
        }
        let ui = match optional_u32(object, "ui")? {
            None => None,
            Some(value) => Some(parse_ui_id(value)?),
        };
        if ui.is_some() && !events {
            return Err("notify.ui requires events=true".to_string());
        }
        Ok(Self::Notify {
            title: truncate_utf8(&title, 63),
            body: truncate_utf8(&body, 255),
            icon,
            source: source.to_string(),
            vibrate,
            preset,
            pattern,
            reminder,
            events,
            action_label,
            action_id,
            ui,
        })
    }

    fn parse_ui_store(object: &Map<String, Value>) -> Result<Self, String> {
        only_keys(object, &["type", "id", "persist", "document"])?;
        let id = parse_ui_id(require_u32(object, "id")?)?;
        let persist = match object.get("persist") {
            None | Some(Value::Null) => true,
            Some(Value::Bool(value)) => *value,
            Some(_) => return Err("ui_store.persist must be a boolean".to_string()),
        };
        let document = match object.get("document") {
            Some(Value::String(text)) => serde_json::from_str::<Value>(text)
                .map_err(|error| format!("ui_store.document is not valid JSON: {error}"))?,
            Some(value @ Value::Object(_)) => value.clone(),
            _ => return Err("ui_store.document must be a JSON object or string".to_string()),
        };
        let prepared = prepare_ui_document(id, persist, &document)?;
        let document = serde_json::from_str::<Value>(&prepared.json)
            .map_err(|error| format!("ui_store.document normalization failed: {error}"))?;
        Ok(Self::UiStore {
            id,
            persist,
            document,
        })
    }

    /// Build the `kairo_probe` command text sent over CanopusConnect.
    pub fn command_text(&self) -> String {
        match self {
            Self::Vibrate {
                duration_ms: Some(ms),
                ..
            } => format!("HAPTIC_VIBRATE duration={ms}"),
            Self::Vibrate {
                pattern: Some(pattern),
                ..
            } => format!(
                "HAPTIC_PATTERN pattern={}",
                pattern
                    .iter()
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join(",")
            ),
            Self::Vibrate {
                preset: Some(preset),
                ..
            } => format!("HAPTIC_PRESET preset={preset}"),
            Self::Vibrate { .. } => "HAPTIC_CANCEL".to_string(),
            Self::Notify {
                title,
                body,
                icon,
                source,
                vibrate,
                preset,
                pattern,
                reminder,
                events,
                action_label,
                action_id,
                ui,
            } => {
                let mut command = format!(
                    "NOTIFY title={} body={}",
                    base64_encode(title.as_bytes()),
                    base64_encode(body.as_bytes())
                );
                if let Some(icon) = icon {
                    command.push_str(" icon=");
                    command.push_str(&base64_encode(icon.as_bytes()));
                }
                command.push_str(" source=");
                command.push_str(&base64_encode(source.as_bytes()));
                command.push_str(if *vibrate {
                    " vibrate=1"
                } else {
                    " vibrate=0"
                });
                if let Some(preset) = preset {
                    command.push_str(" preset=");
                    command.push_str(preset);
                }
                if let Some(pattern) = pattern {
                    command.push_str(" pattern=");
                    command.push_str(
                        &pattern
                            .iter()
                            .map(u32::to_string)
                            .collect::<Vec<_>>()
                            .join(","),
                    );
                }
                if *reminder {
                    command.push_str(" reminder=1");
                }
                if *events {
                    command.push_str(" events=1");
                    if let Some(label) = action_label {
                        command.push_str(" action_label=");
                        command.push_str(&base64_encode(label.as_bytes()));
                    }
                    if let Some(id) = action_id {
                        command.push_str(" action_id=");
                        command.push_str(id);
                    }
                }
                if let Some(ui) = ui {
                    command.push_str(" ui=");
                    command.push_str(&ui.to_string());
                }
                command
            }
            Self::UiStore {
                id,
                persist,
                document,
            } => format!(
                "UI_STORE id={id} persist={} bytes={}",
                u8::from(*persist),
                document.to_string().len()
            ),
            Self::UiDelete { id } => format!("UI_DELETE id={id}"),
            Self::UiOpen { id } => format!("UI_OPEN id={id}"),
            Self::UiFill { id, values } => format!(
                "UI_FILL id={id} bytes={}",
                values.to_string().len()
            ),
            Self::Brightness { percent } => format!("DISPLAY_BRIGHTNESS percent={percent}"),
            Self::DisplayWake => "DISPLAY_WAKE".to_string(),
            Self::Wakelock { acquire: true } => "DISPLAY_WAKELOCK_ACQUIRE".to_string(),
            Self::Wakelock { acquire: false } => "DISPLAY_WAKELOCK_RELEASE".to_string(),
            Self::DisplayInfo => "DISPLAY_STATE".to_string(),
            Self::SystemInfo => "SYSTEM_INFO".to_string(),
            Self::DeviceCaps => "DEVICE_CAPS".to_string(),
        }
    }

    fn reply_prefix(&self) -> &'static str {
        match self {
            Self::Vibrate { .. } => "HAPTIC_OK",
            Self::Notify { .. } => "NOTIFY_OK",
            Self::UiStore { .. }
            | Self::UiDelete { .. }
            | Self::UiOpen { .. }
            | Self::UiFill { .. } => "KUI",
            Self::Brightness { .. } | Self::DisplayWake => "DISPLAY_OK",
            Self::Wakelock { .. } => "WAKELOCK_OK",
            Self::DisplayInfo => "DISPLAY_STATE",
            Self::SystemInfo => "SYSTEM_INFO",
            Self::DeviceCaps => "DEVICE_CAPS",
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Self::Vibrate { .. } => "vibrate",
            Self::Notify { .. } => "notify",
            Self::UiStore { .. } => "ui_store",
            Self::UiDelete { .. } => "ui_delete",
            Self::UiOpen { .. } => "ui_open",
            Self::UiFill { .. } => "ui_fill",
            Self::Brightness { .. } => "brightness",
            Self::DisplayWake => "display_wake",
            Self::Wakelock { .. } => "wakelock",
            Self::DisplayInfo => "display_info",
            Self::SystemInfo => "system_info",
            Self::DeviceCaps => "device_caps",
        }
    }
}

fn parse_ui_id(value: u32) -> Result<u8, String> {
    if (1..=255).contains(&value) {
        Ok(value as u8)
    } else {
        Err("ui template id must be between 1 and 255".to_string())
    }
}

fn only_keys(object: &Map<String, Value>, allowed: &[&str]) -> Result<(), String> {
    for key in object.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(format!("unexpected field {key:?} in device action"));
        }
    }
    Ok(())
}

fn optional_u32(object: &Map<String, Value>, key: &str) -> Result<Option<u32>, String> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_u64()
            .and_then(|number| u32::try_from(number).ok())
            .map(Some)
            .ok_or_else(|| format!("{key} must be a non-negative integer")),
    }
}

fn require_u32(object: &Map<String, Value>, key: &str) -> Result<u32, String> {
    optional_u32(object, key)?.ok_or_else(|| format!("{key} is required"))
}

fn optional_text(object: &Map<String, Value>, key: &str) -> Result<Option<String>, String> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_str()
            .map(|text| Some(text.to_string()))
            .ok_or_else(|| format!("{key} must be a string")),
    }
}

fn truncate_utf8(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
}

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    let mut index = 0;
    while index < bytes.len() {
        let first = bytes[index] as u32;
        let second = bytes.get(index + 1).copied().unwrap_or(0) as u32;
        let third = bytes.get(index + 2).copied().unwrap_or(0) as u32;
        let triple = (first << 16) | (second << 8) | third;
        let remaining = bytes.len() - index;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        out.push(if remaining > 1 {
            TABLE[((triple >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        out.push(if remaining > 2 {
            TABLE[(triple & 0x3f) as usize] as char
        } else {
            '='
        });
        index += 3;
    }
    out
}

fn base64_decode(text: &str) -> Option<Vec<u8>> {
    fn value(byte: u8) -> Option<u32> {
        match byte {
            b'A'..=b'Z' => Some((byte - b'A') as u32),
            b'a'..=b'z' => Some((byte - b'a') as u32 + 26),
            b'0'..=b'9' => Some((byte - b'0') as u32 + 52),
            b'+' | b'-' => Some(62),
            b'/' | b'_' => Some(63),
            _ => None,
        }
    }
    let mut out = Vec::new();
    let mut acc = 0u32;
    let mut bits = 0u32;
    for byte in text.bytes() {
        if byte == b'=' {
            break;
        }
        let digit = value(byte)?;
        acc = (acc << 6) | digit;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((acc >> bits) & 0xff) as u8);
        }
    }
    Some(out)
}

#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DeviceResult {
    pub id: String,
    pub action: Option<DeviceAction>,
    pub action_type: String,
    pub ok: bool,
    pub error: Option<String>,
    pub data: Option<Value>,
    pub raw: Option<String>,
    pub started_at_ms: i64,
    pub completed_at_ms: i64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceSnapshot {
    pub authenticated: bool,
    pub busy: bool,
    pub active_id: Option<String>,
    pub active_action: Option<String>,
    pub queued: usize,
    pub capabilities: DeviceCapabilities,
    pub last_result: Option<DeviceResult>,
    pub results: Vec<DeviceResult>,
    pub events: Vec<DeviceEvent>,
    pub status: String,
}

#[derive(Clone)]
struct QueuedAction {
    id: String,
    action: DeviceAction,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeviceFrame {
    Text(String),
    Binary(Vec<u8>),
}

struct ActiveAction {
    id: String,
    action: DeviceAction,
    command_text: String,
    pending_frames: VecDeque<DeviceFrame>,
    ui_reply: Option<(u8, u8)>,
    started_at_ms: u64,
}

pub struct DeviceRuntime {
    authenticated: bool,
    capabilities: DeviceCapabilities,
    queue: VecDeque<QueuedAction>,
    active: Option<ActiveAction>,
    results: VecDeque<DeviceResult>,
    events: VecDeque<DeviceEvent>,
    next_id: u64,
    next_event_sequence: u64,
    next_kui_seq: u8,
}

impl Default for DeviceRuntime {
    fn default() -> Self {
        Self::new()
    }
}

impl DeviceRuntime {
    pub fn new() -> Self {
        Self {
            authenticated: false,
            capabilities: DeviceCapabilities::default(),
            queue: VecDeque::new(),
            active: None,
            results: VecDeque::new(),
            events: VecDeque::new(),
            next_id: 1,
            next_event_sequence: 1,
            next_kui_seq: 0,
        }
    }

    pub fn on_authenticated(&mut self, now_ms: u64) {
        self.authenticated = true;
        self.queue.clear();
        self.active = None;
        // Query hardware capabilities once per authenticated session so the
        // clients can render only the actions this firmware actually offers.
        let _ = self.enqueue_action(DeviceAction::DeviceCaps, now_ms);
    }

    pub fn on_disconnected(&mut self, now_ms: u64) {
        self.authenticated = false;
        if let Some(active) = self.active.take() {
            self.push_result(DeviceResult {
                id: active.id,
                action: Some(active.action.clone()),
                action_type: active.action.kind().to_string(),
                ok: false,
                error: Some("disconnected".to_string()),
                data: None,
                raw: None,
                started_at_ms: active.started_at_ms as i64,
                completed_at_ms: now_ms as i64,
            });
        }
        self.queue.clear();
    }

    pub fn on_capture_send_failed(&mut self, error: &str, now_ms: u64) {
        if let Some(active) = self.active.take() {
            self.push_result(DeviceResult {
                id: active.id,
                action: Some(active.action.clone()),
                action_type: active.action.kind().to_string(),
                ok: false,
                error: Some(format!("send_failed: {error}")),
                data: None,
                raw: None,
                started_at_ms: active.started_at_ms as i64,
                completed_at_ms: now_ms as i64,
            });
        }
    }

    pub fn enqueue_json(&mut self, action_json: &str, now_ms: u64) -> Result<String, String> {
        let value: Value =
            serde_json::from_str(action_json).map_err(|error| format!("invalid JSON: {error}"))?;
        let action = DeviceAction::parse(&value)?;
        self.enqueue_action(action, now_ms)
    }

    pub fn enqueue_action(&mut self, action: DeviceAction, _now_ms: u64) -> Result<String, String> {
        if let DeviceAction::Notify {
            events,
            ui,
            ..
        } = &action
        {
            if *events && self.capabilities.known && !self.capabilities.notification_events {
                return Err("notify events are not supported by the connected device".to_string());
            }
            if ui.is_some() && self.capabilities.known && !self.capabilities.ui {
                return Err("custom UI pages are not supported by the connected device".to_string());
            }
        }
        if matches!(
            action,
            DeviceAction::UiStore { .. }
                | DeviceAction::UiDelete { .. }
                | DeviceAction::UiOpen { .. }
                | DeviceAction::UiFill { .. }
        ) && self.capabilities.known
            && !self.capabilities.ui
        {
            return Err("custom UI pages are not supported by the connected device".to_string());
        }
        if let DeviceAction::UiStore { document, .. } = &action {
            if self.capabilities.known {
                if !self.capabilities.ui_state && document_uses_state_bindings(document) {
                    return Err(
                        "ui state bindings require watch capability ui_state; update watch firmware"
                            .to_string(),
                    );
                }
                if !self.capabilities.ui_color && document_uses_color_fields(document) {
                    return Err(
                        "ui color styling requires watch capability ui_color; update watch firmware"
                            .to_string(),
                    );
                }
                let bytes = document.to_string().len();
                if bytes > self.capabilities.ui_max_bytes {
                    return Err(format!(
                        "ui document is {bytes} bytes; device maximum is {} bytes",
                        self.capabilities.ui_max_bytes
                    ));
                }
            }
        }
        if let DeviceAction::UiFill { id, values } = &action {
            let prepared = prepare_ui_fill(*id, values)?;
            if self.capabilities.known {
                if !self.capabilities.ui_fill {
                    return Err(
                        "ui fill updates are not supported by the connected device".to_string()
                    );
                }
                if prepared.json.len() > self.capabilities.ui_fill_max_bytes {
                    return Err(format!(
                        "ui fill payload is {} bytes; device maximum is {} bytes",
                        prepared.json.len(),
                        self.capabilities.ui_fill_max_bytes
                    ));
                }
                let typed = values
                    .as_object()
                    .is_some_and(|object| object.values().any(|value| !value.is_string()));
                if typed && !self.capabilities.ui_state {
                    return Err(
                        "typed ui fill values require watch capability ui_state; update watch firmware"
                            .to_string(),
                    );
                }
            }
        }
        let id = format!("dev_{}", self.next_id);
        self.next_id += 1;
        self.queue.push_back(QueuedAction {
            id: id.clone(),
            action,
        });
        Ok(id)
    }

    pub fn has_queued(&self) -> bool {
        !self.queue.is_empty()
    }

    pub fn has_work(&self) -> bool {
        self.active.is_some() || !self.queue.is_empty()
    }

    pub fn is_active(&self) -> bool {
        self.active.is_some()
    }

    fn allocate_kui_seq(&mut self) -> u8 {
        self.next_kui_seq = self.next_kui_seq.wrapping_add(1);
        if self.next_kui_seq == 0 {
            self.next_kui_seq = 1;
        }
        self.next_kui_seq
    }

    /// Return the next wire frame for the active action, promoting the next
    /// queued action when nothing is active. Multi-frame KUI uploads stream
    /// one frame per caller round-trip; text actions and UI control frames
    /// finish only after their matching reply arrives.
    pub fn next_frame_to_send(&mut self, now_ms: u64) -> Option<(Option<String>, DeviceFrame)> {
        if let Some(active) = self.active.as_mut() {
            if let Some(frame) = active.pending_frames.pop_front() {
                return Some((None, frame));
            }
            return None;
        }
        let next = self.queue.pop_front()?;
        let (command_text, frames, ui_reply) = match &next.action {
            DeviceAction::UiStore {
                id,
                persist,
                document,
            } => {
                let seq = self.allocate_kui_seq();
                match prepare_ui_document(*id, *persist, document) {
                    Ok(prepared) => {
                        let frames = build_store_frames(seq, &prepared)
                            .into_iter()
                            .map(DeviceFrame::Binary)
                            .collect::<VecDeque<_>>();
                        (
                            format!("UI_STORE id={id} bytes={}", prepared.json.len()),
                            frames,
                            Some((seq, *id)),
                        )
                    }
                    Err(error) => {
                        self.push_result(DeviceResult {
                            id: next.id,
                            action: Some(next.action),
                            action_type: "ui_store".to_string(),
                            ok: false,
                            error: Some(error),
                            data: None,
                            raw: None,
                            started_at_ms: now_ms as i64,
                            completed_at_ms: now_ms as i64,
                        });
                        return self.next_frame_to_send(now_ms);
                    }
                }
            }
            DeviceAction::UiDelete { id } => {
                let seq = self.allocate_kui_seq();
                (
                    format!("UI_DELETE id={id}"),
                    VecDeque::from([DeviceFrame::Binary(build_delete_frame(seq, *id))]),
                    Some((seq, *id)),
                )
            }
            DeviceAction::UiOpen { id } => {
                let seq = self.allocate_kui_seq();
                (
                    format!("UI_OPEN id={id}"),
                    VecDeque::from([DeviceFrame::Binary(build_open_frame(seq, *id))]),
                    Some((seq, *id)),
                )
            }
            DeviceAction::UiFill { id, values } => {
                let seq = self.allocate_kui_seq();
                match prepare_ui_fill(*id, values) {
                    Ok(prepared) => {
                        let frames = build_fill_frames(seq, &prepared)
                            .into_iter()
                            .map(DeviceFrame::Binary)
                            .collect::<VecDeque<_>>();
                        (
                            format!("UI_FILL id={id} bytes={}", prepared.json.len()),
                            frames,
                            Some((seq, *id)),
                        )
                    }
                    Err(error) => {
                        self.push_result(DeviceResult {
                            id: next.id,
                            action: Some(next.action),
                            action_type: "ui_fill".to_string(),
                            ok: false,
                            error: Some(error),
                            data: None,
                            raw: None,
                            started_at_ms: now_ms as i64,
                            completed_at_ms: now_ms as i64,
                        });
                        return self.next_frame_to_send(now_ms);
                    }
                }
            }
            _ => {
                let text = next.action.command_text();
                (
                    text.clone(),
                    VecDeque::from([DeviceFrame::Text(text)]),
                    None,
                )
            }
        };
        let mut frames = frames;
        let first = frames.pop_front()?;
        let id = next.id.clone();
        self.active = Some(ActiveAction {
            id: id.clone(),
            action: next.action,
            command_text,
            pending_frames: frames,
            ui_reply,
            started_at_ms: 0,
        });
        Some((Some(id), first))
    }

    /// Text-only helper retained for callers that predate binary KUI frames.
    /// The timeout only starts once [`mark_sent`] is called.
    pub fn take_next(&mut self, now_ms: u64) -> Option<(String, String)> {
        if self.active.is_some() {
            return None;
        }
        let (id, frame) = self.next_frame_to_send(now_ms)?;
        let id = id?;
        match frame {
            DeviceFrame::Text(text) => Some((id, text)),
            DeviceFrame::Binary(_) => self
                .active
                .as_ref()
                .map(|active| (id, active.command_text.clone())),
        }
    }

    pub fn mark_sent(&mut self, id: &str, now_ms: u64) {
        if let Some(active) = self.active.as_mut() {
            if active.id == id && active.started_at_ms == 0 {
                active.started_at_ms = now_ms;
            }
        }
    }

    pub fn active_id(&self) -> Option<String> {
        self.active.as_ref().map(|active| active.id.clone())
    }

    pub fn active_command_text(&self) -> Option<&str> {
        self.active
            .as_ref()
            .map(|active| active.command_text.as_str())
    }

    pub fn on_tick(&mut self, now_ms: u64) {
        let timed_out = self.active.as_ref().is_some_and(|active| {
            active.started_at_ms > 0
                && now_ms.saturating_sub(active.started_at_ms) > DEVICE_REPLY_TIMEOUT_MS
        });
        if timed_out {
            self.fail_active("timeout", now_ms, None);
        }
    }

    fn fail_active(&mut self, error: &str, now_ms: u64, raw: Option<String>) {
        if let Some(active) = self.active.take() {
            self.push_result(DeviceResult {
                id: active.id,
                action: Some(active.action.clone()),
                action_type: active.action.kind().to_string(),
                ok: false,
                error: Some(error.to_string()),
                data: None,
                raw,
                started_at_ms: active.started_at_ms as i64,
                completed_at_ms: now_ms as i64,
            });
        }
    }

    /// Returns true when the text belongs to the device action channel (and
    /// therefore must not be fed to the capture parser).
    pub fn handle_reply(&mut self, text: &str, now_ms: u64) -> bool {
        if text.starts_with("NOTIFY_EVENT") {
            self.handle_notify_event(text, now_ms);
            return true;
        }
        let Some(active) = self.active.as_ref() else {
            return false;
        };
        let expected = active.action.reply_prefix();
        if text.starts_with("ERROR ") {
            let map = parse_tokens(text.trim_start_matches("ERROR ").trim());
            let code = map
                .get("code")
                .and_then(Value::as_str)
                .unwrap_or("device_error");
            let error = match map.get("rc").and_then(Value::as_i64) {
                Some(rc) => format!("{code} (rc={rc})"),
                None => code.to_string(),
            };
            let active = self.active.take().expect("checked above");
            self.push_result(DeviceResult {
                id: active.id,
                action: Some(active.action.clone()),
                action_type: active.action.kind().to_string(),
                ok: false,
                error: Some(error),
                data: None,
                raw: Some(text.to_string()),
                started_at_ms: active.started_at_ms as i64,
                completed_at_ms: now_ms as i64,
            });
            return true;
        }
        if !text.starts_with(expected) {
            return false;
        }
        let active = self.active.take().expect("checked above");
        let mut data = parse_tokens(text);
        if let Some(head) = text.split_whitespace().next() {
            data.entry("reply".to_string())
                .or_insert_with(|| Value::String(head.to_string()));
        }
        if matches!(active.action, DeviceAction::SystemInfo) {
            if let Some(encoded) = data.remove("model_b64") {
                let decoded = encoded
                    .as_str()
                    .and_then(base64_decode)
                    .and_then(|bytes| String::from_utf8(bytes).ok())
                    .unwrap_or_default();
                data.insert("model".to_string(), Value::String(decoded));
            }
            if let Some(encoded) = data.remove("firmware_b64") {
                let decoded = encoded
                    .as_str()
                    .and_then(base64_decode)
                    .and_then(|bytes| String::from_utf8(bytes).ok())
                    .unwrap_or_default();
                data.insert("firmware".to_string(), Value::String(decoded));
            }
        }
        if matches!(active.action, DeviceAction::DeviceCaps) {
            self.apply_capabilities(&data);
            let flags = [
                "haptics",
                "pattern",
                "preset",
                "cancel",
                "notify",
                "notify_icon",
                "notify_events",
                "notify_actions",
                "ui",
                "ui_fill",
                "ui_state",
                "ui_color",
                "display",
                "brightness",
                "wake",
                "wakelock",
                "system",
            ];
            for key in flags {
                if let Some(value) = data.get(key).and_then(Value::as_i64) {
                    data.insert(key.to_string(), Value::Bool(value != 0));
                }
            }
        }
        let data = Some(Value::Object(data));
        self.push_result(DeviceResult {
            id: active.id,
            action: Some(active.action.clone()),
            action_type: active.action.kind().to_string(),
            ok: true,
            error: None,
            data,
            raw: Some(text.to_string()),
            started_at_ms: active.started_at_ms as i64,
            completed_at_ms: now_ms as i64,
        });
        true
    }

    /// Returns true when the binary payload is a KUI reply for the device
    /// action channel. Stale or malformed KUI replies are still swallowed so
    /// they never reach the sensor capture decoder.
    pub fn handle_binary_reply(&mut self, bytes: &[u8], now_ms: u64) -> bool {
        let Some(reply) = parse_reply(bytes) else {
            return false;
        };
        let Some(expected) = self.active.as_ref().and_then(|active| active.ui_reply) else {
            return true;
        };
        if expected != (reply.seq, reply.id) {
            return true;
        }
        let active = self.active.take().expect("checked above");
        let ok = reply.code == custom_ui::KUI_OK;
        let data = json!({
            "id": reply.id,
            "seq": reply.seq,
            "code": reply.code,
            "hash": reply.hash,
            "kind": kui_error_name(reply.code),
        });
        self.push_result(DeviceResult {
            id: active.id,
            action: Some(active.action.clone()),
            action_type: active.action.kind().to_string(),
            ok,
            error: if ok {
                None
            } else {
                Some(format!("kui_error_{}: {}", reply.code, kui_error_name(reply.code)))
            },
            data: Some(data),
            raw: None,
            started_at_ms: active.started_at_ms as i64,
            completed_at_ms: now_ms as i64,
        });
        true
    }

    fn apply_capabilities(&mut self, data: &Map<String, Value>) {
        let flag = |key: &str| {
            data.get(key).is_some_and(|value| {
                value
                    .as_bool()
                    .unwrap_or_else(|| value.as_i64().unwrap_or(0) != 0)
            })
        };
        let number = |key: &str| data.get(key).and_then(Value::as_u64);
        let caps = &mut self.capabilities;
        caps.known = true;
        caps.haptics = flag("haptics");
        caps.patterns = flag("pattern");
        caps.presets = flag("preset");
        caps.cancel_haptics = flag("cancel");
        caps.notifications = flag("notify");
        caps.notification_icons = flag("notify_icon");
        caps.notification_events = flag("notify_events");
        caps.notification_actions = flag("notify_actions");
        caps.ui = flag("ui");
        caps.ui_fill = flag("ui_fill");
        caps.ui_state = flag("ui_state");
        caps.ui_color = flag("ui_color");
        caps.display = flag("display");
        caps.brightness = flag("brightness");
        caps.wake = flag("wake");
        caps.wakelock = flag("wakelock");
        caps.system = flag("system");
        if let Some(max) = number("max_vibrate_ms") {
            caps.max_vibrate_ms = max as u32;
        }
        if let Some(max) = number("max_pattern") {
            caps.max_pattern_steps = max as usize;
        }
        if let Some(max) = number("title_max") {
            caps.title_max_bytes = max as usize;
        }
        if let Some(max) = number("body_max") {
            caps.body_max_bytes = max as usize;
        }
        if let Some(max) = number("notify_source_max") {
            caps.source_max_bytes = max as usize;
        }
        if let Some(max) = number("notify_action_label_max") {
            caps.action_label_max_bytes = max as usize;
        }
        if let Some(max) = number("ui_max") {
            caps.ui_max_bytes = max as usize;
        }
        if let Some(max) = number("ui_templates") {
            caps.ui_templates = max as usize;
        }
        if let Some(max) = number("ui_volatile") {
            caps.ui_volatile = max as usize;
        } else if caps.ui {
            caps.ui_volatile = UI_MAX_VOLATILE_SLOTS;
        }
        if let Some(max) = number("ui_fill_max") {
            caps.ui_fill_max_bytes = max as usize;
        }
        if caps.ui && caps.ui_templates == 0 {
            caps.ui_templates = UI_MAX_PERSIST_SLOTS;
        }
    }

    fn handle_notify_event(&mut self, text: &str, now_ms: u64) {
        let data = parse_tokens(text);
        let Some(kind) = data.get("kind").and_then(Value::as_str) else {
            return;
        };
        if !matches!(kind, "open" | "destroy" | "action" | "ui") {
            return;
        }
        let Some(notification_id) = data.get("id").and_then(Value::as_u64) else {
            return;
        };
        let action_id = if matches!(kind, "action" | "ui") {
            data.get("action")
                .and_then(Value::as_u64)
                .map(|value| value.to_string())
        } else {
            None
        };
        let sequence = self.next_event_sequence;
        self.next_event_sequence += 1;
        self.events.push_back(DeviceEvent {
            sequence,
            kind: kind.to_string(),
            notification_id: notification_id.min(u32::MAX as u64) as u32,
            action_id,
            at_ms: now_ms as i64,
        });
        while self.events.len() > RESULT_HISTORY_LIMIT {
            self.events.pop_front();
        }
    }

    fn push_result(&mut self, result: DeviceResult) {
        self.results.push_back(result);
        while self.results.len() > RESULT_HISTORY_LIMIT {
            self.results.pop_front();
        }
    }

    pub fn poll(&self, id: &str) -> Option<DeviceResult> {
        self.results.iter().find(|result| result.id == id).cloned()
    }

    pub fn snapshot(&self) -> DeviceSnapshot {
        let status = if !self.authenticated {
            "disconnected"
        } else if self.active.is_some() {
            "busy"
        } else if !self.queue.is_empty() {
            "queued"
        } else {
            "idle"
        };
        DeviceSnapshot {
            authenticated: self.authenticated,
            busy: self.has_work(),
            active_id: self.active.as_ref().map(|active| active.id.clone()),
            active_action: self
                .active
                .as_ref()
                .map(|active| active.action.kind().to_string()),
            queued: self.queue.len(),
            capabilities: self.capabilities.clone(),
            last_result: self.results.back().cloned(),
            results: self.results.iter().cloned().collect(),
            events: self.events.iter().cloned().collect(),
            status: status.to_string(),
        }
    }
}

fn parse_tokens(text: &str) -> Map<String, Value> {
    let mut out = Map::new();
    for token in text.split_whitespace() {
        let Some((key, raw)) = token.split_once('=') else {
            continue;
        };
        if key.is_empty() || raw.is_empty() {
            continue;
        }
        let value = if let Ok(number) = raw.parse::<i64>() {
            Value::from(number)
        } else {
            Value::String(raw.to_string())
        };
        out.insert(key.to_string(), value);
    }
    out
}

/// Build a snapshot of a standalone action (used by tests and clients that
/// only need the normalized JSON shape).
pub fn normalized_action_json(action_json: &str) -> Result<Value, String> {
    let value: Value =
        serde_json::from_str(action_json).map_err(|error| format!("invalid JSON: {error}"))?;
    let action = DeviceAction::parse(&value)?;
    serde_json::to_value(&action).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn vibrate_encodes_all_modes_and_rejects_ambiguity() {
        let duration = DeviceAction::parse(&json!({"type": "vibrate", "duration_ms": 250}))
            .expect("duration");
        assert_eq!(duration.command_text(), "HAPTIC_VIBRATE duration=250");
        let pattern = DeviceAction::parse(&json!({"type": "vibrate", "pattern": [100, 80, 200]}))
            .expect("pattern");
        assert_eq!(pattern.command_text(), "HAPTIC_PATTERN pattern=100,80,200");
        let preset = DeviceAction::parse(&json!({"type": "haptic", "preset": "double_click"}))
            .expect("preset");
        assert_eq!(preset.command_text(), "HAPTIC_PRESET preset=double_click");
        let cancel = DeviceAction::parse(&json!({"type": "vibrate", "cancel": true}))
            .expect("cancel");
        assert_eq!(cancel.command_text(), "HAPTIC_CANCEL");
        assert!(DeviceAction::parse(
            &json!({"type": "vibrate", "duration_ms": 100, "preset": "click"})
        )
        .is_err());
        assert!(DeviceAction::parse(&json!({"type": "vibrate", "duration_ms": 6000})).is_err());
        assert!(DeviceAction::parse(&json!({"type": "vibrate", "pattern": []})).is_err());
    }

    #[test]
    fn notify_encodes_base64_and_truncates_on_char_boundary() {
        let long_title = "a".repeat(80);
        let action = DeviceAction::parse(&json!({
            "type": "notify",
            "title": long_title,
            "body": "你好",
            "icon": "/apps/kairo/icon.bin",
            "vibrate": false
        }))
        .expect("notify");
        let text = action.command_text();
        assert!(text.starts_with("NOTIFY title="));
        assert!(text.contains(&format!("body={}", base64_encode("你好".as_bytes()))));
        assert!(text.contains(&format!("icon={}", base64_encode(b"/apps/kairo/icon.bin"))));
        assert!(text.ends_with(" vibrate=0"));
        let DeviceAction::Notify { title, .. } = action else {
            panic!("expected notify");
        };
        assert_eq!(title.len(), 63);
        assert!(DeviceAction::parse(&json!({"type": "notify", "title": "x", "icon": "rel.bin"})).is_err());
        assert!(DeviceAction::parse(&json!({"type": "notify"})).is_err());

        let preset = DeviceAction::parse(&json!({
            "type": "notify", "title": "T", "body": "B", "preset": "double_click"
        }))
        .expect("notify preset");
        assert!(preset.command_text().ends_with(" vibrate=1 preset=double_click"));
        let pattern = DeviceAction::parse(&json!({
            "type": "notify", "title": "T", "body": "B", "pattern": [100, 80, 200]
        }))
        .expect("notify pattern");
        assert!(pattern.command_text().ends_with(" vibrate=1 pattern=100,80,200"));
        assert!(DeviceAction::parse(&json!({
            "type": "notify", "title": "T", "preset": "click", "pattern": [10]
        }))
        .is_err());
        assert!(DeviceAction::parse(&json!({
            "type": "notify", "title": "T", "vibrate": false, "preset": "click"
        }))
        .is_err());
        assert!(DeviceAction::parse(&json!({
            "type": "notify", "title": "T", "preset": "warp"
        }))
        .is_err());
    }

    #[test]
    fn display_wakelock_and_query_commands_encode() {
        assert_eq!(
            DeviceAction::parse(&json!({"type": "display_brightness", "percent": 42}))
                .unwrap()
                .command_text(),
            "DISPLAY_BRIGHTNESS percent=42"
        );
        assert_eq!(
            DeviceAction::parse(&json!({"type": "display_wake"}))
                .unwrap()
                .command_text(),
            "DISPLAY_WAKE"
        );
        assert_eq!(
            DeviceAction::parse(&json!({"type": "wakelock", "acquire": true}))
                .unwrap()
                .command_text(),
            "DISPLAY_WAKELOCK_ACQUIRE"
        );
        assert_eq!(
            DeviceAction::parse(&json!({"type": "wakelock", "operation": "release"}))
                .unwrap()
                .command_text(),
            "DISPLAY_WAKELOCK_RELEASE"
        );
        assert_eq!(
            DeviceAction::parse(&json!({"type": "display_info"}))
                .unwrap()
                .command_text(),
            "DISPLAY_STATE"
        );
        assert_eq!(
            DeviceAction::parse(&json!({"type": "system_info"}))
                .unwrap()
                .command_text(),
            "SYSTEM_INFO"
        );
        assert_eq!(
            DeviceAction::parse(&json!({"type": "device_caps"}))
                .unwrap()
                .command_text(),
            "DEVICE_CAPS"
        );
        assert!(DeviceAction::parse(&json!({"type": "brightness", "percent": 101})).is_err());
    }

    #[test]
    fn runtime_encodes_queues_parses_replies_and_times_out() {
        let mut runtime = DeviceRuntime::new();
        runtime.on_authenticated(1000);
        let (id, command) = runtime.take_next(1000).expect("caps command");
        assert_eq!(command, "DEVICE_CAPS");
        runtime.mark_sent(&id, 1000);
        assert!(runtime.handle_reply(
            "DEVICE_CAPS haptics=1 pattern=1 preset=1 cancel=1 notify=1 notify_icon=1 notify_events=1 notify_actions=0 notify_source_max=63 notify_action_label_max=23 display=1 brightness=1 wake=1 wakelock=1 system=1 max_vibrate_ms=5000 max_pattern=16 title_max=63 body_max=255",
            1100
        ));
        let caps = runtime.snapshot().capabilities;
        assert!(caps.known && caps.haptics && caps.notification_icons && caps.wakelock);
        assert!(caps.notification_events && !caps.notification_actions);
        assert_eq!(caps.source_max_bytes, 63);
        assert_eq!(caps.action_label_max_bytes, 23);
        assert_eq!(runtime.poll(&id).unwrap().ok, true);

        let vibrate_id = runtime
            .enqueue_json(r#"{"type":"vibrate","duration_ms":120}"#, 1200)
            .unwrap();
        let (taken, command) = runtime.take_next(1200).unwrap();
        assert_eq!(taken, vibrate_id);
        assert_eq!(command, "HAPTIC_VIBRATE duration=120");
        runtime.mark_sent(&vibrate_id, 1200);
        assert!(runtime.handle_reply("HAPTIC_OK kind=vibrate ms=120", 1300));
        let result = runtime.poll(&vibrate_id).unwrap();
        assert!(result.ok);
        assert_eq!(
            result.data.as_ref().unwrap().get("ms"),
            Some(&Value::from(120))
        );

        let notify_id = runtime
            .enqueue_json(r#"{"type":"notify","title":"Hi","body":"there"}"#, 1400)
            .unwrap();
        let (taken, _) = runtime.take_next(1400).unwrap();
        assert_eq!(taken, notify_id);
        runtime.mark_sent(&notify_id, 1400);
        assert!(runtime.handle_reply("NOTIFY_OK id=258 haptic=played", 1500));
        let notify_result = runtime.poll(&notify_id).unwrap();
        assert!(notify_result.ok);
        assert_eq!(notify_result.data.as_ref().unwrap()["id"], 258);

        let failing_id = runtime
            .enqueue_json(r#"{"type":"display_wake"}"#, 1600)
            .unwrap();
        runtime.take_next(1600);
        runtime.mark_sent(&failing_id, 1600);
        assert!(runtime.handle_reply("ERROR code=display_unsupported rc=-3", 1700));
        let failing = runtime.poll(&failing_id).unwrap();
        assert!(!failing.ok);
        assert_eq!(failing.error.as_deref(), Some("display_unsupported (rc=-3)"));
        assert_eq!(runtime.snapshot().queued, 0);

        let timeout_id = runtime
            .enqueue_json(r#"{"type":"system_info"}"#, 2000)
            .unwrap();
        runtime.take_next(2000);
        runtime.mark_sent(&timeout_id, 2000);
        runtime.on_tick(2000 + DEVICE_REPLY_TIMEOUT_MS + 1);
        let timeout = runtime.poll(&timeout_id).unwrap();
        assert!(!timeout.ok);
        assert_eq!(timeout.error.as_deref(), Some("timeout"));
        assert_eq!(runtime.snapshot().status, "idle");
    }

    #[test]
    fn handles_system_info_base64_and_disconnect_cleanup() {
        let mut runtime = DeviceRuntime::new();
        runtime.on_authenticated(0);
        let (id, _) = runtime.take_next(0).unwrap();
        runtime.mark_sent(&id, 0);
        runtime.handle_reply(
            "DEVICE_CAPS haptics=0 pattern=0 preset=0 cancel=0 notify=0 notify_icon=0 notify_events=0 notify_actions=0 display=0 brightness=0 wake=0 wakelock=0 system=1 max_vibrate_ms=5000 max_pattern=16 title_max=63 body_max=255",
            10,
        );
        assert!(!runtime.snapshot().capabilities.haptics);
        let info_id = runtime
            .enqueue_json(r#"{"type":"system_info"}"#, 20)
            .unwrap();
        runtime.take_next(20);
        runtime.mark_sent(&info_id, 20);
        assert!(runtime.handle_reply(
            "SYSTEM_INFO target=m68 model_b64=TWlCYW5k firmware_b64=MS4w framework=3 battery=80 charging=1 uptime_ms=999",
            30
        ));
        let data = runtime.poll(&info_id).unwrap().data.unwrap();
        assert_eq!(data["model"], "MiBand");
        assert_eq!(data["firmware"], "1.0");
        assert_eq!(data["battery"], 80);

        runtime
            .enqueue_json(r#"{"type":"display_wake"}"#, 40)
            .unwrap();
        runtime.on_disconnected(50);
        assert_eq!(runtime.snapshot().status, "disconnected");
        assert_eq!(runtime.snapshot().queued, 0);
        assert!(runtime.snapshot().capabilities.known);
    }

    #[test]
    fn notify_v2_encodes_options_and_handles_events() {
        let action = DeviceAction::parse(&json!({
            "type": "notify",
            "title": "Build done",
            "body": "OpenCode finished",
            "source": "opencode",
            "reminder": true,
            "events": true,
            "action_label": "Open",
            "action_id": "7",
            "vibrate": false
        }))
        .expect("notify v2");
        let text = action.command_text();
        assert!(text.contains(&format!("source={}", base64_encode(b"opencode"))));
        assert!(text.ends_with(&format!(
            " vibrate=0 reminder=1 events=1 action_label={} action_id=7",
            base64_encode(b"Open")
        )));
        assert!(DeviceAction::parse(&json!({
            "type": "notify", "title": "T", "events": true
        }))
        .is_err());
        assert!(DeviceAction::parse(&json!({
            "type": "notify", "title": "T", "events": true, "action_label": "x", "action_id": "abc"
        }))
        .is_err());
        assert!(DeviceAction::parse(&json!({
            "type": "notify", "title": "T", "action_label": "x"
        }))
        .is_err());

        let mut runtime = DeviceRuntime::new();
        runtime.on_authenticated(0);
        let (caps_id, _) = runtime.take_next(0).unwrap();
        runtime.mark_sent(&caps_id, 0);
        assert!(runtime.handle_reply(
            "DEVICE_CAPS haptics=1 pattern=1 preset=1 cancel=1 notify=1 notify_icon=0 notify_events=0 notify_actions=0 display=1 brightness=1 wake=1 wakelock=1 system=1 max_vibrate_ms=5000 max_pattern=16 title_max=63 body_max=255 notify_source_max=63 notify_action_label_max=23",
            10
        ));
        let error = runtime
            .enqueue_json(r#"{"type":"notify","title":"T","events":true,"action_label":"Open"}"#, 20)
            .unwrap_err();
        assert!(error.contains("not supported"));

        runtime.on_authenticated(30);
        let (caps_id, _) = runtime.take_next(30).unwrap();
        runtime.mark_sent(&caps_id, 30);
        runtime.handle_reply(
            "DEVICE_CAPS haptics=1 pattern=1 preset=1 cancel=1 notify=1 notify_icon=0 notify_events=1 notify_actions=0 display=1 brightness=1 wake=1 wakelock=1 system=1 max_vibrate_ms=5000 max_pattern=16 title_max=63 body_max=255 notify_source_max=63 notify_action_label_max=23",
            40,
        );
        let id = runtime
            .enqueue_json(
                r#"{"type":"notify","title":"T","body":"B","events":true,"action_label":"Open","action_id":7}"#,
                50,
            )
            .unwrap();
        let (taken, command) = runtime.take_next(50).unwrap();
        assert_eq!(taken, id);
        assert!(command.contains(" action_id=7"));
        runtime.mark_sent(&id, 50);
        assert!(runtime.handle_reply("NOTIFY_EVENT kind=open id=258", 60));
        assert!(runtime.handle_reply("NOTIFY_OK id=258 haptic=played", 61));
        assert!(runtime.handle_reply("NOTIFY_EVENT kind=action id=258 action=7", 70));
        assert!(runtime.handle_reply("NOTIFY_EVENT kind=destroy id=258", 80));
        assert!(runtime.handle_reply("NOTIFY_EVENT kind=ui id=5 action=42", 90));
        assert!(runtime.handle_reply("NOTIFY_EVENT kind=ui id=5 action=4294967295", 91));
        assert_eq!(runtime.snapshot().events.len(), 5);
        let events = runtime.snapshot().events;
        assert_eq!(events[0].kind, "open");
        assert_eq!(events[0].notification_id, 258);
        assert_eq!(events[1].kind, "action");
        assert_eq!(events[1].action_id.as_deref(), Some("7"));
        assert_eq!(events[2].kind, "destroy");
        assert_eq!(events[3].kind, "ui");
        assert_eq!(events[3].notification_id, 5);
        assert_eq!(events[3].action_id.as_deref(), Some("42"));
        assert_eq!(events[4].action_id.as_deref(), Some("4294967295"));
        assert_eq!(events[0].sequence, 1);
        assert_eq!(events[4].sequence, 5);
    }

    #[test]
    fn custom_ui_streams_binary_frames_and_parses_kui_replies() {
        let mut runtime = DeviceRuntime::new();
        runtime.on_authenticated(0);
        let (caps_id, _) = runtime.take_next(0).unwrap();
        runtime.mark_sent(&caps_id, 0);
        assert!(runtime.handle_reply(
            "DEVICE_CAPS haptics=1 pattern=1 preset=1 cancel=1 notify=1 notify_icon=1 notify_events=1 notify_actions=1 ui=1 ui_max=2048 ui_templates=8 ui_volatile=4 ui_fill=1 ui_fill_max=512 ui_state=1 ui_color=1 display=1 brightness=1 wake=1 wakelock=1 system=1",
            10
        ));
        let caps = runtime.snapshot().capabilities;
        assert!(caps.ui);
        assert_eq!(caps.ui_templates, 8);
        assert_eq!(caps.ui_volatile, 4);
        assert!(caps.ui_fill);
        assert_eq!(caps.ui_fill_max_bytes, custom_ui::UI_FILL_MAX);
        assert!(caps.ui_state);
        assert_eq!(caps.ui_max_bytes, 2048);

        let store_id = runtime
            .enqueue_json(
                &json!({
                    "type": "ui_store",
                    "id": 5,
                    "persist": true,
                    "document": {
                        "title": "Kairo",
                        "pages": [{
                            "title": "Kairo",
                            "nodes": [
                                {"type": "text", "style": "body", "text": "a".repeat(240)},
                                {"type": "text", "style": "body", "text": "b".repeat(240)},
                                {"type": "status", "label": "状态", "value": "已完成"},
                                {"type": "action", "label": "返回", "action": "close"}
                            ]
                        }]
                    }
                })
                .to_string(),
                20,
            )
            .unwrap();
        let mut frames = Vec::new();
        let mut first_id = None;
        while let Some((id, frame)) = runtime.next_frame_to_send(20) {
            if id.is_some() {
                first_id = id.clone();
            }
            match frame {
                DeviceFrame::Binary(bytes) => frames.push(bytes),
                DeviceFrame::Text(_) => panic!("ui_store must stream binary frames"),
            }
        }
        assert_eq!(first_id.as_deref(), Some(store_id.as_str()));
        assert!(frames.len() >= 2, "multi-chunk upload expected");
        runtime.mark_sent(&store_id, 20);
        let seq = frames[0][4];
        let mut reply = vec![b'K', b'U', b'I', 4, seq, 5, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        // FNV-1a is checked by firmware; the client only decodes code/hash.
        let hash: u32 = 0x1234_5678;
        reply[12..16].copy_from_slice(&hash.to_le_bytes());
        assert!(runtime.handle_binary_reply(&reply, 30));
        let result = runtime.poll(&store_id).unwrap();
        assert!(result.ok, "unexpected error: {:?}", result.error);
        assert_eq!(result.data.unwrap()["hash"], hash as u64);
        assert_eq!(runtime.snapshot().capabilities.ui, true);

        let notify_id = runtime
            .enqueue_json(
                r#"{"type":"notify","title":"Kairo","body":"hi","events":true,"action_label":"打开","ui":5}"#,
                40,
            )
            .unwrap();
        let (taken, command) = runtime.take_next(40).unwrap();
        assert_eq!(taken, notify_id);
        assert!(command.ends_with(" ui=5"));
        assert!(runtime.handle_reply("NOTIFY_OK", 45));

        let open_id = runtime.enqueue_json(r#"{"type":"ui_open","id":5}"#, 50).unwrap();
        let (first, frame) = runtime.next_frame_to_send(50).unwrap();
        assert_eq!(first.as_deref(), Some(open_id.as_str()));
        let DeviceFrame::Binary(open) = frame else {
            panic!("ui_open must be binary");
        };
        assert_eq!(open[3], 3);
        runtime.mark_sent(&open_id, 50);
        let mut reply = vec![b'K', b'U', b'I', 4, open[4], 5, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        reply[10] = 10; // template_not_found
        assert!(runtime.handle_binary_reply(&reply, 60));
        let result = runtime.poll(&open_id).unwrap();
        assert!(!result.ok);
        assert!(result.error.unwrap().contains("template_not_found"));

        let fill_id = runtime
            .enqueue_json(
                r#"{"type":"ui_fill","id":5,"values":{"status":"直播中","title":"OBS"}}"#,
                70,
            )
            .unwrap();
        let (first, frame) = runtime.next_frame_to_send(70).unwrap();
        assert_eq!(first.as_deref(), Some(fill_id.as_str()));
        let DeviceFrame::Binary(fill_frame) = frame else {
            panic!("ui_fill must be binary");
        };
        assert_eq!(&fill_frame[..3], b"KUI");
        assert_eq!(fill_frame[3], 5);
        assert_eq!(fill_frame[5], 5);
        assert!(runtime.next_frame_to_send(70).is_none());
        runtime.mark_sent(&fill_id, 70);
        let mut reply = vec![b'K', b'U', b'I', 4, fill_frame[4], 5, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        reply[12..16].copy_from_slice(&fill_frame[12..16]);
        assert!(runtime.handle_binary_reply(&reply, 80));
        let result = runtime.poll(&fill_id).unwrap();
        assert!(result.ok, "unexpected error: {:?}", result.error);
        assert_eq!(result.action_type, "ui_fill");
        assert_eq!(result.data.unwrap()["hash"], u64::from(u32::from_le_bytes(fill_frame[12..16].try_into().unwrap())));
        assert!(runtime
            .enqueue_json(
                r#"{"type":"ui_fill","id":5,"values":{"status":true,"progress":42}}"#,
                90
            )
            .is_ok());
        assert!(runtime
            .enqueue_json(r#"{"type":"ui_fill","id":5,"values":{"status":1.5}}"#, 90)
            .is_err());
        assert!(runtime
            .enqueue_json(r#"{"type":"ui_fill","id":5,"values":{"status":-1}}"#, 90)
            .is_err());
        assert!(runtime
            .enqueue_json(r#"{"type":"ui_fill","id":5,"values":{"status":1000001}}"#, 90)
            .is_err());
        assert!(runtime
            .enqueue_json(r#"{"type":"ui_fill","id":0,"values":{}}"#, 90)
            .is_err());
    }

    #[test]
    fn typed_ui_requires_ui_state_capability() {
        let mut runtime = DeviceRuntime::new();
        runtime.on_authenticated(0);
        let (caps_id, _) = runtime.take_next(0).unwrap();
        runtime.mark_sent(&caps_id, 0);
        runtime.handle_reply(
            "DEVICE_CAPS haptics=1 ui=1 ui_max=2048 ui_templates=8 ui_volatile=4 ui_fill=1 ui_fill_max=512",
            10,
        );
        let caps = runtime.snapshot().capabilities;
        assert!(caps.known);
        assert!(caps.ui && caps.ui_fill && !caps.ui_state);

        let bound_doc = r#"{"type":"ui_store","id":3,"persist":false,"document":{"version":1,"id":3,"persist":false,"title":"T","pages":[{"title":"T","nodes":[{"type":"switch","label":"触感","checked":"{{dnd}}","action":"vibrate"}]}]}}"#;
        let error = runtime.enqueue_json(bound_doc, 20).unwrap_err();
        assert!(error.contains("ui_state"), "unexpected error: {error}");
        let literal_doc = r#"{"type":"ui_store","id":3,"persist":false,"document":{"version":1,"id":3,"persist":false,"title":"T","pages":[{"title":"T","nodes":[{"type":"switch","label":"触感","checked":true,"action":"vibrate"}]}]}}"#;
        assert!(runtime.enqueue_json(literal_doc, 20).is_ok(), "literal templates remain compatible");

        let typed_error = runtime
            .enqueue_json(r#"{"type":"ui_fill","id":3,"values":{"dnd":true,"progress":42}}"#, 30)
            .unwrap_err();
        assert!(typed_error.contains("ui_state"), "unexpected error: {typed_error}");
        assert!(runtime
            .enqueue_json(r#"{"type":"ui_fill","id":3,"values":{"status":"ok"}}"#, 30)
            .is_ok(), "string fills remain compatible");
    }

    #[test]
    fn color_ui_requires_ui_color_capability() {
        let mut runtime = DeviceRuntime::new();
        runtime.on_authenticated(0);
        let (caps_id, _) = runtime.take_next(0).unwrap();
        runtime.mark_sent(&caps_id, 0);
        runtime.handle_reply(
            "DEVICE_CAPS haptics=1 ui=1 ui_max=2048 ui_templates=8 ui_volatile=4 ui_fill=1 ui_fill_max=512 ui_state=1",
            10,
        );
        assert!(runtime.snapshot().capabilities.ui_state);
        assert!(!runtime.snapshot().capabilities.ui_color);

        let colored_doc = r#"{"type":"ui_store","id":3,"persist":false,"document":{"version":1,"id":3,"persist":false,"title":"T","nodes":[{"type":"tile","label":"麦克风","action":"emit:1","background":"{{mic_color}}"}]}}"#;
        let error = runtime.enqueue_json(colored_doc, 20).unwrap_err();
        assert!(error.contains("ui_color"), "unexpected error: {error}");
        let plain_doc = r#"{"type":"ui_store","id":3,"persist":false,"document":{"version":1,"id":3,"persist":false,"title":"T","nodes":[{"type":"tile","label":"麦克风","action":"emit:1"}]}}"#;
        assert!(runtime.enqueue_json(plain_doc, 20).is_ok(), "plain templates remain compatible");

        let mut runtime = DeviceRuntime::new();
        runtime.on_authenticated(0);
        let (caps_id, _) = runtime.take_next(0).unwrap();
        runtime.mark_sent(&caps_id, 0);
        runtime.handle_reply(
            "DEVICE_CAPS haptics=1 ui=1 ui_max=2048 ui_templates=8 ui_volatile=4 ui_fill=1 ui_fill_max=512 ui_state=1 ui_color=1",
            10,
        );
        assert!(runtime.snapshot().capabilities.ui_color);
        assert!(runtime.enqueue_json(colored_doc, 20).is_ok());
        assert!(runtime
            .enqueue_json(r##"{"type":"ui_fill","id":3,"values":{"mic_color":"#FF8800"}}"##, 30)
            .is_ok());
    }

    #[test]
    fn custom_ui_is_rejected_when_capability_is_missing() {
        let mut runtime = DeviceRuntime::new();
        runtime.on_authenticated(0);
        let (caps_id, _) = runtime.take_next(0).unwrap();
        runtime.mark_sent(&caps_id, 0);
        runtime.handle_reply(
            "DEVICE_CAPS haptics=1 pattern=1 preset=1 cancel=1 notify=1 notify_icon=0 notify_events=1 notify_actions=0 ui=0 display=1 brightness=1 wake=1 wakelock=1 system=1",
            10,
        );
        assert!(runtime
            .enqueue_json(r#"{"type":"ui_open","id":1}"#, 20)
            .is_err());
        assert!(runtime
            .enqueue_json(
                r#"{"type":"notify","title":"T","events":true,"action_label":"x","ui":1}"#,
                20
            )
            .is_err());
        assert!(runtime
            .enqueue_json(r#"{"type":"ui_store","id":1,"document":{"pages":[]}}"#, 20)
            .is_err(), "empty pages are rejected before queueing");
    }
}
