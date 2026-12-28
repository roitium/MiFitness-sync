//! Kairo custom UI documents and the `KUI` binary protocol used by
//! `kairo_probe`. The phone builds JSON templates, the watch validates and
//! renders them; this module keeps both sides on the same contract.

use serde_json::{Map, Value};

pub const KUI_MAGIC: &[u8; 3] = b"KUI";
pub const KUI_HEADER_LEN: usize = 16;
pub const KUI_DATA_MAX: usize = crate::canopus_connect::DATA_MAX - KUI_HEADER_LEN;
pub const UI_DOC_MAX: usize = 2048;
pub const UI_FILL_MAX: usize = 512;
pub const UI_FILL_KEY_MAX: usize = 24;
pub const UI_FILL_VALUE_MAX: usize = 255;
pub const UI_FILL_UINT_MAX: u64 = 1_000_000;
pub const UI_MAX_PAGES: usize = 4;
pub const UI_MAX_EMIT_ID: u32 = u32::MAX;
pub const UI_MAX_TOTAL_NODES: usize = 28;
pub const UI_MAX_PERSIST_SLOTS: usize = 8;
pub const UI_MAX_VOLATILE_SLOTS: usize = 4;

pub const KUI_TYPE_STORE: u8 = 1;
pub const KUI_TYPE_DELETE: u8 = 2;
pub const KUI_TYPE_OPEN: u8 = 3;
pub const KUI_TYPE_REPLY: u8 = 4;
pub const KUI_TYPE_FILL: u8 = 5;

pub const KUI_OK: u16 = 0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KuiReply {
    pub seq: u8,
    pub id: u8,
    pub code: u16,
    pub hash: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedUiFill {
    pub id: u8,
    pub json: String,
    pub hash: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedUiDocument {
    pub id: u8,
    pub persist: bool,
    pub json: String,
    pub hash: u32,
}

/// Fill defaults for the fields the phone action carries separately and
/// validate the complete document before it is serialized for the watch.
pub fn prepare_ui_document(
    id: u8,
    persist: bool,
    document: &Value,
) -> Result<PreparedUiDocument, String> {
    if id == 0 {
        return Err("ui template id must be between 1 and 255".to_string());
    }
    let mut object = document
        .as_object()
        .ok_or_else(|| "ui document must be a JSON object".to_string())?
        .clone();
    match object.get("version") {
        Some(value) if value.as_u64() == Some(1) => {}
        Some(_) => return Err("ui document version must be 1".to_string()),
        None => {
            object.insert("version".to_string(), Value::from(1));
        }
    }
    match object.get("id") {
        Some(value) if value.as_u64() == Some(u64::from(id)) => {}
        Some(_) => return Err("ui document id must match ui_store.id".to_string()),
        None => {
            object.insert("id".to_string(), Value::from(id));
        }
    }
    match object.get("persist") {
        Some(Value::Bool(value)) if *value == persist => {}
        Some(_) => return Err("ui document persist must match ui_store.persist".to_string()),
        None => {
            object.insert("persist".to_string(), Value::Bool(persist));
        }
    }
    validate_ui_document(id, persist, &Value::Object(object.clone()))?;
    let json = serde_json::to_string(&Value::Object(object))
        .map_err(|error| format!("encode ui document: {error}"))?;
    if json.len() > UI_DOC_MAX {
        return Err(format!(
            "ui document is {} bytes; maximum is {UI_DOC_MAX} bytes",
            json.len()
        ));
    }
    let hash = fnv1a32(json.as_bytes());
    Ok(PreparedUiDocument {
        id,
        persist,
        json,
        hash,
    })
}

pub fn validate_ui_document(id: u8, persist: bool, document: &Value) -> Result<(), String> {
    if id == 0 {
        return Err("ui template id must be between 1 and 255".to_string());
    }
    let object = document
        .as_object()
        .ok_or_else(|| "ui document must be a JSON object".to_string())?;
    ensure_keys(
        object,
        &["version", "id", "title", "persist", "pages", "nodes"],
        "ui document",
    )?;
    if object.get("version").and_then(Value::as_u64) != Some(1) {
        return Err("ui document version must be 1".to_string());
    }
    if object.get("id").and_then(Value::as_u64) != Some(u64::from(id)) {
        return Err("ui document id must match the template id".to_string());
    }
    if object.get("persist").and_then(Value::as_bool) != Some(persist) {
        return Err("ui document persist must match the template persist flag".to_string());
    }
    check_string(object.get("title"), "ui document title", 64, true)?;

    let pages = object.get("pages");
    let nodes = object.get("nodes");
    if pages.is_some() == nodes.is_some() {
        return Err("ui document requires exactly one of pages or nodes".to_string());
    }
    let mut total_nodes = 0usize;
    let mut max_target = 0usize;
    let page_count;
    if let Some(pages) = pages {
        let array = pages
            .as_array()
            .ok_or_else(|| "ui document pages must be an array".to_string())?;
        if array.is_empty() || array.len() > UI_MAX_PAGES {
            return Err(format!("ui document must have 1 to {UI_MAX_PAGES} pages"));
        }
        page_count = array.len();
        for (index, page) in array.iter().enumerate() {
            validate_page(page, index, &mut total_nodes, &mut max_target)?;
        }
    } else if let Some(nodes) = nodes {
        page_count = 1;
        validate_nodes(nodes, "ui document nodes", &mut total_nodes, &mut max_target)?;
    } else {
        unreachable!("checked above");
    }
    if total_nodes == 0 || total_nodes > UI_MAX_TOTAL_NODES {
        return Err(format!(
            "ui document must contain 1 to {UI_MAX_TOTAL_NODES} nodes"
        ));
    }
    if max_target > page_count {
        return Err(format!(
            "ui action targets page {max_target}, but the document has {page_count} page(s)"
        ));
    }
    Ok(())
}

fn validate_page(
    page: &Value,
    index: usize,
    total_nodes: &mut usize,
    max_target: &mut usize,
) -> Result<(), String> {
    let label = format!("ui page {}", index + 1);
    let object = page
        .as_object()
        .ok_or_else(|| format!("{label} must be a JSON object"))?;
    ensure_keys(object, &["title", "nodes"], &label)?;
    check_string(object.get("title"), &format!("{label} title"), 64, true)?;
    let nodes = object
        .get("nodes")
        .ok_or_else(|| format!("{label} requires nodes"))?;
    validate_nodes(nodes, &format!("{label} nodes"), total_nodes, max_target)
}

fn validate_nodes(
    nodes: &Value,
    context: &str,
    total_nodes: &mut usize,
    max_target: &mut usize,
) -> Result<(), String> {
    let array = nodes
        .as_array()
        .ok_or_else(|| format!("{context} must be an array"))?;
    if array.is_empty() {
        return Err(format!("{context} must not be empty"));
    }
    for (index, node) in array.iter().enumerate() {
        validate_node(node, index + 1, total_nodes, max_target)?;
    }
    Ok(())
}

fn validate_action(
    action: Option<&Value>,
    label: &str,
    max_target: &mut usize,
) -> Result<(), String> {
    let action = match action {
        None => return Err(format!("{label} action is required")),
        Some(Value::String(value)) => value.as_str(),
        Some(_) => return Err(format!("{label} action must be a string")),
    };
    match action {
        "" => return Err(format!("{label} action must not be empty")),
        "back" | "close" | "vibrate" => {}
        other => {
            if let Some(raw) = other.strip_prefix("emit:") {
                let emit = (!raw.is_empty() && raw.bytes().all(|byte| byte.is_ascii_digit()))
                    .then(|| raw.parse::<u32>().ok())
                    .flatten()
                    .filter(|value| (1..=UI_MAX_EMIT_ID).contains(value))
                    .ok_or_else(|| {
                        format!("{label} action emit id must be 1..{UI_MAX_EMIT_ID}")
                    })?;
                let _ = emit;
            } else {
                let page = other
                    .strip_prefix("page:")
                    .and_then(|value| value.parse::<usize>().ok())
                    .filter(|value| (1..=UI_MAX_PAGES).contains(value))
                    .ok_or_else(|| {
                        format!(
                            "{label} action must be back, close, vibrate, emit:1..{UI_MAX_EMIT_ID}, or page:1..{UI_MAX_PAGES}"
                        )
                    })?;
                *max_target = (*max_target).max(page);
            }
        }
    }
    Ok(())
}

fn check_bool(object: &Map<String, Value>, key: &str, context: &str) -> Result<(), String> {
    if let Some(value) = object.get(key) {
        if !value.is_boolean() {
            return Err(format!("{context} {key} must be a boolean"));
        }
    }
    Ok(())
}

fn check_uint(
    object: &Map<String, Value>,
    key: &str,
    context: &str,
    maximum: u64,
) -> Result<Option<u64>, String> {
    match object.get(key) {
        None => Ok(None),
        Some(value) => match value.as_u64() {
            Some(number) if number <= maximum => Ok(Some(number)),
            _ => Err(format!("{context} {key} must be an integer 0..{maximum}")),
        },
    }
}

fn validate_list_items(
    items: &Value,
    context: &str,
    max_target: &mut usize,
) -> Result<usize, String> {
    let array = items
        .as_array()
        .ok_or_else(|| format!("{context} items must be an array"))?;
    if array.is_empty() || array.len() > 12 {
        return Err(format!("{context} items must contain 1 to 12 entries"));
    }
    for (index, item) in array.iter().enumerate() {
        let label = format!("{context} item {}", index + 1);
        let object = item
            .as_object()
            .ok_or_else(|| format!("{label} must be a JSON object"))?;
        ensure_keys(
            object,
            &[
                "label", "detail", "value", "action", "vibrate", "foreground",
                "background", "border",
            ],
            &label,
        )?;
        check_color_fields(object, &label)?;
        check_string(object.get("label"), &format!("{label} label"), 64, true)?;
        if object.contains_key("action") {
            if object.contains_key("value") {
                return Err(format!("{label} cannot combine value and action"));
            }
            if let Some(detail) = object.get("detail") {
                check_string(Some(detail), &format!("{label} detail"), 128, false)?;
            }
            check_bool(object, "vibrate", &label)?;
            validate_action(object.get("action"), &label, max_target)?;
        } else {
            check_string(object.get("value"), &format!("{label} value"), 64, false)?;
            if object.get("value").is_none() {
                return Err(format!("{label} requires value or action"));
            }
            if object.contains_key("detail") || object.contains_key("vibrate") {
                return Err(format!("{label} status entries cannot set detail or vibrate"));
            }
        }
    }
    Ok(array.len())
}

/// Returns the exact `{{key}}` placeholder key when `value` is a state
/// binding; literal booleans are accepted and reported as `None`.
fn state_placeholder_key(value: &Value, context: &str) -> Result<Option<String>, String> {
    match value {
        Value::Bool(_) => Ok(None),
        Value::String(text) => match state_placeholder(text) {
            Some(key) => Ok(Some(key.to_string())),
            None => Err(format!(
                "{context} must be a boolean or an exact {{{{key}}}} placeholder"
            )),
        },
        _ => Err(format!(
            "{context} must be a boolean or an exact {{{{key}}}} placeholder"
        )),
    }
}

fn state_placeholder(text: &str) -> Option<&str> {
    let inner = text.strip_prefix("{{")?.strip_suffix("}}")?;
    validate_fill_key(inner).ok()?;
    Some(inner)
}

fn is_hex_color(text: &str) -> bool {
    text.len() == 7
        && text.starts_with('#')
        && text.as_bytes()[1..].iter().all(u8::is_ascii_hexdigit)
}

fn check_color_fields(object: &Map<String, Value>, context: &str) -> Result<(), String> {
    for key in ["foreground", "background", "border"] {
        if let Some(value) = object.get(key) {
            let text = value
                .as_str()
                .ok_or_else(|| format!("{context} {key} must be a string"))?;
            if !is_hex_color(text) && state_placeholder(text).is_none() {
                return Err(format!(
                    "{context} {key} must be #RRGGBB or an exact {{{{key}}}} placeholder"
                ));
            }
        }
    }
    Ok(())
}

fn check_bool_or_state_placeholder(
    object: &Map<String, Value>,
    key: &str,
    context: &str,
) -> Result<bool, String> {
    match object.get(key) {
        None => Ok(false),
        Some(value) => Ok(state_placeholder_key(value, &format!("{context} {key}"))?.is_some()),
    }
}

/// True when any supported state field uses a `{{key}}` binding. Such
/// templates require the watch `ui_state` capability so older firmware does
/// not silently render a placeholder string as a literal value.
pub fn document_uses_state_bindings(document: &Value) -> bool {
    if document
        .get("nodes")
        .and_then(Value::as_array)
        .is_some_and(|nodes| nodes.iter().any(node_uses_state_binding))
    {
        return true;
    }
    let Some(pages) = document.get("pages").and_then(Value::as_array) else {
        return false;
    };
    pages.iter().any(|page| {
        page.get("nodes")
            .and_then(Value::as_array)
            .is_some_and(|nodes| nodes.iter().any(node_uses_state_binding))
    })
}

/// True when any supported node or item uses a foreground/background/border
/// color field. Such templates require the watch `ui_color` capability so
/// older firmware does not reject the fields.
pub fn document_uses_color_fields(document: &Value) -> bool {
    if document
        .get("nodes")
        .and_then(Value::as_array)
        .is_some_and(|nodes| nodes.iter().any(node_uses_color_fields))
    {
        return true;
    }
    document
        .get("pages")
        .and_then(Value::as_array)
        .is_some_and(|pages| {
            pages.iter().any(|page| {
                page.get("nodes")
                    .and_then(Value::as_array)
                    .is_some_and(|nodes| nodes.iter().any(node_uses_color_fields))
            })
        })
}

fn node_uses_color_fields(node: &Value) -> bool {
    let has_color = |object: &Value| {
        ["foreground", "background", "border"]
            .iter()
            .any(|key| object.get(*key).is_some())
    };
    if has_color(node) {
        return true;
    }
    node.get("items")
        .and_then(Value::as_array)
        .is_some_and(|items| items.iter().any(has_color))
}

fn node_uses_state_binding(node: &Value) -> bool {
    let Some(kind) = node.get("type").and_then(Value::as_str) else {
        return false;
    };
    match kind {
        "progress" => node
            .get("value")
            .and_then(Value::as_str)
            .and_then(state_placeholder)
            .is_some(),
        "switch" => node
            .get("checked")
            .and_then(Value::as_str)
            .and_then(state_placeholder)
            .is_some(),
        "tile" => node
            .get("active")
            .and_then(Value::as_str)
            .and_then(state_placeholder)
            .is_some(),
        "tiles" => node
            .get("items")
            .and_then(Value::as_array)
            .is_some_and(|items| {
                items.iter().any(|item| {
                    item.get("active")
                        .and_then(Value::as_str)
                        .and_then(state_placeholder)
                        .is_some()
                })
            }),
        _ => false,
    }
}

fn validate_tile_items(
    items: &Value,
    context: &str,
    max_target: &mut usize,
) -> Result<usize, String> {
    let array = items
        .as_array()
        .ok_or_else(|| format!("{context} items must be an array"))?;
    if array.is_empty() || array.len() > 12 {
        return Err(format!("{context} items must contain 1 to 12 entries"));
    }
    for (index, item) in array.iter().enumerate() {
        let label = format!("{context} item {}", index + 1);
        let object = item
            .as_object()
            .ok_or_else(|| format!("{label} must be a JSON object"))?;
        ensure_keys(
            object,
            &[
                "label", "detail", "action", "vibrate", "active", "enabled",
                "foreground", "background", "border",
            ],
            &label,
        )?;
        check_color_fields(object, &label)?;
        check_string(object.get("label"), &format!("{label} label"), 64, true)?;
        if let Some(detail) = object.get("detail") {
            check_string(Some(detail), &format!("{label} detail"), 128, false)?;
        }
        check_bool(object, "vibrate", &label)?;
        check_bool_or_state_placeholder(object, "active", &label)?;
        check_bool(object, "enabled", &label)?;
        validate_action(object.get("action"), &label, max_target)?;
    }
    Ok(array.len())
}

fn validate_node(
    node: &Value,
    ordinal: usize,
    total_nodes: &mut usize,
    max_target: &mut usize,
) -> Result<(), String> {
    let label = format!("ui node {ordinal}");
    let object = node
        .as_object()
        .ok_or_else(|| format!("{label} must be a JSON object"))?;
    let kind = object
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{label} requires a string type"))?;
    check_color_fields(object, &label)?;
    let expanded = match kind {
        "text" => {
            ensure_keys(
                object,
                &["type", "text", "style", "foreground", "background", "border"],
                &label,
            )?;
            check_string(object.get("text"), &format!("{label} text"), 256, true)?;
            if let Some(style) = object.get("style") {
                let style = style
                    .as_str()
                    .ok_or_else(|| format!("{label} style must be a string"))?;
                if !matches!(style, "body" | "title" | "description" | "warning") {
                    return Err(format!(
                        "{label} style must be body, title, description, or warning"
                    ));
                }
            }
            1
        }
        "status" => {
            ensure_keys(
                object,
                &["type", "label", "value", "foreground", "background", "border"],
                &label,
            )?;
            check_string(object.get("label"), &format!("{label} label"), 64, true)?;
            check_string(object.get("value"), &format!("{label} value"), 64, false)?;
            if object.get("value").is_none() {
                return Err(format!("{label} status requires value"));
            }
            1
        }
        "action" => {
            ensure_keys(
                object,
                &[
                    "type", "label", "detail", "action", "vibrate", "foreground",
                    "background", "border",
                ],
                &label,
            )?;
            check_string(object.get("label"), &format!("{label} label"), 64, true)?;
            if let Some(detail) = object.get("detail") {
                check_string(Some(detail), &format!("{label} detail"), 128, false)?;
            }
            check_bool(object, "vibrate", &label)?;
            validate_action(object.get("action"), &label, max_target)?;
            1
        }
        "progress" => {
            ensure_keys(
                object,
                &[
                    "type", "label", "detail", "value", "min", "max",
                    "foreground", "background", "border",
                ],
                &label,
            )?;
            if let Some(label_value) = object.get("label") {
                check_string(Some(label_value), &format!("{label} label"), 64, true)?;
            }
            if let Some(detail) = object.get("detail") {
                check_string(Some(detail), &format!("{label} detail"), 128, false)?;
            }
            let value = object
                .get("value")
                .ok_or_else(|| format!("{label} progress requires value"))?;
            let value_bound = match value {
                Value::String(_) => {
                    state_placeholder_key(value, &format!("{label} progress value"))?.is_some()
                }
                _ => false,
            };
            let minimum = check_uint(object, "min", &label, 1_000_000)?.unwrap_or(0);
            let maximum = check_uint(object, "max", &label, 1_000_000)?.unwrap_or(100);
            if minimum >= maximum {
                return Err(format!("{label} progress requires min < max"));
            }
            if !value_bound {
                let numeric = value
                    .as_u64()
                    .filter(|number| *number <= 1_000_000)
                    .ok_or_else(|| {
                        format!(
                            "{label} progress value must be an integer 0..1000000 or an exact {{{{key}}}} placeholder"
                        )
                    })?;
                if numeric < minimum || numeric > maximum {
                    return Err(format!(
                        "{label} progress requires min <= value <= max"
                    ));
                }
            }
            1 + usize::from(object.contains_key("label"))
                + usize::from(
                    object
                        .get("detail")
                        .and_then(Value::as_str)
                        .is_some_and(|detail| !detail.is_empty()),
                )
        }
        "switch" => {
            ensure_keys(
                object,
                &[
                    "type", "label", "detail", "checked", "action", "vibrate",
                    "foreground", "background", "border",
                ],
                &label,
            )?;
            check_string(object.get("label"), &format!("{label} label"), 64, true)?;
            if let Some(detail) = object.get("detail") {
                check_string(Some(detail), &format!("{label} detail"), 128, false)?;
            }
            check_bool_or_state_placeholder(object, "checked", &label)?;
            check_bool(object, "vibrate", &label)?;
            validate_action(object.get("action"), &label, max_target)?;
            1
        }
        "list" => {
            ensure_keys(
                object,
                &["type", "title", "items", "foreground", "background", "border"],
                &label,
            )?;
            if let Some(title) = object.get("title") {
                check_string(Some(title), &format!("{label} title"), 64, true)?;
            }
            let items = object
                .get("items")
                .ok_or_else(|| format!("{label} list requires items"))?;
            let count = validate_list_items(items, &label, max_target)?;
            1 + count
        }
        "tile" => {
            ensure_keys(
                object,
                &[
                    "type", "label", "detail", "action", "vibrate", "active", "enabled",
                    "size", "foreground", "background", "border",
                ],
                &label,
            )?;
            check_string(object.get("label"), &format!("{label} label"), 64, true)?;
            if let Some(detail) = object.get("detail") {
                check_string(Some(detail), &format!("{label} detail"), 128, false)?;
            }
            check_bool(object, "vibrate", &label)?;
            check_bool_or_state_placeholder(object, "active", &label)?;
            check_bool(object, "enabled", &label)?;
            validate_action(object.get("action"), &label, max_target)?;
            let size = check_uint(object, "size", &label, 120)?.unwrap_or(104);
            if !(48..=120).contains(&size) {
                return Err(format!("{label} size must be 48..120"));
            }
            1
        }
        "tiles" => {
            ensure_keys(
                object,
                &[
                    "type", "columns", "size", "items", "foreground", "background",
                    "border",
                ],
                &label,
            )?;
            let columns = check_uint(object, "columns", &label, 4)?.unwrap_or(3);
            if !(1..=4).contains(&columns) {
                return Err(format!("{label} columns must be 1..4"));
            }
            let size = check_uint(object, "size", &label, 120)?.unwrap_or(104);
            if !(48..=120).contains(&size) {
                return Err(format!("{label} size must be 48..120"));
            }
            let items = object
                .get("items")
                .ok_or_else(|| format!("{label} tiles requires items"))?;
            let count = validate_tile_items(items, &label, max_target)?;
            ((count as u64 + columns - 1) / columns) as usize + count
        }
        other => {
            return Err(format!(
                "{label} has unsupported type {other:?}; expected text, status, action, progress, switch, list, tile, or tiles"
            ))
        }
    };
    if expanded == 0 || expanded > UI_MAX_TOTAL_NODES {
        return Err(format!(
            "ui document must contain at most {UI_MAX_TOTAL_NODES} nodes"
        ));
    }
    *total_nodes += expanded;
    if *total_nodes > UI_MAX_TOTAL_NODES {
        return Err(format!(
            "ui document must contain at most {UI_MAX_TOTAL_NODES} nodes"
        ));
    }
    Ok(())
}

fn ensure_keys(object: &Map<String, Value>, allowed: &[&str], context: &str) -> Result<(), String> {
    for key in object.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(format!("{context} has unexpected field {key:?}"));
        }
    }
    Ok(())
}

fn check_string(
    value: Option<&Value>,
    context: &str,
    capacity: usize,
    required_nonempty: bool,
) -> Result<(), String> {
    let value = value.ok_or_else(|| format!("{context} is required"))?;
    let text = value
        .as_str()
        .ok_or_else(|| format!("{context} must be a string"))?;
    if text.is_empty() && required_nonempty {
        return Err(format!("{context} must not be empty"));
    }
    if text.contains('\0') {
        return Err(format!("{context} must not contain NUL"));
    }
    if text.len() >= capacity {
        return Err(format!(
            "{context} is {} bytes; maximum is {} bytes",
            text.len(),
            capacity - 1
        ));
    }
    Ok(())
}

/// Validate `{{key}}` placeholder values for a UI template. Fills are
/// transient (cached in watch RAM only) and replace strings at render time.
fn validate_fill_values(values: &Value) -> Result<(), String> {
    let object = values.as_object().ok_or_else(|| {
        "ui fill values must be a JSON object of string, boolean, or integer values".to_string()
    })?;
    for (key, value) in object {
        validate_fill_key(key)?;
        match value {
            Value::String(text) => {
                if text.len() > UI_FILL_VALUE_MAX {
                    return Err(format!(
                        "ui fill value for '{key}' is {} bytes; maximum is {UI_FILL_VALUE_MAX} bytes",
                        text.len()
                    ));
                }
                if text.as_bytes().contains(&0) {
                    return Err(format!("ui fill value for '{key}' cannot contain NUL"));
                }
            }
            Value::Bool(_) => {}
            Value::Number(_) => match value.as_u64() {
                Some(number) if number <= UI_FILL_UINT_MAX => {}
                _ => {
                    return Err(format!(
                        "ui fill value for '{key}' must be a string, boolean, or integer 0..{UI_FILL_UINT_MAX}"
                    ))
                }
            },
            _ => {
                return Err(format!(
                    "ui fill value for '{key}' must be a string, boolean, or integer 0..{UI_FILL_UINT_MAX}"
                ))
            }
        }
    }
    Ok(())
}

pub fn prepare_ui_fill(id: u8, values: &Value) -> Result<PreparedUiFill, String> {
    if id == 0 {
        return Err("ui template id must be between 1 and 255".to_string());
    }
    validate_fill_values(values)?;
    let json = serde_json::to_string(values)
        .map_err(|error| format!("encode ui fill values: {error}"))?;
    if json.len() > UI_FILL_MAX {
        return Err(format!(
            "ui fill payload is {} bytes; maximum is {UI_FILL_MAX} bytes",
            json.len()
        ));
    }
    let hash = fnv1a32(json.as_bytes());
    Ok(PreparedUiFill { id, json, hash })
}

fn validate_fill_key(key: &str) -> Result<(), String> {
    if key.is_empty() || key.len() > UI_FILL_KEY_MAX {
        return Err(format!(
            "ui fill key must be 1 to {UI_FILL_KEY_MAX} characters"
        ));
    }
    if !key
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.')
    {
        return Err(format!(
            "ui fill key '{key}' may contain only letters, digits, '_', '-' and '.'"
        ));
    }
    Ok(())
}

pub fn validate_ui_fill(id: u8, values: &Value) -> Result<(), String> {
    if id == 0 {
        return Err("ui template id must be between 1 and 255".to_string());
    }
    validate_fill_values(values)?;
    let json = serde_json::to_string(values)
        .map_err(|error| format!("encode ui fill values: {error}"))?;
    if json.len() > UI_FILL_MAX {
        return Err(format!(
            "ui fill payload is {} bytes; maximum is {UI_FILL_MAX} bytes",
            json.len()
        ));
    }
    Ok(())
}

pub fn fnv1a32(data: &[u8]) -> u32 {
    let mut hash = 2_166_136_261u32;
    for byte in data {
        hash ^= u32::from(*byte);
        hash = hash.wrapping_mul(16_777_619);
    }
    hash
}

pub fn build_store_frames(seq: u8, document: &PreparedUiDocument) -> Vec<Vec<u8>> {
    let bytes = document.json.as_bytes();
    let total = bytes.len() as u16;
    let mut frames = Vec::with_capacity(bytes.len().div_ceil(KUI_DATA_MAX));
    let mut offset = 0usize;
    while offset < bytes.len() {
        let end = (offset + KUI_DATA_MAX).min(bytes.len());
        let chunk = &bytes[offset..end];
        let mut frame = vec![0u8; KUI_HEADER_LEN + chunk.len()];
        frame[..3].copy_from_slice(KUI_MAGIC);
        frame[3] = KUI_TYPE_STORE;
        frame[4] = seq;
        frame[5] = document.id;
        frame[6..8].copy_from_slice(&(chunk.len() as u16).to_le_bytes());
        frame[8..10].copy_from_slice(&(offset as u16).to_le_bytes());
        frame[10..12].copy_from_slice(&total.to_le_bytes());
        frame[12..16].copy_from_slice(&document.hash.to_le_bytes());
        frame[KUI_HEADER_LEN..].copy_from_slice(chunk);
        frames.push(frame);
        offset = end;
    }
    frames
}

pub fn build_fill_frames(seq: u8, fill: &PreparedUiFill) -> Vec<Vec<u8>> {
    let bytes = fill.json.as_bytes();
    let total = bytes.len() as u16;
    let mut frames = Vec::with_capacity(bytes.len().div_ceil(KUI_DATA_MAX));
    let mut offset = 0usize;
    while offset < bytes.len() {
        let end = (offset + KUI_DATA_MAX).min(bytes.len());
        let chunk = &bytes[offset..end];
        let mut frame = vec![0u8; KUI_HEADER_LEN + chunk.len()];
        frame[..3].copy_from_slice(KUI_MAGIC);
        frame[3] = KUI_TYPE_FILL;
        frame[4] = seq;
        frame[5] = fill.id;
        frame[6..8].copy_from_slice(&(chunk.len() as u16).to_le_bytes());
        frame[8..10].copy_from_slice(&(offset as u16).to_le_bytes());
        frame[10..12].copy_from_slice(&total.to_le_bytes());
        frame[12..16].copy_from_slice(&fill.hash.to_le_bytes());
        frame[KUI_HEADER_LEN..].copy_from_slice(chunk);
        frames.push(frame);
        offset = end;
    }
    frames
}

pub fn build_delete_frame(seq: u8, id: u8) -> Vec<u8> {
    build_control_frame(KUI_TYPE_DELETE, seq, id)
}

pub fn build_open_frame(seq: u8, id: u8) -> Vec<u8> {
    build_control_frame(KUI_TYPE_OPEN, seq, id)
}

fn build_control_frame(kind: u8, seq: u8, id: u8) -> Vec<u8> {
    let mut frame = vec![0u8; KUI_HEADER_LEN];
    frame[..3].copy_from_slice(KUI_MAGIC);
    frame[3] = kind;
    frame[4] = seq;
    frame[5] = id;
    frame
}

pub fn parse_reply(bytes: &[u8]) -> Option<KuiReply> {
    if bytes.len() < KUI_HEADER_LEN || &bytes[..3] != KUI_MAGIC || bytes[3] != KUI_TYPE_REPLY {
        return None;
    }
    Some(KuiReply {
        seq: bytes[4],
        id: bytes[5],
        code: u16::from_le_bytes([bytes[10], bytes[11]]),
        hash: u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]),
    })
}

pub fn kui_error_name(code: u16) -> &'static str {
    match code {
        0 => "ok",
        1 => "bad_magic",
        2 => "bad_type",
        3 => "bad_packet",
        4 => "bad_id",
        5 => "too_large",
        6 => "bad_offset",
        7 => "storage_full",
        8 => "hash_mismatch",
        9 => "invalid_document",
        10 => "template_not_found",
        11 => "out_of_memory",
        12 => "filesystem",
        13 => "unsupported",
        _ => "unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample(id: u8, persist: bool) -> Value {
        json!({
            "version": 1,
            "id": id,
            "title": "通知页面",
            "persist": persist,
            "pages": [
                {
                    "title": "第一页",
                    "nodes": [
                        {"type": "text", "text": "来自 Kairo 的自定义页面", "style": "body"},
                        {"type": "status", "label": "状态", "value": "动作跳转成功"},
                        {"type": "action", "label": "下一页", "detail": "打开第二页", "action": "page:2"},
                        {"type": "action", "label": "通知手机", "action": "emit:42"},
                        {"type": "action", "label": "关闭", "action": "close", "vibrate": true}
                    ]
                },
                {
                    "title": "第二页",
                    "nodes": [
                        {"type": "text", "text": "第二页内容", "style": "warning"},
                        {"type": "action", "label": "返回", "action": "back"}
                    ]
                }
            ]
        })
    }

    #[test]
    fn validates_pages_and_fills_defaults() {
        let prepared = prepare_ui_document(7, true, &sample(7, true)).unwrap();
        assert_eq!(prepared.id, 7);
        assert!(prepared.json.len() <= UI_DOC_MAX);
        assert_eq!(prepared.hash, fnv1a32(prepared.json.as_bytes()));

        let mut minimal = json!({"title": "T", "nodes": [{"type": "text", "text": "hello"}]});
        minimal["persist"] = json!("");
        // persist is injected by prepare, so remove the placeholder and retry.
        minimal.as_object_mut().unwrap().remove("persist");
        let prepared = prepare_ui_document(3, false, &minimal).unwrap();
        assert_eq!(prepared.persist, false);
        assert!(prepared.json.contains("\"version\":1"));
        assert!(prepared.json.contains("\"id\":3"));
        assert!(prepared.json.contains("\"persist\":false"));
    }

    #[test]
    fn rejects_bad_documents() {
        let mut bad = sample(2, true);
        bad["version"] = json!(2);
        assert!(prepare_ui_document(2, true, &bad).is_err());

        let mut bad = sample(2, true);
        bad["pages"][0]["nodes"][2]["action"] = json!("page:3");
        assert!(prepare_ui_document(2, true, &bad).is_err());

        for invalid in ["emit:0", "emit:4294967296", "emit:abc", "emit:+1", "emit:"] {
            let mut bad = sample(2, true);
            bad["pages"][0]["nodes"][2]["action"] = json!(invalid);
            assert!(
                prepare_ui_document(2, true, &bad).is_err(),
                "expected {invalid} to be rejected"
            );
        }
        let mut max_emit = sample(2, true);
        max_emit["pages"][0]["nodes"][2]["action"] = json!("emit:4294967295");
        assert!(prepare_ui_document(2, true, &max_emit).is_ok());

        let mut bad = sample(2, true);
        bad["id"] = json!(3);
        assert!(prepare_ui_document(2, true, &bad).is_err());

        let mut bad = sample(2, true);
        bad["pages"][0]["nodes"][0]["unknown"] = json!(true);
        assert!(prepare_ui_document(2, true, &bad).is_err());

        let mut bad = sample(2, true);
        bad["pages"][0]["nodes"][0]["text"] = json!("x".repeat(256));
        assert!(prepare_ui_document(2, true, &bad).is_err());

        let mut huge = sample(2, true);
        let text = "长".repeat(120);
        huge["pages"][0]["nodes"][0]["text"] = json!(text);
        huge["pages"][1]["nodes"][0]["text"] = json!("长".repeat(120));
        assert!(prepare_ui_document(2, true, &huge).is_err());
    }

    #[test]
    fn store_frames_chunk_and_roundtrip_reply() {
        let doc = prepare_ui_document(9, false, &sample(9, false)).unwrap();
        let frames = build_store_frames(42, &doc);
        assert!(frames.len() >= 1);
        let mut rebuilt = Vec::new();
        for (index, frame) in frames.iter().enumerate() {
            assert_eq!(&frame[..3], KUI_MAGIC);
            assert_eq!(frame[3], KUI_TYPE_STORE);
            assert_eq!(frame[4], 42);
            assert_eq!(frame[5], 9);
            let chunk_len = u16::from_le_bytes([frame[6], frame[7]]) as usize;
            let offset = u16::from_le_bytes([frame[8], frame[9]]) as usize;
            let total = u16::from_le_bytes([frame[10], frame[11]]) as usize;
            let hash = u32::from_le_bytes([frame[12], frame[13], frame[14], frame[15]]);
            assert_eq!(offset, rebuilt.len());
            assert_eq!(total, doc.json.len());
            assert_eq!(hash, doc.hash);
            assert!(chunk_len <= KUI_DATA_MAX);
            if index == 0 {
                assert_eq!(chunk_len, KUI_DATA_MAX.min(total));
            }
            rebuilt.extend_from_slice(&frame[KUI_HEADER_LEN..]);
        }
        assert_eq!(rebuilt, doc.json.as_bytes());
        let delete = build_delete_frame(43, 9);
        assert_eq!(delete[3], KUI_TYPE_DELETE);
        let open = build_open_frame(44, 9);
        assert_eq!(open[3], KUI_TYPE_OPEN);
        let mut reply = vec![0u8; KUI_HEADER_LEN];
        reply[..3].copy_from_slice(KUI_MAGIC);
        reply[3] = KUI_TYPE_REPLY;
        reply[4] = 42;
        reply[5] = 9;
        reply[10..12].copy_from_slice(&KUI_OK.to_le_bytes());
        reply[12..16].copy_from_slice(&doc.hash.to_le_bytes());
        assert_eq!(
            parse_reply(&reply),
            Some(KuiReply {
                seq: 42,
                id: 9,
                code: 0,
                hash: doc.hash
            })
        );
        assert_eq!(parse_reply(b"KUI\x01"), None);
    }
    #[test]
    fn validates_and_frames_ui_fill() {
        let values = json!({"status": "直播中", "title": "OBS", "empty": ""});
        let fill = prepare_ui_fill(7, &values).unwrap();
        assert_eq!(fill.id, 7);
        assert!(fill.json.len() <= UI_FILL_MAX);
        assert_eq!(fill.hash, fnv1a32(fill.json.as_bytes()));
        let frames = build_fill_frames(9, &fill);
        assert_eq!(frames.len(), 1);
        assert_eq!(&frames[0][..3], KUI_MAGIC);
        assert_eq!(frames[0][3], KUI_TYPE_FILL);
        assert_eq!(frames[0][4], 9);
        assert_eq!(frames[0][5], 7);
        assert_eq!(
            u16::from_le_bytes([frames[0][6], frames[0][7]]) as usize,
            fill.json.len()
        );
        assert_eq!(u16::from_le_bytes([frames[0][10], frames[0][11]]) as usize, fill.json.len());
        assert_eq!(&frames[0][KUI_HEADER_LEN..], fill.json.as_bytes());
        assert!(prepare_ui_fill(0, &values).is_err());
        assert!(prepare_ui_fill(1, &json!({"status": 1})).is_ok());
        let typed = prepare_ui_fill(7, &json!({"status": true, "progress": 72, "title": "OBS"})).unwrap();
        assert_eq!(typed.json, r#"{"progress":72,"status":true,"title":"OBS"}"#);
        assert!(prepare_ui_fill(1, &json!({"status": 1.5})).is_err());
        assert!(prepare_ui_fill(1, &json!({"status": -1})).is_err());
        assert!(prepare_ui_fill(1, &json!({"status": UI_FILL_UINT_MAX + 1})).is_err());
        assert!(prepare_ui_fill(1, &json!({"status": null})).is_err());
        assert!(prepare_ui_fill(1, &json!({"status": [1]})).is_err());
        assert!(prepare_ui_fill(1, &json!({"bad key": "x"})).is_err());
        assert!(prepare_ui_fill(1, &json!({"": "x"})).is_err());
        assert!(prepare_ui_fill(1, &json!({"big": "x".repeat(UI_FILL_VALUE_MAX + 1)})).is_err());
        let big = json!({"a": "x".repeat(250), "b": "y".repeat(250)});
        assert!(prepare_ui_fill(1, &big).is_err());
        let empty = prepare_ui_fill(1, &json!({})).unwrap();
        assert_eq!(empty.json, "{}");
        assert_eq!(build_fill_frames(1, &empty).len(), 1);
    }

    #[test]
    fn validates_extended_components_and_expanded_budget() {
        let doc = json!({
            "title": "组件",
            "pages": [{
                "title": "Gallery",
                "nodes": [
                    {"type": "progress", "label": "电量", "detail": "{{battery}}", "value": 72},
                    {"type": "progress", "value": 500, "min": 0, "max": 1000},
                    {"type": "switch", "label": "触感", "checked": true, "action": "emit:7", "vibrate": true},
                    {"type": "list", "title": "状态", "items": [
                        {"label": "连接", "value": "已同步"},
                        {"label": "广播", "detail": "切到第 2 页", "action": "page:2"}
                    ]},
                    {"type": "tile", "label": "麦克风", "detail": "开", "action": "vibrate", "active": true, "size": 96},
                    {"type": "tiles", "columns": 3, "size": 80, "items": [
                        {"label": "A", "action": "emit:1"},
                        {"label": "B", "action": "emit:2", "enabled": false}
                    ]},
                    {"type": "text", "text": "{{title}} 电量 {{battery}}"}
                ]
            }, {
                "title": "第二页",
                "nodes": [{"type": "action", "label": "返回", "action": "page:1"}]
            }]
        });
        let prepared = prepare_ui_document(5, false, &doc).unwrap();
        assert!(prepared.json.contains("\"version\":1"));
        assert!(prepared.json.contains("page:2"));
        assert!(prepare_ui_fill(5, &json!({"battery": "72", "title": "Kairo"})).is_ok());

        let invalid_nodes = [
            json!({"type": "action", "label": "缺少动作"}),
            json!({"type": "action", "label": "空动作", "action": ""}),
            json!({"type": "switch", "label": "触感"}),
            json!({"type": "switch", "label": "触感", "action": ""}),
            json!({"type": "list", "items": [{"label": "空动作", "action": ""}]}),
            json!({"type": "tiles", "items": [{"label": "缺少动作"}]}),
            json!({"type": "tiles", "items": [{"label": "空动作", "action": ""}]}),
            json!({"type": "progress", "value": 101}),
            json!({"type": "progress", "value": 5, "min": 10, "max": 20}),
            json!({"type": "progress", "value": 5, "min": 10, "max": 10}),
            json!({"type": "progress", "value": -1}),
            json!({"type": "progress", "value": 1.5}),
            json!({"type": "progress", "value": 1_000_001, "max": 1_000_001}),
            json!({"type": "switch", "label": "触感", "checked": 1}),
            json!({"type": "switch", "label": "触感", "action": "bad"}),
            json!({"type": "list", "items": []}),
            json!({"type": "list", "items": [{"label": "坏", "value": "x", "action": "close"}]}),
            json!({"type": "list", "items": [{"label": "坏", "detail": "x", "value": "y"}]}),
            json!({"type": "list", "items": [{"label": "坏"}]}),
            json!({"type": "list", "items": (0..13).map(|i| json!({"label": format!("项{i}"), "value": "x"})).collect::<Vec<_>>()}),
            json!({"type": "tile", "label": "坏", "size": 47, "action": "close"}),
            json!({"type": "tile", "label": "坏", "size": 121, "action": "close"}),
            json!({"type": "tile", "label": "坏"}),
            json!({"type": "tile", "label": "坏", "action": "close", "active": "yes"}),
            json!({"type": "tiles", "columns": 0, "items": [{"label": "坏", "action": "close"}]}),
            json!({"type": "tiles", "columns": 5, "items": [{"label": "坏", "action": "close"}]}),
            json!({"type": "tiles", "items": []}),
            json!({"type": "tiles", "items": [{"label": "坏", "action": "emit:0"}]}),
        ];
        for node in invalid_nodes {
            let bad = json!({"title": "坏", "pages": [{"title": "坏", "nodes": [node]}]});
            assert!(
                prepare_ui_document(1, false, &bad).is_err(),
                "expected {bad} to be rejected"
            );
        }

        let bound = json!({
            "title": "状态绑定",
            "pages": [{"title": "状态绑定", "nodes": [
                {"type": "progress", "label": "{{title}}", "value": "{{progress}}"},
                {"type": "switch", "label": "勿扰", "checked": "{{dnd}}", "action": "emit:1"},
                {"type": "tile", "label": "麦克风", "active": "{{mic}}", "action": "emit:2"},
                {"type": "tiles", "columns": 2, "items": [
                    {"label": "灯", "active": "{{lamp}}", "action": "emit:3"},
                    {"label": "场景", "active": false, "action": "emit:4"}
                ]}
            ]}]
        });
        assert!(document_uses_state_bindings(&bound));
        assert!(prepare_ui_document(6, false, &bound).is_ok());
        assert!(prepare_ui_fill(6, &json!({"title": "同步", "progress": 88, "dnd": true, "mic": false, "lamp": true})).is_ok());
        for bad_active in ["not-a-placeholder", "{{bad key}}", "{{}}", "{{a}}}"] {
            let bad = json!({"title": "坏", "pages": [{"title": "坏", "nodes": [
                {"type": "tile", "label": "坏", "active": bad_active, "action": "close"}
            ]}]});
            assert!(prepare_ui_document(1, false, &bad).is_err(), "expected bad active {bad_active:?} rejected");
        }
        for bad_progress in [json!("not-a-placeholder"), json!("{{bad key}}"), json!(101)] {
            let bad = json!({"title": "坏", "pages": [{"title": "坏", "nodes": [
                {"type": "progress", "value": bad_progress}
            ]}]});
            assert!(prepare_ui_document(1, false, &bad).is_err(), "expected bad progress {bad_progress:?} rejected");
        }
        let mut nodes = vec![json!({"type": "text", "text": "a"})];
        nodes.push(json!({"type": "list", "items": [{"label": "A", "value": "1"}, {"label": "B", "value": "2"}, {"label": "C", "value": "3"}, {"label": "D", "value": "4"}]}));
        nodes.push(json!({"type": "tiles", "columns": 2, "items": (0..8).map(|i| json!({"label": format!("T{i}"), "action": "vibrate"})).collect::<Vec<_>>()}));
        // 1 + (1 section + 4 rows) + (4 row containers + 8 tiles) = 18 nodes.
        let fits = json!({"title": "边界", "pages": [{"title": "边界", "nodes": nodes.clone()}]});
        assert!(!document_uses_state_bindings(&fits));
        assert!(prepare_ui_document(1, false, &fits).is_ok());
        nodes.push(json!({"type": "progress", "label": "A", "detail": "B", "value": 50}));
        nodes.push(json!({"type": "switch", "label": "S", "action": "vibrate"}));
        nodes.push(json!({"type": "tiles", "columns": 2, "items": [{"label": "C", "action": "close"}, {"label": "D", "action": "close"}]}));
        nodes.push(json!({"type": "list", "items": [{"label": "E", "value": "1"}, {"label": "F", "value": "2"}]}));
        // 18 + 3 + 1 + 3 + 3 = 28 expanded native nodes.
        let more = json!({"title": "边界", "pages": [{"title": "边界", "nodes": nodes.clone()}]});
        assert!(prepare_ui_document(1, false, &more).is_ok());
        nodes.push(json!({"type": "status", "label": "超", "value": "1"}));
        let over = json!({"title": "边界", "pages": [{"title": "边界", "nodes": nodes}]});
        assert!(prepare_ui_document(1, false, &over).is_err());
    }

    #[test]
    fn validates_color_fields_and_top_level_nodes() {
        let doc = json!({
            "title": "颜色",
            "nodes": [
                {"type": "text", "text": "动态颜色", "foreground": "#FF8800"},
                {"type": "tile", "label": "麦克风", "action": "emit:1", "background": "{{mic_color}}", "border": "#00ff7f"},
                {"type": "tiles", "columns": 2, "items": [
                    {"label": "灯", "action": "emit:2", "background": "#112233", "foreground": "{{fg}}"}
                ]},
                {"type": "list", "items": [
                    {"label": "条目", "value": "值", "border": "#123456"}
                ]}
            ]
        });
        assert!(document_uses_color_fields(&doc));
        assert!(prepare_ui_document(8, false, &doc).is_ok());
        assert!(prepare_ui_fill(8, &json!({"mic_color": "#FF8800", "fg": "#ffffff"})).is_ok());

        let plain = sample(3, false);
        assert!(!document_uses_color_fields(&plain));

        for bad_color in [json!("red"), json!("#123"), json!("#GGGGGG"), json!("{{bad key}}"), json!("{{}}"), json!(123)] {
            for field in ["foreground", "background", "border"] {
                let bad = json!({
                    "title": "坏色",
                    "nodes": [{"type": "text", "text": "x", field: bad_color}]
                });
                assert!(prepare_ui_document(1, false, &bad).is_err(), "expected bad color {bad_color:?} rejected");
            }
            let bad_item = json!({
                "title": "坏色",
                "nodes": [{"type": "tiles", "items": [{"label": "A", "action": "emit:1", "background": bad_color}]}]
            });
            assert!(prepare_ui_document(1, false, &bad_item).is_err(), "expected bad item color {bad_color:?} rejected");
        }
    }
}
