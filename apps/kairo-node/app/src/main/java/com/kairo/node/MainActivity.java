package com.kairo.node;

import android.annotation.SuppressLint;
import android.app.Activity;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.content.res.Configuration;
import android.database.Cursor;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.provider.OpenableColumns;
import android.util.Log;
import android.window.OnBackInvokedDispatcher;
import com.longbridge.nsh.NshHostReply;
import com.longbridge.nsh.NshView;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.InputStream;
import java.io.OutputStream;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Collections;
import java.util.HashMap;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import org.json.JSONException;
import org.json.JSONObject;

public final class MainActivity extends Activity {
    private static final String TAG = "Kairo Node";
    private static final int REQUEST_BLE = 41;
    private static final int REQUEST_EXPORT = 42;
    private static final int REQUEST_IMPORT_MODULE = 43;
    private static final int REQUEST_XIAOMI_AUTH = 44;
    private static final int REQUEST_IMPORT_WATCHFACE = 45;
    private static final int REQUEST_IMPORT_FILE = 46;
    private static final int MAX_PACKAGE_BYTES = 16 * 1024 * 1024;
    private static final int MAX_UPLOAD_BYTES = 16 * 1024 * 1024;

    private static final class PendingExport {
        final byte[] data;
        final File source;
        final String fileName;

        PendingExport(byte[] data, String fileName) {
            this.data = data;
            this.source = null;
            this.fileName = fileName;
        }

        PendingExport(File source, String fileName) {
            this.data = null;
            this.source = source;
            this.fileName = fileName;
        }

        long size() {
            return data != null ? data.length : source.length();
        }
    }

    private interface PermissionCallback {
        void onResult(boolean granted);
    }

    private NshView nsh;
    private BleHub bleHub;
    private AccountHub accountHub;
    private RelayManager relayManager;
    private PermissionCallback pendingPermissionCallback;
    private PendingExport pendingExport;
    private String pendingWatchfaceId = "";
    private long pendingWatchfaceVersion;
    private boolean pendingWatchfaceForceOverwrite;
    private String pendingUploadPath = "";
    private final ExecutorService exportExecutor = Executors.newSingleThreadExecutor();
    private final ExecutorService analysisExecutor = Executors.newSingleThreadExecutor();

    private void sendHostEvent(String name, Object payload) {
        if (nsh == null || isFinishing()) return;
        if (!nsh.send(name, payload)) {
            Log.w(TAG, "NSH event not delivered: " + name);
        }
    }

    private final BleHub.Listener bleListener =
            snapshot -> runOnUiThread(() -> sendHostEvent("ble.state", snapshot.toMap()));

    private final BleHub.CaptureListener captureListener =
            snapshotJson -> runOnUiThread(() -> sendHostEvent(
                    "capture.state", Collections.singletonMap("snapshot", snapshotJson)));

    private final RelayManager.Listener relayListener =
            status -> runOnUiThread(() -> sendHostEvent("relay.state", status));

    private final BleHub.DeviceListener deviceListener =
            snapshotJson -> runOnUiThread(() -> sendHostEvent(
                    "device.state", Collections.singletonMap("snapshot", snapshotJson)));

    private final BleHub.ModuleListener moduleListener =
            snapshotJson -> runOnUiThread(() -> sendHostEvent(
                    "module.state", Collections.singletonMap("snapshot", snapshotJson)));

    private final BleHub.AudioListener audioListener =
            snapshotJson -> runOnUiThread(() -> sendHostEvent("audio.state", snapshotJson));

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        int pageColor = getColor(R.color.kairo_page);
        SystemBars.edgeToEdge(this, pageColor);
        bleHub = BleHub.get(this);
        accountHub = AccountHub.get(this);
        relayManager = RelayManager.get(this);
        nsh = new NshView(this);
        nsh.setBackgroundColor(pageColor);
        nsh.setErrorListener(message -> Log.e(TAG, "NSH: " + message));
        nsh.setStorageDirectory(new File(getFilesDir(), "nsh"));
        registerHostHandlers();
        setContentView(nsh);
        if (!nsh.loadAssetBundle("nsh")) {
            Log.e(TAG, "Unable to load the embedded NSH bundle");
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            registerPredictiveBack();
        }
    }

    @Override
    protected void onStart() {
        super.onStart();
        bleHub.addListener(bleListener);
        bleHub.addCaptureListener(captureListener);
        bleHub.addAudioListener(audioListener);
        bleHub.addModuleListener(moduleListener);
        bleHub.addDeviceListener(deviceListener);
        if (relayManager != null) {
            relayManager.addListener(relayListener);
            relayManager.ensureServiceIfEnabled();
        }
        maybeAutoConnect();
    }

    @Override
    public void onWindowFocusChanged(boolean hasFocus) {
        super.onWindowFocusChanged(hasFocus);
        if (hasFocus) {
            SystemBars.applyContrast(getWindow(), getColor(R.color.kairo_page));
        }
    }

    @Override
    public void onConfigurationChanged(Configuration newConfig) {
        super.onConfigurationChanged(newConfig);
        SystemBars.applyContrast(getWindow(), getColor(R.color.kairo_page));
    }

    @Override
    protected void onStop() {
        if (relayManager != null) {
            relayManager.removeListener(relayListener);
        }
        bleHub.removeDeviceListener(deviceListener);
        bleHub.removeModuleListener(moduleListener);
        bleHub.removeAudioListener(audioListener);
        bleHub.removeCaptureListener(captureListener);
        bleHub.removeListener(bleListener);
        bleHub.endForegroundSession(isChangingConfigurations());
        super.onStop();
    }

    private void maybeAutoConnect() {
        if (!bleHub.beginForegroundSession()) {
            return;
        }
        if (!BlePermissions.requiredGranted(this) || !bleHub.canAutoConnect()) {
            return;
        }
        ForegroundService.ensureRunning(this);
        if (!bleHub.startAutoConnect(this)) {
            ForegroundService.releaseIfIdle(this);
        }
    }

    @Override
    protected void onDestroy() {
        exportExecutor.shutdown();
        analysisExecutor.shutdown();
        if (nsh != null) {
            nsh.destroy();
        }
        super.onDestroy();
    }

    @Override
    @SuppressLint("GestureBackNavigation")
    @SuppressWarnings("deprecation")
    public void onBackPressed() {
        if (nsh != null && nsh.handleBack()) {
            return;
        }
        super.onBackPressed();
    }

    @SuppressLint("NewApi")
    private void registerPredictiveBack() {
        getOnBackInvokedDispatcher().registerOnBackInvokedCallback(
                OnBackInvokedDispatcher.PRIORITY_DEFAULT,
                () -> {
                    if (nsh == null || !nsh.handleBack()) {
                        finish();
                    }
                });
    }

    @Override
    public void onRequestPermissionsResult(
            int requestCode,
            String[] permissions,
            int[] grantResults) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults);
        if (requestCode != REQUEST_BLE) {
            return;
        }
        PermissionCallback callback = pendingPermissionCallback;
        pendingPermissionCallback = null;
        if (callback != null) {
            callback.onResult(BlePermissions.requiredGranted(this));
        }
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        if (requestCode == REQUEST_XIAOMI_AUTH) {
            handleXiaomiAuthResult(resultCode, data);
            return;
        }
        if (requestCode == REQUEST_IMPORT_MODULE) {
            handleImportModuleResult(resultCode, data);
            return;
        }
        if (requestCode == REQUEST_IMPORT_WATCHFACE) {
            handleImportWatchfaceResult(resultCode, data);
            return;
        }
        if (requestCode == REQUEST_IMPORT_FILE) {
            handleImportFileResult(resultCode, data);
            return;
        }
        if (requestCode != REQUEST_EXPORT) {
            return;
        }
        PendingExport pending = pendingExport;
        pendingExport = null;
        if (pending == null) {
            return;
        }
        if (resultCode != RESULT_OK || data == null || data.getData() == null) {
            Map<String, Object> result = new HashMap<>();
            result.put("ok", false);
            result.put("fileName", pending.fileName);
            result.put("bytes", pending.size());
            result.put("message", "已取消导出");
            sendExportResult(result);
            return;
        }
        Uri uri = data.getData();
        exportExecutor.execute(() -> {
            Map<String, Object> result = new HashMap<>();
            result.put("fileName", pending.fileName);
            result.put("bytes", pending.size());
            try (OutputStream stream =
                    getContentResolver().openOutputStream(uri, "wt")) {
                if (stream == null) {
                    throw new IllegalStateException("无法打开目标文件");
                }
                writePending(pending, stream);
                stream.flush();
                result.put("ok", true);
                result.put("message", "已通过 SAF 保存");
            } catch (Exception error) {
                result.put("ok", false);
                result.put(
                        "message",
                        error.getMessage() == null ? "写入失败" : error.getMessage());
            }
            if (Boolean.TRUE.equals(result.get("ok")) && relayManager != null) {
                Map<String, Object> event = new LinkedHashMap<>();
                event.put("fileName", pending.fileName);
                event.put("bytes", pending.size());
                relayManager.enqueueEvent("capture_exported", event);
            }
            sendExportResult(result);
        });
    }

    private void handleXiaomiAuthResult(int resultCode, Intent data) {
        Map<String, Object> result = new HashMap<>();
        if (resultCode != RESULT_OK || data == null) {
            result.put("ok", false);
            result.put("cancelled", true);
            nsh.send("account.authCompleted", result);
            return;
        }
        String cookieHeader = data.getStringExtra(XiaomiAuthActivity.EXTRA_COOKIE_HEADER);
        String userAgent = data.getStringExtra(XiaomiAuthActivity.EXTRA_USER_AGENT);
        boolean hasCookies = data.getBooleanExtra(XiaomiAuthActivity.EXTRA_HAS_COOKIES, false);
        accountHub.setWeb2faBridge(cookieHeader, userAgent);
        result.put("ok", true);
        result.put("userAgent", userAgent == null ? "" : userAgent);
        result.put("hasCookies", hasCookies);
        nsh.send("account.authCompleted", result);
    }

    private static void writePending(PendingExport pending, OutputStream stream)
            throws Exception {
        if (pending.data != null) {
            stream.write(pending.data);
            return;
        }
        try (InputStream input = new FileInputStream(pending.source)) {
            byte[] buffer = new byte[16384];
            int read;
            while ((read = input.read(buffer)) > 0) {
                stream.write(buffer, 0, read);
            }
        }
    }

    private void handleImportModuleResult(int resultCode, Intent data) {
        if (resultCode != RESULT_OK || data == null || data.getData() == null) {
            Map<String, Object> result = new HashMap<>();
            result.put("ok", false);
            result.put("bytes", 0);
            result.put("message", "已取消安装");
            sendModuleInstalled(result);
            return;
        }
        Uri uri = data.getData();
        exportExecutor.execute(() -> {
            Map<String, Object> result = new HashMap<>();
            try (InputStream stream = getContentResolver().openInputStream(uri)) {
                if (stream == null) {
                    throw new IllegalStateException("无法打开模块包");
                }
                ByteArrayOutputStream buffer = new ByteArrayOutputStream();
                byte[] chunk = new byte[16384];
                int read;
                int total = 0;
                while ((read = stream.read(chunk)) > 0) {
                    total += read;
                    if (total > MAX_PACKAGE_BYTES) {
                        throw new IllegalStateException("模块包超过 16 MiB 上限");
                    }
                    buffer.write(chunk, 0, read);
                }
                byte[] bytes = buffer.toByteArray();
                bleHub.moduleInstall(bytes);
                result.put("ok", true);
                result.put("bytes", bytes.length);
                result.put("message", "已提交安装，进度见模块面板");
            } catch (Exception error) {
                result.put("ok", false);
                result.put("bytes", 0);
                result.put(
                        "message",
                        error.getMessage() == null ? "读取或安装模块包失败" : error.getMessage());
            }
            sendModuleInstalled(result);
        });
    }

    private void sendModuleInstalled(Map<String, Object> result) {
        runOnUiThread(() -> {
            if (nsh != null && !isFinishing()) {
                nsh.send("module.installed", result);
            }
        });
    }

    private String resolveDisplayName(Uri uri, String fallback) {
        try (Cursor cursor = getContentResolver().query(
                uri,
                new String[] {OpenableColumns.DISPLAY_NAME},
                null,
                null,
                null)) {
            if (cursor != null && cursor.moveToFirst()) {
                int index = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME);
                if (index >= 0) {
                    String name = cursor.getString(index);
                    if (name != null && !name.trim().isEmpty()) {
                        return name.trim();
                    }
                }
            }
        } catch (Exception ignored) {
        }
        String last = uri.getLastPathSegment();
        return last == null || last.trim().isEmpty() ? fallback : last;
    }

    private void handleImportFileResult(int resultCode, Intent data) {
        String targetPath = pendingUploadPath;
        pendingUploadPath = "";
        if (resultCode != RESULT_OK || data == null || data.getData() == null) {
            Map<String, Object> result = new HashMap<>();
            result.put("ok", false);
            result.put("bytes", 0);
            result.put("path", targetPath);
            result.put("message", "已取消上传文件");
            sendFileUploaded(result);
            return;
        }
        Uri uri = data.getData();
        if (targetPath.isEmpty()) {
            targetPath = defaultUploadPath(uri);
        }
        final String uploadPath = targetPath;
        exportExecutor.execute(() -> {
            Map<String, Object> result = new HashMap<>();
            result.put("path", uploadPath);
            try (InputStream stream = getContentResolver().openInputStream(uri)) {
                if (stream == null) {
                    throw new IllegalStateException("无法打开要上传的文件");
                }
                ByteArrayOutputStream buffer = new ByteArrayOutputStream();
                byte[] chunk = new byte[16384];
                int read;
                int total = 0;
                while ((read = stream.read(chunk)) > 0) {
                    total += read;
                    if (total > MAX_UPLOAD_BYTES) {
                        throw new IllegalStateException("文件超过 16 MiB 上限");
                    }
                    buffer.write(chunk, 0, read);
                }
                byte[] bytes = buffer.toByteArray();
                bleHub.fileUpload(uploadPath, bytes);
                result.put("ok", true);
                result.put("bytes", bytes.length);
                result.put("message", "已提交上传，进度见模块面板");
            } catch (Exception error) {
                result.put("ok", false);
                result.put("bytes", 0);
                result.put(
                        "message",
                        error.getMessage() == null ? "读取或上传文件失败" : error.getMessage());
            }
            sendFileUploaded(result);
        });
    }

    private String defaultUploadPath(Uri uri) {
        String raw = resolveDisplayName(uri, "upload.bin");
        StringBuilder clean = new StringBuilder();
        for (int i = 0; i < raw.length(); i++) {
            char ch = raw.charAt(i);
            if (ch < 0x20 || ch == 0x7f || ch == '/' || ch == '\\') continue;
            clean.append(ch);
        }
        String name = clean.toString().trim();
        if (name.isEmpty() || name.equals(".") || name.equals("..")) name = "upload.bin";
        while (name.getBytes(StandardCharsets.UTF_8).length > 100) {
            name = name.substring(0, name.length() - 1);
        }
        if (name.isEmpty()) name = "upload.bin";
        return "/data/canopus/inbox/" + name;
    }

    private void sendFileUploaded(Map<String, Object> result) {
        runOnUiThread(() -> {
            if (nsh != null && !isFinishing()) {
                nsh.send("module.uploaded", result);
            }
        });
    }

    private void handleImportWatchfaceResult(int resultCode, Intent data) {
        String idOverride = pendingWatchfaceId;
        long versionCode = pendingWatchfaceVersion;
        boolean forceOverwrite = pendingWatchfaceForceOverwrite;
        pendingWatchfaceId = "";
        pendingWatchfaceVersion = 0;
        pendingWatchfaceForceOverwrite = false;
        if (resultCode != RESULT_OK || data == null || data.getData() == null) {
            Map<String, Object> result = new HashMap<>();
            result.put("ok", false);
            result.put("cancelled", true);
            result.put("message", "已取消选择表盘文件");
            sendWatchfaceResult(result);
            return;
        }
        Uri uri = data.getData();
        String fileName = resolveDisplayName(uri, "watchface.bin");
        exportExecutor.execute(() -> {
            Map<String, Object> result = new HashMap<>();
            result.put("fileName", fileName);
            try (InputStream stream = getContentResolver().openInputStream(uri)) {
                if (stream == null) {
                    throw new IllegalStateException("无法打开表盘文件");
                }
                ByteArrayOutputStream buffer = new ByteArrayOutputStream();
                byte[] chunk = new byte[16384];
                int read;
                int total = 0;
                while ((read = stream.read(chunk)) > 0) {
                    total += read;
                    if (total > MAX_PACKAGE_BYTES) {
                        throw new IllegalStateException("表盘文件超过 16 MiB 上限");
                    }
                    buffer.write(chunk, 0, read);
                }
                byte[] bytes = buffer.toByteArray();
                bleHub.watchfaceInstall(fileName, idOverride, versionCode, forceOverwrite, bytes);
                result.put("ok", true);
                result.put("bytes", bytes.length);
                result.put("message", "已提交表盘安装：" + fileName);
            } catch (Exception error) {
                result.put("ok", false);
                result.put("bytes", 0);
                result.put(
                        "message",
                        error.getMessage() == null ? "读取或安装表盘失败" : error.getMessage());
            }
            sendWatchfaceResult(result);
        });
    }

    private void sendWatchfaceResult(Map<String, Object> result) {
        runOnUiThread(() -> {
            if (nsh != null && !isFinishing()) {
                nsh.send("watchface.selected", result);
            }
        });
    }

    private void sendExportResult(Map<String, Object> result) {
        runOnUiThread(() -> {
            if (nsh != null && !isFinishing()) {
                nsh.send("capture.exported", result);
            }
        });
    }

    private void registerHostHandlers() {
        nsh.handle("core.version", (data, reply) ->
                reply.resolve(Collections.singletonMap("version", NativeCore.nativeVersion())));
        nsh.handle("relay.version", (data, reply) ->
                reply.resolve(Collections.singletonMap("version", NativeCore.nativeSyncVersion())));

        nsh.handle("core.previewConnectListen", (data, reply) -> {
            try {
                Map<?, ?> args = asMap(data);
                Object rawModule = args.get("moduleId");
                String moduleId = rawModule instanceof String && !((String) rawModule).isEmpty()
                        ? (String) rawModule
                        : "kairo_probe";
                Object rawEnable = args.get("enable");
                boolean enable = !(rawEnable instanceof Boolean) || (Boolean) rawEnable;
                byte[] frame = NativeCore.nativePreviewConnectListen(moduleId, enable);
                if (frame == null) {
                    reply.reject("协议核心未返回 CPC2 帧");
                    return;
                }
                Map<String, Object> out = new HashMap<>();
                out.put("moduleId", moduleId);
                out.put("enable", enable);
                out.put("length", frame.length);
                out.put("hex", toHex(frame));
                reply.resolve(out);
            } catch (RuntimeException error) {
                reply.reject(error.getMessage() == null ? "编码失败" : error.getMessage());
            }
        });

        nsh.handle("capture.getState", (data, reply) -> {
            String snapshot = bleHub.captureSnapshotJson();
            reply.resolve(snapshot == null ? "" : snapshot);
        });

        nsh.handle("audio.getState", (data, reply) -> {
            String snapshot = bleHub.audioSnapshotJson();
            reply.resolve(snapshot == null ? "" : snapshot);
        });

        nsh.handle("audio.setPlayback", (data, reply) -> {
            try {
                Map<?, ?> args = asMap(data);
                Object rawEnabled = args.get("enabled");
                if (!(rawEnabled instanceof Boolean)) {
                    reply.reject("缺少播放开关状态");
                    return;
                }
                String snapshot = bleHub.audioSetPlayback((Boolean) rawEnabled);
                reply.resolve(snapshot == null ? "" : snapshot);
            } catch (RuntimeException error) {
                reply.reject(error.getMessage() == null ? "切换音频监听失败" : error.getMessage());
            }
        });

        nsh.handle("audio.setSaveLocal", (data, reply) -> {
            try {
                Map<?, ?> args = asMap(data);
                Object rawEnabled = args.get("enabled");
                if (!(rawEnabled instanceof Boolean)) {
                    reply.reject("缺少本地保存开关状态");
                    return;
                }
                String snapshot = bleHub.audioSetSaveLocal((Boolean) rawEnabled);
                reply.resolve(snapshot == null ? "" : snapshot);
            } catch (RuntimeException error) {
                reply.reject(error.getMessage() == null ? "切换音频保存失败" : error.getMessage());
            }
        });

        nsh.handle("capture.configure", (data, reply) -> {
            try {
                Map<?, ?> args = asMap(data);
                JSONObject config = new JSONObject();
                copyJsonValue(args, config, "highHz");
                copyJsonValue(args, config, "lowHz");
                copyJsonValue(args, config, "p1High");
                copyJsonValue(args, config, "p2High");
                copyJsonValue(args, config, "recordMinutes");
                copyJsonValue(args, config, "recordMaxMib");
                copyJsonValue(args, config, "waveTopic");
                copyJsonValue(args, config, "waveChannel");
                copyJsonValue(args, config, "waveFiltered");
                copyJsonValue(args, config, "persistLocal");
                reply.resolve(bleHub.captureConfigure(config.toString()));
            } catch (RuntimeException | JSONException error) {
                reply.reject(error.getMessage() == null ? "更新采集配置失败" : error.getMessage());
            }
        });

        nsh.handle("capture.action", (data, reply) -> {
            try {
                Map<?, ?> args = asMap(data);
                Object rawAction = args.get("action");
                if (!(rawAction instanceof String) || ((String) rawAction).isEmpty()) {
                    reply.reject("缺少采集动作");
                    return;
                }
                JSONObject actionArgs = new JSONObject();
                copyJsonValue(args, actionArgs, "captureId");
                copyJsonValue(args, actionArgs, "name");
                copyJsonValue(args, actionArgs, "selected");
                copyJsonValue(args, actionArgs, "mode");
                copyJsonValue(args, actionArgs, "path");
                reply.resolve(
                        bleHub.captureAction((String) rawAction, actionArgs.toString()));
            } catch (RuntimeException | JSONException error) {
                reply.reject(error.getMessage() == null ? "采集操作失败" : error.getMessage());
            }
        });

        nsh.handle("capture.export", (data, reply) -> {
            try {
                Map<?, ?> args = asMap(data);
                Object rawId = args.get("captureId");
                if (!(rawId instanceof Number)) {
                    reply.reject("缺少 captureId");
                    return;
                }
                Object rawFormat = args.get("format");
                String format = rawFormat instanceof String ? (String) rawFormat : "bin";
                int captureId = ((Number) rawId).intValue();
                byte[] bytes = bleHub.captureExport(captureId, format);
                if (bytes == null) {
                    reply.reject("导出内容为空");
                    return;
                }
                String extension = "mpc".equals(format) ? "mpc" : "bin";
                String fileName = String.format(
                        "ppg_offline_%08x_%d.%s",
                        captureId,
                        System.currentTimeMillis(),
                        extension);
                pendingExport = new PendingExport(bytes, fileName);
                Intent intent = new Intent(Intent.ACTION_CREATE_DOCUMENT);
                intent.addCategory(Intent.CATEGORY_OPENABLE);
                intent.setType("application/octet-stream");
                intent.putExtra(Intent.EXTRA_TITLE, fileName);
                startActivityForResult(intent, REQUEST_EXPORT);
                Map<String, Object> result = new HashMap<>();
                result.put("started", true);
                result.put("fileName", fileName);
                result.put("bytes", bytes.length);
                reply.resolve(result);
            } catch (RuntimeException error) {
                reply.reject(error.getMessage() == null ? "导出失败" : error.getMessage());
            }
        });

        nsh.handle("capture.exportFile", (data, reply) -> {
            try {
                Map<?, ?> args = asMap(data);
                Object rawPath = args.get("path");
                if (!(rawPath instanceof String) || ((String) rawPath).isEmpty()) {
                    reply.reject("缺少本地文件路径");
                    return;
                }
                File storageRoot = new File(getFilesDir(), "kairo-node");
                File source = new File((String) rawPath);
                if (!isInside(storageRoot, source) || !source.isFile()) {
                    reply.reject("本地文件无效或不在应用存储目录内");
                    return;
                }
                Object rawName = args.get("name");
                String fileName = rawName instanceof String
                        ? sanitizeFileName((String) rawName)
                        : source.getName();
                pendingExport = new PendingExport(source, fileName);
                Intent intent = new Intent(Intent.ACTION_CREATE_DOCUMENT);
                intent.addCategory(Intent.CATEGORY_OPENABLE);
                intent.setType(fileName.toLowerCase(java.util.Locale.ROOT).endsWith(".wav")
                        ? "audio/wav"
                        : "application/octet-stream");
                intent.putExtra(Intent.EXTRA_TITLE, fileName);
                startActivityForResult(intent, REQUEST_EXPORT);
                Map<String, Object> out = new HashMap<>();
                out.put("started", true);
                out.put("fileName", fileName);
                out.put("bytes", source.length());
                reply.resolve(out);
            } catch (RuntimeException error) {
                reply.reject(error.getMessage() == null ? "导出失败" : error.getMessage());
            }
        });

        nsh.handle("local.getState", (data, reply) -> reply.resolve(localFileState()));

        nsh.handle("local.deleteFile", (data, reply) -> {
            try {
                Map<?, ?> args = asMap(data);
                Object rawPath = args.get("relativePath");
                if (!(rawPath instanceof String) || ((String) rawPath).isEmpty()) {
                    reply.reject("缺少本地文件路径");
                    return;
                }
                String relative = (String) rawPath;
                if (relative.startsWith("/")
                        || relative.contains("..")
                        || relative.contains("\\")) {
                    reply.reject("本地文件路径不合法");
                    return;
                }
                File root = new File(getFilesDir(), "kairo-node");
                File target = new File(root, relative);
                if (!isInside(root, target) || !target.isFile()) {
                    reply.reject("找不到本地文件");
                    return;
                }
                if (!target.delete()) {
                    reply.reject("删除本地文件失败");
                    return;
                }
                reply.resolve(localFileState());
            } catch (RuntimeException error) {
                reply.reject(error.getMessage() == null ? "删除本地文件失败" : error.getMessage());
            }
        });

        nsh.handle("cap1.analyze", (data, reply) -> {
            try {
                Map<?, ?> args = asMap(data);
                Object rawPath = args.get("relativePath");
                if (!(rawPath instanceof String) || ((String) rawPath).isEmpty()) {
                    reply.reject("缺少 CAP1 文件路径");
                    return;
                }
                String relative = (String) rawPath;
                if (relative.startsWith("/")
                        || relative.contains("..")
                        || relative.contains("\\")) {
                    reply.reject("CAP1 文件路径不合法");
                    return;
                }
                File storageRoot = new File(getFilesDir(), "kairo-node");
                File target = new File(storageRoot, relative);
                if (!isInside(storageRoot, target) || !target.isFile()) {
                    reply.reject("找不到 CAP1 文件");
                    return;
                }
                analysisExecutor.execute(() -> {
                    try {
                        Map<String, Object> result = Cap1Analyzer.analyze(target);
                        runOnUiThread(() -> reply.resolve(result));
                    } catch (OutOfMemoryError error) {
                        runOnUiThread(() -> reply.reject("CAP1 文件过大，分析时内存不足"));
                    } catch (Exception error) {
                        String message = error.getMessage();
                        runOnUiThread(() -> reply.reject(
                                message == null || message.isEmpty() ? "CAP1 分析失败" : message));
                    }
                });
            } catch (RuntimeException error) {
                reply.reject(error.getMessage() == null ? "CAP1 分析失败" : error.getMessage());
            }
        });

        nsh.handle("module.getState", (data, reply) -> {
            String snapshot = bleHub.moduleSnapshotJson();
            reply.resolve(snapshot == null ? "" : snapshot);
        });

        nsh.handle("module.refresh", (data, reply) -> {
            try {
                reply.resolve(bleHub.moduleRefresh());
            } catch (RuntimeException error) {
                reply.reject(error.getMessage() == null ? "刷新模块失败" : error.getMessage());
            }
        });

        nsh.handle("module.action", (data, reply) -> {
            try {
                Map<?, ?> args = asMap(data);
                Object rawAction = args.get("action");
                Object rawModuleId = args.get("moduleId");
                if (!(rawAction instanceof String) || ((String) rawAction).isEmpty()) {
                    reply.reject("缺少模块动作");
                    return;
                }
                if (!(rawModuleId instanceof String) || ((String) rawModuleId).isEmpty()) {
                    reply.reject("缺少 module_id");
                    return;
                }
                reply.resolve(bleHub.moduleAction((String) rawAction, (String) rawModuleId));
            } catch (RuntimeException error) {
                reply.reject(error.getMessage() == null ? "模块操作失败" : error.getMessage());
            }
        });

        nsh.handle("module.setBoot", (data, reply) -> {
            try {
                Map<?, ?> args = asMap(data);
                Object rawPinned = args.get("pinned");
                if (!(rawPinned instanceof Boolean)) {
                    reply.reject("缺少开机自启目标状态");
                    return;
                }
                reply.resolve(bleHub.moduleSetBoot((Boolean) rawPinned));
            } catch (RuntimeException error) {
                reply.reject(error.getMessage() == null ? "设置开机自启失败" : error.getMessage());
            }
        });

        nsh.handle("module.install", (data, reply) -> {
            if (!bleHub.snapshot().authenticated) {
                reply.reject("请先连接并认证手环");
                return;
            }
            Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT);
            intent.addCategory(Intent.CATEGORY_OPENABLE);
            intent.setType("*/*");
            startActivityForResult(intent, REQUEST_IMPORT_MODULE);
            reply.resolve(Collections.singletonMap("started", true));
        });

        nsh.handle("module.uploadFile", (data, reply) -> {
            if (!bleHub.snapshot().authenticated) {
                reply.reject("请先连接并认证手环");
                return;
            }
            String path = "";
            try {
                Map<?, ?> args = asMap(data);
                Object rawPath = args.get("path");
                if (rawPath instanceof String) path = ((String) rawPath).trim();
            } catch (RuntimeException error) {
                reply.reject(error.getMessage() == null ? "缺少上传路径" : error.getMessage());
                return;
            }
            pendingUploadPath = path;
            Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT);
            intent.addCategory(Intent.CATEGORY_OPENABLE);
            intent.setType("*/*");
            startActivityForResult(intent, REQUEST_IMPORT_FILE);
            reply.resolve(Collections.singletonMap("started", true));
        });

        nsh.handle("watchface.install", (data, reply) -> {
            if (!bleHub.snapshot().authenticated) {
                reply.reject("请先连接并认证手环");
                return;
            }
            String idOverride = "";
            long versionCode = 0;
            boolean forceOverwrite = false;
            try {
                Map<?, ?> args = asMap(data);
                Object rawId = args.get("watchfaceId");
                if (rawId instanceof String) {
                    idOverride = ((String) rawId).trim();
                }
                Object rawForce = args.get("forceOverwrite");
                forceOverwrite = Boolean.TRUE.equals(rawForce)
                        || "true".equalsIgnoreCase(String.valueOf(rawForce));
                Object rawVersion = args.get("versionCode");
                if (rawVersion instanceof Number) {
                    long value = ((Number) rawVersion).longValue();
                    if (value < 0 || value > 0xFFFFFFFFL) {
                        reply.reject("表盘版本号必须在 0 到 4294967295 之间");
                        return;
                    }
                    versionCode = value;
                } else if (rawVersion instanceof String && !((String) rawVersion).trim().isEmpty()) {
                    try {
                        long value = Long.parseLong(((String) rawVersion).trim());
                        if (value < 0 || value > 0xFFFFFFFFL) {
                            throw new NumberFormatException();
                        }
                        versionCode = value;
                    } catch (NumberFormatException error) {
                        reply.reject("表盘版本号必须是非负整数");
                        return;
                    }
                }
            } catch (RuntimeException error) {
                reply.reject(error.getMessage() == null ? "表盘安装参数无效" : error.getMessage());
                return;
            }
            pendingWatchfaceId = idOverride;
            pendingWatchfaceVersion = versionCode;
            pendingWatchfaceForceOverwrite = forceOverwrite;
            Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT);
            intent.addCategory(Intent.CATEGORY_OPENABLE);
            intent.setType("*/*");
            startActivityForResult(intent, REQUEST_IMPORT_WATCHFACE);
            reply.resolve(Collections.singletonMap("started", true));
        });

        nsh.handle("ble.getState", (data, reply) -> reply.resolve(bleHub.snapshot().toMap()));

        nsh.handle("ble.setAuthKey", (data, reply) -> {
            Map<?, ?> args = asMap(data);
            Object rawKey = args.get("authKey");
            if (!(rawKey instanceof String) || !bleHub.configureAuthKey((String) rawKey)) {
                reply.reject("AuthKey 必须是 32 位十六进制字符串");
                return;
            }
            Map<String, Object> out = new HashMap<>();
            out.put("configured", true);
            out.put("tail", bleHub.snapshot().toMap().get("authKeyTail"));
            reply.resolve(out);
        });

        nsh.handle("ble.sendConnectListen", (data, reply) -> {
            Map<?, ?> args = asMap(data);
            Object rawModule = args.get("moduleId");
            String moduleId = rawModule instanceof String && !((String) rawModule).isEmpty()
                    ? (String) rawModule
                    : "kairo_probe";
            Object rawEnable = args.get("enable");
            boolean enable = !(rawEnable instanceof Boolean) || (Boolean) rawEnable;
            if (!bleHub.sendConnectListen(moduleId, enable)) {
                reply.reject(bleHub.statusMessage());
                return;
            }
            reply.resolve(bleHub.snapshot().toMap());
        });

        nsh.handle("ble.startScan", (data, reply) ->
                withBlePermissions(granted -> {
                    if (!granted) {
                        reply.reject("需要蓝牙扫描与连接权限");
                        return;
                    }
                    ForegroundService.ensureRunning(this);
                    bleHub.cancelAutoConnectWatch();
                    if (!bleHub.startScan(this)) {
                        ForegroundService.releaseIfIdle(this);
                        reply.reject(bleHub.statusMessage());
                        return;
                    }
                    reply.resolve(bleHub.snapshot().toMap());
                }));

        nsh.handle("ble.stopScan", (data, reply) -> {
            bleHub.stopScan();
            ForegroundService.releaseIfIdle(this);
            reply.resolve(bleHub.snapshot().toMap());
        });

        nsh.handle("ble.connect", (data, reply) -> {
            Map<?, ?> args = asMap(data);
            Object rawAddress = args.get("address");
            if (!(rawAddress instanceof String) || ((String) rawAddress).isEmpty()) {
                reply.reject("缺少蓝牙地址");
                return;
            }
            String address = (String) rawAddress;
            withBlePermissions(granted -> {
                if (!granted) {
                    reply.reject("需要蓝牙扫描与连接权限");
                    return;
                }
                ForegroundService.ensureRunning(this);
                if (!bleHub.connect(address)) {
                    ForegroundService.releaseIfIdle(this);
                    reply.reject(bleHub.statusMessage());
                    return;
                }
                reply.resolve(bleHub.snapshot().toMap());
            });
        });

        nsh.handle("ble.disconnect", (data, reply) -> {
            bleHub.disconnect();
            ForegroundService.releaseIfIdle(this);
            reply.resolve(bleHub.snapshot().toMap());
        });

        nsh.handle("account.status", (data, reply) -> reply.resolve(accountHub.status()));

        nsh.handle("account.login", (data, reply) -> {
            Map<?, ?> args = asMap(data);
            Object rawUsername = args.get("username");
            Object rawPassword = args.get("password");
            Object rawUserAgent = args.get("userAgent");
            if (!(rawUsername instanceof String) || ((String) rawUsername).trim().isEmpty()) {
                reply.reject("请输入小米账号");
                return;
            }
            if (!(rawPassword instanceof String) || ((String) rawPassword).isEmpty()) {
                reply.reject("请输入密码");
                return;
            }
            accountHub.login(
                    ((String) rawUsername).trim(),
                    (String) rawPassword,
                    rawUserAgent instanceof String ? (String) rawUserAgent : "",
                    result -> reply.resolve(result));
        });

        nsh.handle("account.openAuthWeb", (data, reply) -> {
            Object rawUrl = asMap(data).get("url");
            if (!(rawUrl instanceof String) || ((String) rawUrl).trim().isEmpty()) {
                reply.reject("缺少验证链接");
                return;
            }
            String url = ((String) rawUrl).trim();
            Uri uri = Uri.parse(url);
            if (!"https".equalsIgnoreCase(uri.getScheme())) {
                reply.reject("验证链接必须使用 HTTPS");
                return;
            }
            try {
                startActivityForResult(
                        XiaomiAuthActivity.createIntent(this, url), REQUEST_XIAOMI_AUTH);
                reply.resolve(Collections.singletonMap("opened", true));
            } catch (RuntimeException error) {
                reply.reject(error.getMessage() == null ? "无法打开应用内验证页面" : error.getMessage());
            }
        });

        nsh.handle("account.completeWeb2fa", (data, reply) ->
                accountHub.completeWeb2fa(result -> reply.resolve(result)));

        nsh.handle("account.complete2fa", (data, reply) -> {
            Object rawStsUrl = asMap(data).get("stsUrl");
            String stsUrl = rawStsUrl instanceof String ? (String) rawStsUrl : "";
            accountHub.complete2fa(stsUrl, result -> reply.resolve(result));
        });

        nsh.handle("account.refresh", (data, reply) ->
                accountHub.refresh(result -> reply.resolve(result)));

        nsh.handle("account.syncDevices", (data, reply) ->
                accountHub.syncDevices(result -> reply.resolve(result)));

        nsh.handle("account.logout", (data, reply) -> {
            accountHub.logout();
            reply.resolve(accountHub.status());
        });

        nsh.handle("account.openUrl", (data, reply) -> {
            Object rawUrl = asMap(data).get("url");
            if (!(rawUrl instanceof String) || ((String) rawUrl).trim().isEmpty()) {
                reply.reject("缺少链接");
                return;
            }
            try {
                startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(((String) rawUrl).trim())));
                reply.resolve(Collections.singletonMap("opened", true));
            } catch (RuntimeException error) {
                reply.reject(error.getMessage() == null ? "无法打开链接" : error.getMessage());
            }
        });

        nsh.handle("account.copyText", (data, reply) -> {
            Object rawText = asMap(data).get("text");
            if (!(rawText instanceof String)) {
                reply.reject("缺少文本");
                return;
            }
            ClipboardManager clipboard = (ClipboardManager) getSystemService(CLIPBOARD_SERVICE);
            if (clipboard == null) {
                reply.reject("剪贴板不可用");
                return;
            }
            clipboard.setPrimaryClip(ClipData.newPlainText("Kairo Node", (String) rawText));
            reply.resolve(Collections.singletonMap("copied", true));
        });

        nsh.handle("device.getState", (data, reply) -> {
            String snapshot = bleHub.deviceSnapshotJson();
            reply.resolve(snapshot == null ? "" : snapshot);
        });

        nsh.handle("device.action", (data, reply) -> {
            try {
                Map<?, ?> args = asMap(data);
                JSONObject actionJson;
                Object nested = args.get("action");
                if (nested instanceof Map) {
                    actionJson = jsonObjectFromMap(asMap(nested));
                } else if (args.get("type") instanceof String) {
                    actionJson = jsonObjectFromMap(args);
                } else {
                    reply.reject("缺少设备动作 type 或 action");
                    return;
                }
                String snapshot = bleHub.deviceAction(actionJson.toString());
                reply.resolve(snapshot == null ? "" : snapshot);
            } catch (RuntimeException | JSONException error) {
                reply.reject(error.getMessage() == null ? "设备动作执行失败" : error.getMessage());
            }
        });

        nsh.handle("relay.getState", (data, reply) -> {
            if (relayManager != null) {
                reply.resolve(relayManager.status());
                return;
            }
            Map<String, Object> result = new HashMap<>();
            result.put("enabled", false);
            result.put("endpoint", "");
            result.put("hasToken", false);
            result.put("configured", false);
            result.put("available", false);
            result.put("lastError", "中继管理器未初始化");
            reply.resolve(result);
        });

        nsh.handle("relay.configure", (data, reply) -> {
            if (relayManager == null) {
                Map<String, Object> result = new HashMap<>();
                result.put("ok", false);
                result.put("error", "中继管理器未初始化");
                reply.resolve(result);
                return;
            }
            Map<?, ?> args = asMap(data);
            String endpoint = args.get("endpoint") instanceof String
                    ? (String) args.get("endpoint")
                    : "";
            String token = args.get("token") instanceof String
                    ? (String) args.get("token")
                    : "";
            boolean enabled = Boolean.TRUE.equals(args.get("enabled"));
            reply.resolve(relayManager.configure(endpoint, token, enabled));
        });
    }

    private static JSONObject jsonObjectFromMap(Map<?, ?> map) throws JSONException {
        JSONObject object = new JSONObject();
        for (Map.Entry<?, ?> entry : map.entrySet()) {
            Object value = entry.getValue();
            if (value instanceof Map) {
                value = jsonObjectFromMap((Map<?, ?>) value);
            } else if (value instanceof java.util.List) {
                value = jsonArrayFromList((java.util.List<?>) value);
            }
            object.put(String.valueOf(entry.getKey()), value == null ? JSONObject.NULL : value);
        }
        return object;
    }

    private static org.json.JSONArray jsonArrayFromList(java.util.List<?> list) throws JSONException {
        org.json.JSONArray array = new org.json.JSONArray();
        for (Object value : list) {
            if (value instanceof Map) {
                value = jsonObjectFromMap((Map<?, ?>) value);
            } else if (value instanceof java.util.List) {
                value = jsonArrayFromList((java.util.List<?>) value);
            }
            array.put(value == null ? JSONObject.NULL : value);
        }
        return array;
    }

    private void withBlePermissions(PermissionCallback callback) {
        if (BlePermissions.requiredGranted(this)) {
            callback.onResult(true);
            return;
        }
        if (pendingPermissionCallback != null) {
            PermissionCallback previous = pendingPermissionCallback;
            pendingPermissionCallback = null;
            previous.onResult(false);
        }
        pendingPermissionCallback = callback;
        requestPermissions(
                BlePermissions.requestable(this).toArray(new String[0]),
                REQUEST_BLE);
    }

    private static Map<?, ?> asMap(Object value) {
        return value instanceof Map<?, ?> ? (Map<?, ?>) value : Collections.emptyMap();
    }

    private static void copyJsonValue(Map<?, ?> args, JSONObject out, String key)
            throws JSONException {
        if (args.containsKey(key) && args.get(key) != null) {
            out.put(key, args.get(key));
        }
    }

    private static String toHex(byte[] bytes) {
        StringBuilder out = new StringBuilder(bytes.length * 3);
        for (int index = 0; index < bytes.length; index++) {
            if (index > 0) {
                out.append(' ');
            }
            int value = bytes[index] & 0xff;
            if (value < 16) {
                out.append('0');
            }
            out.append(Integer.toHexString(value));
        }
        return out.toString();
    }

    private static boolean isInside(File root, File target) {
        try {
            String rootPath = root.getCanonicalPath();
            String targetPath = target.getCanonicalPath();
            return targetPath.equals(rootPath)
                    || targetPath.startsWith(rootPath + File.separator);
        } catch (Exception error) {
            return false;
        }
    }

    private static String sanitizeFileName(String name) {
        String value = name.replace('/', '_').replace('\\', '_').trim();
        return value.isEmpty() ? "kairo_node_export.bin" : value;
    }

    private Map<String, Object> localFileState() {
        File root = new File(getFilesDir(), "kairo-node");
        List<Map<String, Object>> files = new ArrayList<>();
        File audioDir = new File(root, "audio");
        File[] audioEntries = audioDir.listFiles();
        if (audioEntries != null) {
            for (File file : audioEntries) {
                if (!file.isFile() || !file.getName().endsWith(".wav")) {
                    continue;
                }
                files.add(localFileRow(root, file, "audio_wav", null, file.getName()));
            }
        }
        File liveDir = new File(root, "live");
        File[] liveEntries = liveDir.listFiles();
        if (liveEntries != null) {
            for (File file : liveEntries) {
                if (!file.isFile() || !file.getName().endsWith(".cap1")) {
                    continue;
                }
                files.add(localFileRow(
                        root,
                        file,
                        "live",
                        parseLiveCaptureId(file.getName()),
                        file.getName()));
            }
        }
        File offlineDir = new File(root, "offline");
        File[] offlineEntries = offlineDir.listFiles();
        if (offlineEntries != null) {
            for (File dir : offlineEntries) {
                if (!dir.isDirectory()) {
                    continue;
                }
                long captureId;
                try {
                    captureId = Long.parseLong(dir.getName());
                } catch (NumberFormatException ignored) {
                    continue;
                }
                if (captureId < 0 || captureId > 0xffffffffL) {
                    continue;
                }
                String hex = String.format("%08x", captureId);
                File cap1 = new File(dir, "capture.cap1");
                if (cap1.isFile()) {
                    files.add(localFileRow(
                            root,
                            cap1,
                            "offline_cap1",
                            captureId,
                            "offline_" + hex + ".cap1"));
                }
                File mpc = new File(dir, "capture.mpc");
                if (mpc.isFile()) {
                    files.add(localFileRow(
                            root,
                            mpc,
                            "offline_mpc",
                            captureId,
                            "offline_" + hex + ".mpc"));
                }
            }
        }
        files.sort((left, right) -> Long.compare(
                ((Number) right.get("modifiedMs")).longValue(),
                ((Number) left.get("modifiedMs")).longValue()));
        Map<String, Object> out = new HashMap<>();
        out.put("root", root.getAbsolutePath());
        out.put("files", files);
        return out;
    }

    private static Map<String, Object> localFileRow(
            File root,
            File file,
            String kind,
            Long captureId,
            String displayName) {
        Map<String, Object> row = new HashMap<>();
        row.put("name", displayName);
        row.put("kind", kind);
        row.put("captureId", captureId);
        row.put("size", file.length());
        row.put("modifiedMs", file.lastModified());
        row.put("path", file.getAbsolutePath());
        row.put("relativePath", relativePath(root, file));
        return row;
    }

    private static String relativePath(File root, File file) {
        try {
            String rootPath = root.getCanonicalPath();
            String filePath = file.getCanonicalPath();
            if (filePath.startsWith(rootPath + File.separator)) {
                return filePath.substring(rootPath.length() + 1)
                        .replace(File.separatorChar, '/');
            }
        } catch (Exception ignored) {
            // Fall back to the file name when canonical paths are unavailable.
        }
        return file.getName();
    }

    private static Long parseLiveCaptureId(String fileName) {
        if (!fileName.startsWith("live_")) {
            return null;
        }
        int end = fileName.indexOf('_', 5);
        if (end <= 5) {
            return null;
        }
        try {
            return Long.parseLong(fileName.substring(5, end), 16);
        } catch (NumberFormatException error) {
            return null;
        }
    }
}
