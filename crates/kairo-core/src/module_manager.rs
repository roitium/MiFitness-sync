use crate::canopus_package::{parse_package, CanopusPackage};
use crate::client::{CanopusResponse, ClientError, MiWearClient};
use crate::cpc2::ResultCode;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::time::Instant;

pub const OP_INSTALL: u32 = 2;
pub const OP_ENABLE: u32 = 3;
pub const OP_DISABLE: u32 = 4;
pub const OP_REMOVE: u32 = 5;
pub const OP_ROLLBACK: u32 = 7;
pub const OP_QUERY_MODULE: u32 = 8;
pub const OP_QUERY_DEVICE: u32 = 9;
pub const OP_ACTIVATE: u32 = 11;
pub const OP_STAGE_BEGIN: u32 = 15;
pub const OP_STAGE_WRITE: u32 = 16;
pub const OP_STAGE_FINISH: u32 = 17;
pub const OP_STAGE_ABORT: u32 = 18;
pub const OP_QUERY_BOOT: u32 = 23;
pub const OP_SET_BOOT: u32 = 24;
pub const OP_STAGE_RES_BEGIN: u32 = 26;
pub const OP_STAGE_RES_WRITE: u32 = 27;
pub const OP_STAGE_RES_FINISH: u32 = 28;
pub const OP_FILE_BEGIN: u32 = 31;
pub const OP_FILE_WRITE: u32 = 32;
pub const OP_FILE_FINISH: u32 = 33;
pub const OP_FILE_ABORT: u32 = 34;

const MODULE_SLOTS: u32 = 16;
const STAGE_CHUNK_MAX: usize = 508;
// Supervisor 协议里的 magic 按小端 u32 在线路上传输。不要写成 b"CQD1"：
// 那样得到的是大端字节序，会与固件的 0x43514431（"1DQC"）永远不匹配。
const QUERY_DEVICE_MAGIC: u32 = 0x4351_4431;
const QUERY_MODULE_MAGIC: u32 = 0x4351_4d31;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModuleDeviceSnapshot {
    pub framework_revision: u32,
    pub safe_mode: u32,
    pub module_count: u32,
    pub safe_mode_reason: u32,
    pub error_code: i32,
    pub flags: u32,
    pub locale: u32,
    pub target_id: String,
    pub l2_request_slots: u32,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModuleSnapshot {
    pub slot: u32,
    pub module_id: String,
    pub state: u32,
    pub state_name: String,
    pub lifecycle_class: u32,
    pub lifecycle_name: String,
    pub version: u32,
    pub flags: u32,
    pub activation_error: i32,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallProgressSnapshot {
    pub module_id: String,
    pub stage: String,
    pub written: u64,
    pub total: u64,
    pub resource_name: Option<String>,
    pub resource_written: u64,
    pub resource_total: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModuleBootSnapshot {
    pub known: bool,
    pub supported: bool,
    pub pinned: bool,
    /// The flash pin is still set, but the boot files on /data/canopus are
    /// missing or stale, so a reboot would not run the start sequence.
    pub incomplete: bool,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileUploadProgressSnapshot {
    pub path: String,
    pub stage: String,
    pub written: u64,
    pub total: u64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModuleManagerSnapshot {
    pub device: Option<ModuleDeviceSnapshot>,
    pub modules: Vec<ModuleSnapshot>,
    pub boot: ModuleBootSnapshot,
    pub status: String,
    pub error: Option<String>,
    pub busy: bool,
    pub install_progress: Option<InstallProgressSnapshot>,
    pub file_upload_progress: Option<FileUploadProgressSnapshot>,
    pub last_result: Option<String>,
    pub reboot_required: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InstallPhase {
    StageBegin,
    ArtifactWrite,
    StageFinish,
    ResourceBegin,
    ResourceWrite,
    ResourceFinish,
    Install,
}

#[derive(Clone, Debug)]
struct UploadChunk {
    request_id: u32,
    offset: usize,
    bytes_sent: usize,
    probe: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FileUploadPhase {
    Begin,
    Write,
    Finish,
}

struct FileUploadState {
    path: String,
    data: Vec<u8>,
    sha256: [u8; 32],
    offset: usize,
    next_offset: usize,
    inflight: Vec<UploadChunk>,
    window: usize,
    phase: FileUploadPhase,
}

struct InstallState {
    package: CanopusPackage,
    phase: InstallPhase,
    artifact_offset: usize,
    artifact_next_offset: usize,
    artifact_inflight: Vec<UploadChunk>,
    artifact_halted: bool,
    artifact_window: usize,
    resource_index: usize,
    resource_offset: usize,
}

fn artifact_window(request_slots: u32) -> usize {
    let slots = if request_slots == 0 { 4 } else { request_slots };
    (slots.saturating_sub(1) as usize).clamp(1, 15)
}

enum PendingRequest {
    QueryDevice {
        request_id: u32,
    },
    QueryBoot {
        request_id: u32,
    },
    QueryModule {
        request_id: u32,
        slot: u32,
    },
    Action {
        request_id: u32,
        action: String,
        module_id: String,
    },
    SetBoot {
        request_id: u32,
        pinned: bool,
    },
    Stage {
        request_id: u32,
        opcode: u32,
        bytes_sent: usize,
    },
    File {
        request_id: u32,
        opcode: u32,
    },
}

impl PendingRequest {
    fn request_id(&self) -> u32 {
        match self {
            Self::QueryDevice { request_id }
            | Self::QueryBoot { request_id }
            | Self::QueryModule { request_id, .. }
            | Self::Action { request_id, .. }
            | Self::SetBoot { request_id, .. }
            | Self::Stage { request_id, .. }
            | Self::File { request_id, .. } => *request_id,

        }
    }

}

pub struct ModuleManager {
    device: Option<ModuleDeviceSnapshot>,
    modules: Vec<ModuleSnapshot>,
    boot: ModuleBootSnapshot,
    status: String,
    error: Option<String>,
    last_result: Option<String>,
    reboot_required: bool,
    pending: Option<PendingRequest>,
    install: Option<InstallState>,
    file_upload: Option<FileUploadState>,
    query_next_slot: Option<u32>,
}

impl Default for ModuleManager {
    fn default() -> Self {
        Self::new()
    }
}

impl ModuleManager {
    pub fn new() -> Self {
        Self {
            device: None,
            modules: Vec::new(),
            boot: ModuleBootSnapshot::default(),
            status: "等待读取模块状态".to_string(),
            error: None,
            last_result: None,
            reboot_required: false,
            pending: None,
            install: None,
            file_upload: None,
            query_next_slot: None,
        }
    }

    pub fn snapshot(&self) -> ModuleManagerSnapshot {
        ModuleManagerSnapshot {
            device: self.device.clone(),
            modules: self.modules.clone(),
            boot: self.boot.clone(),
            status: self.status.clone(),
            error: self.error.clone(),
            busy: self.pending.is_some()
                || self.install.is_some()
                || self.file_upload.is_some()
                || self.query_next_slot.is_some(),
            install_progress: self.install.as_ref().map(install_progress),
            file_upload_progress: self.file_upload.as_ref().map(file_upload_progress),
            last_result: self.last_result.clone(),
            reboot_required: self.reboot_required,
        }
    }

    pub fn on_authenticated(&mut self, client: &mut MiWearClient, now: Instant) {
        self.reset_transient();
        self.error = None;
        if let Err(error) = self.start_refresh(client, now) {
            self.fail(error);
        }
    }

    pub fn on_disconnected(&mut self) {
        self.reset_transient();
        self.device = None;
        self.modules.clear();
        self.boot = ModuleBootSnapshot::default();
        self.status = "手环已断开".to_string();
    }

    fn reset_transient(&mut self) {
        self.pending = None;
        self.install = None;
        self.file_upload = None;
        self.query_next_slot = None;
    }

    pub fn refresh(&mut self, client: &mut MiWearClient, now: Instant) -> Result<(), String> {
        if self.install.is_some() {
            return Err("正在安装模块，请等待完成".to_string());
        }
        if self.file_upload.is_some() {
            return Err("正在上传文件，请等待完成".to_string());
        }
        if self.pending.is_some() || self.query_next_slot.is_some() {
            return Err("模块管理请求尚未完成".to_string());
        }
        self.error = None;
        self.last_result = None;
        self.start_refresh(client, now)
    }

    fn start_refresh(
        &mut self,
        client: &mut MiWearClient,
        now: Instant,
    ) -> Result<(), String> {
        self.status = "正在读取设备信息".to_string();
        let request_id = send(client, OP_QUERY_DEVICE, &[], now)?;
        self.pending = Some(PendingRequest::QueryDevice { request_id });
        Ok(())
    }

    pub fn module_action(
        &mut self,
        action: &str,
        module_id: &str,
        client: &mut MiWearClient,
        now: Instant,
    ) -> Result<(), String> {
        if self.install.is_some() {
            return Err("正在安装模块，请等待完成".to_string());
        }
        if self.file_upload.is_some() {
            return Err("正在上传文件，请等待完成".to_string());
        }
        if self.pending.is_some() || self.query_next_slot.is_some() {
            return Err("模块管理请求尚未完成".to_string());
        }
        let opcode = action_opcode(action);
        if opcode == 0 {
            return Err(format!("未知的模块动作：{action}"));
        }
        if module_id.is_empty() || module_id.len() > 32 {
            return Err("module_id 长度不合法".to_string());
        }
        let mut payload = vec![0u8; 32];
        payload[..module_id.len()].copy_from_slice(module_id.as_bytes());
        self.error = None;
        self.status = format!("正在执行模块操作：{} {module_id}", action_label(action));
        let request_id = send(client, opcode, &payload, now)?;
        self.pending = Some(PendingRequest::Action {
            request_id,
            action: action.to_string(),
            module_id: module_id.to_string(),
        });
        Ok(())
    }

    pub fn set_boot(
        &mut self,
        pinned: bool,
        client: &mut MiWearClient,
        now: Instant,
    ) -> Result<(), String> {
        if self.install.is_some() {
            return Err("正在安装模块，请等待完成".to_string());
        }
        if self.file_upload.is_some() {
            return Err("正在上传文件，请等待完成".to_string());
        }
        if self.pending.is_some() || self.query_next_slot.is_some() {
            return Err("模块管理请求尚未完成".to_string());
        }
        if !self.boot.known || !self.boot.supported {
            return Err("当前固件未提供开机自启能力".to_string());
        }
        if self.boot.pinned == pinned && !(pinned && self.boot.incomplete) {
            return Err(if pinned {
                "开机自启已开启"
            } else {
                "开机自启已关闭"
            }
            .to_string());
        }
        self.error = None;
        self.last_result = None;
        self.status = if pinned {
            "正在开启开机自启".to_string()
        } else {
            "正在关闭开机自启".to_string()
        };
        let payload = (if pinned { 1u32 } else { 0u32 }).to_le_bytes();
        let request_id = send(client, OP_SET_BOOT, &payload, now)?;
        self.pending = Some(PendingRequest::SetBoot { request_id, pinned });
        Ok(())
    }

    pub fn install(
        &mut self,
        package_bytes: &[u8],
        client: &mut MiWearClient,
        now: Instant,
    ) -> Result<(), String> {
        if self.install.is_some() {
            return Err("已有模块安装任务进行中".to_string());
        }
        if self.pending.is_some() || self.query_next_slot.is_some() {
            return Err("模块管理请求尚未完成".to_string());
        }
        let Some(device) = self.device.as_ref() else {
            return Err("请先刷新模块信息，确认设备 target_id".to_string());
        };
        let package = parse_package(package_bytes, &device.target_id)?;
        let artifact_window = artifact_window(device.l2_request_slots);
        self.error = None;
        self.last_result = None;
        self.reboot_required = false;
        self.status = format!(
            "准备安装 {}（{} 字节，{} 个资源）",
            package.module_id,
            package.artifact.len(),
            package.resources.len()
        );
        self.install = Some(InstallState {
            package,
            phase: InstallPhase::StageBegin,
            artifact_offset: 0,
            artifact_next_offset: 0,
            artifact_inflight: Vec::new(),
            artifact_halted: false,
            artifact_window,
            resource_index: 0,
            resource_offset: 0,
        });
        self.pump_install(client, now)
    }

    pub fn upload_file(
        &mut self,
        path: &str,
        bytes: &[u8],
        client: &mut MiWearClient,
        now: Instant,
    ) -> Result<(), String> {
        if self.install.is_some() {
            return Err("正在安装模块，请等待完成".to_string());
        }
        if self.file_upload.is_some() {
            return Err("已有文件上传任务进行中".to_string());
        }
        if self.pending.is_some() || self.query_next_slot.is_some() {
            return Err("模块管理请求尚未完成".to_string());
        }
        if bytes.len() > u32::MAX as usize {
            return Err("文件超过 4 GiB 上限".to_string());
        }
        validate_upload_path(path)?;
        let digest: [u8; 32] = Sha256::digest(bytes).into();
        let window = artifact_window(self.device.as_ref().map_or(0, |device| device.l2_request_slots));
        self.error = None;
        self.last_result = None;
        self.status = format!("准备上传文件 {path}（{} 字节）", bytes.len());
        self.file_upload = Some(FileUploadState {
            path: path.to_string(),
            data: bytes.to_vec(),
            sha256: digest,
            offset: 0,
            next_offset: 0,
            inflight: Vec::new(),
            window,
            phase: FileUploadPhase::Begin,
        });
        self.pump_file_upload(client, now)
    }

    pub fn handle_response(
        &mut self,
        response: &CanopusResponse,
        client: &mut MiWearClient,
        now: Instant,
    ) {
        if self.is_artifact_chunk(response.request_id) {
            self.handle_artifact_response(response, client, now);
            return;
        }
        if self.is_file_chunk(response.request_id) {
            self.handle_file_chunk_response(response, client, now);
            return;
        }
        let Some(pending) = self.pending.take() else {
            return;
        };
        if pending.request_id() != response.request_id {
            self.pending = Some(pending);
            return;
        }
        match pending {
            PendingRequest::QueryDevice { .. } => {
                if !success(response.result) {
                    self.fail(format!("查询设备信息失败：{:?}", response.result));
                    return;
                }
                match parse_device(&response.payload) {
                    Ok(device) => {
                        self.device = Some(device);
                        self.modules.clear();
                        self.status = "正在读取开机自启状态".to_string();
                        match send(client, OP_QUERY_BOOT, &[], now) {
                            Ok(request_id) => {
                                self.pending = Some(PendingRequest::QueryBoot { request_id });
                            }
                            Err(error) => self.fail(error),
                        }
                    }
                    Err(error) => self.fail(error),
                }
            }
            PendingRequest::QueryBoot { .. } => {
                self.boot = if success(response.result) {
                    match parse_boot(&response.payload) {
                        Ok(boot) => boot,
                        Err(error) => ModuleBootSnapshot {
                            known: true,
                            supported: false,
                            pinned: false,
                            incomplete: false,
                            error: Some(error),
                        },
                    }
                } else {
                    ModuleBootSnapshot {
                        known: true,
                        supported: false,
                        pinned: false,
                        incomplete: false,
                        error: Some(format!(
                            "查询开机自启状态失败：{:?}",
                            response.result
                        )),
                    }
                };
                self.modules.clear();
                self.query_next_slot = Some(0);
                self.status = "正在枚举模块槽位".to_string();
                self.send_next_query(client, now);
            }
            PendingRequest::QueryModule { slot, .. } => {
                if success(response.result) {
                    match parse_module(&response.payload, slot) {
                        Ok(module) => self.modules.push(module),
                        Err(error) => {
                            self.fail(error);
                            return;
                        }
                    }
                } else if response.result != ResultCode::Disallowed {
                    self.fail(format!("查询槽位 {slot} 失败：{:?}", response.result));
                    return;
                }
                self.send_next_query(client, now);
            }
            PendingRequest::Action {
                action,
                module_id,
                ..
            } => {
                let reboot = response.result == ResultCode::RebootRequired;
                if !success(response.result) && !reboot {
                    self.fail(format!(
                        "{} {module_id} 失败：{:?}",
                        action_label(&action),
                        response.result
                    ));
                    return;
                }
                self.reboot_required = reboot;
                let message = if reboot {
                    format!("{} {module_id} 已提交，需要重启手环", action_label(&action))
                } else {
                    format!("{} {module_id} 已完成", action_label(&action))
                };
                self.status = message.clone();
                self.last_result = Some(message);
                self.error = None;
                if let Err(error) = self.start_refresh(client, now) {
                    self.fail(error);
                }
            }
            PendingRequest::SetBoot { pinned, .. } => {
                let reboot = response.result == ResultCode::RebootRequired;
                if !success(response.result) && !reboot {
                    self.fail(format!(
                        "{}开机自启失败：{:?}",
                        if pinned { "开启" } else { "关闭" },
                        response.result
                    ));
                    return;
                }
                self.reboot_required = true;
                self.boot = ModuleBootSnapshot {
                    known: true,
                    supported: true,
                    pinned,
                    incomplete: false,
                    error: None,
                };
                let message = if pinned {
                    "已开启开机自启，需要重启手环"
                } else {
                    "已关闭开机自启，需要重启手环"
                };
                self.status = message.to_string();
                self.last_result = Some(message.to_string());
                self.error = None;
                if let Err(error) = self.start_refresh(client, now) {
                    self.fail(error);
                }
            }
            PendingRequest::Stage {
                opcode, bytes_sent, ..
            } => self.handle_stage_response(opcode, bytes_sent, response, client, now),
            PendingRequest::File { opcode, .. } => {
                self.handle_file_response(opcode, response, client, now)
            }
        }
    }

    pub fn handle_timeout(
        &mut self,
        opcode: u32,
        request_id: u32,
        client: &mut MiWearClient,
        now: Instant,
    ) {
        if self.handle_artifact_timeout(request_id, client, now) {
            return;
        }
        if self.handle_file_timeout(opcode, request_id, client, now) {
            return;
        }
        if self
            .pending
            .as_ref()
            .is_some_and(|pending| pending.request_id() == request_id)
        {
            let was_stage = matches!(
                self.pending.as_ref(),
                Some(PendingRequest::Stage { .. })
            );
            let was_file = matches!(
                self.pending.as_ref(),
                Some(PendingRequest::File { .. })
            );
            self.pending = None;
            if was_file {
                let _ = send(client, OP_FILE_ABORT, &[], now);
            } else if was_stage && opcode != OP_INSTALL {
                let _ = send(client, OP_STAGE_ABORT, &[], now);
            }
            self.fail(format!("模块请求超时（opcode {opcode}）"));
            return;
        }
        if self.pending.is_none() && self.file_upload.is_some() && is_file_opcode(opcode) {
            let _ = send(client, OP_FILE_ABORT, &[], now);
            self.fail(format!("文件上传超时（opcode {opcode}）"));
            return;
        }
        if self.pending.is_none() && self.install.is_none() && is_stage_opcode(opcode) {
            let _ = send(client, OP_STAGE_ABORT, &[], now);
            self.fail(format!("模块上传超时（opcode {opcode}）"));
        }
    }

    fn fail(&mut self, message: String) {
        self.install = None;
        self.file_upload = None;
        self.query_next_slot = None;
        self.error = Some(message.clone());
        self.status = message;
    }

    fn send_next_query(&mut self, client: &mut MiWearClient, now: Instant) {
        let Some(slot) = self.query_next_slot else {
            return;
        };
        let expected = self.device.as_ref().map(|device| device.module_count as usize);
        if expected.is_some_and(|count| self.modules.len() >= count) || slot >= MODULE_SLOTS {
            self.query_next_slot = None;
            self.pending = None;
            self.error = None;
            let count = self.modules.len();
            self.status = format!("模块信息已刷新：{count} 个模块");
            return;
        }
        let payload = slot.to_le_bytes();
        match send(client, OP_QUERY_MODULE, &payload, now) {
            Ok(request_id) => {
                self.pending = Some(PendingRequest::QueryModule { request_id, slot });
                self.query_next_slot = Some(slot + 1);
            }
            Err(error) => self.fail(error),
        }
    }

    fn handle_stage_response(
        &mut self,
        opcode: u32,
        bytes_sent: usize,
        response: &CanopusResponse,
        client: &mut MiWearClient,
        now: Instant,
    ) {
        if opcode == OP_INSTALL {
            if success(response.result) || response.result == ResultCode::RebootRequired {
                let reboot = response.result == ResultCode::RebootRequired
                    || self
                        .install
                        .as_ref()
                        .is_some_and(|state| state.package.reboot_required);
                let module_id = self
                    .install
                    .as_ref()
                    .map(|state| state.package.module_id.clone())
                    .unwrap_or_default();
                self.install = None;
                self.reboot_required = reboot;
                let message = if reboot {
                    format!("模块 {module_id} 安装完成，需要重启手环")
                } else {
                    format!("模块 {module_id} 安装完成")
                };
                self.status = message.clone();
                self.last_result = Some(message);
                self.error = None;
                if let Err(error) = self.start_refresh(client, now) {
                    self.fail(error);
                }
            } else {
                self.fail(format!("模块安装失败：{:?}", response.result));
            }
            return;
        }

        if !success(response.result) {
            let _ = send(client, OP_STAGE_ABORT, &[], now);
            self.fail(format!("模块上传失败（opcode {opcode}）：{:?}", response.result));
            return;
        }

        let outcome = {
            let Some(state) = self.install.as_mut() else {
                return;
            };
            match opcode {
                OP_STAGE_BEGIN => {
                    state.phase = InstallPhase::ArtifactWrite;
                    state.artifact_offset = 0;
                    state.artifact_next_offset = 0;
                    state.artifact_inflight.clear();
                    state.artifact_halted = false;
                    Ok(())
                }
                OP_STAGE_FINISH => {
                    if state.package.resources.is_empty() {
                        state.phase = InstallPhase::Install;
                    } else {
                        state.phase = InstallPhase::ResourceBegin;
                        state.resource_index = 0;
                        state.resource_offset = 0;
                    }
                    Ok(())
                }
                OP_STAGE_RES_BEGIN => {
                    state.phase = InstallPhase::ResourceWrite;
                    state.resource_offset = 0;
                    if state
                        .package
                        .resources
                        .get(state.resource_index)
                        .is_some_and(|resource| resource.bytes.is_empty())
                    {
                        state.phase = InstallPhase::ResourceFinish;
                    }
                    Ok(())
                }
                OP_STAGE_RES_WRITE => {
                    let expected = state.resource_offset + bytes_sent;
                    if let Some(reported) = response_offset(response) {
                        if reported as usize != expected {
                            Err(format!(
                                "模块资源写入位置不一致：设备 {reported}，预期 {expected}"
                            ))
                        } else {
                            state.resource_offset = expected;
                            let complete = state
                                .package
                                .resources
                                .get(state.resource_index)
                                .is_some_and(|resource| {
                                    state.resource_offset >= resource.bytes.len()
                                });
                            if complete {
                                state.phase = InstallPhase::ResourceFinish;
                            }
                            Ok(())
                        }
                    } else {
                        state.resource_offset = expected;
                        let complete = state
                            .package
                            .resources
                            .get(state.resource_index)
                            .is_some_and(|resource| {
                                state.resource_offset >= resource.bytes.len()
                            });
                        if complete {
                            state.phase = InstallPhase::ResourceFinish;
                        }
                        Ok(())
                    }
                }
                OP_STAGE_RES_FINISH => {
                    state.resource_index += 1;
                    if state.resource_index >= state.package.resources.len() {
                        state.phase = InstallPhase::Install;
                    } else {
                        state.phase = InstallPhase::ResourceBegin;
                        state.resource_offset = 0;
                    }
                    Ok(())
                }
                _ => Err(format!("未知的模块上传响应：opcode {opcode}")),
            }
        };
        if let Err(error) = outcome {
            let _ = send(client, OP_STAGE_ABORT, &[], now);
            self.fail(error);
            return;
        }
        if let Err(error) = self.pump_install(client, now) {
            self.fail(error);
        }
    }

    fn is_artifact_chunk(&self, request_id: u32) -> bool {
        self.install.as_ref().is_some_and(|state| {
            matches!(state.phase, InstallPhase::ArtifactWrite)
                && state
                    .artifact_inflight
                    .iter()
                    .any(|chunk| chunk.request_id == request_id)
        })
    }

    fn pump_artifact_stream(
        &mut self,
        client: &mut MiWearClient,
        now: Instant,
    ) -> Result<(), String> {
        enum Step {
            Wait,
            Finish,
            SendProbe(Vec<u8>),
            SendChunk {
                offset: usize,
                bytes_sent: usize,
                payload: Vec<u8>,
            },
        }
        loop {
            let step = {
                let Some(state) = self.install.as_mut() else {
                    return Ok(());
                };
                if !matches!(state.phase, InstallPhase::ArtifactWrite) {
                    return Ok(());
                }
                let total = state.package.artifact.len();
                if state.artifact_halted {
                    if !state.artifact_inflight.is_empty() {
                        Step::Wait
                    } else {
                        let payload = (state.artifact_offset as u32).to_le_bytes().to_vec();
                        Step::SendProbe(payload)
                    }
                } else if state.artifact_next_offset >= total {
                    if state.artifact_inflight.is_empty() {
                        state.phase = InstallPhase::StageFinish;
                        Step::Finish
                    } else {
                        Step::Wait
                    }
                } else if state.artifact_inflight.len() < state.artifact_window {
                    let offset = state.artifact_next_offset;
                    let chunk_len = (total - offset).min(STAGE_CHUNK_MAX);
                    let mut payload = Vec::with_capacity(4 + chunk_len);
                    payload.extend_from_slice(&(offset as u32).to_le_bytes());
                    payload.extend_from_slice(&state.package.artifact[offset..offset + chunk_len]);
                    Step::SendChunk {
                        offset,
                        bytes_sent: chunk_len,
                        payload,
                    }
                } else {
                    Step::Wait
                }
            };
            match step {
                Step::Wait | Step::Finish => return Ok(()),
                Step::SendProbe(payload) => {
                    let offset = self
                        .install
                        .as_ref()
                        .map_or(0, |state| state.artifact_offset);
                    let request_id = send(client, OP_STAGE_WRITE, &payload, now)?;
                    if let Some(state) = self.install.as_mut() {
                        state.artifact_inflight.push(UploadChunk {
                            request_id,
                            offset,
                            bytes_sent: 0,
                            probe: true,
                        });
                    }
                    return Ok(());
                }
                Step::SendChunk {
                    offset,
                    bytes_sent,
                    payload,
                } => {
                    let request_id = send(client, OP_STAGE_WRITE, &payload, now)?;
                    if let Some(state) = self.install.as_mut() {
                        state.artifact_inflight.push(UploadChunk {
                            request_id,
                            offset,
                            bytes_sent,
                            probe: false,
                        });
                        state.artifact_next_offset = offset + bytes_sent;
                    }
                }
            }
        }
    }

    fn handle_artifact_response(
        &mut self,
        response: &CanopusResponse,
        client: &mut MiWearClient,
        now: Instant,
    ) {
        let mut failure: Option<String> = None;
        {
            let Some(state) = self.install.as_mut() else {
                return;
            };
            if !matches!(state.phase, InstallPhase::ArtifactWrite) {
                return;
            }
            let Some(index) = state
                .artifact_inflight
                .iter()
                .position(|chunk| chunk.request_id == response.request_id)
            else {
                return;
            };
            let chunk = state.artifact_inflight.remove(index);
            let reported = response_offset(response);
            let total = state.package.artifact.len();
            if chunk.probe {
                match reported {
                    Some(position) => {
                        let position = (position as usize).min(total);
                        state.artifact_offset = position;
                        state.artifact_next_offset = position;
                        state.artifact_halted = false;
                        self.status = format!(
                            "上传模块 ELF · {}（已写入 {position}/{total} 字节）",
                            state.package.module_id
                        );
                    }
                    None => {
                        failure = Some(format!(
                            "模块 ELF 位置查询失败：{:?}",
                            response.result
                        ));
                    }
                }
            } else if success(response.result) {
                let end = chunk.offset + chunk.bytes_sent;
                match reported {
                    Some(position) => {
                        let position = (position as usize).min(total);
                        state.artifact_offset = state.artifact_offset.max(position);
                        if position != end {
                            state.artifact_halted = true;
                        }
                    }
                    None => {
                        // 旧 Supervisor 的应答不携带位置；发送顺序即到达顺序。
                        state.artifact_offset = state.artifact_offset.max(end);
                    }
                }
            } else if let Some(position) = reported {
                let position = (position as usize).min(total);
                state.artifact_offset = state.artifact_offset.max(position);
                state.artifact_halted = true;
            } else {
                failure = Some(format!("模块上传失败（opcode 16）：{:?}", response.result));
            }
        }
        if let Some(message) = failure {
            let _ = send(client, OP_STAGE_ABORT, &[], now);
            self.fail(message);
            return;
        }
        if let Err(error) = self.pump_install(client, now) {
            self.fail(error);
        }
    }

    fn handle_artifact_timeout(
        &mut self,
        request_id: u32,
        client: &mut MiWearClient,
        now: Instant,
    ) -> bool {
        let mut handled = false;
        let mut probe_timed_out = false;
        if let Some(state) = self.install.as_mut() {
            if matches!(state.phase, InstallPhase::ArtifactWrite) {
                if let Some(index) = state
                    .artifact_inflight
                    .iter()
                    .position(|chunk| chunk.request_id == request_id)
                {
                    let chunk = state.artifact_inflight.remove(index);
                    handled = true;
                    if chunk.probe {
                        probe_timed_out = true;
                    } else {
                        state.artifact_halted = true;
                    }
                }
            }
        }
        if !handled {
            return false;
        }
        if probe_timed_out {
            let _ = send(client, OP_STAGE_ABORT, &[], now);
            self.fail("模块上传超时（opcode 16）".to_string());
            return true;
        }
        if let Err(error) = self.pump_install(client, now) {
            self.fail(error);
        }
        true
    }

    fn pump_install(&mut self, client: &mut MiWearClient, now: Instant) -> Result<(), String> {
        if self.pending.is_some() {
            return Ok(());
        }
        if self
            .install
            .as_ref()
            .is_some_and(|state| matches!(state.phase, InstallPhase::ArtifactWrite))
        {
            self.pump_artifact_stream(client, now)?;
            if self
                .install
                .as_ref()
                .is_some_and(|state| matches!(state.phase, InstallPhase::ArtifactWrite))
            {
                return Ok(());
            }
        }
        let Some(state) = self.install.as_ref() else {
            return Ok(());
        };
        let (opcode, payload, bytes_sent, stage_name) = match state.phase {
            InstallPhase::StageBegin => (
                OP_STAGE_BEGIN,
                state.package.receipt.clone(),
                0,
                "开始上传模块 ELF",
            ),
            InstallPhase::ArtifactWrite => return Ok(()),
            InstallPhase::StageFinish => (
                OP_STAGE_FINISH,
                Vec::new(),
                0,
                "校验模块 ELF",
            ),
            InstallPhase::ResourceBegin => {
                let resource = &state.package.resources[state.resource_index];
                let mut payload = Vec::with_capacity(37 + resource.name.len());
                payload.push(resource.name.len() as u8);
                payload.extend_from_slice(resource.name.as_bytes());
                payload.extend_from_slice(&(resource.bytes.len() as u32).to_le_bytes());
                payload.extend_from_slice(&resource.sha256);
                (
                    OP_STAGE_RES_BEGIN,
                    payload,
                    0,
                    "开始上传模块资源",
                )
            }
            InstallPhase::ResourceWrite => {
                let resource = &state.package.resources[state.resource_index];
                let offset = state.resource_offset;
                let chunk_len = (resource.bytes.len() - offset).min(STAGE_CHUNK_MAX);
                let mut payload = Vec::with_capacity(4 + chunk_len);
                payload.extend_from_slice(&(offset as u32).to_le_bytes());
                payload.extend_from_slice(&resource.bytes[offset..offset + chunk_len]);
                (OP_STAGE_RES_WRITE, payload, chunk_len, "上传模块资源")
            }
            InstallPhase::ResourceFinish => (
                OP_STAGE_RES_FINISH,
                Vec::new(),
                0,
                "校验模块资源",
            ),
            InstallPhase::Install => {
                let mut payload = state.package.module_id.as_bytes().to_vec();
                payload.push(0);
                (OP_INSTALL, payload, 0, "注册模块")
            }
        };
        let module_id = state.package.module_id.clone();
        self.status = format!("{stage_name} · {module_id}");
        match send(client, opcode, &payload, now) {
            Ok(request_id) => {
                self.pending = Some(PendingRequest::Stage {
                    request_id,
                    opcode,
                    bytes_sent,
                });
                Ok(())
            }
            Err(error) => {
                self.fail(error.clone());
                Err(error)
            }
        }
    }

    fn handle_file_response(
        &mut self,
        opcode: u32,
        response: &CanopusResponse,
        client: &mut MiWearClient,
        now: Instant,
    ) {
        if !success(response.result) {
            let _ = send(client, OP_FILE_ABORT, &[], now);
            self.fail(format!("文件上传失败（opcode {opcode}）：{:?}", response.result));
            return;
        }
        let mut finished: Option<(String, usize)> = None;
        let outcome = {
            let Some(state) = self.file_upload.as_mut() else {
                return;
            };
            match opcode {
                OP_FILE_BEGIN => {
                    state.phase = if state.data.is_empty() {
                        FileUploadPhase::Finish
                    } else {
                        FileUploadPhase::Write
                    };
                    state.offset = 0;
                    state.next_offset = 0;
                    state.inflight.clear();
                    Ok(())
                }
                OP_FILE_FINISH => {
                    finished = Some((state.path.clone(), state.data.len()));
                    Ok(())
                }
                _ => Err(format!("未知的文件上传响应：opcode {opcode}")),
            }
        };
        if let Err(error) = outcome {
            let _ = send(client, OP_FILE_ABORT, &[], now);
            self.fail(error);
            return;
        }
        if let Some((path, len)) = finished {
            self.file_upload = None;
            let message = format!("文件已上传：{path}（{len} 字节）");
            self.status = message.clone();
            self.last_result = Some(message);
            self.error = None;
            if let Err(error) = self.start_refresh(client, now) {
                self.fail(error);
            }
            return;
        }
        let _ = self.pump_file_upload(client, now);
    }

    fn is_file_chunk(&self, request_id: u32) -> bool {
        self.file_upload.as_ref().is_some_and(|state| {
            matches!(state.phase, FileUploadPhase::Write)
                && state
                    .inflight
                    .iter()
                    .any(|chunk| chunk.request_id == request_id)
        })
    }

    fn handle_file_chunk_response(
        &mut self,
        response: &CanopusResponse,
        client: &mut MiWearClient,
        now: Instant,
    ) {
        let mut failure: Option<String> = None;
        {
            let Some(state) = self.file_upload.as_mut() else {
                return;
            };
            if !matches!(state.phase, FileUploadPhase::Write) {
                return;
            }
            let Some(index) = state
                .inflight
                .iter()
                .position(|chunk| chunk.request_id == response.request_id)
            else {
                return;
            };
            let chunk = state.inflight.remove(index);
            if !success(response.result) {
                failure = Some(format!(
                    "文件上传失败（opcode {OP_FILE_WRITE}）：{:?}",
                    response.result
                ));
            } else {
                let end = chunk.offset + chunk.bytes_sent;
                let total = state.data.len();
                match response_offset(response) {
                    Some(reported) => {
                        let reported = (reported as usize).min(total);
                        if reported < end {
                            failure = Some(format!(
                                "文件写入位置不一致：设备 {reported}，预期 {end}"
                            ));
                        } else {
                            state.offset = state.offset.max(reported);
                        }
                    }
                    None => {
                        // 旧 Supervisor 的应答不携带位置；发送顺序即到达顺序。
                        state.offset = state.offset.max(end);
                    }
                }
            }
        }
        if let Some(message) = failure {
            let _ = send(client, OP_FILE_ABORT, &[], now);
            self.fail(message);
            return;
        }
        let _ = self.pump_file_upload(client, now);
    }

    fn handle_file_timeout(
        &mut self,
        opcode: u32,
        request_id: u32,
        client: &mut MiWearClient,
        now: Instant,
    ) -> bool {
        let handled = self.file_upload.as_mut().is_some_and(|state| {
            if !matches!(state.phase, FileUploadPhase::Write) {
                return false;
            }
            let Some(index) = state
                .inflight
                .iter()
                .position(|chunk| chunk.request_id == request_id)
            else {
                return false;
            };
            state.inflight.remove(index);
            true
        });
        if !handled {
            return false;
        }
        let _ = send(client, OP_FILE_ABORT, &[], now);
        self.fail(format!("文件上传超时（opcode {opcode}）"));
        true
    }

    fn pump_file_stream(
        &mut self,
        client: &mut MiWearClient,
        now: Instant,
    ) -> Result<(), String> {
        if let Some(state) = self.file_upload.as_ref() {
            if matches!(state.phase, FileUploadPhase::Write)
                && state.next_offset < state.data.len()
            {
                self.status = format!("上传文件内容 · {}", state.path);
            }
        }
        loop {
            enum Step {
                Wait,
                Finish,
                SendChunk {
                    offset: usize,
                    bytes_sent: usize,
                    payload: Vec<u8>,
                },
            }
            let step = {
                let Some(state) = self.file_upload.as_mut() else {
                    return Ok(());
                };
                if !matches!(state.phase, FileUploadPhase::Write) {
                    return Ok(());
                }
                let total = state.data.len();
                if state.next_offset >= total {
                    if state.inflight.is_empty() {
                        state.phase = FileUploadPhase::Finish;
                        Step::Finish
                    } else {
                        Step::Wait
                    }
                } else if state.inflight.len() < state.window {
                    let offset = state.next_offset;
                    let chunk_len = (total - offset).min(STAGE_CHUNK_MAX);
                    let mut payload = Vec::with_capacity(4 + chunk_len);
                    payload.extend_from_slice(&(offset as u32).to_le_bytes());
                    payload.extend_from_slice(&state.data[offset..offset + chunk_len]);
                    Step::SendChunk {
                        offset,
                        bytes_sent: chunk_len,
                        payload,
                    }
                } else {
                    Step::Wait
                }
            };
            match step {
                Step::Wait | Step::Finish => return Ok(()),
                Step::SendChunk {
                    offset,
                    bytes_sent,
                    payload,
                } => {
                    let request_id = send(client, OP_FILE_WRITE, &payload, now)?;
                    if let Some(state) = self.file_upload.as_mut() {
                        state.inflight.push(UploadChunk {
                            request_id,
                            offset,
                            bytes_sent,
                            probe: false,
                        });
                        state.next_offset = offset + bytes_sent;
                    }
                }
            }
        }
    }

    fn pump_file_upload(
        &mut self,
        client: &mut MiWearClient,
        now: Instant,
    ) -> Result<(), String> {
        if self.pending.is_some() {
            return Ok(());
        }
        if self
            .file_upload
            .as_ref()
            .is_some_and(|state| matches!(state.phase, FileUploadPhase::Write))
        {
            if let Err(error) = self.pump_file_stream(client, now) {
                let _ = send(client, OP_FILE_ABORT, &[], now);
                self.fail(error.clone());
                return Err(error);
            }
            if self
                .file_upload
                .as_ref()
                .is_some_and(|state| matches!(state.phase, FileUploadPhase::Write))
            {
                return Ok(());
            }
        }
        let Some(state) = self.file_upload.as_ref() else {
            return Ok(());
        };
        let (opcode, payload, stage) = match state.phase {
            FileUploadPhase::Begin => {
                let mut payload = Vec::with_capacity(37 + state.path.len());
                payload.push(state.path.len() as u8);
                payload.extend_from_slice(state.path.as_bytes());
                payload.extend_from_slice(&(state.data.len() as u32).to_le_bytes());
                payload.extend_from_slice(&state.sha256);
                (OP_FILE_BEGIN, payload, "开始上传文件")
            }
            FileUploadPhase::Write => return Ok(()),
            FileUploadPhase::Finish => (OP_FILE_FINISH, Vec::new(), "校验文件"),
        };
        let path = state.path.clone();
        self.status = format!("{stage} · {path}");
        match send(client, opcode, &payload, now) {
            Ok(request_id) => {
                self.pending = Some(PendingRequest::File { request_id, opcode });
                Ok(())
            }
            Err(error) => {
                let _ = send(client, OP_FILE_ABORT, &[], now);
                self.fail(error.clone());
                Err(error)
            }
        }
    }
}

fn file_upload_progress(state: &FileUploadState) -> FileUploadProgressSnapshot {
    let total = state.data.len() as u64;
    let (stage, written) = match state.phase {
        FileUploadPhase::Begin => ("准备上传文件".to_string(), 0),
        FileUploadPhase::Write => ("上传文件".to_string(), state.offset as u64),
        FileUploadPhase::Finish => ("校验文件".to_string(), total),
    };
    FileUploadProgressSnapshot {
        path: state.path.clone(),
        stage,
        written,
        total,
    }
}

fn validate_upload_path(path: &str) -> Result<(), String> {
    if path.is_empty() {
        return Err("目标文件路径不能为空".to_string());
    }
    if path.len() > 255 {
        return Err("目标文件路径过长（最多 255 字节）".to_string());
    }
    if !path.starts_with('/') || path.ends_with('/') {
        return Err("目标文件路径必须是绝对文件路径".to_string());
    }
    if path.chars().any(|ch| {
        ch.is_control() || ch == '\\'
    }) {
        return Err("目标文件路径包含非法字符".to_string());
    }
    if path[1..].split('/').any(|component| {
        component.is_empty()
            || component == "."
            || component == ".."
            || component.len() > 63
    }) {
        return Err("目标文件路径包含空段、. / .. 或过长的文件名".to_string());
    }
    if path == "/data/canopus/inbox/upload.part" {
        return Err("目标文件路径使用了保留的临时文件名".to_string());
    }
    Ok(())
}

fn install_progress(state: &InstallState) -> InstallProgressSnapshot {
    let total = state.package.artifact.len() as u64;
    let (stage, resource_name, resource_written, resource_total) = match state.phase {
        InstallPhase::StageBegin => ("准备上传 ELF".to_string(), None, 0, 0),
        InstallPhase::ArtifactWrite => (
            "上传 ELF".to_string(),
            None,
            state.artifact_offset as u64,
            total,
        ),
        InstallPhase::StageFinish => ("校验 ELF".to_string(), None, total, total),
        InstallPhase::ResourceBegin | InstallPhase::ResourceWrite | InstallPhase::ResourceFinish => {
            let resource = state.package.resources.get(state.resource_index);
            (
                "上传资源".to_string(),
                resource.map(|item| item.name.clone()),
                if matches!(state.phase, InstallPhase::ResourceWrite) {
                    state.resource_offset as u64
                } else {
                    resource.map_or(0, |item| item.bytes.len() as u64)
                },
                resource.map_or(0, |item| item.bytes.len() as u64),
            )
        }
        InstallPhase::Install => ("注册模块".to_string(), None, total, total),
    };
    InstallProgressSnapshot {
        module_id: state.package.module_id.clone(),
        stage,
        written: if matches!(
            state.phase,
            InstallPhase::StageBegin | InstallPhase::ArtifactWrite
        ) {
            state.artifact_offset as u64
        } else {
            total
        },
        total,
        resource_name,
        resource_written,
        resource_total,
    }
}

fn send(
    client: &mut MiWearClient,
    opcode: u32,
    payload: &[u8],
    now: Instant,
) -> Result<u32, String> {
    if payload.len() > 512 {
        return Err("模块请求负载超过 512 字节".to_string());
    }
    client
        .send_canopus_request(opcode, payload, now)
        .map_err(|error| client_error_text(error))
}

fn client_error_text(error: ClientError) -> String {
    match error {
        ClientError::NotAuthenticated => "手环尚未完成认证，无法访问模块管理".to_string(),
        other => other.to_string(),
    }
}

fn success(result: ResultCode) -> bool {
    matches!(
        result,
        ResultCode::Accepted
            | ResultCode::Queued
            | ResultCode::Running
            | ResultCode::Completed
            | ResultCode::None
    )
}

fn response_offset(response: &CanopusResponse) -> Option<u32> {
    let bytes = response.payload.get(0..4)?;
    Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn is_stage_opcode(opcode: u32) -> bool {
    matches!(
        opcode,
        OP_STAGE_BEGIN
            | OP_STAGE_WRITE
            | OP_STAGE_FINISH
            | OP_STAGE_ABORT
            | OP_STAGE_RES_BEGIN
            | OP_STAGE_RES_WRITE
            | OP_STAGE_RES_FINISH
    )
}

fn is_file_opcode(opcode: u32) -> bool {
    matches!(
        opcode,
        OP_FILE_BEGIN | OP_FILE_WRITE | OP_FILE_FINISH | OP_FILE_ABORT
    )
}

fn action_opcode(action: &str) -> u32 {
    match action {
        "enable" => OP_ENABLE,
        "disable" => OP_DISABLE,
        "remove" => OP_REMOVE,
        "activate" => OP_ACTIVATE,
        "rollback" => OP_ROLLBACK,
        _ => 0,
    }
}

fn action_label(action: &str) -> &'static str {
    match action {
        "enable" => "启用",
        "disable" => "禁用",
        "remove" => "删除",
        "activate" => "激活",
        "rollback" => "回滚",
        _ => "操作",
    }
}

pub fn parse_boot(payload: &[u8]) -> Result<ModuleBootSnapshot, String> {
    let flags = read_u32(payload, 0)
        .ok_or_else(|| "开机自启状态响应不足 4 字节".to_string())?;
    let supported = flags & 1 != 0;
    let pinned = supported && flags & 2 != 0;
    Ok(ModuleBootSnapshot {
        known: true,
        supported,
        pinned,
        incomplete: pinned && flags & 4 != 0,
        error: None,
    })
}

pub fn parse_device(payload: &[u8]) -> Result<ModuleDeviceSnapshot, String> {
    if payload.len() < 84 || read_u32(payload, 0) != Some(QUERY_DEVICE_MAGIC) {
        return Err("设备信息不是 CQD1 记录".to_string());
    }
    let size = read_u32(payload, 4).unwrap_or(0);
    if size != 88 && size != 84 {
        return Err(format!("不支持的 CQD1 长度：{size}"));
    }
    Ok(ModuleDeviceSnapshot {
        framework_revision: read_u32(payload, 8).unwrap_or(0),
        safe_mode: read_u32(payload, 12).unwrap_or(0),
        module_count: read_u32(payload, 16).unwrap_or(0),
        safe_mode_reason: read_u32(payload, 20).unwrap_or(0),
        error_code: read_u32(payload, 24).unwrap_or(0) as i32,
        flags: read_u32(payload, 28).unwrap_or(0),
        locale: read_u32(payload, 32).unwrap_or(0),
        target_id: fixed_string(&payload[36..84]).unwrap_or_default(),
        l2_request_slots: read_u32(payload, 84).unwrap_or(0),
    })
}

pub fn parse_module(payload: &[u8], slot: u32) -> Result<ModuleSnapshot, String> {
    if payload.len() < 64 || read_u32(payload, 0) != Some(QUERY_MODULE_MAGIC) {
        return Err("模块信息不是 CQM1 记录".to_string());
    }
    if read_u32(payload, 4) != Some(64) || read_u32(payload, 8) != Some(slot) {
        return Err("CQM1 头长度或槽位不匹配".to_string());
    }
    let state = read_u32(payload, 12).unwrap_or(0);
    let lifecycle_class = read_u32(payload, 16).unwrap_or(0);
    Ok(ModuleSnapshot {
        slot,
        module_id: fixed_string(&payload[28..60])
            .ok_or_else(|| "CQM1 module_id 未以 NUL 结束".to_string())?,
        state,
        state_name: state_name(state).to_string(),
        lifecycle_class,
        lifecycle_name: lifecycle_name(lifecycle_class).to_string(),
        version: read_u32(payload, 20).unwrap_or(0),
        flags: read_u32(payload, 24).unwrap_or(0),
        activation_error: read_u32(payload, 60).unwrap_or(0) as i32,
    })
}

fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset + 4)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn fixed_string(bytes: &[u8]) -> Option<String> {
    let end = bytes.iter().position(|byte| *byte == 0).unwrap_or(bytes.len());
    let text = std::str::from_utf8(&bytes[..end]).ok()?;
    (!text.is_empty()).then(|| text.to_string())
}

fn state_name(state: u32) -> &'static str {
    match state {
        1 => "discovered",
        2 => "verified",
        3 => "installed",
        4 => "disabled",
        5 => "enabled",
        6 => "loading",
        7 => "preparing",
        8 => "ready",
        9 => "active",
        10 => "stopping",
        11 => "draining",
        12 => "unloaded",
        13 => "boot-resident",
        14 => "disabled-next-boot",
        15 => "failed",
        16 => "fail-stop",
        17 => "quarantined-next-boot",
        18 => "update-staged",
        19 => "reboot-required",
        20 => "remove-pending",
        _ => "unknown",
    }
}

fn lifecycle_name(lifecycle: u32) -> &'static str {
    match lifecycle {
        0 => "removable",
        1 => "resident-after-activation",
        2 => "always-resident",
        3 => "patch-reboot-required",
        _ => "unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_u32(out: &mut Vec<u8>, value: u32) {
        out.extend_from_slice(&value.to_le_bytes());
    }

    #[test]
    fn parses_device_and_module_records() {
        let mut device = Vec::new();
        device.extend_from_slice(&QUERY_DEVICE_MAGIC.to_le_bytes());
        push_u32(&mut device, 88);
        push_u32(&mut device, 12);
        push_u32(&mut device, 0);
        push_u32(&mut device, 2);
        push_u32(&mut device, 0);
        push_u32(&mut device, 0);
        push_u32(&mut device, 0);
        push_u32(&mut device, 2);
        let mut target = [0u8; 48];
        let target_text = b"xiaomi-band-10-pro-3.101.043";
        target[..target_text.len()].copy_from_slice(target_text);
        device.extend_from_slice(&target);
        push_u32(&mut device, 4);
        let parsed = parse_device(&device).unwrap();
        assert_eq!(parsed.target_id, "xiaomi-band-10-pro-3.101.043");
        assert_eq!(parsed.l2_request_slots, 4);

        let mut module = vec![0u8; 64];
        module[0..4].copy_from_slice(&QUERY_MODULE_MAGIC.to_le_bytes());
        module[4..8].copy_from_slice(&64u32.to_le_bytes());
        module[8..12].copy_from_slice(&2u32.to_le_bytes());
        module[12..16].copy_from_slice(&9u32.to_le_bytes());
        module[16..20].copy_from_slice(&0u32.to_le_bytes());
        module[20..24].copy_from_slice(&20u32.to_le_bytes());
        module[28..39].copy_from_slice(b"kairo_probe");
        let parsed = parse_module(&module, 2).unwrap();
        assert_eq!(parsed.module_id, "kairo_probe");
        assert_eq!(parsed.state_name, "active");
        assert_eq!(parsed.version, 20);
    }

    #[test]
    fn artifact_window_leaves_a_manager_slot() {
        assert_eq!(artifact_window(0), 3);
        assert_eq!(artifact_window(1), 1);
        assert_eq!(artifact_window(4), 3);
        assert_eq!(artifact_window(16), 15);
        assert_eq!(artifact_window(64), 15);
    }

    #[test]
    fn parses_boot_persistence_flags() {
        assert_eq!(
            parse_boot(&0u32.to_le_bytes()).unwrap(),
            ModuleBootSnapshot {
                known: true,
                supported: false,
                pinned: false,
                incomplete: false,
                error: None,
            }
        );
        assert_eq!(
            parse_boot(&3u32.to_le_bytes()).unwrap(),
            ModuleBootSnapshot {
                known: true,
                supported: true,
                pinned: true,
                incomplete: false,
                error: None,
            }
        );
        let incomplete = parse_boot(&7u32.to_le_bytes()).unwrap();
        assert!(incomplete.supported && incomplete.pinned && incomplete.incomplete);
        assert!(!parse_boot(&4u32.to_le_bytes()).unwrap().incomplete);
        assert!(parse_boot(&1u32.to_le_bytes()).unwrap().supported);
        assert!(!parse_boot(&1u32.to_le_bytes()).unwrap().pinned);
        assert!(parse_boot(&[1, 0]).is_err());
    }

    fn manager_with_request_slots(request_slots: u32) -> ModuleManager {
        let mut manager = ModuleManager::new();
        manager.device = Some(ModuleDeviceSnapshot {
            framework_revision: 1,
            safe_mode: 0,
            module_count: 0,
            safe_mode_reason: 0,
            error_code: 0,
            flags: 0,
            locale: 0,
            target_id: "xiaomi-band-10-pro-3.101.043".to_string(),
            l2_request_slots: request_slots,
        });
        manager
    }

    fn response(
        opcode: u32,
        request_id: u32,
        result: ResultCode,
        payload: Vec<u8>,
    ) -> CanopusResponse {
        CanopusResponse {
            opcode,
            request_id,
            result,
            payload,
        }
    }

    fn begin_file_upload(
        manager: &mut ModuleManager,
        client: &mut MiWearClient,
        bytes: &[u8],
        now: Instant,
    ) {
        manager
            .upload_file("/data/canopus/test.bin", bytes, client, now)
            .unwrap();
        let request_id = manager.pending.as_ref().unwrap().request_id();
        assert!(matches!(
            manager.pending,
            Some(PendingRequest::File {
                opcode: OP_FILE_BEGIN,
                ..
            })
        ));
        manager.handle_response(
            &response(OP_FILE_BEGIN, request_id, ResultCode::Completed, Vec::new()),
            client,
            now,
        );
    }

    #[test]
    fn file_upload_pipelines_chunks_across_request_window() {
        let now = Instant::now();
        let mut client = MiWearClient::authenticated_for_test(now);
        let mut manager = manager_with_request_slots(4);
        let bytes = vec![0x5au8; STAGE_CHUNK_MAX * 5 + 17];

        manager
            .upload_file("/data/canopus/test.bin", &bytes, &mut client, now)
            .unwrap();
        assert_eq!(manager.file_upload.as_ref().unwrap().window, 3);
        assert!(manager.file_upload.as_ref().unwrap().inflight.is_empty());
        let begin_id = manager.pending.as_ref().unwrap().request_id();
        assert!(matches!(
            manager.pending,
            Some(PendingRequest::File {
                opcode: OP_FILE_BEGIN,
                ..
            })
        ));
        manager.handle_response(
            &response(OP_FILE_BEGIN, begin_id, ResultCode::Completed, Vec::new()),
            &mut client,
            now,
        );

        {
            let state = manager.file_upload.as_ref().unwrap();
            assert_eq!(state.phase, FileUploadPhase::Write);
            assert!(manager.pending.is_none());
            assert_eq!(state.offset, 0);
            assert_eq!(state.inflight.len(), 3);
            assert_eq!(state.next_offset, STAGE_CHUNK_MAX * 3);
            let offsets: Vec<usize> = state.inflight.iter().map(|chunk| chunk.offset).collect();
            assert_eq!(offsets, vec![0, STAGE_CHUNK_MAX, STAGE_CHUNK_MAX * 2]);
        }

        while manager
            .file_upload
            .as_ref()
            .is_some_and(|state| matches!(state.phase, FileUploadPhase::Write))
        {
            let chunk = manager
                .file_upload
                .as_ref()
                .and_then(|state| state.inflight.first().cloned())
                .expect("write chunk in flight");
            let end = chunk.offset + chunk.bytes_sent;
            assert!(manager.file_upload.as_ref().unwrap().inflight.len() <= 3);
            manager.handle_response(
                &response(
                    OP_FILE_WRITE,
                    chunk.request_id,
                    ResultCode::Completed,
                    (end as u32).to_le_bytes().to_vec(),
                ),
                &mut client,
                now,
            );
        }

        {
            let state = manager.file_upload.as_ref().unwrap();
            assert_eq!(state.phase, FileUploadPhase::Finish);
            assert_eq!(state.offset, bytes.len());
            assert!(state.inflight.is_empty());
        }
        assert!(matches!(
            manager.pending,
            Some(PendingRequest::File {
                opcode: OP_FILE_FINISH,
                ..
            })
        ));
        let finish_id = manager.pending.as_ref().unwrap().request_id();
        manager.handle_response(
            &response(OP_FILE_FINISH, finish_id, ResultCode::Completed, Vec::new()),
            &mut client,
            now,
        );
        assert!(manager.file_upload.is_none());
        assert!(manager
            .last_result
            .as_deref()
            .is_some_and(|message| message.contains("/data/canopus/test.bin")));
        assert!(matches!(
            manager.pending,
            Some(PendingRequest::QueryDevice { .. })
        ));
    }

    #[test]
    fn file_upload_accepts_out_of_order_position_answers() {
        let now = Instant::now();
        let mut client = MiWearClient::authenticated_for_test(now);
        let mut manager = manager_with_request_slots(4);
        let bytes = vec![1u8; STAGE_CHUNK_MAX * 4];
        begin_file_upload(&mut manager, &mut client, &bytes, now);

        let second = manager.file_upload.as_ref().unwrap().inflight[1].clone();
        let second_end = second.offset + second.bytes_sent;
        manager.handle_response(
            &response(
                OP_FILE_WRITE,
                second.request_id,
                ResultCode::Completed,
                (second_end as u32).to_le_bytes().to_vec(),
            ),
            &mut client,
            now,
        );
        let state = manager.file_upload.as_ref().unwrap();
        assert_eq!(state.offset, second_end);

        let first = state.inflight[0].clone();
        let first_end = first.offset + first.bytes_sent;
        manager.handle_response(
            &response(
                OP_FILE_WRITE,
                first.request_id,
                ResultCode::Completed,
                (first_end as u32).to_le_bytes().to_vec(),
            ),
            &mut client,
            now,
        );
        assert_eq!(manager.file_upload.as_ref().unwrap().offset, second_end);
    }

    #[test]
    fn file_upload_aborts_on_regressed_position_or_timeout() {
        let now = Instant::now();
        let mut client = MiWearClient::authenticated_for_test(now);
        let bytes = vec![2u8; STAGE_CHUNK_MAX * 4];

        let mut manager = manager_with_request_slots(4);
        begin_file_upload(&mut manager, &mut client, &bytes, now);
        let first = manager.file_upload.as_ref().unwrap().inflight[0].clone();
        manager.handle_response(
            &response(
                OP_FILE_WRITE,
                first.request_id,
                ResultCode::Completed,
                0u32.to_le_bytes().to_vec(),
            ),
            &mut client,
            now,
        );
        assert!(manager.file_upload.is_none());
        assert!(manager
            .error
            .as_deref()
            .is_some_and(|message| message.contains("位置不一致")));

        let mut manager = manager_with_request_slots(4);
        begin_file_upload(&mut manager, &mut client, &bytes, now);
        let timed_out = manager.file_upload.as_ref().unwrap().inflight[0].request_id;
        manager.handle_timeout(OP_FILE_WRITE, timed_out, &mut client, now);
        assert!(manager.file_upload.is_none());
        assert!(manager
            .error
            .as_deref()
            .is_some_and(|message| message.contains("超时")));
    }

    #[test]
    fn validates_file_upload_paths() {
        assert!(validate_upload_path("/data/canopus/kairo_icon.bin").is_ok());
        assert!(validate_upload_path("/data/canopus/inbox/测试 文件.bin").is_ok());
        assert!(validate_upload_path("").is_err());
        assert!(validate_upload_path("relative/file.bin").is_err());
        assert!(validate_upload_path("/data/canopus/").is_err());
        assert!(validate_upload_path("/data//canopus/file.bin").is_err());
        assert!(validate_upload_path("/data/canopus/../file.bin").is_err());
        assert!(validate_upload_path("/data/canopus/./file.bin").is_err());
        assert!(validate_upload_path("/data/canopus/a\\b.bin").is_err());
        assert!(validate_upload_path("/data/canopus/a\nb.bin").is_err());
        assert!(validate_upload_path("/data/canopus/inbox/upload.part").is_err());
        let long = format!("/{}", "a".repeat(255));
        assert!(validate_upload_path(&long).is_err());
        let long_name = format!("/data/canopus/{}.bin", "a".repeat(64));
        assert!(validate_upload_path(&long_name).is_err());
    }
}
