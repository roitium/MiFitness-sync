use jni::objects::{JByteArray, JClass, JString};
use jni::sys::{jboolean, jbyteArray, jdouble, jint, jlong, jstring, JNI_FALSE, JNI_TRUE};
use jni::JNIEnv;
use kairo_account::{
    block_on, complete_2fa, complete_2fa_with_cookies, login, login_with_ua, refresh_token,
    sync_devices, user_profile, LoginOutcome, MiAccountToken, Pending2fa, DEFAULT_USER_AGENT,
};
use kairo_core::canopus_connect::{
    build_connect_listen, decode_module_message, ConnectPayload,
};
use kairo_core::capture::StandaloneSession;
use kairo_core::client::{ClientError, ClientEvent};
use kairo_core::crypto::parse_auth_key_hex;
use kairo_core::mpp1::Mpp1Frame;
use kairo_core::proto::{CompanionPlatform, SystemTimeSync};
use kairo_core::CORE_VERSION;
use kairo_node::{DeviceMeta, PhoneObservation, RelayClient, SYNC_CORE_VERSION};
use serde_json::json;
use serde_json::Value;
use std::collections::VecDeque;
use std::ops::{Deref, DerefMut};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};
use std::time::Instant;

struct NativeClient {
    session: StandaloneSession,
    pending_writes: VecDeque<Vec<u8>>,
}

impl NativeClient {
    fn new(session: StandaloneSession) -> Self {
        Self {
            session,
            pending_writes: VecDeque::new(),
        }
    }

    fn pop_ble_write(&mut self) -> Option<Vec<u8>> {
        if self.pending_writes.is_empty() {
            self.pending_writes.extend(self.session.drain_ble_writes());
        }
        self.pending_writes.pop_front()
    }
}

impl Deref for NativeClient {
    type Target = StandaloneSession;

    fn deref(&self) -> &Self::Target {
        &self.session
    }
}

impl DerefMut for NativeClient {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.session
    }
}

type SharedClient = Mutex<NativeClient>;

fn client_from_handle<'a>(handle: jlong) -> Option<MutexGuard<'a, NativeClient>> {
    if handle == 0 {
        return None;
    }
    let client = unsafe { &*(handle as *const SharedClient) };
    client.lock().ok()
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn jstring_or_null(env: &mut JNIEnv, value: String) -> jstring {
    match env.new_string(value) {
        Ok(value) => value.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

fn json_error(error: impl ToString) -> String {
    json!({ "ok": false, "error": error.to_string() }).to_string()
}

fn jstring_arg(env: &mut JNIEnv, value: &JString) -> Result<String, String> {
    env.get_string(value)
        .map(|value| value.into())
        .map_err(|error| error.to_string())
}

fn format_events(events: &[ClientEvent]) -> String {
    let mut lines = Vec::with_capacity(events.len());
    for event in events {
        let line = match event {
            ClientEvent::HandshakeComplete => "handshake".to_owned(),
            ClientEvent::Authenticated => "authenticated".to_owned(),
            ClientEvent::SessionReset => "reset".to_owned(),
            ClientEvent::Debug(message) => format!(
                "debug:{}",
                message.replace(['\r', '\n', ':'], " ")
            ),
            ClientEvent::CanopusPayload(payload) => {
                format!("canopus:{}", hex_encode(payload))
            }
            ClientEvent::CanopusEvent { opcode, payload } => {
                format!("canopus_event:{opcode}:{}", hex_encode(payload))
            }
            ClientEvent::CanopusResponse(response) => format!(
                "canopus_response:{}:{}:{:?}:{}",
                response.request_id,
                response.opcode,
                response.result,
                hex_encode(&response.payload)
            ),
            ClientEvent::CanopusTimeout { opcode, request_id } => {
                format!("canopus_timeout:{request_id}:{opcode}")
            }
            ClientEvent::AccountError { account_id, code } => {
                format!("account_error:{account_id}:{code}")
            }
            ClientEvent::Watchface(message) => format!("watchface:{message:?}"),
            ClientEvent::Failed(message) => {
                format!("failed:{}", message.replace(['\r', '\n', ':'], " "))
            }
        };
        lines.push(line);
    }
    lines.join("\n")
}

#[no_mangle]
pub extern "system" fn Java_com_kairo_node_NativeCore_nativeVersion<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
) -> jstring {
    match env.new_string(CORE_VERSION) {
        Ok(value) => value.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

#[no_mangle]
pub extern "system" fn Java_com_kairo_node_NativeCore_nativeSyncVersion<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
) -> jstring {
    match env.new_string(SYNC_CORE_VERSION) {
        Ok(value) => value.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

#[no_mangle]
pub extern "system" fn Java_com_kairo_node_NativeCore_nativePreviewConnectListen<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    module_id: JString<'local>,
    enable: jboolean,
) -> jbyteArray {
    let module_id: String = match env.get_string(&module_id) {
        Ok(value) => value.into(),
        Err(error) => {
            let _ = env.throw_new("java/lang/IllegalArgumentException", error.to_string());
            return std::ptr::null_mut();
        }
    };
    let bytes = match build_connect_listen(&module_id, enable != JNI_FALSE) {
        Ok(value) => value,
        Err(error) => {
            let _ = env.throw_new("java/lang/IllegalArgumentException", error.to_string());
            return std::ptr::null_mut();
        }
    };
    match env.byte_array_from_slice(&bytes) {
        Ok(value) => value.into_raw(),
        Err(error) => {
            let _ = env.throw_new("java/lang/RuntimeException", error.to_string());
            std::ptr::null_mut()
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_com_kairo_node_NativeCore_nativeDecodeConnectMessage<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    payload: JByteArray<'local>,
) -> jstring {
    let bytes = match env.convert_byte_array(&payload) {
        Ok(value) => value,
        Err(error) => {
            let _ = env.throw_new("java/lang/IllegalArgumentException", error.to_string());
            return std::ptr::null_mut();
        }
    };
    let message = match decode_module_message(&bytes) {
        Ok(value) => value,
        Err(error) => {
            let _ = env.throw_new("java/lang/IllegalArgumentException", error.to_string());
            return std::ptr::null_mut();
        }
    };
    let description = match message.payload {
        ConnectPayload::Text(text) => format!("{}:{}", message.module_id, text),
        ConnectPayload::Binary(data) => format!("{}:{} bytes", message.module_id, data.len()),
    };
    match env.new_string(description) {
        Ok(value) => value.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

#[no_mangle]
pub extern "system" fn Java_com_kairo_node_NativeCore_nativeValidateMpp1<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    frame: JByteArray<'local>,
) -> jstring {
    let bytes = match env.convert_byte_array(&frame) {
        Ok(value) => value,
        Err(error) => {
            let _ = env.throw_new("java/lang/IllegalArgumentException", error.to_string());
            return std::ptr::null_mut();
        }
    };
    let description = match Mpp1Frame::parse(&bytes) {
        Ok(frame) => format!(
            "topic={} seq={} capture={} bytes={}",
            frame.topic_id,
            frame.sequence,
            frame.capture_id,
            frame.payload.len()
        ),
        Err(error) => {
            let _ = env.throw_new("java/lang/IllegalArgumentException", error.to_string());
            return std::ptr::null_mut();
        }
    };
    match env.new_string(description) {
        Ok(value) => value.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

#[no_mangle]
pub extern "system" fn Java_com_kairo_node_NativeCore_nativeCreateClient<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    auth_key_hex: JString<'local>,
    phone_nonce: JByteArray<'local>,
    max_write_len: jint,
    force_android: jboolean,
) -> jlong {
    create_native_client(
        &mut env,
        &auth_key_hex,
        &phone_nonce,
        max_write_len,
        force_android,
        None,
    )
}

#[no_mangle]
pub extern "system" fn Java_com_kairo_node_NativeCore_nativeCreateClientWithStorage<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    auth_key_hex: JString<'local>,
    phone_nonce: JByteArray<'local>,
    max_write_len: jint,
    force_android: jboolean,
    storage_dir: JString<'local>,
) -> jlong {
    let storage = match jstring_arg(&mut env, &storage_dir) {
        Ok(value) if value.trim().is_empty() => None,
        Ok(value) => Some(value),
        Err(error) => {
            let _ = env.throw_new("java/lang/IllegalArgumentException", error);
            return 0;
        }
    };
    create_native_client(
        &mut env,
        &auth_key_hex,
        &phone_nonce,
        max_write_len,
        force_android,
        storage,
    )
}

fn create_native_client(
    env: &mut JNIEnv,
    auth_key_hex: &JString,
    phone_nonce: &JByteArray,
    max_write_len: jint,
    force_android: jboolean,
    storage_dir: Option<String>,
) -> jlong {
    let auth_key_text: String = match env.get_string(auth_key_hex) {
        Ok(value) => value.into(),
        Err(error) => {
            let _ = env.throw_new("java/lang/IllegalArgumentException", error.to_string());
            return 0;
        }
    };
    let auth_key = match parse_auth_key_hex(&auth_key_text) {
        Ok(value) => value,
        Err(error) => {
            let _ = env.throw_new("java/lang/IllegalArgumentException", error.to_string());
            return 0;
        }
    };
    let nonce_bytes = match env.convert_byte_array(phone_nonce) {
        Ok(value) => value,
        Err(error) => {
            let _ = env.throw_new("java/lang/IllegalArgumentException", error.to_string());
            return 0;
        }
    };
    let phone_nonce: [u8; 16] = match nonce_bytes.try_into() {
        Ok(value) => value,
        Err(bytes) => {
            let _ = env.throw_new(
                "java/lang/IllegalArgumentException",
                format!("phone nonce must be 16 bytes, got {}", bytes.len()),
            );
            return 0;
        }
    };
    let platform = if force_android == JNI_TRUE {
        CompanionPlatform::Android
    } else {
        CompanionPlatform::Ios
    };
    let client = StandaloneSession::new_with_storage(
        auth_key,
        phone_nonce,
        usize::try_from(max_write_len).unwrap_or(20).max(20),
        platform,
        "Kairo Node",
        Instant::now(),
        storage_dir.map(PathBuf::from),
    );
    let boxed = Box::new(Mutex::new(NativeClient::new(client)));
    Box::into_raw(boxed) as jlong
}

#[no_mangle]
pub extern "system" fn Java_com_kairo_node_NativeCore_nativeDestroyClient<'local>(
    _env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) {
    if handle == 0 {
        return;
    }
    let _ = unsafe { Box::from_raw(handle as *mut SharedClient) };
}

#[no_mangle]
pub extern "system" fn Java_com_kairo_node_NativeCore_nativeClientFeed<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
    bytes: JByteArray<'local>,
) -> jstring {
    let input = match env.convert_byte_array(&bytes) {
        Ok(value) => value,
        Err(error) => {
            let _ = env.throw_new("java/lang/IllegalArgumentException", error.to_string());
            return std::ptr::null_mut();
        }
    };
    let result = match client_from_handle(handle) {
        Some(mut client) => match client.receive_ble(&input, Instant::now()) {
            Ok(events) => format_events(&events),
            Err(error) => format!(
                "error:{}",
                error.to_string().replace(['\r', '\n', ':'], " ")
            ),
        },
        None => "error:invalid native client handle".to_owned(),
    };
    match env.new_string(result) {
        Ok(value) => value.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

#[no_mangle]
pub extern "system" fn Java_com_kairo_node_NativeCore_nativeClientTick<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jstring {
    let result = match client_from_handle(handle) {
        Some(mut client) => format_events(&client.tick(Instant::now())),
        None => "error:invalid native client handle".to_owned(),
    };
    match env.new_string(result) {
        Ok(value) => value.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

#[no_mangle]
pub extern "system" fn Java_com_kairo_node_NativeCore_nativeClientNextTickInMs<'local>(
    _env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jlong {
    let Some(client) = client_from_handle(handle) else {
        return -1;
    };
    match client.next_tick_deadline() {
        Some(deadline) => {
            let remaining = deadline
                .saturating_duration_since(Instant::now())
                .as_millis()
                .min(i64::MAX as u128);
            remaining as jlong
        }
        None => -1,
    }
}

#[no_mangle]
pub extern "system" fn Java_com_kairo_node_NativeCore_nativeClientPopWrite<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jbyteArray {
    let write = client_from_handle(handle).and_then(|mut client| client.pop_ble_write());
    let Some(write) = write else {
        return std::ptr::null_mut();
    };
    match env.byte_array_from_slice(&write) {
        Ok(value) => value.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

#[no_mangle]
pub extern "system" fn Java_com_kairo_node_NativeCore_nativeClientSendCanopus<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
    payload: JByteArray<'local>,
) -> jint {
    let payload = match env.convert_byte_array(&payload) {
        Ok(value) => value,
        Err(error) => {
            let _ = env.throw_new("java/lang/IllegalArgumentException", error.to_string());
            return -1;
        }
    };
    let Some(mut client) = client_from_handle(handle) else {
        let _ = env.throw_new(
            "java/lang/IllegalStateException",
            "invalid native client handle",
        );
        return -1;
    };
    match client.send_canopus(payload, Instant::now()) {
        Ok(sequence) => jint::from(sequence),
        Err(ClientError::NotAuthenticated) => {
            let _ = env.throw_new(
                "java/lang/IllegalStateException",
                "session is not authenticated",
            );
            -1
        }
        Err(error) => {
            let _ = env.throw_new("java/lang/IllegalArgumentException", error.to_string());
            -1
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_com_kairo_node_NativeCore_nativeClientSendTimeSync<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
    year: jint,
    month: jint,
    day: jint,
    hour: jint,
    minute: jint,
    second: jint,
    millisecond: jint,
    timezone_offset_blocks: jint,
    timezone_dst_blocks: jint,
    timezone_id: JString<'local>,
    is_12_hour: jboolean,
) -> jint {
    let timezone_id = match jstring_arg(&mut env, &timezone_id) {
        Ok(value) => value,
        Err(error) => {
            let _ = env.throw_new("java/lang/IllegalArgumentException", error);
            return -1;
        }
    };
    let props = (|| -> Result<SystemTimeSync, String> {
        Ok(SystemTimeSync {
            year: u32::try_from(year).map_err(|_| "year must be non-negative".to_owned())?,
            month: u32::try_from(month).map_err(|_| "month must be non-negative".to_owned())?,
            day: u32::try_from(day).map_err(|_| "day must be non-negative".to_owned())?,
            hour: u32::try_from(hour).map_err(|_| "hour must be non-negative".to_owned())?,
            minute: u32::try_from(minute).map_err(|_| "minute must be non-negative".to_owned())?,
            second: u32::try_from(second).map_err(|_| "second must be non-negative".to_owned())?,
            millisecond: u32::try_from(millisecond)
                .map_err(|_| "millisecond must be non-negative".to_owned())?,
            timezone_offset_blocks,
            timezone_dst_blocks,
            timezone_id,
            is_12_hour: is_12_hour != JNI_FALSE,
        })
    })();
    let props = match props {
        Ok(props) => props,
        Err(error) => {
            let _ = env.throw_new("java/lang/IllegalArgumentException", error);
            return -1;
        }
    };
    let Some(mut client) = client_from_handle(handle) else {
        let _ = env.throw_new(
            "java/lang/IllegalStateException",
            "invalid native client handle",
        );
        return -1;
    };
    match client.send_system_time(&props, Instant::now()) {
        Ok(sequence) => jint::from(sequence),
        Err(ClientError::NotAuthenticated) => {
            let _ = env.throw_new(
                "java/lang/IllegalStateException",
                "session is not authenticated",
            );
            -1
        }
        Err(error) => {
            let _ = env.throw_new("java/lang/IllegalArgumentException", error.to_string());
            -1
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_com_kairo_node_NativeCore_nativeClientSendConnectListen<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
    module_id: JString<'local>,
    enable: jboolean,
) -> jint {
    let module_id: String = match env.get_string(&module_id) {
        Ok(value) => value.into(),
        Err(error) => {
            let _ = env.throw_new("java/lang/IllegalArgumentException", error.to_string());
            return -1;
        }
    };
    let Some(mut client) = client_from_handle(handle) else {
        let _ = env.throw_new(
            "java/lang/IllegalStateException",
            "invalid native client handle",
        );
        return -1;
    };
    match client.send_connect_listen(&module_id, enable != JNI_FALSE, Instant::now()) {
        Ok(request_id) => jint::try_from(request_id).unwrap_or(i32::MAX),
        Err(error) => {
            let _ = env.throw_new("java/lang/IllegalArgumentException", error.to_string());
            -1
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_com_kairo_node_NativeCore_nativeClientIsAuthenticated<'local>(
    _env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jboolean {
    match client_from_handle(handle) {
        Some(client) if client.is_authenticated() => JNI_TRUE,
        _ => JNI_FALSE,
    }
}

fn capture_snapshot_json(client: &mut StandaloneSession) -> String {
    serde_json::to_string(&client.capture())
        .unwrap_or_else(|error| json_error(format!("无法序列化采集状态：{error}")))
}

#[no_mangle]
pub extern "system" fn Java_com_kairo_node_NativeCore_nativeCaptureSnapshot<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jstring {
    let Some(mut client) = client_from_handle(handle) else {
        return jstring_or_null(&mut env, json_error("invalid native client handle"));
    };
    let result = capture_snapshot_json(&mut client);
    match env.new_string(result) {
        Ok(value) => value.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

#[no_mangle]
pub extern "system" fn Java_com_kairo_node_NativeCore_nativeCaptureConfigure<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
    config_json: JString<'local>,
) -> jstring {
    let raw = match jstring_arg(&mut env, &config_json) {
        Ok(value) => value,
        Err(error) => return jstring_or_null(&mut env, json_error(error)),
    };
    let value: Value = match serde_json::from_str(&raw) {
        Ok(value) => value,
        Err(error) => {
            return jstring_or_null(&mut env, json_error(format!("无效的配置 JSON：{error}")))
        }
    };
    let Some(mut client) = client_from_handle(handle) else {
        return jstring_or_null(&mut env, json_error("invalid native client handle"));
    };
    let high_hz = value
        .get("highHz")
        .and_then(Value::as_u64)
        .map(|value| value as u32);
    let low_hz = value
        .get("lowHz")
        .and_then(Value::as_u64)
        .map(|value| value as u32);
    let p1_high = value.get("p1High").and_then(Value::as_bool);
    let p2_high = value.get("p2High").and_then(Value::as_bool);
    let record_minutes = value
        .get("recordMinutes")
        .and_then(Value::as_u64)
        .map(|value| value as u32);
    let record_max_mib = value
        .get("recordMaxMib")
        .and_then(Value::as_u64)
        .map(|value| value as u32);
    let wave_topic = value
        .get("waveTopic")
        .and_then(Value::as_str)
        .map(str::to_string);
    let wave_channel = value
        .get("waveChannel")
        .and_then(Value::as_u64)
        .map(|value| value as usize);
    let wave_filtered = value.get("waveFiltered").and_then(Value::as_bool);
    let persist_local = value.get("persistLocal").and_then(Value::as_bool);
    client.configure(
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
    let result = capture_snapshot_json(&mut client);
    match env.new_string(result) {
        Ok(value) => value.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

#[no_mangle]
pub extern "system" fn Java_com_kairo_node_NativeCore_nativeCaptureAction<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
    action: JString<'local>,
    args_json: JString<'local>,
) -> jstring {
    let action = match jstring_arg(&mut env, &action) {
        Ok(value) => value,
        Err(error) => return jstring_or_null(&mut env, json_error(error)),
    };
    let raw_args = match jstring_arg(&mut env, &args_json) {
        Ok(value) if !value.trim().is_empty() => value,
        Ok(_) => "{}".to_string(),
        Err(error) => return jstring_or_null(&mut env, json_error(error)),
    };
    let args: Value = match serde_json::from_str(&raw_args) {
        Ok(value) => value,
        Err(error) => {
            return jstring_or_null(&mut env, json_error(format!("无效的参数 JSON：{error}")))
        }
    };
    let Some(mut client) = client_from_handle(handle) else {
        return jstring_or_null(&mut env, json_error("invalid native client handle"));
    };
    let now = Instant::now();
    let result = match action.as_str() {
        "start" => client.start_stream(now),
        "stop" => client.stop(now),
        "start_record" => client.start_record(now),
        "list_records" => client.list_records(now),
        "replay_record" => args
            .get("captureId")
            .and_then(Value::as_u64)
            .ok_or_else(|| "缺少 captureId".to_string())
            .and_then(|capture_id| client.replay_record(capture_id as u32, now)),
        "delete_record" => args
            .get("captureId")
            .and_then(Value::as_u64)
            .ok_or_else(|| "缺少 captureId".to_string())
            .and_then(|capture_id| client.delete_record(capture_id as u32, now)),
        "probe_all" => client.probe_all(now),
        "refresh" => client.refresh(now),
        "audio_start" => client.audio_command("AUDIO_START", now),
        "audio_stop" => client.audio_command("AUDIO_STOP", now),
        "audio_status" => client.audio_command("AUDIO_STATUS", now),
        "select_topic" => {
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| "缺少节点名称".to_string());
            match name {
                Ok(name) => {
                    let selected = args
                        .get("selected")
                        .and_then(Value::as_bool)
                        .unwrap_or(true);
                    client.select_topic(name, selected);
                    Ok(())
                }
                Err(error) => Err(error),
            }
        }
        "selection" => args
            .get("mode")
            .and_then(Value::as_str)
            .ok_or_else(|| "缺少选择模式".to_string())
            .and_then(|mode| client.set_selection_mode(mode)),
        "delete_local_file" => args
            .get("path")
            .and_then(Value::as_str)
            .ok_or_else(|| "缺少本地文件路径".to_string())
            .and_then(|path| client.delete_local_file(path)),
        _ => Err(format!("未知的采集动作：{action}")),
    };
    match result {
        Ok(()) => {
            let snapshot = capture_snapshot_json(&mut client);
            match env.new_string(snapshot) {
                Ok(value) => value.into_raw(),
                Err(_) => std::ptr::null_mut(),
            }
        }
        Err(error) => {
            let _ = env.throw_new("java/lang/IllegalArgumentException", error);
            std::ptr::null_mut()
        }
    }
}

fn module_snapshot_json(client: &StandaloneSession) -> String {
    serde_json::to_string(&client.module_snapshot())
        .unwrap_or_else(|error| json_error(format!("无法序列化模块状态：{error}")))
}

#[no_mangle]
pub extern "system" fn Java_com_kairo_node_NativeCore_nativeModuleSnapshot<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jstring {
    let Some(client) = client_from_handle(handle) else {
        return jstring_or_null(&mut env, json_error("invalid native client handle"));
    };
    jstring_or_null(&mut env, module_snapshot_json(&client))
}

#[no_mangle]
pub extern "system" fn Java_com_kairo_node_NativeCore_nativeModuleRefresh<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jstring {
    let Some(mut client) = client_from_handle(handle) else {
        return jstring_or_null(&mut env, json_error("invalid native client handle"));
    };
    match client.refresh_modules(Instant::now()) {
        Ok(()) => {}
        Err(error) => {
            let _ = env.throw_new("java/lang/IllegalArgumentException", error);
            return std::ptr::null_mut();
        }
    }
    jstring_or_null(&mut env, module_snapshot_json(&client))
}

#[no_mangle]
pub extern "system" fn Java_com_kairo_node_NativeCore_nativeModuleAction<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
    action: JString<'local>,
    module_id: JString<'local>,
) -> jstring {
    let action = match jstring_arg(&mut env, &action) {
        Ok(value) => value,
        Err(error) => {
            let _ = env.throw_new("java/lang/IllegalArgumentException", error);
            return std::ptr::null_mut();
        }
    };
    let module_id = match jstring_arg(&mut env, &module_id) {
        Ok(value) => value,
        Err(error) => {
            let _ = env.throw_new("java/lang/IllegalArgumentException", error);
            return std::ptr::null_mut();
        }
    };
    let Some(mut client) = client_from_handle(handle) else {
        let _ = env.throw_new(
            "java/lang/IllegalStateException",
            "invalid native client handle",
        );
        return std::ptr::null_mut();
    };
    if let Err(error) =
        client.module_action(&action, &module_id, Instant::now())
    {
        let _ = env.throw_new("java/lang/IllegalArgumentException", error);
        return std::ptr::null_mut();
    }
    jstring_or_null(&mut env, module_snapshot_json(&client))
}

#[no_mangle]
pub extern "system" fn Java_com_kairo_node_NativeCore_nativeModuleSetBoot<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
    pinned: jboolean,
) -> jstring {
    let Some(mut client) = client_from_handle(handle) else {
        let _ = env.throw_new(
            "java/lang/IllegalStateException",
            "invalid native client handle",
        );
        return std::ptr::null_mut();
    };
    if let Err(error) = client.set_module_boot(pinned != 0, Instant::now()) {
        let _ = env.throw_new("java/lang/IllegalArgumentException", error);
        return std::ptr::null_mut();
    }
    jstring_or_null(&mut env, module_snapshot_json(&client))
}

#[no_mangle]
pub extern "system" fn Java_com_kairo_node_NativeCore_nativeModuleInstall<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
    package: JByteArray<'local>,
) -> jstring {
    let bytes = match env.convert_byte_array(&package) {
        Ok(value) => value,
        Err(error) => {
            let _ = env.throw_new("java/lang/IllegalArgumentException", error.to_string());
            return std::ptr::null_mut();
        }
    };
    let Some(mut client) = client_from_handle(handle) else {
        let _ = env.throw_new(
            "java/lang/IllegalStateException",
            "invalid native client handle",
        );
        return std::ptr::null_mut();
    };
    if let Err(error) = client.install_module(&bytes, Instant::now()) {
        let _ = env.throw_new("java/lang/IllegalArgumentException", error);
        return std::ptr::null_mut();
    }
    jstring_or_null(&mut env, module_snapshot_json(&client))
}

#[no_mangle]
pub extern "system" fn Java_com_kairo_node_NativeCore_nativeFileUpload<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
    path: JString<'local>,
    data: JByteArray<'local>,
) -> jstring {
    let path = match jstring_arg(&mut env, &path) {
        Ok(value) => value,
        Err(error) => {
            let _ = env.throw_new("java/lang/IllegalArgumentException", error);
            return std::ptr::null_mut();
        }
    };
    let bytes = match env.convert_byte_array(&data) {
        Ok(value) => value,
        Err(error) => {
            let _ = env.throw_new("java/lang/IllegalArgumentException", error.to_string());
            return std::ptr::null_mut();
        }
    };
    let Some(mut client) = client_from_handle(handle) else {
        let _ = env.throw_new(
            "java/lang/IllegalStateException",
            "invalid native client handle",
        );
        return std::ptr::null_mut();
    };
    if let Err(error) = client.upload_file(&path, &bytes, Instant::now()) {
        let _ = env.throw_new("java/lang/IllegalArgumentException", error);
        return std::ptr::null_mut();
    }
    jstring_or_null(&mut env, module_snapshot_json(&client))
}

fn device_snapshot_json(client: &StandaloneSession) -> String {
    let mut value = serde_json::to_value(client.device_snapshot()).unwrap_or_else(|_| json!({}));
    if let Some(object) = value.as_object_mut() {
        object.insert(
            "watchface".to_owned(),
            serde_json::to_value(client.watchface_snapshot()).unwrap_or(serde_json::Value::Null),
        );
    }
    value.to_string()
}

#[no_mangle]
pub extern "system" fn Java_com_kairo_node_NativeCore_nativeWatchfaceInstall<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
    file_name: JString<'local>,
    id_override: JString<'local>,
    version_code: jlong,
    force_overwrite: jboolean,
    data: JByteArray<'local>,
) -> jstring {
    let file_name = match jstring_arg(&mut env, &file_name) {
        Ok(value) => value,
        Err(error) => {
            let _ = env.throw_new("java/lang/IllegalArgumentException", error);
            return std::ptr::null_mut();
        }
    };
    let id_override = match jstring_arg(&mut env, &id_override) {
        Ok(value) => value,
        Err(error) => {
            let _ = env.throw_new("java/lang/IllegalArgumentException", error);
            return std::ptr::null_mut();
        }
    };
    if version_code < 0 || version_code > u32::MAX as jlong {
        let _ = env.throw_new(
            "java/lang/IllegalArgumentException",
            "表盘版本号必须是非负整数".to_owned(),
        );
        return std::ptr::null_mut();
    }
    let bytes = match env.convert_byte_array(&data) {
        Ok(value) => value,
        Err(error) => {
            let _ = env.throw_new("java/lang/IllegalArgumentException", error.to_string());
            return std::ptr::null_mut();
        }
    };
    let Some(mut client) = client_from_handle(handle) else {
        let _ = env.throw_new(
            "java/lang/IllegalStateException",
            "invalid native client handle",
        );
        return std::ptr::null_mut();
    };
    let id_trimmed = id_override.trim();
    let id_option = (!id_trimmed.is_empty()).then_some(id_trimmed);
    let version_option = (version_code > 0).then_some(version_code as u32);
    if let Err(error) = client.install_watchface(
        &file_name,
        id_option,
        version_option,
        force_overwrite != JNI_FALSE,
        &bytes,
        Instant::now(),
    ) {
        let _ = env.throw_new("java/lang/IllegalArgumentException", error);
        return std::ptr::null_mut();
    }
    jstring_or_null(&mut env, device_snapshot_json(&client))
}

#[no_mangle]
pub extern "system" fn Java_com_kairo_node_NativeCore_nativeDeviceSnapshot<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jstring {
    let Some(client) = client_from_handle(handle) else {
        return jstring_or_null(&mut env, json_error("invalid native client handle"));
    };
    jstring_or_null(&mut env, device_snapshot_json(&client))
}

#[no_mangle]
pub extern "system" fn Java_com_kairo_node_NativeCore_nativeDeviceAction<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
    action_json: JString<'local>,
) -> jstring {
    let action_json = match jstring_arg(&mut env, &action_json) {
        Ok(value) => value,
        Err(error) => {
            let _ = env.throw_new("java/lang/IllegalArgumentException", error);
            return std::ptr::null_mut();
        }
    };
    let Some(mut client) = client_from_handle(handle) else {
        let _ = env.throw_new(
            "java/lang/IllegalStateException",
            "invalid native client handle",
        );
        return std::ptr::null_mut();
    };
    if let Err(error) = client.device_action(&action_json, Instant::now()) {
        let _ = env.throw_new("java/lang/IllegalArgumentException", error);
        return std::ptr::null_mut();
    }
    jstring_or_null(&mut env, device_snapshot_json(&client))
}

#[no_mangle]
pub extern "system" fn Java_com_kairo_node_NativeCore_nativeCaptureExport<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
    capture_id: jint,
    format: JString<'local>,
) -> jbyteArray {
    let format = match jstring_arg(&mut env, &format) {
        Ok(value) => value,
        Err(error) => {
            let _ = env.throw_new("java/lang/IllegalArgumentException", error);
            return std::ptr::null_mut();
        }
    };
    let Some(client) = client_from_handle(handle) else {
        let _ = env.throw_new(
            "java/lang/IllegalStateException",
            "invalid native client handle",
        );
        return std::ptr::null_mut();
    };
    let bytes = match client.export_record(capture_id as u32, &format) {
        Ok(bytes) => bytes,
        Err(error) => {
            let _ = env.throw_new("java/lang/IllegalArgumentException", error);
            return std::ptr::null_mut();
        }
    };
    match env.byte_array_from_slice(&bytes) {
        Ok(value) => value.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

fn parse_token_arg(env: &mut JNIEnv, token: &JString) -> Result<MiAccountToken, String> {
    let raw = jstring_arg(env, token)?;
    serde_json::from_str::<MiAccountToken>(&raw)
        .map_err(|error| format!("无效的小米账号令牌: {error}"))
}

#[no_mangle]
pub extern "system" fn Java_com_kairo_node_NativeCore_nativeAccountLogin<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    username: JString<'local>,
    password: JString<'local>,
) -> jstring {
    let result = (|| -> String {
        let username = match jstring_arg(&mut env, &username) {
            Ok(value) => value,
            Err(error) => return json_error(error),
        };
        let password = match jstring_arg(&mut env, &password) {
            Ok(value) => value,
            Err(error) => return json_error(error),
        };
        match block_on(login(&username, &password)) {
            outcome => login_outcome_json(outcome),
        }
    })();
    jstring_or_null(&mut env, result)
}

fn login_outcome_json<E: ToString>(outcome: Result<LoginOutcome, E>) -> String {
    match outcome {
        Ok(LoginOutcome::Ok { token, profile }) => json!({
            "ok": true,
            "status": "ok",
            "token": token,
            "profile": profile,
        })
        .to_string(),
        Ok(LoginOutcome::Needs2fa { url, pending }) => json!({
            "ok": true,
            "status": "needs_2fa",
            "url": url,
            "pending": pending,
        })
        .to_string(),
        Err(error) => json_error(error),
    }
}

#[no_mangle]
pub extern "system" fn Java_com_kairo_node_NativeCore_nativeAccountLoginWithUa<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    username: JString<'local>,
    password: JString<'local>,
    user_agent: JString<'local>,
) -> jstring {
    let result = (|| -> String {
        let username = match jstring_arg(&mut env, &username) {
            Ok(value) => value,
            Err(error) => return json_error(error),
        };
        let password = match jstring_arg(&mut env, &password) {
            Ok(value) => value,
            Err(error) => return json_error(error),
        };
        let user_agent = match jstring_arg(&mut env, &user_agent) {
            Ok(value) => value,
            Err(error) => return json_error(error),
        };
        login_outcome_json(block_on(login_with_ua(
            &username,
            &password,
            &user_agent,
        )))
    })();
    jstring_or_null(&mut env, result)
}

#[no_mangle]
pub extern "system" fn Java_com_kairo_node_NativeCore_nativeAccountUserAgent<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
) -> jstring {
    jstring_or_null(&mut env, DEFAULT_USER_AGENT.to_string())
}

#[no_mangle]
pub extern "system" fn Java_com_kairo_node_NativeCore_nativeAccountComplete2fa<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    pending_json: JString<'local>,
    sts_url: JString<'local>,
) -> jstring {
    let result = (|| -> String {
        let pending_raw = match jstring_arg(&mut env, &pending_json) {
            Ok(value) => value,
            Err(error) => return json_error(error),
        };
        let pending = match serde_json::from_str::<Pending2fa>(&pending_raw) {
            Ok(value) => value,
            Err(error) => return json_error(format!("无效的 2FA 会话: {error}")),
        };
        let sts_url = match jstring_arg(&mut env, &sts_url) {
            Ok(value) => value,
            Err(error) => return json_error(error),
        };
        match block_on(complete_2fa(
            &pending,
            (!sts_url.trim().is_empty()).then_some(sts_url.as_str()),
        )) {
            Ok(session) => json!({
                "ok": true,
                "token": session.token,
                "profile": session.profile,
            })
            .to_string(),
            Err(error) => json_error(error),
        }
    })();
    jstring_or_null(&mut env, result)
}

#[no_mangle]
pub extern "system" fn Java_com_kairo_node_NativeCore_nativeAccountCompleteWeb2fa<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    pending_json: JString<'local>,
    cookie_header: JString<'local>,
    user_agent: JString<'local>,
) -> jstring {
    let result = (|| -> String {
        let pending_raw = match jstring_arg(&mut env, &pending_json) {
            Ok(value) => value,
            Err(error) => return json_error(error),
        };
        let pending = match serde_json::from_str::<Pending2fa>(&pending_raw) {
            Ok(value) => value,
            Err(error) => return json_error(format!("无效的 2FA 会话: {error}")),
        };
        let cookie_header = match jstring_arg(&mut env, &cookie_header) {
            Ok(value) => value,
            Err(error) => return json_error(error),
        };
        let user_agent = match jstring_arg(&mut env, &user_agent) {
            Ok(value) => value,
            Err(error) => return json_error(error),
        };
        match block_on(complete_2fa_with_cookies(
            &pending,
            &cookie_header,
            &user_agent,
        )) {
            Ok(session) => json!({
                "ok": true,
                "token": session.token,
                "profile": session.profile,
            })
            .to_string(),
            Err(error) => json_error(error),
        }
    })();
    jstring_or_null(&mut env, result)
}

#[no_mangle]
pub extern "system" fn Java_com_kairo_node_NativeCore_nativeAccountRefresh<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    token_json: JString<'local>,
) -> jstring {
    let result = (|| -> String {
        let token = match parse_token_arg(&mut env, &token_json) {
            Ok(value) => value,
            Err(error) => return json_error(error),
        };
        match block_on(refresh_token(&token)) {
            Ok(session) => json!({
                "ok": true,
                "token": session.token,
                "profile": session.profile,
            })
            .to_string(),
            Err(error) => json_error(error),
        }
    })();
    jstring_or_null(&mut env, result)
}

#[no_mangle]
pub extern "system" fn Java_com_kairo_node_NativeCore_nativeAccountUserInfo<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    token_json: JString<'local>,
) -> jstring {
    let result = (|| -> String {
        let token = match parse_token_arg(&mut env, &token_json) {
            Ok(value) => value,
            Err(error) => return json_error(error),
        };
        match block_on(user_profile(&token)) {
            Ok(profile) => json!({ "ok": true, "profile": profile }).to_string(),
            Err(error) => json_error(error),
        }
    })();
    jstring_or_null(&mut env, result)
}

#[no_mangle]
pub extern "system" fn Java_com_kairo_node_NativeCore_nativeAccountSyncDevices<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    token_json: JString<'local>,
) -> jstring {
    let result = (|| -> String {
        let token = match parse_token_arg(&mut env, &token_json) {
            Ok(value) => value,
            Err(error) => return json_error(error),
        };
        match block_on(sync_devices(&token)) {
            Ok(synced) => json!({
                "ok": true,
                "token": synced.token,
                "profile": synced.profile,
                "devices": synced.devices,
            })
            .to_string(),
            Err(error) => json_error(error),
        }
    })();
    jstring_or_null(&mut env, result)
}

type SharedRelay = Mutex<RelayClient>;

fn relay_from_handle<'a>(handle: jlong) -> Option<MutexGuard<'a, RelayClient>> {
    if handle == 0 {
        return None;
    }
    let relay = unsafe { &*(handle as *const SharedRelay) };
    relay.lock().ok()
}

fn relay_now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

#[no_mangle]
pub extern "system" fn Java_com_kairo_node_NativeCore_nativeRelayCreate<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    storage_dir: JString<'local>,
    endpoint: JString<'local>,
    token: JString<'local>,
    enabled: jboolean,
) -> jlong {
    let storage_dir = match jstring_arg(&mut env, &storage_dir) {
        Ok(value) => value,
        Err(error) => {
            let _ = env.throw_new("java/lang/IllegalArgumentException", error);
            return 0;
        }
    };
    let endpoint = match jstring_arg(&mut env, &endpoint) {
        Ok(value) => value,
        Err(error) => {
            let _ = env.throw_new("java/lang/IllegalArgumentException", error);
            return 0;
        }
    };
    let token = match jstring_arg(&mut env, &token) {
        Ok(value) => value,
        Err(error) => {
            let _ = env.throw_new("java/lang/IllegalArgumentException", error);
            return 0;
        }
    };
    match RelayClient::new(
        &PathBuf::from(storage_dir),
        &endpoint,
        &token,
        enabled != JNI_FALSE,
        relay_now_ms(),
    ) {
        Ok(client) => Box::into_raw(Box::new(Mutex::new(client))) as jlong,
        Err(error) => {
            let _ = env.throw_new("java/lang/IllegalArgumentException", error.to_string());
            0
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_com_kairo_node_NativeCore_nativeRelayDestroy<'local>(
    _env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) {
    if handle == 0 {
        return;
    }
    let relay = unsafe { Box::from_raw(handle as *mut SharedRelay) };
    drop(relay);
}

#[no_mangle]
pub extern "system" fn Java_com_kairo_node_NativeCore_nativeRelayConfigure<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
    endpoint: JString<'local>,
    token: JString<'local>,
    enabled: jboolean,
) -> jstring {
    let result = (|| -> String {
        let endpoint = match jstring_arg(&mut env, &endpoint) {
            Ok(value) => value,
            Err(error) => return json_error(error),
        };
        let token = match jstring_arg(&mut env, &token) {
            Ok(value) => value,
            Err(error) => return json_error(error),
        };
        let Some(client) = relay_from_handle(handle) else {
            return json_error("invalid relay handle");
        };
        match client.configure(&endpoint, &token, enabled != JNI_FALSE, relay_now_ms()) {
            Ok(result) => json!({
                "ok": true,
                "status": result.status,
                "queueReset": result.queue_reset,
            })
            .to_string(),
            Err(error) => json_error(error),
        }
    })();
    jstring_or_null(&mut env, result)
}

#[no_mangle]
pub extern "system" fn Java_com_kairo_node_NativeCore_nativeRelayStatus<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jstring {
    let result = match relay_from_handle(handle) {
        Some(client) => json!({ "ok": true, "status": client.status() }).to_string(),
        None => json_error("invalid relay handle"),
    };
    jstring_or_null(&mut env, result)
}

#[no_mangle]
pub extern "system" fn Java_com_kairo_node_NativeCore_nativeRelaySetDevice<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
    device_name: JString<'local>,
) -> jstring {
    let result = (|| -> String {
        let name = match jstring_arg(&mut env, &device_name) {
            Ok(value) => value,
            Err(error) => return json_error(error),
        };
        let Some(client) = relay_from_handle(handle) else {
            return json_error("invalid relay handle");
        };
        let device = if name.trim().is_empty() {
            None
        } else {
            Some(DeviceMeta {
                display_name: name,
                ..DeviceMeta::default()
            })
        };
        client.set_device(device);
        json!({ "ok": true }).to_string()
    })();
    jstring_or_null(&mut env, result)
}

#[no_mangle]
pub extern "system" fn Java_com_kairo_node_NativeCore_nativeRelayEnqueueEvent<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
    name: JString<'local>,
    data_json: JString<'local>,
) -> jstring {
    let result = (|| -> String {
        let name = match jstring_arg(&mut env, &name) {
            Ok(value) => value,
            Err(error) => return json_error(error),
        };
        let data_text = match jstring_arg(&mut env, &data_json) {
            Ok(value) => value,
            Err(error) => return json_error(error),
        };
        let data: serde_json::Value = match serde_json::from_str(&data_text) {
            Ok(value) => value,
            Err(error) => return json_error(format!("invalid event data: {error}")),
        };
        let Some(client) = relay_from_handle(handle) else {
            return json_error("invalid relay handle");
        };
        match client.enqueue_event(&name, data) {
            Ok(queued) => json!({ "ok": true, "queued": queued }).to_string(),
            Err(error) => json_error(error),
        }
    })();
    jstring_or_null(&mut env, result)
}

#[no_mangle]
pub extern "system" fn Java_com_kairo_node_NativeCore_nativeRelayObservePhone<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
    ble_connected: jboolean,
    authenticated: jboolean,
    battery_pct: jdouble,
    has_battery: jboolean,
    charging: jboolean,
    has_charging: jboolean,
) -> jstring {
    let result = (|| -> String {
        let Some(client) = relay_from_handle(handle) else {
            return json_error("invalid relay handle");
        };
        let observation = PhoneObservation {
            ble_connected: ble_connected != JNI_FALSE,
            authenticated: authenticated != JNI_FALSE,
            battery_pct: if has_battery != JNI_FALSE && battery_pct.is_finite() {
                Some(battery_pct)
            } else {
                None
            },
            charging: if has_charging != JNI_FALSE {
                Some(charging != JNI_FALSE)
            } else {
                None
            },
            ..Default::default()
        };
        match client.observe_phone(&observation) {
            Ok(changed) => json!({ "ok": true, "changed": changed }).to_string(),
            Err(error) => json_error(error),
        }
    })();
    jstring_or_null(&mut env, result)
}

#[no_mangle]
pub extern "system" fn Java_com_kairo_node_NativeCore_nativeRelayObserveTelemetry<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
    observation_json: JString<'local>,
) -> jstring {
    let result = (|| -> String {
        let text = match jstring_arg(&mut env, &observation_json) {
            Ok(value) => value,
            Err(error) => return json_error(error),
        };
        let observation: PhoneObservation = match serde_json::from_str(&text) {
            Ok(value) => value,
            Err(error) => return json_error(format!("invalid relay observation: {error}")),
        };
        let Some(client) = relay_from_handle(handle) else {
            return json_error("invalid relay handle");
        };
        match client.observe_phone(&observation) {
            Ok(changed) => json!({ "ok": true, "changed": changed }).to_string(),
            Err(error) => json_error(error),
        }
    })();
    jstring_or_null(&mut env, result)
}

#[no_mangle]
pub extern "system" fn Java_com_kairo_node_NativeCore_nativeRelayFlushHealth<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    capture_handle: jlong,
    relay_handle: jlong,
) -> jstring {
    let result = (|| -> String {
        let Some(mut capture) = client_from_handle(capture_handle) else {
            return json_error("invalid capture handle");
        };
        let pending = capture.pending_health_records(128);
        if pending.is_empty() {
            return json!({"ok": true, "queued": 0}).to_string();
        }
        let Some(relay) = relay_from_handle(relay_handle) else {
            return json_error("invalid relay handle");
        };
        match relay.enqueue_event("health.capture", json!({ "records": pending })) {
            Ok(true) => {
                capture.acknowledge_health_records(pending.len());
                json!({"ok": true, "queued": pending.len()}).to_string()
            }
            Ok(false) => json!({"ok": true, "queued": 0}).to_string(),
            Err(error) => json_error(error),
        }
    })();
    jstring_or_null(&mut env, result)
}

#[no_mangle]
pub extern "system" fn Java_com_kairo_node_NativeCore_nativeRelayNextCommand<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jstring {
    let result = (|| -> String {
        let Some(client) = relay_from_handle(handle) else {
            return String::new();
        };
        match client.next_command() {
            Some(command) => serde_json::to_string(&command).unwrap_or_default(),
            None => String::new(),
        }
    })();
    jstring_or_null(&mut env, result)
}

#[no_mangle]
pub extern "system" fn Java_com_kairo_node_NativeCore_nativeRelayAckCommand<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
    command_id: JString<'local>,
    ok: jboolean,
    error: JString<'local>,
    rtt_ms: jlong,
) -> jstring {
    let result = (|| -> String {
        let command_id = match jstring_arg(&mut env, &command_id) {
            Ok(value) => value,
            Err(error) => return json_error(error),
        };
        let error_text = match jstring_arg(&mut env, &error) {
            Ok(value) => value,
            Err(error) => return json_error(error),
        };
        let Some(client) = relay_from_handle(handle) else {
            return json_error("invalid relay handle");
        };
        let failure = if ok == JNI_TRUE {
            None
        } else if error_text.trim().is_empty() {
            Some("command failed".to_owned())
        } else {
            Some(error_text)
        };
        let rtt = if rtt_ms >= 0 { Some(rtt_ms) } else { None };
        match client.ack_command(&command_id, ok == JNI_TRUE, failure, rtt) {
            Ok(acked) => json!({ "ok": true, "acked": acked }).to_string(),
            Err(error) => json_error(error),
        }
    })();
    jstring_or_null(&mut env, result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_client_preserves_every_queued_ble_write() {
        let session = StandaloneSession::new(
            [0u8; 16],
            [0u8; 16],
            20,
            CompanionPlatform::Ios,
            "test",
            Instant::now(),
        );
        let mut client = NativeClient::new(session);
        client
            .pending_writes
            .extend([vec![1], vec![2, 3], vec![4, 5, 6]]);

        assert_eq!(client.pop_ble_write(), Some(vec![1]));
        assert_eq!(client.pop_ble_write(), Some(vec![2, 3]));
        assert_eq!(client.pop_ble_write(), Some(vec![4, 5, 6]));
        let initial = client
            .pop_ble_write()
            .expect("queued initial session write");
        assert_eq!(&initial[..2], &[0xa5, 0xa5]);
    }
}
