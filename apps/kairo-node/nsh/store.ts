// Application state. Signals stay private to this module; components and
// actions read through accessors and computed values, so every UI update is
// tracked at the point where it is displayed.
import { computed, signal } from "nsh";
import {
  emptyAccountStatus,
  emptyAudio,
  emptyCapture,
  emptyDeviceSnapshot,
  emptyModuleState,
  emptyRelayStatus,
  emptyState,
} from "./defaults";
import type {
  AccountDevice,
  AccountStatus,
  AudioState,
  BleState,
  Cap1Analysis,
  CaptureState,
  CaptureTopic,
  DeviceSnapshot,
  FramePreview,
  LocalFile,
  ModuleState,
  RelayStatus,
} from "./types";
import { addLog } from "./logs";
import { toast } from "./toast";

function sameSnapshot(a: unknown, b: unknown) {
  if (a === b) return true;
  return JSON.stringify(a) === JSON.stringify(b);
}

export function isTopicBlocked(name: string) {
  return (
    name === "algo_osahs_mem0" ||
    name === "algo_stress0"
  );
}

const ble = signal<BleState>(emptyState);
const coreVersion = signal("读取中");
const syncCoreVersion = signal("读取中");
const preview = signal<FramePreview | null>(null);
const error = signal("");
const busy = signal(false);

const account = signal<AccountStatus>(emptyAccountStatus);
const accountDevices = signal<AccountDevice[]>([]);
const accountBusy = signal(false);
const accountError = signal("");

const capture = signal<CaptureState>(emptyCapture);
const captureError = signal("");
const capturePresetId = signal("daily");
const captureStartBusy = signal(false);
const capturePresetSheetOpen = signal(false);
const audio = signal<AudioState>(emptyAudio);
const audioError = signal("");
const localFiles = signal<LocalFile[]>([]);
const storageRoot = signal("");
const exportNotice = signal("");

const analysisResult = signal<Cap1Analysis | null>(null);
const analysisTarget = signal<LocalFile | null>(null);
const analysisBusy = signal(false);
const analysisError = signal("");

const modules = signal<ModuleState>(emptyModuleState);
const moduleError = signal("");
const moduleBusy = signal(false);
const moduleNotice = signal("");
const moduleBootConfirm = signal(false);

const device = signal<DeviceSnapshot>(emptyDeviceSnapshot);
const deviceError = signal("");
const deviceNotice = signal("");
const deviceSending = signal(false);

const relay = signal<RelayStatus>(emptyRelayStatus);
const relayError = signal("");
const relayBusy = signal(false);
const relayNotice = signal("");
let relayDraftSeeded = false;

/** User-edited form drafts; these are UI state and stay writable signals. */
export const form = {
  authKey: signal(""),
  accountUsername: signal(""),
  accountPassword: signal(""),
  accountWebUa: signal(""),
  highHz: signal("100"),
  lowHz: signal("25"),
  topicFilter: signal(""),
  relayEndpoint: signal(""),
  relayToken: signal(""),
  vibrateDuration: signal("500"),
  vibratePattern: signal("120,80,200"),
  notifyTitle: signal(""),
  notifyBody: signal(""),
  notifyIcon: signal(""),
  notifySource: signal("kairo"),
  notifyVibrate: signal(true),
  notifyReminder: signal(false),
  notifyEvents: signal(false),
  notifyActionLabel: signal("打开"),
  notifyActionId: signal("1"),
  notifyUiId: signal(""),
  uiTemplateId: signal("1"),
  uiPersist: signal(true),
  uiTitle: signal("{{title}}"),
  uiText: signal("{{message}}"),
  uiStatusLabel: signal("状态"),
  uiStatusValue: signal("{{status}}"),
  uiActionLabel: signal("振动一下"),
  uiAction: signal("vibrate"),
  uiNodesJson: signal(""),
  uiFillJson: signal('{"title":"Kairo 控制台","message":"点击下方按钮触发动作，或由电脑端实时更新。","status":"已连接"}'),
  watchfaceId: signal(""),
  fileUploadPath: signal(""),
  watchfaceVersion: signal(""),
  watchfaceForceOverwrite: signal(false),
  brightness: signal("60"),
};

// Snapshots received from the native host.
export const bleState = () => ble();
export const coreVersionLabel = () => coreVersion();
export const syncCoreVersionLabel = () => syncCoreVersion();
export const framePreview = () => preview();
export const bleError = () => error();
export const bleBusy = () => busy();
export const accountStatus = () => account();
export const accountDevicesList = () => accountDevices();
export const accountBusyState = () => accountBusy();
export const accountErrorMessage = () => accountError();
export const captureState = () => capture();
export const captureErrorMessage = () => captureError();
export const capturePreset = () => capturePresetId();
export const captureStartPending = () => captureStartBusy();
export const capturePresetSheetVisible = () => capturePresetSheetOpen();
export function setCapturePresetId(next: string) {
  if (capturePresetId() !== next) capturePresetId.set(next);
}
export function setCaptureStartPending(next: boolean) {
  if (captureStartBusy() !== next) captureStartBusy.set(next);
}
export function openCapturePresetSheet() {
  if (!capturePresetSheetOpen()) capturePresetSheetOpen.set(true);
}
export function closeCapturePresetSheet() {
  if (capturePresetSheetOpen()) capturePresetSheetOpen.set(false);
}
export const audioState = () => audio();
export const audioErrorMessage = () => audioError();
export const localFilesList = () => localFiles();
export const storageRootPath = () => storageRoot();
export const exportNoticeMessage = () => exportNotice();
export const cap1AnalysisResult = () => analysisResult();
export const cap1AnalysisTarget = () => analysisTarget();
export const cap1AnalysisBusy = () => analysisBusy();
export const cap1AnalysisError = () => analysisError();
export const moduleState = () => modules();
export const moduleErrorMessage = () => moduleError();
export const moduleBusyState = () => moduleBusy();
export const moduleNoticeMessage = () => moduleNotice();
export const moduleBootConfirmPending = () => moduleBootConfirm();
export const deviceState = () => device();
export const deviceErrorMessage = () => deviceError();
export const deviceNoticeMessage = () => deviceNotice();
export const deviceSendingState = () => deviceSending();
export const relayState = () => relay();
export const relayBusyState = () => relayBusy();
export const relayErrorMessage = () => relayError();
export const relayNoticeMessage = () => relayNotice();

// Mutators are called by actions and the host sync layer.
let bleInitialized = false;
let lastBleMessage = "";
export function applyBleState(next: BleState) {
  const previous = ble();
  if (sameSnapshot(previous, next)) return;
  if (bleInitialized) {
    if (next.message && next.message !== lastBleMessage)
      addLog("连接", next.message, "info");
    if (next.connectionState !== previous.connectionState)
      addLog(
        "连接",
        next.connectionState === "connected"
          ? "蓝牙已连接"
          : `连接状态：${next.connectionState}`,
        next.connectionState === "connected" ? "success" : "info",
      );
    if (next.authenticated !== previous.authenticated)
      addLog(
        "连接",
        next.authenticated ? "穿戴认证完成" : "穿戴认证已断开",
        next.authenticated ? "success" : "warning",
      );
  }
  ble.set(next);
  bleInitialized = true;
  lastBleMessage = next.message || "";
}
export function setCoreVersionLabel(next: string) {
  coreVersion.set(next);
}
export function setSyncCoreVersionLabel(next: string) {
  syncCoreVersion.set(next);
}
export function setFramePreview(next: FramePreview | null) {
  preview.set(next);
}
export function setBleError(next: string) {
  error.set(next);
  if (next) {
    toast.error(next);
    addLog("连接", next, "error");
  }
}
export function setBleBusy(next: boolean) {
  busy.set(next);
}
export function applyAccountStatus(next: AccountStatus) {
  if (!sameSnapshot(account(), next)) account.set(next);
}
export function setAccountDevices(next: AccountDevice[]) {
  if (!sameSnapshot(accountDevices(), next)) accountDevices.set(next);
}
export function setAccountBusy(next: boolean) {
  accountBusy.set(next);
}
export function setAccountError(next: string) {
  accountError.set(next);
  if (next) {
    toast.error(next);
    addLog("账号", next, "error");
  }
}
let captureInitialized = false;
let lastCaptureStatus = "";
let lastCaptureError = "";
export function applyCaptureState(next: CaptureState) {
  const previous = capture();
  if (sameSnapshot(previous, next)) return;
  if (captureInitialized) {
    if (next.status && next.status !== lastCaptureStatus)
      addLog("采集", next.status, "info");
    if (next.error && next.error !== lastCaptureError)
      addLog("采集", next.error, "error");
    if (next.recording !== previous.recording)
      addLog(
        "采集",
        next.recording ? "开始离线记录" : "离线记录已停止",
        next.recording ? "success" : "info",
      );
    if (next.probing !== previous.probing || next.probeReplaying !== previous.probeReplaying)
      addLog(
        "采集",
        next.probing || next.probeReplaying ? "节点探测中" : "节点探测结束",
        "info",
      );
  }
  // A named preset from the backend is authoritative. A null preset means
  // "custom" or a UI-level mode (default/all), so keep the local choice.
  if (next.selectedPreset) setCapturePresetId(next.selectedPreset);
  capture.set(next);
  captureInitialized = true;
  lastCaptureStatus = next.status || "";
  lastCaptureError = next.error || "";
}
export function setCaptureError(next: string) {
  captureError.set(next);
  if (next) {
    toast.error(next);
    addLog("采集", next, "error");
  }
}
let audioInitialized = false;
let lastAudioReply = "";
let lastAudioError = "";
export function applyAudioState(next: AudioState) {
  const previous = audio();
  if (sameSnapshot(previous, next)) return;
  if (audioInitialized) {
    if (next.lastReply && next.lastReply !== lastAudioReply)
      addLog("音频", next.lastReply, "info");
    if (next.lastError && next.lastError !== lastAudioError)
      addLog("音频", next.lastError, "error");
    if (next.state !== previous.state && (next.state === "recording" || previous.state === "recording"))
      addLog(
        "音频",
        next.state === "recording" ? "开始实时音频监听" : "实时音频监听已停止",
        next.state === "recording" ? "success" : "info",
      );
  }
  audio.set(next);
  audioInitialized = true;
  lastAudioReply = next.lastReply || "";
  lastAudioError = next.lastError || "";
}
export function setAudioError(next: string) {
  audioError.set(next);
  if (next) {
    toast.error(next);
    addLog("音频", next, "error");
  }
}
/** Optimistic single-topic update: toggling one row must not freeze or mask
 * every other control in the capture panel while the host call is in flight. */
export function setTopicSelectedLocal(name: string, selected: boolean) {
  const current = capture();
  let changed = 0;
  const topics = current.topics.map((topic) => {
    if (topic.name !== name) return topic;
    if (topic.blocked || isTopicBlocked(topic.name)) {
      if (!topic.selected) return topic;
      changed -= 1;
      return { ...topic, selected: false };
    }
    if (topic.selected === selected) return topic;
    changed += selected ? 1 : -1;
    return { ...topic, selected };
  });
  if (changed === 0) return;
  capture.set({
    ...current,
    topics,
    selectedCount: Math.max(0, current.selectedCount + changed),
  });
}
// Capture snapshots cover live and offline data. Only Android inventories WAV recordings.
export function updateCaptureFiles(files: LocalFile[]) {
  const recordings = localFiles().filter((file) => file.kind === "audio_wav");
  if (!recordings.length) return setLocalFiles(files);
  const captures = files.filter((file) => file.kind !== "audio_wav");
  setLocalFiles([...recordings, ...captures].sort((a, b) => b.modifiedMs - a.modifiedMs));
}

export function setLocalFiles(next: LocalFile[]) {
  if (!sameSnapshot(localFiles(), next)) localFiles.set(next);
}
export function setStorageRoot(next: string) {
  if (storageRoot() !== next) storageRoot.set(next);
}
export function setExportNotice(next: string) {
  if (exportNotice() !== next) {
    exportNotice.set(next);
    if (next) {
      toast.success(next);
      addLog("采集", next, "success");
    }
  }
}
export function beginCap1Analysis(file: LocalFile) {
  analysisTarget.set(file);
  analysisResult.set(null);
  analysisError.set("");
  analysisBusy.set(true);
}
export function setCap1AnalysisResult(next: Cap1Analysis | null) {
  if (!sameSnapshot(analysisResult(), next)) analysisResult.set(next);
}
export function setCap1AnalysisBusy(next: boolean) {
  if (analysisBusy() !== next) analysisBusy.set(next);
}
export function setCap1AnalysisError(next: string) {
  if (analysisError() !== next) analysisError.set(next);
}
export function closeCap1Analysis() {
  analysisTarget.set(null);
  analysisResult.set(null);
  analysisError.set("");
  analysisBusy.set(false);
}
export function applyModuleState(next: ModuleState) {
  const previous = modules();
  if (!sameSnapshot(previous, next)) {
    const freshResult = next.lastResult && next.lastResult !== previous.lastResult;
    modules.set(next);
    if (!next.boot.supported || !next.boot.pinned || next.boot.incomplete)
      moduleBootConfirm.set(false);
    if (freshResult) {
      if (next.error) {
        toast.error(next.error);
        addLog("模块", next.error, "error");
      } else if (!next.installProgress && next.lastResult) {
        toast.success(next.lastResult);
        addLog("模块", next.lastResult, "success");
      }
    }
  }
}
export function setModuleBootConfirm(next: boolean) {
  moduleBootConfirm.set(next);
}
export function setModuleError(next: string) {
  moduleError.set(next);
  if (next) {
    toast.error(next);
    addLog("模块", next, "error");
  }
}
export function setModuleBusy(next: boolean) {
  moduleBusy.set(next);
}
export function setModuleNotice(next: string) {
  moduleNotice.set(next);
  if (next) {
    toast.success(next);
    addLog("模块", next, "success");
  }
}
let deviceInitialized = false;
let lastEventSeq = 0;
let seenResultIds = new Set<string>();
const EVENT_KIND: Record<string, string> = {
  open: "已打开",
  action: "动作按钮",
  destroy: "已销毁",
  ui: "页面事件",
};
export function applyDeviceState(next: DeviceSnapshot) {
  const previous = device();
  if (sameSnapshot(previous, next)) return;
  if (deviceInitialized) {
    let maxSeq = lastEventSeq;
    const newestSeq = (next.events || []).reduce(
      (max, event) => Math.max(max, event.sequence),
      0,
    );
    if (newestSeq > 0 && newestSeq < lastEventSeq) {
      lastEventSeq = 0;
      maxSeq = 0;
    }
    for (const event of next.events || []) {
      if (!(event.sequence > lastEventSeq)) continue;
      if (event.sequence > maxSeq) maxSeq = event.sequence;
      const kind = EVENT_KIND[event.kind] || event.kind;
      const detail =
        event.kind === "ui"
          ? `事件 ${event.actionId || "—"}`
          : event.actionId
            ? `动作 ${event.actionId}`
            : `通知 #${event.notificationId}`;
      addLog("设备", `事件 · ${kind} · ${detail}`, "info");
    }
    lastEventSeq = maxSeq;
    for (const result of next.results || []) {
      if (seenResultIds.has(result.id)) continue;
      seenResultIds.add(result.id);
      const error = result.error != null ? ` · ${String(result.error)}` : "";
      addLog(
        "设备",
        `执行 · ${result.actionType} · ${result.ok ? "成功" : "失败"}${error}`,
        result.ok ? "success" : "error",
      );
    }
    if (seenResultIds.size > 200) {
      seenResultIds = new Set(Array.from(seenResultIds).slice(-100));
    }
    const prevMode = previous.watchface?.state || "";
    const nextMode = next.watchface?.state || "";
    if (nextMode !== prevMode && (nextMode === "success" || nextMode === "failed") && next.watchface?.message)
      addLog("设备", next.watchface.message, nextMode === "success" ? "success" : "error");
  } else {
    lastEventSeq = (next.events || []).reduce(
      (max, event) => Math.max(max, event.sequence),
      0,
    );
    seenResultIds = new Set((next.results || []).map((result) => result.id));
  }
  device.set(next);
  deviceInitialized = true;
}
export function setDeviceError(next: string) {
  deviceError.set(next);
  if (next) {
    toast.error(next);
    addLog("设备", next, "error");
  }
}
export function setDeviceNotice(next: string) {
  deviceNotice.set(next);
  if (next) {
    toast.success(next);
    addLog("设备", next, "success");
  }
}
export function setDeviceSending(next: boolean) {
  deviceSending.set(next);
}
let relayInitialized = false;
let lastRelayError = "";
let lastRelayAck = 0;
export function applyRelayStatus(next: Partial<RelayStatus>) {
  const normalized: RelayStatus = { ...emptyRelayStatus, ...next };
  const previous = relay();
  if (!sameSnapshot(previous, normalized)) {
    if (relayInitialized) {
      if (normalized.lastError && normalized.lastError !== lastRelayError)
        addLog("云端", normalized.lastError, "error");
      if (
        normalized.lastAckedAt &&
        normalized.lastAckedAt !== lastRelayAck &&
        normalized.lastAckedAt !== previous.lastAckedAt
      )
        addLog("云端", "同步数据已确认", "success");
    }
    relay.set(normalized);
  }
  relayInitialized = true;
  lastRelayError = normalized.lastError || "";
  lastRelayAck = normalized.lastAckedAt || 0;
  if (!relayDraftSeeded) {
    relayDraftSeeded = true;
    form.relayEndpoint.set(normalized.endpoint || "");
  }
}
export function setRelayError(next: string) {
  relayError.set(next);
  if (next) {
    toast.error(next);
    addLog("云端", next, "error");
  }
}
export function setRelayBusy(next: boolean) {
  relayBusy.set(next);
}
export function setRelayNotice(next: string) {
  relayNotice.set(next);
  if (next) {
    toast.success(next);
    addLog("云端", next, "success");
  }
}

// Derived values: computed caches them and notifies only their readers.
export const connected = computed(
  () => ble().connectionState === "connected",
);
export const connecting = computed(
  () =>
    ble().connectionState === "connecting" ||
    ble().connectionState === "discovering",
);
export const authenticated = computed(() => ble().authenticated);
export const protocolLabel = computed(() => {
  const state = ble();
  return state.authenticated
    ? "已认证"
    : state.handshakeComplete
      ? "已握手 · 认证中"
      : state.protocolState;
});

export const modulePanelBusy = computed(
  () => moduleBusy() || modules().busy,
);
export const moduleActionDisabled = computed(
  () =>
    !authenticated() ||
    modulePanelBusy() ||
    !modules().device ||
    modules().installProgress != null,
);

/** The capture panel masks its snapshot until the watch is authenticated. */
export const captureView = computed(() =>
  authenticated() ? capture() : emptyCapture,
);

export const captureActive = computed(
  () =>
    authenticated() &&
    (capture().running ||
      capture().recording ||
      capture().probing ||
      capture().recordReplaying),
);

export const audioView = computed(() =>
  authenticated() ? audio() : emptyAudio,
);

export const audioRecording = computed(
  () =>
    authenticated() &&
    (audio().state === "recording" || audio().active),
);
/** Control availability depends only on connection/auth, never on unrelated
 * in-flight requests; otherwise one tap dims every button on the page. */
export const captureConfigDisabled = computed(() => !authenticated());
function sameTopic(a: CaptureTopic, b: CaptureTopic) {
  return (
    a.id === b.id &&
    a.name === b.name &&
    a.description === b.description &&
    a.blocked === b.blocked &&
    a.selected === b.selected
  );
}
let lastTopicQuery: string | null = null;
let lastTopicResult: CaptureTopic[] = [];
export const captureFilteredTopics = computed(() => {
  const query = form.topicFilter().trim().toLowerCase();
  const topics = captureView().topics;
  const next = query
    ? topics.filter(
        (topic) =>
          topic.name.toLowerCase().includes(query) ||
          topic.description.toLowerCase().includes(query),
      )
    : topics;
  if (
    lastTopicQuery === query &&
    lastTopicResult.length === next.length &&
    lastTopicResult.every((topic, index) => sameTopic(topic, next[index]))
  ) {
    return lastTopicResult;
  }
  lastTopicQuery = query;
  lastTopicResult = next;
  return next;
});
export const localFilesTotalBytes = computed(() =>
  localFiles().reduce((sum, file) => sum + file.size, 0),
);

export const deviceActionDisabled = computed(
  () => !authenticated() || deviceSendingState(),
);
export const deviceCapabilities = computed(() => deviceState().capabilities);
export const relayStatusLabel = computed(() => {
  const state = relay();
  if (!state.enabled) return "未启用";
  if (state.connected) return "已连接";
  if (state.lastError) return "等待重连";
  return state.configured ? "连接中" : "待配置";
});
export const relayFormReady = computed(
  () =>
    form.relayEndpoint().trim().length > 0 &&
    (relay().hasToken || form.relayToken().trim().length > 0),
);
