//! Xiaomi watchface installation over the L1 / SAR / L2 link.
//!
//! Only plain `.bin` watchfaces are supported. The flow mirrors AstroBox:
//! 1. encrypted PB `WatchFace.PrepareInfo` request (WearPacket type 4),
//! 2. encrypted PB `Mass.PrepareRequest` (WearPacket type 22, Mass field 1),
//! 3. plaintext L2 channel 2 mass fragments carrying a framed stream
//!    `[0x00, 0x10, md5(whole file), remaining_len LE, body, crc32 LE]`,
//! 4. PB `WatchFace.InstallResult` (success code 2 or 3).

use crate::client::{ClientError, MiWearClient};
use md5::{Digest, Md5};
use serde::Serialize;
use std::time::{Duration, Instant};

pub const WATCHFACE_MAGIC: [u8; 4] = [0x5A, 0xA5, 0x34, 0x12];
pub const WEAR_TYPE_WATCH_FACE: u32 = 4;
pub const WEAR_TYPE_MASS: u32 = 22;
pub const WATCH_FACE_ID_PREPARE: u32 = 4;
pub const MASS_DATA_TYPE_WATCHFACE: u32 = 16;
pub const MAX_WATCHFACE_BYTES: usize = 16 * 1024 * 1024;

const ID_FIELD_OFFSET: usize = 34;
const ID_FIELD_LEN: usize = 24;
const DEFAULT_SLICE_LENGTH: u32 = 4096;
const PREPARE_TIMEOUT: Duration = Duration::from_secs(30);
const UPLOAD_STALL_TIMEOUT: Duration = Duration::from_secs(60);
const RESULT_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_PENDING_FRAGMENTS: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MassPrepareReply {
    pub data_id: Vec<u8>,
    pub status: u32,
    pub select_compress_mode: u32,
    pub remained_data_length: u64,
    pub expected_slice_length: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallResultInfo {
    pub id: String,
    pub code: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WatchfaceMessage {
    pub watch_prepare_status: Option<u32>,
    pub watch_prepare_reply_status: Option<u32>,
    pub watch_expected_slice_length: Option<u32>,
    pub install_result: Option<InstallResultInfo>,
    pub mass_prepare: Option<MassPrepareReply>,
}

impl WatchfaceMessage {
    pub fn has_any(&self) -> bool {
        self.watch_prepare_status.is_some()
            || self.watch_prepare_reply_status.is_some()
            || self.watch_expected_slice_length.is_some()
            || self.install_result.is_some()
            || self.mass_prepare.is_some()
    }
}

#[derive(Debug, Clone)]
pub struct PreparedWatchface {
    pub id: String,
    pub version_code: u32,
    pub bytes: Vec<u8>,
    pub md5: [u8; 16],
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchfaceSnapshot {
    /// idle | preparing | uploading | installing | success | failed
    pub state: String,
    pub busy: bool,
    pub file_name: String,
    pub watchface_id: String,
    pub version_code: u32,
    pub total_bytes: u32,
    pub sent_bytes: u32,
    pub total_parts: u32,
    pub sent_parts: u32,
    pub slice_length: u32,
    pub message: String,
    pub error: String,
}

impl Default for WatchfaceSnapshot {
    fn default() -> Self {
        Self {
            state: "idle".to_owned(),
            busy: false,
            file_name: String::new(),
            watchface_id: String::new(),
            version_code: 0,
            total_bytes: 0,
            sent_bytes: 0,
            total_parts: 0,
            sent_parts: 0,
            slice_length: 0,
            message: "未开始安装表盘".to_owned(),
            error: String::new(),
        }
    }
}

#[derive(Debug, Clone)]
struct Transfer {
    data: Vec<u8>,
    md5: [u8; 16],
    total_bytes: usize,
    resume: usize,
    slice_length: u32,
    fragment_max: usize,
    total_parts: u16,
    next_part: u32,
    sent_parts: u32,
    framed: Vec<u8>,
    watch_slice_hint: Option<u32>,
    request_version: u32,
    force_overwrite: bool,
    force_retried: bool,
}

#[derive(Debug, Clone, Copy)]
enum Phase {
    Idle,
    WaitWatchPrepare { deadline: Instant },
    WaitMassPrepare { deadline: Instant },
    Uploading { stall_deadline: Instant },
    AwaitResult { deadline: Instant },
}

pub struct WatchfaceInstaller {
    phase: Phase,
    transfer: Option<Transfer>,
    snapshot: WatchfaceSnapshot,
}

impl Default for WatchfaceInstaller {
    fn default() -> Self {
        Self::new()
    }
}

impl WatchfaceInstaller {
    pub fn new() -> Self {
        Self {
            phase: Phase::Idle,
            transfer: None,
            snapshot: WatchfaceSnapshot::default(),
        }
    }

    pub fn snapshot(&self) -> WatchfaceSnapshot {
        self.snapshot.clone()
    }

    pub fn is_busy(&self) -> bool {
        self.snapshot.busy
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        match self.phase {
            Phase::Idle => None,
            Phase::WaitWatchPrepare { deadline } | Phase::WaitMassPrepare { deadline } => {
                Some(deadline)
            }
            Phase::Uploading { stall_deadline } => Some(stall_deadline),
            Phase::AwaitResult { deadline } => Some(deadline),
        }
    }

    pub fn start(
        &mut self,
        file_name: &str,
        id_override: Option<&str>,
        version_override: Option<u32>,
        force_overwrite: bool,
        bytes: &[u8],
        client: &mut MiWearClient,
        now: Instant,
    ) -> Result<(), String> {
        if self.snapshot.busy {
            return Err("当前已有表盘正在安装，请等待完成".to_owned());
        }
        let prepared = inspect_watchface(file_name, bytes, id_override, version_override)?;
        let watch_name = if file_name.trim().is_empty() {
            "watchface.bin".to_owned()
        } else {
            file_name.trim().to_owned()
        };
        let total_bytes = prepared.bytes.len();
        self.snapshot = WatchfaceSnapshot {
            state: "preparing".to_owned(),
            busy: true,
            file_name: watch_name.clone(),
            watchface_id: prepared.id.clone(),
            version_code: prepared.version_code,
            total_bytes: total_bytes as u32,
            sent_bytes: 0,
            total_parts: 0,
            sent_parts: 0,
            slice_length: 0,
            message: "正在发送表盘准备请求…".to_owned(),
            error: String::new(),
        };
        let packet = build_watchface_prepare(&prepared.id, total_bytes as u32, prepared.version_code);
        if let Err(error) = client.send_watchface_pb(&packet, now) {
            self.fail(&format!("发送表盘准备请求失败：{error}"));
            return Err(error.to_string());
        }
        self.transfer = Some(Transfer {
            data: prepared.bytes,
            md5: prepared.md5,
            total_bytes,
            resume: 0,
            slice_length: 0,
            fragment_max: 0,
            total_parts: 0,
            next_part: 1,
            sent_parts: 0,
            framed: Vec::new(),
            watch_slice_hint: None,
            request_version: prepared.version_code,
            force_overwrite,
            force_retried: false,
        });
        self.phase = Phase::WaitWatchPrepare {
            deadline: now + PREPARE_TIMEOUT,
        };
        Ok(())
    }

    pub fn pump(&mut self, client: &mut MiWearClient, now: Instant) {
        if !matches!(self.phase, Phase::Uploading { .. }) {
            return;
        }
        loop {
            if client.pending_sar_packets() >= MAX_PENDING_FRAGMENTS {
                break;
            }
            let (frame, done_all, sent_parts, sent_bytes) = {
                let Some(transfer) = self.transfer.as_mut() else {
                    self.fail("表盘安装状态丢失");
                    return;
                };
                if transfer.next_part == 0
                    || transfer.next_part > u32::from(transfer.total_parts)
                {
                    (Vec::new(), true, transfer.sent_parts, self.snapshot.sent_bytes)
                } else {
                    let part_index = (transfer.next_part - 1) as usize;
                    let start = part_index.saturating_mul(transfer.fragment_max);
                    let end = (start + transfer.fragment_max).min(transfer.framed.len());
                    let mut frame = Vec::with_capacity(4 + end.saturating_sub(start));
                    frame.extend_from_slice(&transfer.total_parts.to_le_bytes());
                    frame.extend_from_slice(&(transfer.next_part as u16).to_le_bytes());
                    if start < end {
                        frame.extend_from_slice(&transfer.framed[start..end]);
                    }
                    transfer.next_part += 1;
                    transfer.sent_parts = transfer.sent_parts.saturating_add(1);
                    let framed_sent = ((transfer.next_part - 1) as usize)
                        .saturating_mul(transfer.fragment_max)
                        .min(transfer.framed.len());
                    let body_sent = framed_sent
                        .saturating_sub(22)
                        .min(transfer.total_bytes.saturating_sub(transfer.resume));
                    let done = transfer.next_part > u32::from(transfer.total_parts);
                    let final_sent = if done {
                        transfer.total_bytes
                    } else {
                        transfer.resume + body_sent
                    }
                    .min(transfer.total_bytes);
                    (
                        frame,
                        done,
                        transfer.sent_parts,
                        final_sent as u32,
                    )
                }
            };
            if frame.is_empty() && done_all {
                self.enter_await_result(now);
                return;
            }
            match client.send_mass_fragment(&frame, now) {
                Ok(_) => {
                    self.snapshot.sent_parts = sent_parts;
                    self.snapshot.sent_bytes = sent_bytes;
                    if done_all {
                        self.enter_await_result(now);
                        return;
                    }
                    if let Phase::Uploading { stall_deadline } = &mut self.phase {
                        *stall_deadline = now + UPLOAD_STALL_TIMEOUT;
                    }
                }
                Err(error) => {
                    self.fail(&format!("发送表盘数据失败：{error}"));
                    return;
                }
            }
        }
    }

    pub fn on_message(&mut self, message: &WatchfaceMessage, client: &mut MiWearClient, now: Instant) {
        if let Some(result) = &message.install_result {
            if !matches!(self.phase, Phase::Uploading { .. } | Phase::AwaitResult { .. }) {
                return;
            }
            if result.code == 2 || result.code == 3 {
                let total_parts = self.snapshot.total_parts;
                let total_bytes = self.snapshot.total_bytes;
                self.snapshot.state = "success".to_owned();
                self.snapshot.busy = false;
                self.snapshot.sent_parts = total_parts;
                self.snapshot.sent_bytes = total_bytes;
                self.snapshot.message = if result.code == 3 {
                    format!("表盘安装成功（设备返回已使用） · {}", result.id)
                } else {
                    format!("表盘安装成功 · {}", result.id)
                };
                self.snapshot.error.clear();
                self.phase = Phase::Idle;
                self.transfer = None;
            } else {
                self.fail(&format!(
                    "手环拒绝安装表盘：{}（code={}）",
                    install_result_text(result.code),
                    result.code
                ));
            }
            return;
        }

        match self.phase {
            Phase::WaitWatchPrepare { .. } => {
                let Some(status) = message
                    .watch_prepare_status
                    .or(message.watch_prepare_reply_status)
                else {
                    return;
                };
                if status != 0 {
                    let (retry_version, was_retried) = match self.transfer.as_ref() {
                        Some(transfer) => (
                            retry_version_after_rejection(
                                transfer.force_overwrite,
                                transfer.force_retried,
                                transfer.request_version,
                                status,
                            ),
                            transfer.force_retried,
                        ),
                        None => {
                            self.fail("表盘安装状态丢失");
                            return;
                        }
                    };
                    if let Some(next_version) = retry_version {
                        let packet = build_watchface_prepare(
                            &self.snapshot.watchface_id,
                            self.snapshot.total_bytes,
                            next_version,
                        );
                        if let Err(error) = client.send_watchface_pb(&packet, now) {
                            self.fail(&format!("发送表盘强制覆盖准备请求失败：{error}"));
                            return;
                        }
                        if let Some(transfer) = self.transfer.as_mut() {
                            transfer.force_retried = true;
                            transfer.request_version = next_version;
                        }
                        self.phase = Phase::WaitWatchPrepare {
                            deadline: now + PREPARE_TIMEOUT,
                        };
                        self.snapshot.message = format!(
                            "手环提示表盘已存在或版本相同，正在以请求版本 {next_version} 尝试强制覆盖…"
                        );
                        return;
                    }
                    if was_retried {
                        self.fail(&format!(
                            "手环拒绝表盘准备请求：{}（status={}，已尝试强制覆盖仍未通过；手环上的版本可能更高）",
                            prepare_status_text(status),
                            status
                        ));
                    } else {
                        self.fail(&format!(
                            "手环拒绝表盘准备请求：{}（status={}）",
                            prepare_status_text(status),
                            status
                        ));
                    }
                    return;
                }
                if let Some(slice) = message.watch_expected_slice_length {
                    if let Some(transfer) = self.transfer.as_mut() {
                        if slice > 6 {
                            transfer.watch_slice_hint = Some(slice);
                        }
                    }
                }
                let Some(transfer) = self.transfer.as_ref() else {
                    self.fail("表盘安装状态丢失");
                    return;
                };
                let packet = build_mass_prepare(&transfer.md5, transfer.total_bytes as u32);
                if let Err(error) = client.send_watchface_pb(&packet, now) {
                    self.fail(&format!("发送表盘分片协商失败：{error}"));
                    return;
                }
                self.phase = Phase::WaitMassPrepare {
                    deadline: now + PREPARE_TIMEOUT,
                };
                self.snapshot.message = "表盘准备完成，正在协商分片大小…".to_owned();
            }
            Phase::WaitMassPrepare { .. } => {
                let Some(reply) = &message.mass_prepare else {
                    return;
                };
                if reply.status != 0 {
                    self.fail(&format!(
                        "手环拒绝 MASS 准备请求：{}（status={}）",
                        prepare_status_text(reply.status),
                        reply.status
                    ));
                    return;
                }
                if !reply.data_id.is_empty() {
                    let matches_id = reply.data_id.len() == 16
                        && self
                            .transfer
                            .as_ref()
                            .is_some_and(|transfer| transfer.md5.as_slice() == reply.data_id.as_slice());
                    if !matches_id {
                        self.fail("手环返回的 MASS 数据校验不匹配");
                        return;
                    }
                }
                let slice_length = if reply.expected_slice_length > 0 {
                    reply.expected_slice_length
                } else {
                    self.transfer
                        .as_ref()
                        .and_then(|transfer| transfer.watch_slice_hint)
                        .unwrap_or(DEFAULT_SLICE_LENGTH)
                };
                if slice_length <= 6 {
                    self.fail(&format!("手环返回的分片长度无效：{slice_length}"));
                    return;
                }
                let fragment_max = (slice_length - 6) as usize;
                let Some(transfer) = self.transfer.as_mut() else {
                    self.fail("表盘安装状态丢失");
                    return;
                };
                let resume = (reply.remained_data_length as usize).min(transfer.total_bytes);
                let framed = match build_mass_framed(&transfer.md5, &transfer.data, resume) {
                    Ok(framed) => framed,
                    Err(error) => {
                        self.fail(&error);
                        return;
                    }
                };
                let total_parts = framed.len().div_ceil(fragment_max);
                if total_parts == 0 || total_parts > usize::from(u16::MAX) {
                    self.fail(&format!("表盘分片数量超出范围：{total_parts}"));
                    return;
                }
                transfer.resume = resume;
                transfer.slice_length = slice_length;
                transfer.fragment_max = fragment_max;
                transfer.total_parts = total_parts as u16;
                transfer.next_part = 1;
                transfer.sent_parts = 0;
                transfer.framed = framed;
                self.snapshot.state = "uploading".to_owned();
                self.snapshot.slice_length = slice_length;
                self.snapshot.total_parts = total_parts as u32;
                self.snapshot.sent_parts = 0;
                self.snapshot.sent_bytes = resume as u32;
                self.snapshot.message = format!(
                    "正在上传表盘分片（0 / {total_parts}，每片 {slice_length} 字节）…"
                );
                self.phase = Phase::Uploading {
                    stall_deadline: now + UPLOAD_STALL_TIMEOUT,
                };
                self.pump(client, now);
            }
            Phase::Uploading { .. } | Phase::AwaitResult { .. } | Phase::Idle => {}
        }
    }

    pub fn on_tick(&mut self, client: &mut MiWearClient, now: Instant) {
        let timed_out = match self.phase {
            Phase::Idle => None,
            Phase::WaitWatchPrepare { deadline } | Phase::WaitMassPrepare { deadline } => {
                (now >= deadline).then_some("等待表盘准备应答超时")
            }
            Phase::Uploading { stall_deadline } => {
                (now >= stall_deadline).then_some("表盘上传长时间无进展，已中止")
            }
            Phase::AwaitResult { deadline } => {
                (now >= deadline).then_some("等待表盘安装结果超时")
            }
        };
        if let Some(reason) = timed_out {
            self.fail(reason);
            return;
        }
        self.pump(client, now);
    }

    pub fn on_disconnected(&mut self) {
        if self.snapshot.busy {
            self.fail("连接已断开，表盘安装已中止");
        }
    }

    fn enter_await_result(&mut self, now: Instant) {
        let total_parts = self.snapshot.total_parts;
        self.phase = Phase::AwaitResult {
            deadline: now + RESULT_TIMEOUT,
        };
        self.snapshot.state = "installing".to_owned();
        self.snapshot.sent_parts = total_parts;
        self.snapshot.sent_bytes = self.snapshot.total_bytes;
        self.snapshot.message = "数据发送完成，正在等待手环安装结果…".to_owned();
    }

    fn fail(&mut self, reason: &str) {
        self.phase = Phase::Idle;
        self.transfer = None;
        self.snapshot.busy = false;
        self.snapshot.state = "failed".to_owned();
        self.snapshot.error = reason.to_owned();
        self.snapshot.message = reason.to_owned();
    }
}

/// The watch compares the installed watchface's file-header version with the
/// `version_code` from `PrepareInfo`: the installed version wins on equality
/// (DOWNGRADE). The request version is not persisted, so bumping only the
/// prepare request by one lets a same-version package overwrite the installed
/// one while a genuinely newer installed version still rejects the retry.
fn retry_version_after_rejection(
    force_overwrite: bool,
    already_retried: bool,
    request_version: u32,
    status: u32,
) -> Option<u32> {
    if !force_overwrite || already_retried || request_version == u32::MAX {
        return None;
    }
    matches!(status, 2 | 5).then_some(request_version + 1)
}

fn prepare_status_text(status: u32) -> &'static str {
    match status {
        0 => "就绪",
        1 => "忙碌",
        2 => "重复安装",
        3 => "存储空间不足",
        4 => "电量不足",
        5 => "版本降级被拒绝",
        6 => "不支持该操作",
        7 => "超出数量限制",
        8 => "网络错误",
        255 => "失败",
        _ => "未知错误",
    }
}

fn install_result_text(code: u32) -> &'static str {
    match code {
        0 => "校验失败",
        1 => "安装失败",
        2 => "安装成功",
        3 => "已使用",
        _ => "未知结果",
    }
}

/// Inspect a plain Xiaomi `.bin` watchface and optionally rewrite its ID/version.
pub fn inspect_watchface(
    file_name: &str,
    bytes: &[u8],
    id_override: Option<&str>,
    version_override: Option<u32>,
) -> Result<PreparedWatchface, String> {
    if bytes.is_empty() {
        return Err("表盘文件为空".to_owned());
    }
    if bytes.len() > MAX_WATCHFACE_BYTES {
        return Err("表盘文件超过 16 MiB 上限".to_owned());
    }
    if bytes.len() < 8 || bytes[0..4] != WATCHFACE_MAGIC {
        return Err(format!(
            "不是有效的小米 .bin 表盘（{} 缺少 5A A5 34 12 文件头）",
            if file_name.trim().is_empty() {
                "所选文件"
            } else {
                file_name.trim()
            }
        ));
    }
    let file_version = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    let detected_id = extract_watchface_id(bytes);
    let override_id = id_override.map(str::trim).filter(|value| !value.is_empty());
    if let Some(id) = override_id {
        if !is_valid_watchface_id(id) {
            return Err("表盘 ID 只能包含 1–24 位字母或数字".to_owned());
        }
    }
    let (id, rewrite) = match (override_id, detected_id.as_deref()) {
        (Some(override_id), _) => (override_id.to_owned(), override_id != detected_id.as_deref().unwrap_or("")),
        (None, Some(detected)) => (detected.to_owned(), false),
        (None, None) => {
            return Err("无法从 .bin 中读取表盘 ID，请手动填写 9 或 12 位 ID".to_owned())
        }
    };
    let version_code = version_override.unwrap_or(file_version);
    let mut output = bytes.to_vec();
    if rewrite {
        if output.len() < ID_FIELD_OFFSET + ID_FIELD_LEN {
            return Err("表盘文件过短，无法写入自定义 ID".to_owned());
        }
        let field = &output[ID_FIELD_OFFSET..ID_FIELD_OFFSET + ID_FIELD_LEN];
        let start = find_watchface_id_range(field)
            .map(|range| range.start)
            .or_else(|| fallback_watchface_id_start(field))
            .unwrap_or(0);
        let id_bytes = id.as_bytes();
        if start + id_bytes.len() > ID_FIELD_LEN {
            return Err(format!("表盘 ID 字段剩余空间不足（最多 {} 字节）", ID_FIELD_LEN - start));
        }
        let id_start = ID_FIELD_OFFSET + start;
        output[id_start..id_start + id_bytes.len()].copy_from_slice(id_bytes);
        output[id_start + id_bytes.len()..ID_FIELD_OFFSET + ID_FIELD_LEN].fill(0);
    }
    let md5: [u8; 16] = Md5::digest(&output).into();
    Ok(PreparedWatchface {
        id,
        version_code,
        bytes: output,
        md5,
    })
}

fn is_valid_watchface_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= ID_FIELD_LEN && id.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

pub fn extract_watchface_id(bytes: &[u8]) -> Option<String> {
    if bytes.len() < ID_FIELD_OFFSET {
        return None;
    }
    let end = (ID_FIELD_OFFSET + ID_FIELD_LEN).min(bytes.len());
    let field = &bytes[ID_FIELD_OFFSET..end];
    let range = find_watchface_id_range(field)?;
    String::from_utf8(field[range].to_vec()).ok()
}

fn find_watchface_id_range(field: &[u8]) -> Option<std::ops::Range<usize>> {
    let mut start = 0usize;
    while start < field.len() {
        if !field[start].is_ascii_alphanumeric() {
            start += 1;
            continue;
        }
        let mut stop = start;
        while stop < field.len() && field[stop].is_ascii_alphanumeric() {
            stop += 1;
        }
        let len = stop - start;
        if len == 9 || len == 12 {
            return Some(start..stop);
        }
        start = stop;
    }
    None
}

/// Nonstandard IDs (e.g. prefixed by letters) start at the first digit's
/// alphanumeric run, matching AstroBox's plain-bin rewrite behavior.
fn fallback_watchface_id_start(field: &[u8]) -> Option<usize> {
    let mut start = field.iter().position(u8::is_ascii_digit)?;
    while start > 0 && field[start - 1].is_ascii_alphanumeric() {
        start -= 1;
    }
    Some(start)
}

fn build_mass_framed(md5: &[u8; 16], data: &[u8], resume: usize) -> Result<Vec<u8>, String> {
    let resume = resume.min(data.len());
    let remaining = data.len() - resume;
    if remaining > u32::MAX as usize {
        return Err("表盘数据超过 4 GiB，无法打包".to_owned());
    }
    let mut framed = Vec::with_capacity(remaining + 26);
    framed.push(0x00);
    framed.push(MASS_DATA_TYPE_WATCHFACE as u8);
    framed.extend_from_slice(md5);
    framed.extend_from_slice(&(remaining as u32).to_le_bytes());
    framed.extend_from_slice(&data[resume..]);
    let crc = crc32fast::hash(&framed);
    framed.extend_from_slice(&crc.to_le_bytes());
    Ok(framed)
}

pub fn build_watchface_prepare(id: &str, size: u32, version_code: u32) -> Vec<u8> {
    let mut prepare_info = Vec::new();
    write_bytes_field(&mut prepare_info, 1, id.as_bytes());
    write_varint_field(&mut prepare_info, 2, u64::from(size));
    write_varint_field(&mut prepare_info, 3, u64::from(version_code));

    let mut watch_face = Vec::new();
    write_bytes_field(&mut watch_face, 6, &prepare_info);

    let mut wear = Vec::new();
    write_varint_field(&mut wear, 1, u64::from(WEAR_TYPE_WATCH_FACE));
    write_varint_field(&mut wear, 2, u64::from(WATCH_FACE_ID_PREPARE));
    write_bytes_field(&mut wear, 6, &watch_face);
    wear
}

pub fn build_mass_prepare(md5: &[u8; 16], data_length: u32) -> Vec<u8> {
    let mut request = Vec::new();
    write_varint_field(&mut request, 1, u64::from(MASS_DATA_TYPE_WATCHFACE));
    write_bytes_field(&mut request, 2, md5);
    write_varint_field(&mut request, 3, u64::from(data_length));

    let mut mass = Vec::new();
    write_bytes_field(&mut mass, 1, &request);

    let mut wear = Vec::new();
    write_varint_field(&mut wear, 1, u64::from(WEAR_TYPE_MASS));
    write_varint_field(&mut wear, 2, 0);
    write_bytes_field(&mut wear, 24, &mass);
    wear
}

pub fn decode_watchface_response(packet_type: u32, bytes: &[u8]) -> Option<WatchfaceMessage> {
    if packet_type != WEAR_TYPE_WATCH_FACE && packet_type != WEAR_TYPE_MASS {
        return None;
    }
    let mut watch_bytes: Option<&[u8]> = None;
    let mut mass_bytes: Option<&[u8]> = None;
    let mut reader = Reader::new(bytes);
    while !reader.is_empty() {
        let (field, wire) = reader.read_key().ok()?;
        match (field, wire) {
            (6, 2) => watch_bytes = Some(reader.read_bytes().ok()?),
            (24, 2) => mass_bytes = Some(reader.read_bytes().ok()?),
            _ => reader.skip(wire).ok()?,
        }
    }
    let mut message = WatchfaceMessage::default();
    if let Some(watch_bytes) = watch_bytes {
        let mut reader = Reader::new(watch_bytes);
        while !reader.is_empty() {
            let (field, wire) = reader.read_key().ok()?;
            match (field, wire) {
                (5, 0) => {
                    message.watch_prepare_status = Some(reader.read_varint().ok()? as u32);
                }
                (7, 2) => {
                    let payload = reader.read_bytes().ok()?;
                    let mut rr = Reader::new(payload);
                    let mut id = String::new();
                    let mut code = 0u32;
                    while !rr.is_empty() {
                        let (f, w) = rr.read_key().ok()?;
                        match (f, w) {
                            (1, 2) => id = String::from_utf8_lossy(rr.read_bytes().ok()?).into_owned(),
                            (2, 0) => code = rr.read_varint().ok()? as u32,
                            _ => rr.skip(w).ok()?,
                        }
                    }
                    message.install_result = Some(InstallResultInfo { id, code });
                }
                (9, 2) => {
                    let payload = reader.read_bytes().ok()?;
                    let mut rr = Reader::new(payload);
                    let mut status = 0u32;
                    let mut slice = 0u32;
                    while !rr.is_empty() {
                        let (f, w) = rr.read_key().ok()?;
                        match (f, w) {
                            (1, 2) => {
                                let _ = rr.read_bytes().ok()?;
                            }
                            (2, 0) => status = rr.read_varint().ok()? as u32,
                            (3, 0) => {
                                let _ = rr.read_varint().ok()?;
                            }
                            (4, 0) => slice = rr.read_varint().ok()? as u32,
                            _ => rr.skip(w).ok()?,
                        }
                    }
                    message.watch_prepare_reply_status = Some(status);
                    if slice > 0 {
                        message.watch_expected_slice_length = Some(slice);
                    }
                }
                _ => reader.skip(wire).ok()?,
            }
        }
    }
    if let Some(mass_bytes) = mass_bytes {
        let mut reader = Reader::new(mass_bytes);
        while !reader.is_empty() {
            let (field, wire) = reader.read_key().ok()?;
            match (field, wire) {
                (2, 2) => {
                    let payload = reader.read_bytes().ok()?;
                    let mut rr = Reader::new(payload);
                    let mut reply = MassPrepareReply {
                        data_id: Vec::new(),
                        status: 0,
                        select_compress_mode: 0,
                        remained_data_length: 0,
                        expected_slice_length: 0,
                    };
                    while !rr.is_empty() {
                        let (f, w) = rr.read_key().ok()?;
                        match (f, w) {
                            (1, 2) => reply.data_id = rr.read_bytes().ok()?.to_vec(),
                            (2, 0) => reply.status = rr.read_varint().ok()? as u32,
                            (3, 0) => reply.select_compress_mode = rr.read_varint().ok()? as u32,
                            (4, 0) => reply.remained_data_length = rr.read_varint().ok()?,
                            (5, 0) => reply.expected_slice_length = rr.read_varint().ok()? as u32,
                            _ => rr.skip(w).ok()?,
                        }
                    }
                    message.mass_prepare = Some(reply);
                }
                _ => reader.skip(wire).ok()?,
            }
        }
    }
    message.has_any().then_some(message)
}

pub fn send_watchface_pb(
    client: &mut MiWearClient,
    packet: &[u8],
    now: Instant,
) -> Result<u8, ClientError> {
    client.send_watchface_pb(packet, now)
}

fn write_varint_field(out: &mut Vec<u8>, field_number: u32, value: u64) {
    write_varint(out, (u64::from(field_number) << 3) | 0);
    write_varint(out, value);
}

fn write_bytes_field(out: &mut Vec<u8>, field_number: u32, value: &[u8]) {
    write_varint(out, (u64::from(field_number) << 3) | 2);
    write_varint(out, value.len() as u64);
    out.extend_from_slice(value);
}

fn write_varint(out: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        out.push((value as u8) | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

struct Reader<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, offset: 0 }
    }

    fn is_empty(&self) -> bool {
        self.offset >= self.bytes.len()
    }

    fn read_varint(&mut self) -> Result<u64, ()> {
        let mut value = 0u64;
        let mut shift = 0u32;
        loop {
            if self.offset >= self.bytes.len() || shift >= 64 {
                return Err(());
            }
            let byte = self.bytes[self.offset];
            self.offset += 1;
            value |= u64::from(byte & 0x7F) << shift;
            if byte & 0x80 == 0 {
                return Ok(value);
            }
            shift += 7;
        }
    }

    fn read_key(&mut self) -> Result<(u32, u8), ()> {
        let key = self.read_varint()?;
        Ok(((key >> 3) as u32, (key & 0x07) as u8))
    }

    fn read_bytes(&mut self) -> Result<&'a [u8], ()> {
        let len = self.read_varint()? as usize;
        let end = self.offset.checked_add(len).ok_or(())?;
        if end > self.bytes.len() {
            return Err(());
        }
        let value = &self.bytes[self.offset..end];
        self.offset = end;
        Ok(value)
    }

    fn skip(&mut self, wire: u8) -> Result<(), ()> {
        match wire {
            0 => {
                let _ = self.read_varint()?;
                Ok(())
            }
            1 => {
                self.offset = self.offset.checked_add(8).ok_or(())?;
                if self.offset > self.bytes.len() {
                    Err(())
                } else {
                    Ok(())
                }
            }
            2 => {
                let _ = self.read_bytes()?;
                Ok(())
            }
            5 => {
                self.offset = self.offset.checked_add(4).ok_or(())?;
                if self.offset > self.bytes.len() {
                    Err(())
                } else {
                    Ok(())
                }
            }
            _ => Err(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_bin() -> Vec<u8> {
        let mut bin = vec![0u8; 512];
        bin[0..4].copy_from_slice(&WATCHFACE_MAGIC);
        bin[4..8].copy_from_slice(&0x01020304u32.to_le_bytes());
        bin[ID_FIELD_OFFSET..ID_FIELD_OFFSET + 4].copy_from_slice(b"xxx_");
        bin[ID_FIELD_OFFSET + 4..ID_FIELD_OFFSET + 13].copy_from_slice(b"ABC123456");
        bin
    }

    #[test]
    fn inspect_reads_version_and_detected_id() {
        let bin = sample_bin();
        let prepared = inspect_watchface("demo.bin", &bin, None, None).unwrap();
        assert_eq!(prepared.id, "ABC123456");
        assert_eq!(prepared.version_code, 0x01020304);
        assert_eq!(prepared.bytes, bin);
        let md5_expected: [u8; 16] = Md5::digest(&bin).into();
        assert_eq!(prepared.md5, md5_expected);
    }

    #[test]
    fn inspect_rewrites_id_field_and_rejects_bad_magic() {
        let bin = sample_bin();
        let prepared = inspect_watchface("demo.bin", &bin, Some("123456789012"), Some(7)).unwrap();
        assert_eq!(prepared.id, "123456789012");
        assert_eq!(prepared.version_code, 7);
        assert_eq!(
            &prepared.bytes[ID_FIELD_OFFSET..ID_FIELD_OFFSET + 16],
            b"xxx_123456789012"
        );
        assert_eq!(prepared.bytes[ID_FIELD_OFFSET + 16], 0);
        assert!(inspect_watchface("bad.bin", b"not a watchface", None, None).is_err());
    }

    #[test]
    fn inspect_rewrites_keeping_letter_prefix() {
        let mut bin = sample_bin();
        bin[ID_FIELD_OFFSET..ID_FIELD_OFFSET + 3].copy_from_slice(b"ab\0");
        bin[ID_FIELD_OFFSET + 3..ID_FIELD_OFFSET + 12].copy_from_slice(b"123456789");
        let prepared = inspect_watchface("demo.bin", &bin, Some("123456789012"), None).unwrap();
        assert_eq!(
            &prepared.bytes[ID_FIELD_OFFSET..ID_FIELD_OFFSET + 15],
            b"ab\0123456789012"
        );
        assert_eq!(prepared.bytes[ID_FIELD_OFFSET + 15], 0);
    }

    #[test]
    fn framed_stream_has_header_body_and_crc() {
        let data: Vec<u8> = (0..100u8).collect();
        let md5: [u8; 16] = Md5::digest(&data).into();
        let full = build_mass_framed(&md5, &data, 0).unwrap();
        assert_eq!(full.len(), data.len() + 26);
        assert_eq!(full[0], 0x00);
        assert_eq!(full[1], 0x10);
        assert_eq!(&full[2..18], &md5);
        assert_eq!(&full[18..22], &(100u32).to_le_bytes());
        let crc = crc32fast::hash(&full[..full.len() - 4]);
        assert_eq!(&full[full.len() - 4..], &crc.to_le_bytes());

        let resumed = build_mass_framed(&md5, &data, 40).unwrap();
        assert_eq!(resumed.len(), 60 + 26);
        assert_eq!(&resumed[18..22], &(60u32).to_le_bytes());
        assert_eq!(&resumed[22..82], &data[40..]);
    }

    #[test]
    fn force_overwrite_retries_only_same_version_rejections_once() {
        assert_eq!(retry_version_after_rejection(true, false, 7, 5), Some(8));
        assert_eq!(retry_version_after_rejection(true, false, 7, 2), Some(8));
        assert_eq!(retry_version_after_rejection(true, false, 7, 3), None);
        assert_eq!(retry_version_after_rejection(false, false, 7, 5), None);
        assert_eq!(retry_version_after_rejection(true, true, 8, 5), None);
        assert_eq!(
            retry_version_after_rejection(true, false, u32::MAX, 5),
            None
        );
    }

    #[test]
    fn prepare_packets_encode_expected_wear_fields() {
        let watch = build_watchface_prepare("ABC123456", 512, 0x01020304);
        let mut r = Reader::new(&watch);
        let (field, wire) = r.read_key().unwrap();
        assert_eq!((field, wire), (1, 0));
        assert_eq!(r.read_varint().unwrap(), 4);
        let (field, wire) = r.read_key().unwrap();
        assert_eq!((field, wire), (2, 0));
        assert_eq!(r.read_varint().unwrap(), 4);
        let (field, wire) = r.read_key().unwrap();
        assert_eq!((field, wire), (6, 2));
        let wf = r.read_bytes().unwrap();
        assert!(!wf.is_empty());

        let md5 = [0xAB; 16];
        let mass = build_mass_prepare(&md5, 512);
        let mut r = Reader::new(&mass);
        let (field, _) = r.read_key().unwrap();
        assert_eq!(field, 1);
        assert_eq!(r.read_varint().unwrap(), 22);
        let (field, _) = r.read_key().unwrap();
        assert_eq!(field, 2);
        assert_eq!(r.read_varint().unwrap(), 0);
        let (field, wire) = r.read_key().unwrap();
        assert_eq!((field, wire), (24, 2));
        assert!(!r.read_bytes().unwrap().is_empty());
    }

    #[test]
    fn decodes_prepare_reply_mass_reply_and_install_result() {
        // Build a Wear type 4 response with watch_face.prepare_reply(field 9)
        // and install_result(field 7).
        let mut prepare_reply = Vec::new();
        write_bytes_field(&mut prepare_reply, 1, b"ABC123456");
        write_varint_field(&mut prepare_reply, 2, 0);
        write_varint_field(&mut prepare_reply, 4, 4000);
        let mut install = Vec::new();
        write_bytes_field(&mut install, 1, b"ABC123456");
        write_varint_field(&mut install, 2, 2);
        let mut wf = Vec::new();
        write_bytes_field(&mut wf, 9, &prepare_reply);
        write_bytes_field(&mut wf, 7, &install);
        let mut wear = Vec::new();
        write_varint_field(&mut wear, 1, 4);
        write_varint_field(&mut wear, 2, 4);
        write_bytes_field(&mut wear, 6, &wf);
        let msg = decode_watchface_response(4, &wear).unwrap();
        assert_eq!(msg.watch_prepare_reply_status, Some(0));
        assert_eq!(msg.watch_expected_slice_length, Some(4000));
        assert_eq!(msg.install_result.unwrap().code, 2);

        // Build a Wear type 22 mass prepare_response.
        let mut resp = Vec::new();
        write_bytes_field(&mut resp, 1, &[0xAB; 16]);
        write_varint_field(&mut resp, 2, 0);
        write_varint_field(&mut resp, 4, 128);
        write_varint_field(&mut resp, 5, 600);
        let mut mass = Vec::new();
        write_bytes_field(&mut mass, 2, &resp);
        let mut wear = Vec::new();
        write_varint_field(&mut wear, 1, 22);
        write_varint_field(&mut wear, 2, 0);
        write_bytes_field(&mut wear, 24, &mass);
        let msg = decode_watchface_response(22, &wear).unwrap();
        let reply = msg.mass_prepare.unwrap();
        assert_eq!(reply.status, 0);
        assert_eq!(reply.remained_data_length, 128);
        assert_eq!(reply.expected_slice_length, 600);
    }
}
