import { host } from "nsh";
import {
  applyAudioSnapshot,
  refreshLocalFiles,
  applyCaptureSnapshot,
  applyModuleSnapshot,
  handleAuthCompleted,
  applyDeviceSnapshot,
} from "./actions";
import {
  applyAccountStatus,
  applyBleState,
  applyRelayStatus,
  setBleError,
  setCoreVersionLabel,
  setDeviceError,
  setDeviceNotice,
  setExportNotice,
  setModuleError,
  setModuleNotice,
  setSyncCoreVersionLabel,
} from "./store";
import type {
  AccountAuthWebResult,
  AccountStatus,
  BleState,
  CaptureExportResult,
  CaptureStateEnvelope,
  DeviceStateEnvelope,
  ModuleInstallResult,
  ModuleStateEnvelope,
  RelayStatus,
  WatchfaceSelectionResult,
} from "./types";
import { errorText } from "./lib/format";

let syncStarted = false;

/** Registers native host events, loads initial snapshots and starts polling.
 * Native events are not delivered reliably on Android, so the live protocol
 * state is pulled through cheap local host reads. */
export function startHostSync() {
  if (syncStarted) return;
  syncStarted = true;

  host.on<BleState>("ble.state", (next) => applyBleState(next));
  host.on<CaptureStateEnvelope>("capture.state", (payload) =>
    applyCaptureSnapshot(payload.snapshot),
  );
  host.on<string>("audio.state", (payload) => applyAudioSnapshot(payload));
  host.on<CaptureExportResult>("capture.exported", (result) =>
    setExportNotice(result.message),
  );
  host.on<ModuleStateEnvelope>("module.state", (payload) =>
    applyModuleSnapshot(payload.snapshot),
  );
  host.on<DeviceStateEnvelope>("device.state", (payload) =>
    applyDeviceSnapshot(payload.snapshot),
  );
  host.on<ModuleInstallResult>("module.installed", (result) => {
    setModuleNotice(result.message);
    setModuleError(result.ok ? "" : result.message);
  });
  host.on<ModuleInstallResult>("module.uploaded", (result) => {
    if (result.ok) {
      setModuleError("");
    } else {
      setModuleError(result.message);
    }
  });
  host.on<WatchfaceSelectionResult>("watchface.selected", (result) => {
    setDeviceNotice(result.message);
    setDeviceError(result.ok || result.cancelled ? "" : result.message);
  });
  host.on<AccountAuthWebResult>("account.authCompleted", (result) =>
    handleAuthCompleted(result),
  );
  host.on<RelayStatus>("relay.state", (next) => applyRelayStatus(next));

  host.call<{ version: string }>("core.version")
    .then((result) => setCoreVersionLabel(result.version))
    .catch((reason) => setCoreVersionLabel(`读取失败：${errorText(reason)}`));
  host.call<{ version: string }>("relay.version")
    .then((result) => setSyncCoreVersionLabel(result.version))
    .catch((reason) => setSyncCoreVersionLabel(`读取失败：${errorText(reason)}`));

  host.call<BleState>("ble.getState")
    .then((result) => applyBleState(result))
    .catch((reason) => setBleError(errorText(reason)));

  host.call<AccountStatus>("account.status")
    .then((result) => applyAccountStatus(result))
    .catch(() => {});

  host.call<string>("capture.getState")
    .then((result) => applyCaptureSnapshot(result))
    .catch(() => {});

  host.call<string>("audio.getState")
    .then((result) => applyAudioSnapshot(result))
    .catch(() => {});

  host.call<string>("module.getState")
    .then((result) => applyModuleSnapshot(result))
    .catch(() => {});

  host.call<string>("device.getState")
    .then((result) => applyDeviceSnapshot(result))
    .catch(() => {});

  void refreshLocalFiles();

  host.call<RelayStatus>("relay.getState")
    .then((result) => applyRelayStatus(result))
    .catch(() => {});

  let polling = false;
  const pollLiveState = async () => {
    if (polling) return;
    polling = true;
    try {
      try {
        applyBleState(await host.call<BleState>("ble.getState"));
      } catch (_) {}
      try {
        applyCaptureSnapshot(await host.call<string>("capture.getState"));
      } catch (_) {}
      try {
        applyAudioSnapshot(await host.call<string>("audio.getState"));
      } catch (_) {}
      try {
        applyModuleSnapshot(await host.call<string>("module.getState"));
      } catch (_) {}
      try {
        applyDeviceSnapshot(await host.call<string>("device.getState"));
      } catch (_) {}
    } finally {
      polling = false;
    }
  };
  setInterval(pollLiveState, 300);

  let relayPolling = false;
  setInterval(async () => {
    if (relayPolling) return;
    relayPolling = true;
    try {
      applyRelayStatus(await host.call<RelayStatus>("relay.getState"));
    } catch (_) {
    } finally {
      relayPolling = false;
    }
  }, 1000);
}
