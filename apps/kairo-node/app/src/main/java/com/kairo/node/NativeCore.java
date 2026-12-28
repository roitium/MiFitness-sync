package com.kairo.node;

final class NativeCore {
    static {
        System.loadLibrary("kairo_jni");
    }

    private NativeCore() {}

    static native String nativeVersion();

    static native String nativeSyncVersion();

    static native byte[] nativePreviewConnectListen(String moduleId, boolean enable);

    static native String nativeDecodeConnectMessage(byte[] payload);

    static native String nativeValidateMpp1(byte[] frame);

    static native long nativeCreateClient(
            String authKeyHex,
            byte[] phoneNonce,
            int maxWriteLen,
            boolean forceAndroid);

    static native long nativeCreateClientWithStorage(
            String authKeyHex,
            byte[] phoneNonce,
            int maxWriteLen,
            boolean forceAndroid,
            String storageDir);

    static native void nativeDestroyClient(long handle);

    static native String nativeClientFeed(long handle, byte[] bytes);

    static native String nativeClientTick(long handle);

    static native long nativeClientNextTickInMs(long handle);

    static native byte[] nativeClientPopWrite(long handle);

    static native int nativeClientSendCanopus(long handle, byte[] payload);

    static native int nativeClientSendTimeSync(
            long handle,
            int year,
            int month,
            int day,
            int hour,
            int minute,
            int second,
            int millisecond,
            int timezoneOffsetBlocks,
            int timezoneDstBlocks,
            String timezoneId,
            boolean is12Hour);

    static native int nativeClientSendConnectListen(
            long handle,
            String moduleId,
            boolean enable);

    static native boolean nativeClientIsAuthenticated(long handle);

    static native String nativeCaptureSnapshot(long handle);

    static native String nativeCaptureConfigure(long handle, String configJson);

    static native String nativeCaptureAction(
            long handle,
            String action,
            String argsJson);

    static native String nativeDeviceSnapshot(long handle);

    static native String nativeDeviceAction(long handle, String actionJson);

    static native byte[] nativeCaptureExport(
            long handle,
            int captureId,
            String format);

    static native String nativeModuleSnapshot(long handle);

    static native String nativeModuleRefresh(long handle);

    static native String nativeModuleAction(
            long handle,
            String action,
            String moduleId);

    static native String nativeModuleSetBoot(long handle, boolean pinned);

    static native String nativeModuleInstall(long handle, byte[] packageBytes);

    static native String nativeFileUpload(
            long handle,
            String path,
            byte[] data);

    static native String nativeWatchfaceInstall(
            long handle,
            String fileName,
            String idOverride,
            long versionCode,
            boolean forceOverwrite,
            byte[] data);

    static native String nativeAccountLogin(String username, String password);

    static native String nativeAccountLoginWithUa(
            String username,
            String password,
            String userAgent);

    static native String nativeAccountUserAgent();

    static native String nativeAccountComplete2fa(String pendingJson, String stsUrl);

    static native String nativeAccountCompleteWeb2fa(
            String pendingJson,
            String cookieHeader,
            String userAgent);

    static native String nativeAccountRefresh(String tokenJson);

    static native String nativeAccountUserInfo(String tokenJson);

    static native String nativeAccountSyncDevices(String tokenJson);

    static native long nativeRelayCreate(
            String storageDir,
            String endpoint,
            String token,
            boolean enabled);

    static native void nativeRelayDestroy(long handle);

    static native String nativeRelayConfigure(
            long handle,
            String endpoint,
            String token,
            boolean enabled);

    static native String nativeRelayStatus(long handle);

    static native String nativeRelaySetDevice(long handle, String deviceName);

    static native String nativeRelayEnqueueEvent(
            long handle,
            String name,
            String dataJson);

    static native String nativeRelayObservePhone(
            long handle,
            boolean bleConnected,
            boolean authenticated,
            double batteryPct,
            boolean hasBattery,
            boolean charging,
            boolean hasCharging);

    static native String nativeRelayObserveTelemetry(long handle, String observationJson);
    static native String nativeRelayFlushHealth(long captureHandle, long relayHandle);
    static native String nativeRelayNextCommand(long handle);

    static native String nativeRelayAckCommand(
            long handle,
            String commandId,
            boolean ok,
            String error,
            long rttMs);
}
