import { host } from "nsh";
import { errorText } from "./lib/format";
import {
  accountBusyState,
  accountStatus,
  applyAccountStatus,
  applyAudioState,
  applyBleState,
  audioState,
  applyCaptureState,
  applyModuleState,
  beginCap1Analysis,
  bleBusy,
  bleError,
  cap1AnalysisTarget,
  captureStartPending,
  captureView,
  closeCap1Analysis,
  deviceCapabilities,
  form,
  capturePreset,
  isTopicBlocked,
  moduleBusyState,
  relayBusyState,
  relayState,
  moduleErrorMessage,
  setAccountBusy,
  setCap1AnalysisBusy,
  setCap1AnalysisError,
  setCap1AnalysisResult,
  setAccountDevices,
  setAccountError,
  setBleBusy,
  setBleError,
  setDeviceError,
  setDeviceNotice,
  setDeviceSending,
  setAudioError,
  setCaptureError,
  setCapturePresetId,
  setCaptureStartPending,
  setExportNotice,
  setFramePreview,
  setLocalFiles,
  updateCaptureFiles,
  setModuleBootConfirm,
  setModuleBusy,
  setModuleError,
  setModuleNotice,
  applyRelayStatus,
  applyDeviceState,
  deviceSendingState,
  setRelayBusy,
  setRelayError,
  setRelayNotice,
  setStorageRoot,
  setTopicSelectedLocal,
} from "./store";
import { addLog } from "./logs";
import { toast } from "./toast";
import { capturePresetById, capturePresetTitle } from "./capture/presets";
import type {
  AccountAuthWebResult,
  AccountDevice,
  AccountOperationResult,
  AccountStatus,
  AudioState,
  BleState,
  Cap1Analysis,
  CaptureConfig,
  CaptureExportStart,
  CaptureState,
  CaptureTopic,
  Device,
  FramePreview,
  LocalFile,
  LocalState,
  ModuleState,
  DeviceSnapshot,
  RelayConfigureResult,
} from "./types";

let captureDraftsInitialized = false;

export function applyCaptureSnapshot(json: string) {
  if (!json) return;
  try {
    const next = JSON.parse(json) as CaptureState;
    applyCaptureState(next);
    if (next.localFiles) {
      updateCaptureFiles(next.localFiles);
    }
    if (next.storageRoot) {
      setStorageRoot(next.storageRoot);
    }
    if (!captureDraftsInitialized) {
      form.highHz.set(String(next.config.highHz));
      form.lowHz.set(String(next.config.lowHz));
      captureDraftsInitialized = true;
    }
  } catch (reason) {
    setCaptureError(`采集状态解析失败：${errorText(reason)}`);
  }
}

let localRequestId = 0;

export function refreshLocalFiles() {
  const requestId = ++localRequestId;
  return host.call<LocalState>("local.getState").then((result) => {
    if (requestId !== localRequestId) return;
    setStorageRoot(result.root ?? "");
    setLocalFiles(result.files ?? []);
  }).catch(() => {});
}

export function applyAudioSnapshot(json: string) {
  if (!json) return;
  try {
    const before = audioState();
    const next = JSON.parse(json) as AudioState;
    applyAudioState(next);
    if (
      before.saveActive &&
      (!next.saveActive || next.saveFileName !== before.saveFileName)
    ) {
      if (!next.saveError && before.saveFileName && before.savePcmBytes > 0) {
        toast.success(`音频已保存：${before.saveFileName}`);
      }
      void refreshLocalFiles();
    }
  } catch (reason) {
    setAudioError(`音频状态解析失败：${errorText(reason)}`);
  }
}

export function applyModuleSnapshot(json: string) {
  if (!json) return;
  try {
    applyModuleState(JSON.parse(json) as ModuleState);
  } catch (reason) {
    setModuleError(`模块状态解析失败：${errorText(reason)}`);
  }
}

const perform = async (work: () => Promise<void>) => {
  if (bleBusy()) return;
  setBleBusy(true);
  setBleError("");
  try {
    await work();
  } catch (reason) {
    setBleError(errorText(reason));
  } finally {
    setBleBusy(false);
  }
};

export const startScan = () =>
  perform(async () => {
    applyBleState(await host.call<BleState>("ble.startScan"));
  });

export const stopScan = () =>
  perform(async () => {
    applyBleState(await host.call<BleState>("ble.stopScan"));
  });

export const connectDevice = (device: Device) =>
  perform(async () => {
    applyBleState(
      await host.call<BleState>("ble.connect", {
        address: device.address,
      }),
    );
  });

export const disconnect = () =>
  perform(async () => {
    applyBleState(await host.call<BleState>("ble.disconnect"));
  });

export const saveAuthKey = () =>
  perform(async () => {
    const value = form.authKey().trim();
    if (!value) {
      throw new Error("请输入 32 位十六进制 AuthKey");
    }
    await host.call("ble.setAuthKey", { authKey: value });
    form.authKey.set("");
    applyBleState(await host.call<BleState>("ble.getState"));
  });

export const sendConnectListen = () =>
  perform(async () => {
    applyBleState(
      await host.call<BleState>("ble.sendConnectListen", {
        moduleId: "kairo_probe",
        enable: true,
      }),
    );
  });

export const previewFrame = () =>
  perform(async () => {
    setFramePreview(
      await host.call<FramePreview>("core.previewConnectListen", {
        moduleId: "kairo_probe",
        enable: true,
      }),
    );
  });

/** Serialize capture operations without toggling a global busy state that all
 * controls react to. Rapid taps are queued instead of dropped, and no unrelated
 * control changes opacity while a request is in flight. */
let captureQueue: Promise<void> = Promise.resolve();

const enqueueCapture = (work: () => Promise<void>) => {
  const run = async () => {
    setCaptureError("");
    try {
      await work();
    } catch (reason) {
      setCaptureError(errorText(reason));
    }
  };
  captureQueue = captureQueue.then(run, run);
  return captureQueue;
};

const performCapture = (work: () => Promise<string>) =>
  enqueueCapture(async () => {
    applyCaptureSnapshot(await work());
  });

export const captureAction = (
  action: string,
  args: Record<string, unknown> = {},
) =>
  performCapture(() =>
    host.call<string>("capture.action", { action, ...args }),
  );

export const audioAction = (action: "audio_start" | "audio_stop" | "audio_status") =>
  performCapture(() => host.call<string>("capture.action", { action }));

export const setAudioPlayback = (enabled: boolean) =>
  enqueueCapture(async () => {
    try {
      const snapshot = await host.call<string>("audio.setPlayback", { enabled });
      applyAudioSnapshot(snapshot);
    } catch (reason) {
      setAudioError(errorText(reason));
      throw reason;
    }
  });

export const setAudioSaveLocal = (enabled: boolean) =>
  enqueueCapture(async () => {
    try {
      const snapshot = await host.call<string>("audio.setSaveLocal", { enabled });
      applyAudioSnapshot(snapshot);
      toast.success(enabled ? "已开启实时音频本地保存" : "已关闭实时音频本地保存");
      addLog(
        "音频",
        enabled ? "开启实时音频本地保存" : "关闭实时音频本地保存",
        "info",
      );
    } catch (reason) {
      setAudioError(errorText(reason));
      throw reason;
    }
  });

export const configureCapture = (patch: Partial<CaptureConfig>) =>
  performCapture(() => host.call<string>("capture.configure", patch));

const applyPresetSelection = async (presetId: string) => {
  const preset = capturePresetById(presetId);
  if (!preset?.mode) {
    setCapturePresetId(presetId);
    return;
  }
  applyCaptureSnapshot(
    await host.call<string>("capture.action", {
      action: "selection",
      mode: preset.mode,
    }),
  );
  // Backend snapshots only name the daily preset; default/all are UI-level
  // modes, so restore the chosen id after applying the snapshot.
  setCapturePresetId(presetId);
};

export const selectCapturePreset = (presetId: string) =>
  enqueueCapture(async () => {
    const previous = capturePreset();
    const preset = capturePresetById(presetId);
    if (!preset?.mode) return;
    setCapturePresetId(presetId);
    try {
      await applyPresetSelection(presetId);
      toast.success(`已切换到「${preset.title}」预设`);
      addLog("采集", `已切换到「${preset.title}」预设`, "info");
    } catch (reason) {
      setCapturePresetId(previous);
      throw reason;
    }
  });

export const clearCaptureSelection = () =>
  enqueueCapture(async () => {
    const previous = capturePreset();
    setCapturePresetId("custom");
    try {
      applyCaptureSnapshot(
        await host.call<string>("capture.action", {
          action: "selection",
          mode: "clear",
        }),
      );
      setCapturePresetId("custom");
      toast.info("已清空节点选择");
    } catch (reason) {
      setCapturePresetId(previous);
      throw reason;
    }
  });

// Reserve the button before queueing so repeated taps cannot enqueue duplicate commands.
function runCaptureCommand(work: () => Promise<void>) {
  if (captureStartPending()) return;
  setCaptureStartPending(true);
  return enqueueCapture(work).finally(() => setCaptureStartPending(false));
}

export const startCaptureWithPreset = (presetId: string) =>
  runCaptureCommand(async () => {
    const preset = capturePresetById(presetId);
    if (preset?.mode) await applyPresetSelection(presetId);
    applyCaptureSnapshot(
      await host.call<string>("capture.action", { action: "start" }),
    );
    if (preset) setCapturePresetId(presetId);
    if (!captureView().running) return;
    const label = capturePresetTitle(presetId);
    toast.success(`已开始「${label}」采集`);
    addLog("采集", `已开始「${label}」采集`, "success");
  });

export const stopCapture = () =>
  runCaptureCommand(async () => {
    applyCaptureSnapshot(
      await host.call<string>("capture.action", { action: "stop" }),
    );
    if (captureView().stopping || captureView().running) return;
    toast.success("采集已停止");
    addLog("采集", "采集已停止", "success");
  });

export const applyRates = () => {
  const high = Number(form.highHz().trim());
  const low = Number(form.lowHz().trim());
  if (!Number.isInteger(high) || high < 1 || high > 1000) {
    setCaptureError("高频采样率必须是 1–1000 的整数");
    return;
  }
  if (!Number.isInteger(low) || low < 1 || low > 1000) {
    setCaptureError("低频采样率必须是 1–1000 的整数");
    return;
  }
  configureCapture({ highHz: high, lowHz: low });
};

export const toggleTopic = (topic: CaptureTopic) => {
  const live = captureView().topics.find((item) => item.name === topic.name);
  if ((live ? live.blocked : topic.blocked) || isTopicBlocked(topic.name)) {
    return;
  }
  const selected = !(live ? live.selected : topic.selected);
  setCapturePresetId("custom");
  setTopicSelectedLocal(topic.name, selected);
  return captureAction("select_topic", {
    name: topic.name,
    selected,
  });
};

export const exportRecord = (captureId: number, format: "bin" | "mpc") =>
  enqueueCapture(async () => {
    const result = await host.call<CaptureExportStart>("capture.export", {
      captureId,
      format,
    });
    setExportNotice(`已打开系统保存界面：${result.fileName}`);
  });

export const exportLocalFile = (file: LocalFile) =>
  enqueueCapture(async () => {
    const result = await host.call<CaptureExportStart>("capture.exportFile", {
      path: file.path,
      name: file.name,
    });
    setExportNotice(`已打开系统保存界面：${result.fileName}`);
  });

export const deleteLocalFile = (file: LocalFile) =>
  enqueueCapture(async () => {
    const result = await host.call<LocalState>("local.deleteFile", {
      relativePath: file.relativePath,
    });
    ++localRequestId;
    setStorageRoot(result.root ?? "");
    setLocalFiles(result.files ?? []);
    setExportNotice("已删除本地文件");
  });

let analysisRequestId = 0;

/** The analysis request can outlive a quick close/reopen; only the latest
 * request is allowed to publish a result. */
export const openCap1Analysis = async (file: LocalFile) => {
  const requestId = ++analysisRequestId;
  beginCap1Analysis(file);
  try {
    const raw = await host.call<Cap1Analysis | string>("cap1.analyze", {
      relativePath: file.relativePath,
    });
    if (requestId !== analysisRequestId) return;
    const result = typeof raw === "string" ? (JSON.parse(raw) as Cap1Analysis) : raw;
    setCap1AnalysisResult(result);
  } catch (reason) {
    if (requestId !== analysisRequestId) return;
    setCap1AnalysisError(errorText(reason));
  } finally {
    if (requestId === analysisRequestId) setCap1AnalysisBusy(false);
  }
};

export const retryCap1Analysis = () => {
  const file = cap1AnalysisTarget();
  if (file) return openCap1Analysis(file);
};

export const closeCap1AnalysisPage = () => {
  analysisRequestId++;
  closeCap1Analysis();
};

const performModule = async (work: () => Promise<string>) => {
  if (moduleBusyState()) return;
  setModuleBusy(true);
  setModuleError("");
  try {
    applyModuleSnapshot(await work());
  } catch (reason) {
    setModuleError(errorText(reason));
  } finally {
    setModuleBusy(false);
  }
};

export const refreshModules = () =>
  performModule(() => host.call<string>("module.refresh"));

export const moduleAction = (action: string, moduleId: string) =>
  performModule(() =>
    host.call<string>("module.action", { action, moduleId }),
  );

export const setModuleBoot = async (pinned: boolean) => {
  setModuleBootConfirm(false);
  await performModule(() =>
    host.call<string>("module.setBoot", { pinned }),
  );
};

const startFileUpload = async (path: string) => {
  if (moduleBusyState()) return;
  setModuleBusy(true);
  setModuleError("");
  setModuleNotice("");
  try {
    const result = await host.call<{ started: boolean }>("module.uploadFile", {
      path,
    });
    setModuleNotice(
      result.started ? "请在系统文件选择器中选择要上传的文件" : "",
    );
  } catch (reason) {
    setModuleError(errorText(reason));
  } finally {
    setModuleBusy(false);
  }
};

export const uploadFile = () =>
  startFileUpload(form.fileUploadPath().trim());

export const uploadKairoIcon = () =>
  startFileUpload("/data/canopus/kairo_icon.bin");

export const installModule = async () => {
  if (moduleBusyState()) return;
  setModuleBusy(true);
  setModuleError("");
  setModuleNotice("");
  try {
    const result = await host.call<{ started: boolean }>("module.install");
    setModuleNotice(
      result.started ? "请在系统文件选择器中选择 .canopus 包" : "",
    );
  } catch (reason) {
    setModuleError(errorText(reason));
  } finally {
    setModuleBusy(false);
  }
};

const performAccount = async (work: () => Promise<void>) => {
  if (accountBusyState()) return;
  setAccountBusy(true);
  setAccountError("");
  try {
    await work();
  } catch (reason) {
    setAccountError(errorText(reason));
  } finally {
    setAccountBusy(false);
  }
};

const reloadAccount = async () => {
  applyAccountStatus(await host.call<AccountStatus>("account.status"));
};

const syncDevicesNow = async () => {
  const result = await host.call<AccountOperationResult>("account.syncDevices");
  if (!result.ok) throw new Error(result.error || "同步设备失败");
  setAccountDevices(result.devices ?? []);
  await reloadAccount();
};

export const loginWithXiaomi = () =>
  performAccount(async () => {
    const username = form.accountUsername().trim();
    const password = form.accountPassword();
    if (!username || !password) throw new Error("请输入小米账号和密码");
    const result = await host.call<AccountOperationResult>("account.login", {
      username,
      password,
    });
    if (!result.ok) throw new Error(result.error || "登录失败");
    await reloadAccount();
    if (result.status === "needs_2fa") {
      form.accountWebUa.set("");
      return;
    }
    form.accountPassword.set("");
    await syncDevicesNow();
  });

export const finishWebTwoFa = (useCookies: boolean) =>
  performAccount(async () => {
    let result: AccountOperationResult = {
      ok: false,
      error: "验证页面未返回登录会话",
    };
    if (useCookies) {
      result = await host.call<AccountOperationResult>("account.completeWeb2fa");
    }
    if (!result.ok) {
      const username = form.accountUsername().trim();
      const password = form.accountPassword();
      if (username && password) {
        result = await host.call<AccountOperationResult>("account.login", {
          username,
          password,
          userAgent: form.accountWebUa(),
        });
      }
    }
    if (!result.ok) throw new Error(result.error || "二次验证后登录失败");
    if (result.status === "needs_2fa") {
      throw new Error("二次验证仍未完成，请重新打开应用内验证页面");
    }
    form.accountPassword.set("");
    form.accountWebUa.set("");
    await reloadAccount();
    await syncDevicesNow();
  });

export const refreshAccount = () =>
  performAccount(async () => {
    const result = await host.call<AccountOperationResult>("account.refresh");
    if (!result.ok) throw new Error(result.error || "刷新令牌失败");
    await reloadAccount();
  });

export const syncAccountDevices = () => performAccount(syncDevicesNow);

export const logoutAccount = () =>
  performAccount(async () => {
    const status = await host.call<AccountStatus>("account.logout");
    applyAccountStatus(status);
    setAccountDevices([]);
    form.accountPassword.set("");
    form.accountWebUa.set("");
  });

export const openTwoFa = () =>
  performAccount(async () => {
    const url = accountStatus().url.trim();
    if (!url) throw new Error("没有可打开的验证链接");
    await host.call("account.openAuthWeb", { url });
  });

export const copyTwoFa = () =>
  performAccount(async () => {
    const url = accountStatus().url.trim();
    if (!url) throw new Error("没有可复制的验证链接");
    await host.call("account.copyText", { text: url });
  });

export function handleAuthCompleted(result: AccountAuthWebResult) {
  if (!result.ok) return;
  form.accountWebUa.set(result.userAgent ?? "");
  void finishWebTwoFa(result.hasCookies ?? false);
}

export const useAccountAuthKey = (device: AccountDevice) =>
  perform(async () => {
    const authKey = (device.detail?.encrypt_key ?? "").trim();
    if (!authKey) throw new Error("该设备没有可用的 AuthKey");
    await host.call("ble.setAuthKey", { authKey });
    applyBleState(await host.call<BleState>("ble.getState"));
  });

const configureRelay = async (enabled: boolean) => {
  if (relayBusyState()) return;
  setRelayBusy(true);
  setRelayError("");
  setRelayNotice("");
  const wasEnabled = relayState().enabled;
  const endpoint = form.relayEndpoint().trim() || relayState().endpoint;
  const token = form.relayToken().trim();
  try {
    if (enabled && !endpoint) {
      throw new Error("请输入中继服务地址");
    }
    if (enabled && !relayState().hasToken && !token) {
      throw new Error("请输入设备令牌");
    }
    const result = await host.call<RelayConfigureResult>("relay.configure", {
      endpoint,
      token,
      enabled,
    });
    if (!result.ok) {
      throw new Error(result.error || "中继配置失败");
    }
    if (result.status) applyRelayStatus(result.status);
    form.relayEndpoint.set(
      (result.status?.endpoint || endpoint).trim(),
    );
    form.relayToken.set("");
    if (result.queueReset) {
      setRelayNotice("已切换中继服务，旧队列已清空");
    } else if (enabled) {
      setRelayNotice(wasEnabled ? "中继配置已保存" : "云端同步已启用");
    } else {
      setRelayNotice("云端同步已停用");
    }
  } catch (reason) {
    setRelayError(errorText(reason));
  } finally {
    setRelayBusy(false);
  }
};

export const enableRelay = () => configureRelay(true);
export const disableRelay = () => configureRelay(false);



export function applyDeviceSnapshot(json: string) {
  if (!json) return;
  try {
    applyDeviceState(JSON.parse(json) as DeviceSnapshot);
  } catch (reason) {
    setDeviceError(`设备状态解析失败：${errorText(reason)}`);
  }
}

export async function refreshDeviceState() {
  setDeviceError("");
  try {
    applyDeviceSnapshot(await host.call<string>("device.getState"));
  } catch (reason) {
    setDeviceError(`刷新设备状态失败：${errorText(reason)}`);
  }
}

async function sendDeviceAction(
  action: Record<string, unknown>,
  label: string,
) {
  if (deviceSendingState()) return;
  setDeviceSending(true);
  setDeviceError("");
  setDeviceNotice("");
  try {
    const snapshot = await host.call<string>("device.action", action);
    applyDeviceSnapshot(snapshot);
    setDeviceNotice(`${label}已提交到手环`);
  } catch (reason) {
    setDeviceError(`${label}失败：${errorText(reason)}`);
  } finally {
    setDeviceSending(false);
  }
}

export function vibratePreset(preset: string) {
  void sendDeviceAction({ type: "vibrate", preset }, `振动 ${preset}`);
}

export function vibrateDuration() {
  const raw = form.vibrateDuration().trim();
  const duration = Number(raw);
  if (!Number.isInteger(duration) || duration < 1 || duration > 5000) {
    setDeviceError("振动时长必须是 1 到 5000 之间的整数毫秒");
    return;
  }
  void sendDeviceAction(
    { type: "vibrate", duration_ms: duration },
    `振动 ${duration} ms`,
  );
}

export function vibratePattern() {
  const parts = form.vibratePattern()
    .trim()
    .split(/[,\s，、]+/)
    .filter((part) => part.length > 0);
  if (parts.length < 1 || parts.length > 16) {
    setDeviceError("振动图案需要 1 到 16 段毫秒数");
    return;
  }
  const steps: number[] = [];
  for (const part of parts) {
    const value = Number(part);
    if (!Number.isInteger(value) || value < 1 || value > 5000) {
      setDeviceError("每一段振动或间隔都必须是 1 到 5000 之间的整数毫秒");
      return;
    }
    steps.push(value);
  }
  void sendDeviceAction({ type: "vibrate", pattern: steps }, "播放振动图案");
}

export function cancelVibrate() {
  void sendDeviceAction({ type: "vibrate", cancel: true }, "停止振动");
}

export function sendNotification() {
  const title = form.notifyTitle().trim();
  const body = form.notifyBody().trim();
  if (!title && !body) {
    setDeviceError("通知标题和正文至少填写一项");
    return;
  }
  const events = form.notifyEvents();
  const caps = deviceCapabilities();
  if (events && caps.known && !caps.notificationEvents) {
    setDeviceError("当前手环未声明通知事件能力，请先更新固件或关闭事件监听");
    return;
  }
  const action: Record<string, unknown> = {
    type: "notify",
    title,
    body,
    source: form.notifySource().trim() || "kairo",
    vibrate: form.notifyVibrate(),
    reminder: form.notifyReminder(),
    events,
  };
  const icon = form.notifyIcon().trim();
  if (icon) action.icon = icon;
  const uiId = form.notifyUiId().trim();
  if (uiId) {
    const parsed = Number(uiId);
    if (!Number.isInteger(parsed) || parsed < 1 || parsed > 255) {
      setDeviceError("自定义页面模板 ID 必须是 1 到 255 的整数");
      return;
    }
    if (!events) {
      setDeviceError("绑定自定义页面需要开启“监听通知事件”");
      return;
    }
    if (caps.known && !caps.ui) {
      setDeviceError("当前手环未声明自定义页面能力");
      return;
    }
    action.ui = parsed;
  }
  if (events) {
    const label = form.notifyActionLabel().trim();
    const actionId = form.notifyActionId().trim();
    if (!label) {
      setDeviceError("开启通知事件时必须填写动作按钮文字");
      return;
    }
    if (!/^\d+$/.test(actionId) || Number(actionId) > 4294967295) {
      setDeviceError("动作 ID 必须是 0 到 4294967295 的十进制整数");
      return;
    }
    action.action_label = label;
    action.action_id = actionId;
  }
  void sendDeviceAction(action, "发送通知");
}

function parseUiTemplateId(): number | null {
  const raw = form.uiTemplateId().trim();
  const id = Number(raw);
  if (!/^\d+$/.test(raw) || !Number.isInteger(id) || id < 1 || id > 255) {
    setDeviceError("自定义页面模板 ID 必须是 1 到 255 的整数");
    return null;
  }
  return id;
}

type UiFillPrimitive = string | boolean | number;

function parseUiFillValues(): Record<string, UiFillPrimitive> | null {
  const raw = form.uiFillJson().trim();
  if (!raw) {
    setDeviceError("请填写要下发的填充值 JSON，例如 {\"status\":\"直播中\"}");
    return null;
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    setDeviceError("填充值必须是合法的 JSON 对象，例如 {\"status\":\"直播中\",\"progress\":72}");
    return null;
  }
  if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) {
    setDeviceError("填充值必须是 JSON 对象（键值对），不能是数组或普通值");
    return null;
  }
  const values = Object.create(null) as Record<string, UiFillPrimitive>;
  let hasTypedValue = false;
  for (const key of Object.keys(parsed as Record<string, unknown>)) {
    if (!/^[A-Za-z0-9_.-]{1,24}$/.test(key)) {
      setDeviceError(`占位符名称 ${key} 不合法：只能包含字母、数字、_、-、.，长度 1–24`);
      return null;
    }
    const value = (parsed as Record<string, unknown>)[key];
    if (typeof value === "string") {
      if (value.includes("\0")) {
        setDeviceError(`占位符 ${key} 的值不能包含 NUL 字符`);
        return null;
      }
      if (new TextEncoder().encode(value).length > 255) {
        setDeviceError(`占位符 ${key} 的值最长 255 字节`);
        return null;
      }
      values[key] = value;
    } else if (typeof value === "boolean") {
      values[key] = value;
      hasTypedValue = true;
    } else if (typeof value === "number") {
      if (!Number.isInteger(value) || value < 0 || value > 1_000_000) {
        setDeviceError(`占位符 ${key} 的数值必须是 0 到 1000000 的整数`);
        return null;
      }
      values[key] = value;
      hasTypedValue = true;
    } else {
      setDeviceError(`占位符 ${key} 的值只能是字符串、布尔值或 0–1000000 的整数`);
      return null;
    }
  }
  const caps = deviceCapabilities();
  if (hasTypedValue && caps.known && !caps.uiState) {
    setDeviceError("当前手环固件不支持类型化填充值（ui_state），请更新手环固件或只使用字符串值");
    return null;
  }
  const limit = Math.min(512, caps.uiFillMaxBytes || 512);
  const encoded = new TextEncoder().encode(JSON.stringify(values)).length;
  if (encoded > limit) {
    setDeviceError(`填充值 JSON 共 ${encoded} 字节，超过上限 ${limit} 字节`);
    return null;
  }
  return values;
}

function uiNodesUseStateBindings(nodes: Record<string, unknown>[]): boolean {
  const isPlaceholder = (v: unknown) =>
    typeof v === "string" && /^\{\{[A-Za-z0-9_.-]{1,24}\}\}$/.test(v);
  for (const node of nodes) {
    if (typeof node !== "object" || node === null) continue;
    if (isPlaceholder(node.checked) || isPlaceholder(node.active)) return true;
    if (node.type === "progress" && isPlaceholder(node.value)) return true;
    if (node.type === "tiles" && Array.isArray(node.items)) {
      for (const item of node.items) {
        if (typeof item === "object" && item !== null && isPlaceholder((item as Record<string, unknown>).active)) {
          return true;
        }
      }
    }
  }
  return false;
}

function uiNodesUseColorFields(nodes: Record<string, unknown>[]): boolean {
  const hasColor = (object: Record<string, unknown>) =>
    "foreground" in object || "background" in object || "border" in object;
  for (const node of nodes) {
    if (typeof node !== "object" || node === null) continue;
    if (hasColor(node as Record<string, unknown>)) return true;
    if ((node.type === "tiles" || node.type === "list") && Array.isArray(node.items)) {
      for (const item of node.items) {
        if (
          typeof item === "object" &&
          item !== null &&
          hasColor(item as Record<string, unknown>)
        ) {
          return true;
        }
      }
    }
  }
  return false;
}

function uiNodesActionError(nodes: Record<string, unknown>[]): string | null {
  const requireAction = (item: Record<string, unknown>, where: string): string | null => {
    if (typeof item.action !== "string" || item.action.trim() === "") {
      return `${where}必须填写非空 action`;
    }
    return null;
  };
  for (let index = 0; index < nodes.length; index++) {
    const node = nodes[index];
    if (typeof node !== "object" || node === null || Array.isArray(node)) continue;
    const type = typeof node.type === "string" ? node.type : "未知";
    const where = `高级组件第 ${index + 1} 项（${type}）`;
    if (type === "action" || type === "switch" || type === "tile") {
      const error = requireAction(node, where);
      if (error) return error;
    }
    if ((type === "tiles" || type === "list") && Array.isArray(node.items)) {
      for (let itemIndex = 0; itemIndex < node.items.length; itemIndex++) {
        const rawItem: unknown = node.items[itemIndex];
        if (typeof rawItem !== "object" || rawItem === null || Array.isArray(rawItem)) continue;
        const item = rawItem as Record<string, unknown>;
        if (type === "list" && !("action" in item)) continue;
        const error = requireAction(item, `${where}第 ${itemIndex + 1} 个列表项`);
        if (error) return error;
      }
    }
  }
  return null;
}

export function fillUiTemplate() {
  const id = parseUiTemplateId();
  if (id === null) return;
  const caps = deviceCapabilities();
  if (caps.known && !caps.uiFill) {
    setDeviceError("当前手环未声明页面填充能力，请先更新手环固件");
    return;
  }
  const values = parseUiFillValues();
  if (!values) return;
  void sendDeviceAction({ type: "ui_fill", id, values }, `填充并刷新自定义页面 #${id}`);
}

export function uploadUiTemplate() {
  const id = parseUiTemplateId();
  if (id === null) return;
  const title = form.uiTitle().trim();
  if (!title) {
    setDeviceError("自定义页面标题不能为空");
    return;
  }
  const statusLabel = form.uiStatusLabel().trim();
  const statusValue = form.uiStatusValue().trim();
  const actionLabel = form.uiActionLabel().trim();
  const actionCode = form.uiAction().trim();
  const allowedActions = ["close", "back", "vibrate", "page:1", "page:2", "page:3", "page:4"];
  let normalizedAction = actionCode;
  const rawNodes = form.uiNodesJson().trim();
  let nodes: Record<string, unknown>[];
  if (rawNodes) {
    try {
      const parsed: unknown = JSON.parse(rawNodes);
      if (!Array.isArray(parsed) || parsed.length === 0) {
        setDeviceError("高级组件 JSON 必须是非空数组");
        return;
      }
      nodes = parsed as Record<string, unknown>[];
      const actionError = uiNodesActionError(nodes);
      if (actionError) {
        setDeviceError(actionError);
        return;
      }
    } catch (parseError) {
      setDeviceError(
        `高级组件 JSON 解析失败：${parseError instanceof Error ? parseError.message : String(parseError)}`,
      );
      return;
    }
  } else {
    if ((statusLabel && !statusValue) || (!statusLabel && statusValue)) {
      setDeviceError("状态行的标签和值需要同时填写或同时留空");
      return;
    }
    if (!actionLabel) {
      setDeviceError("自定义页面按钮文字不能为空");
      return;
    }
    if (!actionCode) {
      setDeviceError("按钮动作不能为空，请填写 close、back、vibrate、page:1–4 或 emit:<ID>");
      return;
    }
    if (!allowedActions.includes(actionCode)) {
      const emitMatch = /^emit:(\d+)$/.exec(actionCode);
      const emitId = emitMatch ? Number(emitMatch[1]) : 0;
      if (!emitMatch || !Number.isInteger(emitId) || emitId < 1 || emitId > 4294967295) {
        setDeviceError("按钮动作只能是 close、back、vibrate、page:1–4 或 emit:<1–4294967295>");
        return;
      }
      normalizedAction = `emit:${emitId}`;
    }
    nodes = [];
    const text = form.uiText().trim();
    if (text) nodes.push({ type: "text", style: "body", text });
    if (statusLabel && statusValue) {
      nodes.push({ type: "status", label: statusLabel, value: statusValue });
    }
    nodes.push({
      type: "action",
      label: actionLabel,
      action: normalizedAction,
      detail:
        normalizedAction === "vibrate"
          ? "触发手环振动"
          : normalizedAction.startsWith("emit:")
            ? `回传事件 ${normalizedAction.slice(5)}`
            : normalizedAction === "page:1"
              ? "重新打开第 1 页"
              : normalizedAction.startsWith("page:")
                ? `打开第 ${normalizedAction.slice(5)} 页`
                : "点击执行",
    });
  }
  const caps = deviceCapabilities();
  if (uiNodesUseStateBindings(nodes) && caps.known && !caps.uiState) {
    setDeviceError("当前手环固件不支持状态绑定（ui_state），请更新手环固件或改用固定值");
    return;
  }
  if (uiNodesUseColorFields(nodes) && caps.known && !caps.uiColor) {
    setDeviceError("当前手环固件不支持自定义颜色（ui_color），请更新手环固件或移除颜色字段");
    return;
  }
  const persist = form.uiPersist();
  const document = {
    version: 1,
    id,
    persist,
    title,
    pages: [{ title, nodes }],
  };
  void sendDeviceAction(
    { type: "ui_store", id, persist, document },
    persist ? `上传并保存自定义页面 #${id}` : `上传临时自定义页面 #${id}`,
  );
}

export function openUiTemplate() {
  const id = parseUiTemplateId();
  if (id === null) return;
  void sendDeviceAction({ type: "ui_open", id }, `打开自定义页面 #${id}`);
}

export function deleteUiTemplate() {
  const id = parseUiTemplateId();
  if (id === null) return;
  void sendDeviceAction({ type: "ui_delete", id }, `删除自定义页面 #${id}`);
}

export async function installWatchface() {
  const watchfaceId = form.watchfaceId().trim();
  if (watchfaceId && !/^[A-Za-z0-9]{1,24}$/.test(watchfaceId)) {
    setDeviceError("表盘 ID 只能包含 1–24 位字母或数字，留空则自动读取");
    return;
  }
  const rawVersion = form.watchfaceVersion().trim();
  let versionCode = 0;
  if (rawVersion) {
    const parsed = Number(rawVersion);
    if (!Number.isInteger(parsed) || parsed < 0 || parsed > 4294967295) {
      setDeviceError("表盘版本号必须是 0 到 4294967295 之间的整数，留空则读取文件头");
      return;
    }
    versionCode = parsed;
  }
  if (deviceSendingState()) return;
  setDeviceSending(true);
  setDeviceError("");
  setDeviceNotice("");
  try {
    const result = await host.call<{ started: boolean }>("watchface.install", {
      watchfaceId,
      versionCode,
      forceOverwrite: form.watchfaceForceOverwrite(),
    });
    if (result.started) {
      setDeviceNotice("请选择要安装的 .bin 表盘文件");
    }
  } catch (reason) {
    setDeviceError(`安装表盘失败：${errorText(reason)}`);
  } finally {
    setDeviceSending(false);
  }
}

export function setBrightness() {
  const value = Number(form.brightness().trim());
  if (!Number.isInteger(value) || value < 0 || value > 100) {
    setDeviceError("亮度必须是 0 到 100 之间的整数");
    return;
  }
  void sendDeviceAction({ type: "brightness", percent: value }, `设置亮度 ${value}%`);
}

export function wakeDisplay() {
  void sendDeviceAction({ type: "display_wake" }, "点亮屏幕");
}

export function setWakelock(acquire: boolean) {
  void sendDeviceAction(
    { type: "wakelock", acquire },
    acquire ? "获取屏幕常亮" : "释放屏幕常亮",
  );
}

export function queryDisplayInfo() {
  void sendDeviceAction({ type: "display_info" }, "查询显示信息");
}

export function querySystemInfo() {
  void sendDeviceAction({ type: "system_info" }, "查询系统信息");
}

export function queryDeviceCaps() {
  void sendDeviceAction({ type: "device_caps" }, "查询设备能力");
}
