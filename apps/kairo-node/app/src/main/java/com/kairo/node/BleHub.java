package com.kairo.node;

import android.bluetooth.BluetoothAdapter;
import android.bluetooth.BluetoothDevice;
import android.bluetooth.BluetoothGatt;
import android.bluetooth.BluetoothGattCallback;
import android.bluetooth.BluetoothGattCharacteristic;
import android.bluetooth.BluetoothGattDescriptor;
import android.bluetooth.BluetoothGattService;
import android.bluetooth.BluetoothStatusCodes;
import android.bluetooth.BluetoothManager;
import android.bluetooth.BluetoothProfile;
import android.bluetooth.le.BluetoothLeScanner;
import android.bluetooth.le.ScanCallback;
import android.bluetooth.le.ScanResult;
import android.bluetooth.le.ScanSettings;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.SharedPreferences;
import android.media.AudioAttributes;
import android.media.AudioFormat;
import android.media.AudioTrack;
import android.os.Build;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.Looper;
import android.os.SystemClock;
import android.text.format.DateFormat;
import java.text.SimpleDateFormat;
import android.util.Log;
import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.RandomAccessFile;
import java.nio.charset.StandardCharsets;
import java.security.SecureRandom;
import java.time.Instant;
import java.time.ZoneId;
import java.time.ZoneOffset;
import java.time.ZonedDateTime;
import java.time.zone.ZoneRules;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.Comparator;
import java.util.Date;
import java.util.LinkedHashMap;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.Set;
import java.util.UUID;
import org.json.JSONException;
import org.json.JSONObject;

final class BleHub {
    private static final String LOG_TAG = "KairoBle";
    private static final long PROTOCOL_TICK_MAX_MS = 60_000L;
    private static final long CAPTURE_TICK_MS = 100L;
    private static final long AUDIO_TICK_MS = 200L;
    private static final long AUDIO_STALE_AFTER_MS = 1500L;
    private static final int AUDIO_STREAM_OPCODE = 21;
    private static final int AUDIO_KAU_HEADER_BYTES = 32;
    private static final int AUDIO_KAU_PACKET_BYTES = 480;
    private static final int AUDIO_SAMPLE_RATE = 8000;
    private static final int[] ADPCM_INDEX_TABLE = {-1, -1, -1, -1, 2, 4, 6, 8};
    private static final int[] ADPCM_STEP_TABLE = {
        7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31,
        34, 37, 41, 45, 50, 55, 60, 66, 73, 80, 88, 97, 107, 118, 130, 143,
        157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449, 494, 544,
        598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878,
        2066, 2272, 2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894,
        6484, 7132, 7845, 8630, 9493, 10442, 11487, 12635, 13899, 15289, 16818,
        18500, 20350, 22385, 24623, 27086, 29794, 32767
    };

    interface Listener {
        void onStateChanged(Snapshot snapshot);
    }

    interface CaptureListener {
        void onCaptureChanged(String snapshotJson);
    }

    interface ModuleListener {
        void onModuleChanged(String snapshotJson);
    }

    interface DeviceListener {
        void onDeviceChanged(String snapshotJson);
    }

    interface AudioListener {
        void onAudioChanged(String snapshotJson);
    }

    static final class Device {
        final String address;
        final String name;
        final int rssi;

        Device(String address, String name, int rssi) {
            this.address = address;
            this.name = name;
            this.rssi = rssi;
        }
    }

    static final class Snapshot {
        final boolean bluetoothAvailable;
        final boolean bluetoothEnabled;
        final boolean scanning;
        final String connectionState;
        final String message;
        final String connectedAddress;
        final String connectedName;
        final int serviceCount;
        final String protocolState;
        final boolean handshakeComplete;
        final boolean authenticated;
        final boolean authKeyConfigured;
        final String authKeyTail;
        final int mtu;
        final int maxWriteLen;
        final int canopusPackets;
        final List<Device> devices;

        Snapshot(
                boolean bluetoothAvailable,
                boolean bluetoothEnabled,
                boolean scanning,
                String connectionState,
                String message,
                String connectedAddress,
                String connectedName,
                int serviceCount,
                String protocolState,
                boolean handshakeComplete,
                boolean authenticated,
                boolean authKeyConfigured,
                String authKeyTail,
                int mtu,
                int maxWriteLen,
                int canopusPackets,
                List<Device> devices) {
            this.bluetoothAvailable = bluetoothAvailable;
            this.bluetoothEnabled = bluetoothEnabled;
            this.scanning = scanning;
            this.connectionState = connectionState;
            this.message = message;
            this.connectedAddress = connectedAddress;
            this.connectedName = connectedName;
            this.serviceCount = serviceCount;
            this.protocolState = protocolState;
            this.handshakeComplete = handshakeComplete;
            this.authenticated = authenticated;
            this.authKeyConfigured = authKeyConfigured;
            this.authKeyTail = authKeyTail;
            this.mtu = mtu;
            this.maxWriteLen = maxWriteLen;
            this.canopusPackets = canopusPackets;
            this.devices = devices;
        }

        Map<String, Object> toMap() {
            Map<String, Object> out = new LinkedHashMap<>();
            out.put("bluetoothAvailable", bluetoothAvailable);
            out.put("bluetoothEnabled", bluetoothEnabled);
            out.put("scanning", scanning);
            out.put("connectionState", connectionState);
            out.put("message", message);
            out.put("connectedAddress", connectedAddress);
            out.put("connectedName", connectedName);
            out.put("serviceCount", serviceCount);
            out.put("protocolState", protocolState);
            out.put("handshakeComplete", handshakeComplete);
            out.put("authenticated", authenticated);
            out.put("authKeyConfigured", authKeyConfigured);
            out.put("authKeyTail", authKeyTail);
            out.put("mtu", mtu);
            out.put("maxWriteLen", maxWriteLen);
            out.put("canopusPackets", canopusPackets);

            List<Map<String, Object>> rows = new ArrayList<>();
            for (Device device : devices) {
                Map<String, Object> row = new LinkedHashMap<>();
                row.put("address", device.address);
                row.put("name", device.name);
                row.put("rssi", device.rssi);
                rows.add(row);
            }
            out.put("devices", rows);
            return out;
        }
    }

    private static final class SeenDevice {
        String address;
        String name;
        int rssi;
        long seenAtMs;

        SeenDevice(String address, String name, int rssi, long seenAtMs) {
            this.address = address;
            this.name = name;
            this.rssi = rssi;
            this.seenAtMs = seenAtMs;
        }
    }

    private static final String PREFS_NAME = "kairo-node";
    private static final String PREF_AUTH_KEY = "auth_key";
    private static final String PREF_REMEMBERED_ADDRESS = "remembered_device_address";
    private static final String PREF_REMEMBERED_NAME = "remembered_device_name";
    private static final String PREF_CAPTURE_PERSIST_LOCAL = "capture_persist_local";
    private static final String PREF_AUDIO_SAVE_LOCAL = "audio_save_local";
    private static final UUID CCCD_UUID =
            UUID.fromString("00002902-0000-1000-8000-00805f9b34fb");

    private static BleHub instance;

    static synchronized BleHub get(Context context) {
        if (instance == null) {
            instance = new BleHub(context.getApplicationContext());
        }
        return instance;
    }

    private final Context appContext;
    private final SharedPreferences preferences;
    private final BluetoothAdapter adapter;
    private final SecureRandom secureRandom = new SecureRandom();
    private final Object lock = new Object();
    private final Set<Listener> listeners = new LinkedHashSet<>();
    private final Set<CaptureListener> captureListeners = new LinkedHashSet<>();
    private final Set<ModuleListener> moduleListeners = new LinkedHashSet<>();
    private final Set<DeviceListener> deviceListeners = new LinkedHashSet<>();
    private final Set<AudioListener> audioListeners = new LinkedHashSet<>();
    private final Map<String, SeenDevice> devices = new LinkedHashMap<>();
    private final Handler mainHandler = new Handler(Looper.getMainLooper());
    private final HandlerThread protocolThread;
    private final Handler protocolHandler;
    private final HandlerThread captureThread;
    private final Handler captureHandler;
    private final HandlerThread audioThread;
    private final Handler audioHandler;

    private boolean scanning;
    private ScanCallback scanCallback;
    private BluetoothLeScanner scanner;
    private BluetoothGatt gatt;
    private String connectionState = "disconnected";
    private String message = "尚未连接";
    private String connectedAddress;
    private String connectedName;
    private int serviceCount;
    private boolean publishScheduled;
    private String authKeyHex;
    private String rememberedAddress;
    private String rememberedName;
    private boolean autoReconnectPending;
    private boolean autoConnectHandled;
    private BluetoothGattCharacteristic writeCharacteristic;
    private BluetoothGattCharacteristic notifyCharacteristic;
    private BluetoothGattCharacteristic serviceCharacteristic;
    private long clientHandle;
    private String protocolState = "disconnected";
    private boolean handshakeComplete;
    private boolean authenticated;
    private int mtu = 23;
    private int maxWriteLen = 20;
    private int canopusPackets;
    private boolean notificationsReady;
    private boolean protocolProbePending;
    private boolean waitingForBond;
    private boolean writeInFlight;
    private int writeFailures;
    private byte[] inFlightWrite;
    private final ArrayDeque<byte[]> writeQueue = new ArrayDeque<>();
    private boolean pumpScheduled;
    private boolean protocolTickScheduled;
    private long protocolTickDueElapsed = -1L;
    private boolean captureTickScheduled;
    private String lastCaptureJson;
    private String lastModuleJson;
    private String lastDeviceJson;
    private final Runnable protocolTick;
    private final Runnable captureTick;
    private boolean audioTickScheduled;
    private boolean audioProcessScheduled;
    private String lastAudioJson;
    private String audioModuleState = "idle";
    private String audioStreamId = "";
    private String audioLastError = "";
    private String audioLastReply = "";
    private static final int AUDIO_PREBUFFER_FRAMES = 4;
    private static final long AUDIO_PREBUFFER_TIMEOUT_MS = 250L;
    private static final long AUDIO_LINK_KEEPER_MS = 250L;
    private static final int AUDIO_PENDING_MAX_FRAMES = 16;
    private static final long AUDIO_REQUEST_STALE_MS = 15000L;
    private boolean audioActive;
    private boolean audioRequested;
    private long audioRequestedAtMs;
    private long audioFirstPendingAtMs;
    private boolean linkKeeperScheduled;
    private Runnable linkKeeper;
    private boolean audioPlaybackEnabled = true;
    private boolean audioSaveLocal;
    private FileOutputStream audioSaveWav;
    private File audioSavePartFile;
    private File audioSaveTargetFile;
    private String audioSaveFileName = "";
    private long audioSavePcmBytes;
    private String audioSaveError = "";
    private int audioSampleRate = AUDIO_SAMPLE_RATE;
    private int audioChannels = 1;
    private int audioFrameMs = 80;
    private int audioLastSeq = -1;
    private int audioPacketsRx;
    private int audioPacketsDecoded;
    private int audioPacketsPlayed;
    private int audioPacketsLost;
    private int audioPacketsBad;
    private int audioPacketsDropped;
    private long audioPcmBytes;
    private long audioFramesDecoded;
    private int audioModulePackets;
    private int audioModuleBytes;
    private int audioModuleDropped;
    private long audioLastPacketAtMs;
    private AudioTrack audioTrack;
    private boolean audioTrackPlaying;
    private int audioWriteShort;
    private int audioWriteZero;
    private int audioMaxGapMs;
    private long audioDiagPcmBytes;
    private int audioDiagRawPackets;
    private FileOutputStream audioDiagWav;
    private FileOutputStream audioDiagRaw;
    private File audioDiagWavFile;
    private String audioDiagStreamKey = "";
    private final ArrayDeque<byte[]> pendingAudioFrames = new ArrayDeque<>();
    private final Runnable audioTick;
    private final Runnable audioProcess;

    private BleHub(Context context) {
        appContext = context;
        preferences = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE);
        authKeyHex = preferences.getString(PREF_AUTH_KEY, null);
        rememberedAddress = normalizeStoredText(preferences.getString(PREF_REMEMBERED_ADDRESS, null));
        rememberedName = normalizeStoredText(preferences.getString(PREF_REMEMBERED_NAME, null));
        audioSaveLocal = preferences.getBoolean(PREF_AUDIO_SAVE_LOCAL, false);
        BluetoothManager manager =
                (BluetoothManager) context.getSystemService(Context.BLUETOOTH_SERVICE);
        adapter = manager == null ? null : manager.getAdapter();
        if (adapter == null) {
            message = "设备不支持蓝牙";
        }

        IntentFilter bondFilter = new IntentFilter(BluetoothDevice.ACTION_BOND_STATE_CHANGED);
        if (Build.VERSION.SDK_INT >= 33) {
            appContext.registerReceiver(bondStateReceiver, bondFilter, Context.RECEIVER_EXPORTED);
        } else {
            appContext.registerReceiver(bondStateReceiver, bondFilter);
        }

        protocolThread = new HandlerThread(
                "kairo-ble-protocol", android.os.Process.THREAD_PRIORITY_AUDIO);
        protocolThread.start();
        protocolHandler = new Handler(protocolThread.getLooper());
        captureThread = new HandlerThread("kairo-ble-capture");
        captureThread.start();
        captureHandler = new Handler(captureThread.getLooper());
        audioThread = new HandlerThread(
                "kairo-ble-audio", android.os.Process.THREAD_PRIORITY_AUDIO);
        audioThread.start();
        audioHandler = new Handler(audioThread.getLooper());

        linkKeeper = () -> {
            BluetoothGatt target = null;
            synchronized (lock) {
                linkKeeperScheduled = false;
                if (gatt == null || !(audioRequested || audioActive)) {
                    return;
                }
                target = gatt;
            }
            requestHighPriority(target);
            synchronized (lock) {
                if (gatt == target
                        && (audioRequested || audioActive)
                        && !linkKeeperScheduled) {
                    linkKeeperScheduled = true;
                    mainHandler.postDelayed(linkKeeper, AUDIO_LINK_KEEPER_MS);
                }
            }
        };

        protocolTick = () -> {
            Snapshot current = null;
            boolean changed;
            synchronized (lock) {
                protocolTickScheduled = false;
                protocolTickDueElapsed = -1L;
                if (clientHandle == 0) {
                    return;
                }
                String events = null;
                boolean drainChanged;
                try {
                    events = NativeCore.nativeClientTick(clientHandle);
                    handleProtocolEventsLocked(events);
                    drainChanged = drainNativeWritesLocked();
                } catch (RuntimeException error) {
                    protocolState = "tick_failed";
                    message = "协议核心处理定时任务失败：" + error.getMessage();
                    drainChanged = true;
                }
                scheduleProtocolTickLocked();
                changed = (events != null && !events.isEmpty()) || drainChanged;
                if (changed) {
                    current = snapshotLocked();
                }
            }
            if (changed) {
                schedulePumpWrites();
                publish(current);
            }
        };

        captureTick = () -> {
            String snapshot = null;
            String moduleSnapshot = null;
            String deviceSnapshot = null;
            synchronized (lock) {
                captureTickScheduled = false;
                if (clientHandle == 0) {
                    return;
                }
                try {
                    String next = NativeCore.nativeCaptureSnapshot(clientHandle);
                    if (next != null && !next.equals(lastCaptureJson)) {
                        lastCaptureJson = next;
                        snapshot = next;
                    }
                    String nextModule = NativeCore.nativeModuleSnapshot(clientHandle);
                    if (nextModule != null && !nextModule.equals(lastModuleJson)) {
                        lastModuleJson = nextModule;
                        moduleSnapshot = nextModule;
                    }
                    String nextDevice = NativeCore.nativeDeviceSnapshot(clientHandle);
                    if (nextDevice != null && !nextDevice.equals(lastDeviceJson)) {
                        lastDeviceJson = nextDevice;
                        deviceSnapshot = nextDevice;
                    }
                } catch (RuntimeException error) {
                    message = "读取采集状态失败：" + error.getMessage();
                }
                scheduleCaptureTickLocked();
            }
            if (snapshot != null) {
                publishCapture(snapshot);
            }
            if (moduleSnapshot != null) {
                publishModule(moduleSnapshot);
            }
            if (deviceSnapshot != null) {
                publishDevice(deviceSnapshot);
            }
        };

        audioTick = () -> {
            String snapshot = null;
            synchronized (lock) {
                audioTickScheduled = false;
                if (clientHandle == 0) {
                    return;
                }
                long now = SystemClock.elapsedRealtime();
                if (audioActive
                        && now - audioLastPacketAtMs > AUDIO_STALE_AFTER_MS) {
                    audioActive = false;
                    closeAudioSaveLocked();
                }
                if (audioRequested
                        && !audioActive
                        && audioRequestedAtMs > 0
                        && now - audioRequestedAtMs > AUDIO_REQUEST_STALE_MS) {
                    audioRequested = false;
                }
                if (!audioRequested && !audioActive) {
                    stopLinkKeeperLocked();
                }
                if (!audioTrackPlaying && !pendingAudioFrames.isEmpty()) {
                    scheduleAudioProcessLocked();
                }
                String next = audioSnapshotJsonLocked();
                if (next != null && !next.equals(lastAudioJson)) {
                    lastAudioJson = next;
                    snapshot = next;
                }
                scheduleAudioTickLocked();
            }
            if (snapshot != null) {
                publishAudio(snapshot);
            }
        };

        audioProcess = () -> {
            while (true) {
                byte[] pcm;
                AudioTrack track;
                synchronized (lock) {
                    if (!audioPlaybackEnabled || clientHandle == 0) {
                        audioProcessScheduled = false;
                        return;
                    }
                    if (audioTrack == null) {
                        audioTrack = buildAudioTrackLocked();
                    }
                    track = audioTrack;
                    if (track == null) {
                        audioProcessScheduled = false;
                        return;
                    }
                    if (!audioTrackPlaying) {
                        long now = SystemClock.elapsedRealtime();
                        boolean enough = pendingAudioFrames.size() >= AUDIO_PREBUFFER_FRAMES
                                || (!pendingAudioFrames.isEmpty()
                                        && audioFirstPendingAtMs > 0
                                        && now - audioFirstPendingAtMs
                                                >= AUDIO_PREBUFFER_TIMEOUT_MS);
                        if (!enough) {
                            audioProcessScheduled = false;
                            return;
                        }
                        try {
                            track.play();
                            audioTrackPlaying = true;
                        } catch (RuntimeException error) {
                            audioLastError = "AudioTrack 启动失败：" + error.getMessage();
                            releaseAudioTrackLocked();
                            audioProcessScheduled = false;
                            return;
                        }
                    }
                    pcm = pendingAudioFrames.pollFirst();
                    if (pcm == null) {
                        audioProcessScheduled = false;
                        return;
                    }
                }
                try {
                    int written = track.write(
                            pcm, 0, pcm.length, AudioTrack.WRITE_BLOCKING);
                    synchronized (lock) {
                        if (written > 0) {
                            audioPcmBytes += written;
                            audioPacketsPlayed++;
                            if (written < pcm.length) {
                                audioWriteShort++;
                            }
                        } else if (written == 0) {
                            audioWriteZero++;
                        } else {
                            audioLastError = "AudioTrack 写入失败：" + written;
                            if (audioTrack == track) {
                                releaseAudioTrackLocked();
                            }
                        }
                    }
                } catch (RuntimeException error) {
                    synchronized (lock) {
                        audioLastError = "音频播放失败：" + error.getMessage();
                        if (audioTrack == track) {
                            releaseAudioTrackLocked();
                        }
                    }
                }
            }
        };
        scheduleAudioTickLocked();
    }

    Snapshot snapshot() {
        synchronized (lock) {
            return snapshotLocked();
        }
    }

    String statusMessage() {
        synchronized (lock) {
            return message;
        }
    }

    boolean configureAuthKey(String raw) {
        String normalized = normalizeAuthKey(raw);
        if (normalized == null) {
            return false;
        }
        synchronized (lock) {
            authKeyHex = normalized;
            preferences.edit().putString(PREF_AUTH_KEY, normalized).apply();
        }
        return true;
    }

    boolean hasAuthKey() {
        synchronized (lock) {
            return authKeyHex != null && !authKeyHex.isEmpty();
        }
    }

    boolean sendConnectListen(String moduleId, boolean enable) {
        Snapshot current;
        synchronized (lock) {
            if (clientHandle == 0 || !authenticated) {
                return false;
            }
            try {
                int requestId =
                        NativeCore.nativeClientSendConnectListen(clientHandle, moduleId, enable);
                drainNativeWritesLocked();
                message = "已发送 CanopusConnect LISTEN（request " + requestId + "）";
                protocolState = "authenticated";
            } catch (RuntimeException error) {
                message = "发送 CanopusConnect 失败：" + error.getMessage();
                protocolState = "send_failed";
                current = snapshotLocked();
                publish(current);
                return false;
            }
            current = snapshotLocked();
        }
        publish(current);
        schedulePumpWrites();
        return true;
    }

    void addCaptureListener(CaptureListener listener) {
        synchronized (lock) {
            captureListeners.add(listener);
        }
        String snapshot = captureSnapshotJson();
        if (snapshot != null) {
            publishCapture(snapshot);
        }
    }

    void removeCaptureListener(CaptureListener listener) {
        synchronized (lock) {
            captureListeners.remove(listener);
        }
    }

    void addAudioListener(AudioListener listener) {
        synchronized (lock) {
            audioListeners.add(listener);
        }
        String snapshot = audioSnapshotJson();
        if (snapshot != null) {
            publishAudio(snapshot);
        }
    }

    void removeAudioListener(AudioListener listener) {
        synchronized (lock) {
            audioListeners.remove(listener);
        }
    }

    String audioSnapshotJson() {
        synchronized (lock) {
            return audioSnapshotJsonLocked();
        }
    }

    String audioSetPlayback(boolean enabled) {
        synchronized (lock) {
            audioPlaybackEnabled = enabled;
            if (!enabled) {
                pendingAudioFrames.clear();
                audioFirstPendingAtMs = 0L;
                audioHandler.removeCallbacks(audioProcess);
                audioProcessScheduled = false;
                releaseAudioTrackLocked();
            }
            lastAudioJson = null;
        }
        String snapshot = audioSnapshotJson();
        if (snapshot != null) {
            publishAudio(snapshot);
        }
        return snapshot;
    }

    String audioSetSaveLocal(boolean enabled) {
        synchronized (lock) {
            audioSaveLocal = enabled;
            preferences.edit().putBoolean(PREF_AUDIO_SAVE_LOCAL, enabled).apply();
            if (!enabled) {
                closeAudioSaveLocked();
            } else {
                audioSaveError = "";
            }
            lastAudioJson = null;
        }
        String snapshot = audioSnapshotJson();
        if (snapshot != null) {
            publishAudio(snapshot);
        }
        return snapshot;
    }

    void addModuleListener(ModuleListener listener) {
        synchronized (lock) {
            moduleListeners.add(listener);
        }
        String snapshot = moduleSnapshotJson();
        if (snapshot != null) {
            publishModule(snapshot);
        }
    }

    void removeModuleListener(ModuleListener listener) {
        synchronized (lock) {
            moduleListeners.remove(listener);
        }
    }

    String moduleSnapshotJson() {
        synchronized (lock) {
            if (clientHandle == 0) {
                return null;
            }
            return NativeCore.nativeModuleSnapshot(clientHandle);
        }
    }

    String moduleRefresh() {
        String snapshot;
        synchronized (lock) {
            if (clientHandle == 0) {
                throw new IllegalStateException("手环协议会话尚未建立");
            }
            snapshot = NativeCore.nativeModuleRefresh(clientHandle);
            lastModuleJson = snapshot;
            drainNativeWritesLocked();
            scheduleCaptureTickLocked();
        }
        publishModule(snapshot);
        schedulePumpWrites();
        return snapshot;
    }

    String moduleAction(String action, String moduleId) {
        String snapshot;
        synchronized (lock) {
            if (clientHandle == 0) {
                throw new IllegalStateException("手环协议会话尚未建立");
            }
            snapshot = NativeCore.nativeModuleAction(clientHandle, action, moduleId);
            lastModuleJson = snapshot;
            drainNativeWritesLocked();
            scheduleCaptureTickLocked();
        }
        publishModule(snapshot);
        schedulePumpWrites();
        return snapshot;
    }

    String moduleSetBoot(boolean pinned) {
        String snapshot;
        synchronized (lock) {
            if (clientHandle == 0) {
                throw new IllegalStateException("手环协议会话尚未建立");
            }
            snapshot = NativeCore.nativeModuleSetBoot(clientHandle, pinned);
            lastModuleJson = snapshot;
            drainNativeWritesLocked();
            scheduleCaptureTickLocked();
        }
        publishModule(snapshot);
        schedulePumpWrites();
        return snapshot;
    }

    String moduleInstall(byte[] packageBytes) {
        String snapshot;
        synchronized (lock) {
            if (clientHandle == 0) {
                throw new IllegalStateException("手环协议会话尚未建立");
            }
            snapshot = NativeCore.nativeModuleInstall(clientHandle, packageBytes);
            lastModuleJson = snapshot;
            drainNativeWritesLocked();
            scheduleCaptureTickLocked();
        }
        publishModule(snapshot);
        schedulePumpWrites();
        return snapshot;
    }

    String fileUpload(String path, byte[] data) {
        String snapshot;
        synchronized (lock) {
            if (clientHandle == 0) {
                throw new IllegalStateException("手环协议会话尚未建立");
            }
            snapshot = NativeCore.nativeFileUpload(clientHandle, path, data);
            lastModuleJson = snapshot;
            drainNativeWritesLocked();
            scheduleCaptureTickLocked();
        }
        publishModule(snapshot);
        schedulePumpWrites();
        return snapshot;
    }

    String watchfaceInstall(
            String fileName,
            String idOverride,
            long versionCode,
            boolean forceOverwrite,
            byte[] data) {
        String snapshot;
        synchronized (lock) {
            if (clientHandle == 0) {
                throw new IllegalStateException("手环协议会话尚未建立");
            }
            snapshot = NativeCore.nativeWatchfaceInstall(
                    clientHandle, fileName, idOverride, versionCode, forceOverwrite, data);
            lastDeviceJson = snapshot;
            drainNativeWritesLocked();
            scheduleCaptureTickLocked();
        }
        publishDevice(snapshot);
        schedulePumpWrites();
        return snapshot;
    }

    void addDeviceListener(DeviceListener listener) {
        synchronized (lock) {
            deviceListeners.add(listener);
        }
        String snapshot = deviceSnapshotJson();
        if (snapshot != null) {
            publishDevice(snapshot);
        }
    }

    void removeDeviceListener(DeviceListener listener) {
        synchronized (lock) {
            deviceListeners.remove(listener);
        }
    }

    String deviceSnapshotJson() {
        synchronized (lock) {
            if (clientHandle == 0) {
                return null;
            }
            return NativeCore.nativeDeviceSnapshot(clientHandle);
        }
    }

    String deviceAction(String actionJson) {
        String snapshot;
        synchronized (lock) {
            if (clientHandle == 0) {
                throw new IllegalStateException("手环协议会话尚未建立");
            }
            snapshot = NativeCore.nativeDeviceAction(clientHandle, actionJson);
            lastDeviceJson = snapshot;
            drainNativeWritesLocked();
            scheduleCaptureTickLocked();
        }
        publishDevice(snapshot);
        schedulePumpWrites();
        return snapshot;
    }

    String captureSnapshotJson() {
        synchronized (lock) {
            if (clientHandle == 0) {
                return null;
            }
            return NativeCore.nativeCaptureSnapshot(clientHandle);
        }
    }

    String flushRelayHealth(long relayHandle) {
        synchronized (lock) {
            if (clientHandle == 0) return null;
            return NativeCore.nativeRelayFlushHealth(clientHandle, relayHandle);
        }
    }

    String captureConfigure(String configJson) {
        String snapshot;
        Boolean persistLocal = null;
        try {
            JSONObject patch = new JSONObject(configJson);
            if (patch.has("persistLocal")) {
                persistLocal = patch.optBoolean("persistLocal", true);
            }
        } catch (JSONException ignored) {
            persistLocal = null;
        }
        synchronized (lock) {
            if (clientHandle == 0) {
                throw new IllegalStateException("手环协议会话尚未建立");
            }
            snapshot = NativeCore.nativeCaptureConfigure(clientHandle, configJson);
            lastCaptureJson = snapshot;
            if (persistLocal != null) {
                preferences.edit()
                        .putBoolean(PREF_CAPTURE_PERSIST_LOCAL, persistLocal)
                        .apply();
            }
        }
        publishCapture(snapshot);
        return snapshot;
    }

    String captureAction(String action, String argsJson) {
        Snapshot current;
        String snapshot;
        BluetoothGatt linkTarget = null;
        String actionName = action == null ? "" : action.trim();
        boolean startingAudio = false;
        synchronized (lock) {
            if (clientHandle == 0) {
                throw new IllegalStateException("手环协议会话尚未建立");
            }
            snapshot = NativeCore.nativeCaptureAction(clientHandle, action, argsJson);
            if (snapshot == null || snapshot.contains("\"ok\":false")) {
                throw new IllegalArgumentException(
                        snapshot == null ? "采集动作失败" : snapshot);
            }
            lastCaptureJson = snapshot;
            drainNativeWritesLocked();
            scheduleCaptureTickLocked();
            if ("audio_start".equals(actionName)) {
                audioRequested = true;
                audioRequestedAtMs = SystemClock.elapsedRealtime();
                if ("idle".equals(audioModuleState)) {
                    audioModuleState = "starting";
                }
                startLinkKeeperLocked();
                linkTarget = gatt;
                startingAudio = true;
            } else if ("audio_stop".equals(actionName)) {
                audioRequested = false;
                stopLinkKeeperLocked();
                linkTarget = gatt;
            }
            current = snapshotLocked();
        }
        if (linkTarget != null) {
            if (startingAudio) {
                requestHighPriority(linkTarget);
            } else {
                requestBalancedLink(linkTarget);
            }
        }
        publish(current);
        publishCapture(snapshot);
        schedulePumpWrites();
        return snapshot;
    }

    byte[] captureExport(int captureId, String format) {
        synchronized (lock) {
            if (clientHandle == 0) {
                throw new IllegalStateException("手环协议会话尚未建立");
            }
            return NativeCore.nativeCaptureExport(clientHandle, captureId, format);
        }
    }

    private static String normalizeStoredText(String raw) {
        if (raw == null) {
            return null;
        }
        String trimmed = raw.trim();
        return trimmed.isEmpty() ? null : trimmed;
    }

    private boolean matchesRememberedDeviceLocked(String address, String name) {
        if (rememberedAddress != null && rememberedAddress.equalsIgnoreCase(address)) {
            return true;
        }
        if (rememberedName == null || rememberedName.isEmpty()) {
            return false;
        }
        String candidate = name == null ? "" : name.trim();
        return !candidate.isEmpty() && rememberedName.equalsIgnoreCase(candidate);
    }

    private boolean sendTimeSyncLocked() {
        if (clientHandle == 0) {
            return false;
        }
        try {
            Instant now = Instant.now();
            ZoneId zone = ZoneId.systemDefault();
            ZoneRules rules = zone.getRules();
            ZonedDateTime local = now.atZone(zone);
            ZoneOffset standard = rules.getStandardOffset(now);
            long dstSeconds = rules.getDaylightSavings(now).getSeconds();
            int offsetBlocks = (int) Math.round(standard.getTotalSeconds() / 900.0);
            int dstBlocks = (int) Math.round(dstSeconds / 900.0);
            boolean use24Hour = DateFormat.is24HourFormat(appContext);
            int sequence = NativeCore.nativeClientSendTimeSync(
                    clientHandle,
                    local.getYear(),
                    local.getMonthValue(),
                    local.getDayOfMonth(),
                    local.getHour(),
                    local.getMinute(),
                    local.getSecond(),
                    local.getNano() / 1_000_000,
                    offsetBlocks,
                    dstBlocks,
                    zone.getId(),
                    !use24Hour);
            if (sequence < 0) {
                Log.w(LOG_TAG, "time sync enqueue failed");
                return false;
            }
            Log.i(
                    LOG_TAG,
                    "time sync queued seq=" + (sequence & 0xff)
                            + " local=" + local
                            + " zone=" + zone.getId()
                            + " offsetBlocks=" + offsetBlocks
                            + " dstBlocks=" + dstBlocks);
            return true;
        } catch (RuntimeException error) {
            Log.w(LOG_TAG, "time sync failed", error);
            return false;
        }
    }

    private void rememberConnectedDeviceLocked() {
        String address = normalizeStoredText(connectedAddress);
        if (address == null) {
            return;
        }
        String name = normalizeStoredText(connectedName);
        if (name == null || name.equalsIgnoreCase(address) || "未命名设备".equals(name)) {
            SeenDevice seen = devices.get(address);
            if (seen != null) {
                name = normalizeStoredText(seen.name);
            }
        }
        if (name != null && (name.equalsIgnoreCase(address) || "未命名设备".equals(name))) {
            name = null;
        }
        String previousName = rememberedName == null ? "" : rememberedName;
        String nextName = name == null ? "" : name;
        if (address.equalsIgnoreCase(rememberedAddress == null ? "" : rememberedAddress)
                && nextName.equals(previousName)) {
            return;
        }
        rememberedAddress = address;
        rememberedName = name;
        SharedPreferences.Editor editor = preferences.edit()
                .putString(PREF_REMEMBERED_ADDRESS, address);
        if (name == null) {
            editor.remove(PREF_REMEMBERED_NAME);
        } else {
            editor.putString(PREF_REMEMBERED_NAME, name);
        }
        editor.apply();
        Log.i(LOG_TAG, "remembered device for auto connect: " + address
                + (name == null ? "" : " (" + name + ")"));
    }

    private static String normalizeAuthKey(String raw) {
        if (raw == null) {
            return null;
        }
        String value = raw.trim();
        if (value.startsWith("0x") || value.startsWith("0X")) {
            value = value.substring(2);
        }
        if (value.length() != 32) {
            return null;
        }
        for (int index = 0; index < value.length(); index++) {
            char current = value.charAt(index);
            boolean digit = current >= '0' && current <= '9';
            boolean lower = current >= 'a' && current <= 'f';
            boolean upper = current >= 'A' && current <= 'F';
            if (!digit && !lower && !upper) {
                return null;
            }
        }
        return value.toLowerCase(Locale.ROOT);
    }

    void addListener(Listener listener) {
        Snapshot current;
        synchronized (lock) {
            listeners.add(listener);
            current = snapshotLocked();
        }
        listener.onStateChanged(current);
    }

    void removeListener(Listener listener) {
        synchronized (lock) {
            listeners.remove(listener);
        }
    }

    boolean beginForegroundSession() {
        synchronized (lock) {
            if (autoConnectHandled) {
                return false;
            }
            autoConnectHandled = true;
            return true;
        }
    }

    void endForegroundSession(boolean changingConfigurations) {
        if (changingConfigurations) {
            return;
        }
        synchronized (lock) {
            autoConnectHandled = false;
        }
    }

    boolean canAutoConnect() {
        synchronized (lock) {
            if (rememberedAddress == null || rememberedAddress.isEmpty()) {
                return false;
            }
            if (gatt != null || scanning) {
                return false;
            }
            return !"connecting".equals(connectionState)
                    && !"discovering".equals(connectionState);
        }
    }

    boolean startAutoConnect(Context context) {
        if (!BlePermissions.requiredGranted(context)) {
            return false;
        }
        synchronized (lock) {
            if (rememberedAddress == null || rememberedAddress.isEmpty()) {
                return false;
            }
            if (gatt != null || scanning) {
                return false;
            }
            if ("connecting".equals(connectionState)
                    || "discovering".equals(connectionState)) {
                return false;
            }
            autoReconnectPending = true;
        }
        if (!startScan(context)) {
            synchronized (lock) {
                autoReconnectPending = false;
            }
            return false;
        }
        return true;
    }

    void cancelAutoConnectWatch() {
        synchronized (lock) {
            autoReconnectPending = false;
        }
    }

    boolean startScan(Context context) {
        if (!BlePermissions.requiredGranted(context)) {
            updateState("error", "缺少蓝牙扫描/连接权限", null, null, 0);
            return false;
        }

        Snapshot current;
        synchronized (lock) {
            if (adapter == null) {
                message = "设备不支持蓝牙";
                current = snapshotLocked();
            } else if (!adapterEnabledLocked()) {
                message = "蓝牙未开启";
                connectionState = "error";
                current = snapshotLocked();
            } else {
                stopScanLocked();
                devices.clear();
                try {
                    scanner = adapter.getBluetoothLeScanner();
                } catch (SecurityException error) {
                    scanner = null;
                }
                if (scanner == null) {
                    connectionState = "error";
                    message = "无法获取 BLE 扫描器";
                    current = snapshotLocked();
                } else {
                    scanCallback = createScanCallback();
                    ScanSettings settings = new ScanSettings.Builder()
                            .setScanMode(ScanSettings.SCAN_MODE_LOW_LATENCY)
                            .setReportDelay(0)
                            .build();
                    try {
                        scanner.startScan(null, settings, scanCallback);
                        scanning = true;
                        message = "正在扫描附近的 BLE 设备";
                        current = snapshotLocked();
                    } catch (SecurityException error) {
                        scanner = null;
                        scanCallback = null;
                        connectionState = "error";
                        message = "蓝牙扫描权限被拒绝";
                        current = snapshotLocked();
                    }
                }
            }
        }
        publish(current);
        return current.scanning;
    }

    void stopScan() {
        Snapshot current;
        synchronized (lock) {
            autoReconnectPending = false;
            stopScanLocked();
            if ("disconnected".equals(connectionState) || "scanning".equals(connectionState)) {
                connectionState = "disconnected";
                message = "扫描已停止";
            }
            current = snapshotLocked();
        }
        publish(current);
    }

    boolean connect(String address) {
        if (!BlePermissions.requiredGranted(appContext)) {
            updateState("error", "缺少蓝牙连接权限", null, null, 0);
            return false;
        }

        synchronized (lock) {
            if (adapter == null) {
                message = "设备不支持蓝牙";
                return false;
            }
            if (!adapterEnabledLocked()) {
                connectionState = "error";
                message = "蓝牙未开启";
                return false;
            }
        }

        BluetoothDevice device;
        try {
            device = adapter.getRemoteDevice(address);
        } catch (IllegalArgumentException error) {
            updateState("error", "蓝牙地址无效", null, null, 0);
            return false;
        }

        String resolvedName = null;
        try {
            resolvedName = device.getName();
        } catch (SecurityException ignored) {
            resolvedName = null;
        }
        BluetoothGatt oldGatt;
        String name = address;
        Snapshot pending;
        synchronized (lock) {
            autoReconnectPending = false;
            stopScanLocked();
            oldGatt = gatt;
            gatt = null;
            destroyProtocolLocked();
            SeenDevice seen = devices.get(address);
            if (seen != null && seen.name != null && !seen.name.trim().isEmpty()) {
                name = seen.name.trim();
            } else if (resolvedName != null && !resolvedName.trim().isEmpty()) {
                name = resolvedName.trim();
            }
            connectionState = "connecting";
            message = "正在建立 GATT 连接";
            connectedAddress = address;
            connectedName = name;
            serviceCount = 0;
            protocolState = "connecting";
            pending = snapshotLocked();
        }
        closeGatt(oldGatt);
        publish(pending);

        BluetoothGatt created;
        try {
            created = device.connectGatt(appContext, false, gattCallback, BluetoothDevice.TRANSPORT_LE);
        } catch (SecurityException error) {
            updateState("error", "蓝牙连接权限被拒绝", null, null, 0);
            return false;
        }
        if (created == null) {
            updateState("error", "无法创建 GATT 连接", null, null, 0);
            return false;
        }

        Snapshot active;
        synchronized (lock) {
            gatt = created;
            active = snapshotLocked();
        }
        publish(active);
        return true;
    }

    void disconnect() {
        BluetoothGatt currentGatt;
        Snapshot current;
        synchronized (lock) {
            autoReconnectPending = false;
            stopScanLocked();
            currentGatt = gatt;
            gatt = null;
            destroyProtocolLocked();
            connectionState = "disconnected";
            message = "已断开";
            connectedAddress = null;
            connectedName = null;
            serviceCount = 0;
            current = snapshotLocked();
        }
        closeGatt(currentGatt);
        publish(current);
    }

    boolean hasActiveWork() {
        synchronized (lock) {
            return scanning || gatt != null || "connecting".equals(connectionState)
                    || "discovering".equals(connectionState);
        }
    }

    void shutdown() {
        BluetoothGatt currentGatt;
        synchronized (lock) {
            autoReconnectPending = false;
            stopScanLocked();
            currentGatt = gatt;
            gatt = null;
            destroyProtocolLocked();
            scanning = false;
            if (!"disconnected".equals(connectionState)) {
                connectionState = "disconnected";
                message = "服务已停止";
            }
        }
        closeGatt(currentGatt);
    }

    private ScanCallback createScanCallback() {
        return new ScanCallback() {
            @Override
            public void onScanResult(int callbackType, ScanResult result) {
                BluetoothDevice device = result.getDevice();
                if (device == null) {
                    return;
                }
                String address = device.getAddress();
                String name = null;
                if (result.getScanRecord() != null) {
                    name = result.getScanRecord().getDeviceName();
                }
                if (name == null || name.trim().isEmpty()) {
                    try {
                        name = device.getName();
                    } catch (SecurityException ignored) {
                        name = null;
                    }
                }

                long now = SystemClock.elapsedRealtime();
                String autoConnectAddress = null;
                synchronized (lock) {
                    SeenDevice seen = devices.get(address);
                    if (seen == null) {
                        seen = new SeenDevice(address, name, result.getRssi(), now);
                        devices.put(address, seen);
                    } else {
                        if (name != null && !name.trim().isEmpty()) {
                            seen.name = name;
                        }
                        seen.rssi = result.getRssi();
                        seen.seenAtMs = now;
                    }
                    if (autoReconnectPending && matchesRememberedDeviceLocked(address, seen.name)) {
                        autoReconnectPending = false;
                        autoConnectAddress = address;
                    }
                }
                if (autoConnectAddress != null) {
                    Log.i(LOG_TAG, "auto connect matched remembered device " + autoConnectAddress);
                    connect(autoConnectAddress);
                } else {
                    schedulePublish();
                }
            }

            @Override
            public void onScanFailed(int errorCode) {
                synchronized (lock) {
                    autoReconnectPending = false;
                }
                updateState("error", "BLE 扫描失败，错误码 " + errorCode, null, null, 0);
            }
        };
    }

    private final BroadcastReceiver bondStateReceiver = new BroadcastReceiver() {
        @Override
        public void onReceive(Context context, Intent intent) {
            if (intent == null || !BluetoothDevice.ACTION_BOND_STATE_CHANGED.equals(intent.getAction())) {
                return;
            }
            BluetoothDevice device;
            if (Build.VERSION.SDK_INT >= 33) {
                device = intent.getParcelableExtra(BluetoothDevice.EXTRA_DEVICE, BluetoothDevice.class);
            } else {
                @SuppressWarnings("deprecation")
                BluetoothDevice legacy = intent.getParcelableExtra(BluetoothDevice.EXTRA_DEVICE);
                device = legacy;
            }
            int state = intent.getIntExtra(
                    BluetoothDevice.EXTRA_BOND_STATE, BluetoothDevice.BOND_NONE);
            int previous = intent.getIntExtra(
                    BluetoothDevice.EXTRA_PREVIOUS_BOND_STATE, BluetoothDevice.BOND_NONE);
            Log.i(LOG_TAG, "bond state changed prev=" + previous + " state=" + state);

            boolean start = false;
            Snapshot current;
            synchronized (lock) {
                if (gatt == null || device == null) {
                    return;
                }
                String target;
                String active;
                try {
                    target = device.getAddress();
                    active = gatt.getDevice().getAddress();
                } catch (SecurityException error) {
                    target = null;
                    active = null;
                }
                if (target == null || active == null || !target.equalsIgnoreCase(active)) {
                    return;
                }
                if (state == BluetoothDevice.BOND_BONDED) {
                    waitingForBond = false;
                    if (clientHandle == 0 && "bonding".equals(protocolState)) {
                        start = true;
                    }
                } else if (state == BluetoothDevice.BOND_NONE && waitingForBond) {
                    waitingForBond = false;
                    connectionState = "error";
                    protocolState = "bond_failed";
                    message = "系统蓝牙配对失败，请重新连接";
                }
                current = snapshotLocked();
            }
            publish(current);
            if (start) {
                startProtocolSession();
            }
        }
    };

    private final BluetoothGattCallback gattCallback = new BluetoothGattCallback() {
        @Override
        public void onConnectionStateChange(BluetoothGatt callbackGatt, int status, int newState) {
            boolean stale;
            boolean connected = false;
            Snapshot current = null;
            synchronized (lock) {
                stale = callbackGatt != gatt;
                if (!stale) {
                    if (newState == BluetoothProfile.STATE_CONNECTED) {
                        connected = true;
                        connectionState = "discovering";
                        message = "GATT 已连接，正在发现服务";
                        current = snapshotLocked();
                    } else if (newState == BluetoothProfile.STATE_DISCONNECTED) {
                        gatt = null;
                        destroyProtocolLocked();
                        connectionState = "disconnected";
                        message = status == BluetoothGatt.GATT_SUCCESS
                                ? "连接已断开"
                                : "连接断开，GATT 状态 " + status;
                        connectedAddress = null;
                        connectedName = null;
                        serviceCount = 0;
                        current = snapshotLocked();
                    }
                }
            }

            if (stale) {
                closeGatt(callbackGatt);
                return;
            }
            if (current != null) {
                publish(current);
            }
            if (connected) {
                requestLowLatencyLink(callbackGatt);
                boolean started;
                try {
                    started = callbackGatt.discoverServices();
                } catch (SecurityException error) {
                    started = false;
                }
                if (!started) {
                    updateState("error", "GATT 已连接，但无法开始发现服务", connectedAddress, connectedName, 0);
                }
            }
        }

        @Override
        public void onServicesDiscovered(BluetoothGatt callbackGatt, int status) {
            Snapshot current = null;
            boolean requestMtu = false;
            boolean startNotifications = false;
            synchronized (lock) {
                if (callbackGatt != gatt) {
                    return;
                }
                if (status == BluetoothGatt.GATT_SUCCESS) {
                    serviceCount = callbackGatt.getServices().size();
                    connectionState = "connected";
                    discoverXiaomiCharacteristicsLocked(callbackGatt);
                    if (writeCharacteristic == null || notifyCharacteristic == null
                            || serviceCharacteristic == null) {
                        connectionState = "error";
                        protocolState = "unsupported";
                        message = "GATT 已连接，但没有找到小米协议特征值（fe95 / 005f / 005e / 0050）";
                    } else {
                        protocolState = "negotiating";
                        message = "已找到小米特征值，正在协商 BLE MTU";
                        requestLowLatencyLink(callbackGatt);
                        try {
                            requestMtu = callbackGatt.requestMtu(517);
                        } catch (SecurityException error) {
                            requestMtu = false;
                        }
                        if (!requestMtu) {
                            mtu = 23;
                            maxWriteLen = 20;
                            startNotifications = true;
                        } else {
                            mainHandler.postDelayed(BleHub.this::finishMtuIfPending, 2500L);
                        }
                    }
                } else {
                    connectionState = "error";
                    message = "服务发现失败，GATT 状态 " + status;
                }
                current = snapshotLocked();
            }
            publish(current);
            if (startNotifications) {
                beginNotificationSetup();
            }
        }

        @Override
        public void onMtuChanged(BluetoothGatt callbackGatt, int nextMtu, int status) {
            boolean ready = false;
            synchronized (lock) {
                if (callbackGatt != gatt) {
                    return;
                }
                if (!"negotiating".equals(protocolState)) {
                    return;
                }
                if (status == BluetoothGatt.GATT_SUCCESS) {
                    mtu = Math.max(23, nextMtu);
                    // Android BluetoothGatt.writeCharacteristic 会在原生层强制校验
                    // 单个 attribute value 不能超过 512 字节，即使协商 MTU=517 后
                    // 理论 ATT payload 是 514，也必须按 512 切包，否则大块传输
                    // （例如模块 ELF 上传）会直接抛 IllegalArgumentException 崩溃。
                    maxWriteLen = Math.max(20, Math.min(512, mtu - 3));
                } else {
                    mtu = 23;
                    maxWriteLen = 20;
                }
                message = "BLE MTU " + mtu + "，单次写入上限 " + maxWriteLen + " 字节";
                ready = true;
            }
            publish(snapshot());
            if (ready) {
                beginNotificationSetup();
            }
        }

        @Override
        @SuppressWarnings("deprecation")
        public void onDescriptorWrite(
                BluetoothGatt callbackGatt,
                BluetoothGattDescriptor descriptor,
                int status) {
            if (!CCCD_UUID.equals(descriptor.getUuid())) {
                return;
            }
            boolean ready = false;
            synchronized (lock) {
                if (callbackGatt != gatt) {
                    return;
                }
                if (status != BluetoothGatt.GATT_SUCCESS) {
                    connectionState = "error";
                    protocolState = "notify_failed";
                    message = "启用小米通知失败，GATT 状态 " + status;
                } else {
                    notificationsReady = true;
                    protocolState = "probing";
                    message = "通知已启用，准备启动独立协议会话";
                    ready = true;
                }
            }
            publish(snapshot());
            if (ready) {
                probeServiceCharacteristic();
            }
        }

        @Override
        @SuppressWarnings("deprecation")
        public void onCharacteristicRead(
                BluetoothGatt callbackGatt,
                BluetoothGattCharacteristic characteristic,
                int status) {
            if (Build.VERSION.SDK_INT < 33) {
                handleServiceRead(callbackGatt, characteristic);
            }
        }

        @Override
        public void onCharacteristicRead(
                BluetoothGatt callbackGatt,
                BluetoothGattCharacteristic characteristic,
                byte[] value,
                int status) {
            handleServiceRead(callbackGatt, characteristic);
        }

        private void handleServiceRead(
                BluetoothGatt callbackGatt,
                BluetoothGattCharacteristic characteristic) {
            boolean start = false;
            synchronized (lock) {
                if (callbackGatt != gatt || !protocolProbePending
                        || serviceCharacteristic == null
                        || !serviceCharacteristic.getUuid().equals(characteristic.getUuid())) {
                    return;
                }
                protocolProbePending = false;
                start = true;
            }
            if (start) {
                startProtocolSession();
            }
        }

        @Override
        public void onCharacteristicWrite(
                BluetoothGatt callbackGatt,
                BluetoothGattCharacteristic characteristic,
                int status) {
            synchronized (lock) {
                if (callbackGatt != gatt || writeCharacteristic == null
                        || !writeCharacteristic.getUuid().equals(characteristic.getUuid())) {
                    return;
                }
                writeInFlight = false;
                if (status == BluetoothGatt.GATT_SUCCESS) {
                    writeFailures = 0;
                    inFlightWrite = null;
                } else if (inFlightWrite != null && writeFailures < 5) {
                    writeQueue.addFirst(inFlightWrite);
                    inFlightWrite = null;
                    writeFailures++;
                } else {
                    protocolState = "write_failed";
                    message = "向小米设备写入失败，GATT 状态 " + status;
                    inFlightWrite = null;
                }
            }
            pumpWritesNow();
        }

        @Override
        @SuppressWarnings("deprecation")
        public void onCharacteristicChanged(
                BluetoothGatt callbackGatt,
                BluetoothGattCharacteristic characteristic) {
            if (Build.VERSION.SDK_INT < 33) {
                handleNotification(callbackGatt, characteristic, characteristic.getValue());
            }
        }

        @Override
        public void onCharacteristicChanged(
                BluetoothGatt callbackGatt,
                BluetoothGattCharacteristic characteristic,
                byte[] value) {
            handleNotification(callbackGatt, characteristic, value);
        }
    };

    private void discoverXiaomiCharacteristicsLocked(BluetoothGatt callbackGatt) {
        writeCharacteristic = null;
        notifyCharacteristic = null;
        serviceCharacteristic = null;
        for (BluetoothGattService service : callbackGatt.getServices()) {
            String serviceUuid = service.getUuid().toString().toLowerCase(Locale.ROOT);
            if (!serviceUuid.contains("fe95")) {
                continue;
            }
            for (BluetoothGattCharacteristic characteristic : service.getCharacteristics()) {
                String characteristicUuid =
                        characteristic.getUuid().toString().toLowerCase(Locale.ROOT);
                if (characteristicUuid.contains("005f")) {
                    writeCharacteristic = characteristic;
                } else if (characteristicUuid.contains("005e")) {
                    notifyCharacteristic = characteristic;
                } else if (characteristicUuid.contains("0050")) {
                    serviceCharacteristic = characteristic;
                }
            }
        }
    }

    private void beginNotificationSetup() {
        boolean startWithoutDescriptor = false;
        Snapshot current = null;
        synchronized (lock) {
            if (gatt == null || notifyCharacteristic == null || notificationsReady) {
                return;
            }
            try {
                boolean notificationSet =
                        gatt.setCharacteristicNotification(notifyCharacteristic, true);
                if (!notificationSet) {
                    connectionState = "error";
                    protocolState = "notify_failed";
                    message = "系统拒绝启用小米通知特征值";
                } else {
                    BluetoothGattDescriptor descriptor =
                            notifyCharacteristic.getDescriptor(CCCD_UUID);
                    if (descriptor == null) {
                        protocolState = "probing";
                        message = "通知已启用（未发现 CCCD），准备启动协议会话";
                        notificationsReady = true;
                        startWithoutDescriptor = true;
                    } else {
                        boolean writeStarted;
                        if (Build.VERSION.SDK_INT >= 33) {
                            writeStarted = gatt.writeDescriptor(
                                    descriptor,
                                    BluetoothGattDescriptor.ENABLE_NOTIFICATION_VALUE)
                                    == BluetoothStatusCodes.SUCCESS;
                        } else {
                            descriptor.setValue(
                                    BluetoothGattDescriptor.ENABLE_NOTIFICATION_VALUE);
                            writeStarted = gatt.writeDescriptor(descriptor);
                        }
                        if (!writeStarted) {
                            connectionState = "error";
                            protocolState = "notify_failed";
                            message = "无法写入小米通知的 CCCD";
                        } else {
                            protocolState = "notify";
                            message = "正在启用小米通知";
                            mainHandler.postDelayed(this::finishNotifySetupIfPending, 2500L);
                        }
                    }
                }
            } catch (SecurityException error) {
                connectionState = "error";
                protocolState = "notify_failed";
                message = "启用小米通知需要蓝牙连接权限";
            }
            current = snapshotLocked();
        }
        publish(current);
        if (startWithoutDescriptor) {
            probeServiceCharacteristic();
        }
    }

    private void finishMtuIfPending() {
        boolean ready = false;
        synchronized (lock) {
            if (gatt != null && "negotiating".equals(protocolState)) {
                mtu = 23;
                maxWriteLen = 20;
                protocolState = "notify";
                message = "未收到 MTU 回调，按默认 MTU 23 继续";
                ready = true;
            }
        }
        if (ready) {
            beginNotificationSetup();
        }
    }

    private void finishNotifySetupIfPending() {
        boolean ready = false;
        synchronized (lock) {
            if (gatt != null && !notificationsReady && "notify".equals(protocolState)) {
                notificationsReady = true;
                protocolState = "probing";
                message = "未收到 CCCD 回调，按已启用通知继续";
                ready = true;
            }
        }
        if (ready) {
            probeServiceCharacteristic();
        }
    }

    private void probeServiceCharacteristic() {
        boolean startNow = false;
        synchronized (lock) {
            if (gatt == null) {
                return;
            }
            if (serviceCharacteristic == null) {
                startNow = true;
            } else {
                try {
                    boolean started = gatt.readCharacteristic(serviceCharacteristic);
                    if (started) {
                        protocolProbePending = true;
                    } else {
                        startNow = true;
                    }
                } catch (SecurityException error) {
                    startNow = true;
                }
            }
        }
        if (startNow) {
            startProtocolSession();
            return;
        }
        mainHandler.postDelayed(this::finishProbeIfPending, 2500L);
    }

    private void finishProbeIfPending() {
        boolean start = false;
        synchronized (lock) {
            if (protocolProbePending && gatt != null) {
                protocolProbePending = false;
                start = true;
            }
        }
        if (start) {
            startProtocolSession();
        }
    }

    private void startProtocolSession() {
        Snapshot current = null;
        synchronized (lock) {
            if (gatt == null || clientHandle != 0) {
                return;
            }
            if (authKeyHex == null || authKeyHex.isEmpty()) {
                connectionState = "connected";
                protocolState = "need_auth_key";
                message = "GATT 已连接；请先配置 AuthKey 后重新连接";
                current = snapshotLocked();
            } else {
                int bondState = BluetoothDevice.BOND_NONE;
                try {
                    bondState = gatt.getDevice().getBondState();
                } catch (SecurityException ignored) {
                    bondState = BluetoothDevice.BOND_NONE;
                }
                if (bondState != BluetoothDevice.BOND_BONDED) {
                    if (waitingForBond || bondState == BluetoothDevice.BOND_BONDING) {
                        waitingForBond = true;
                        protocolState = "bonding";
                        message = "等待系统蓝牙配对确认";
                    } else {
                        waitingForBond = true;
                        protocolState = "bonding";
                        message = "正在发起系统蓝牙配对，请在弹窗中确认";
                        boolean started = false;
                        try {
                            started = gatt.getDevice().createBond();
                        } catch (SecurityException ignored) {
                            started = false;
                        }
                        if (!started) {
                            waitingForBond = false;
                            connectionState = "error";
                            protocolState = "bond_failed";
                            message = "无法发起系统蓝牙配对，请重试连接";
                        }
                    }
                    current = snapshotLocked();
                    publish(current);
                    return;
                }
                byte[] phoneNonce = new byte[16];
                secureRandom.nextBytes(phoneNonce);
                try {
                    File storageDir = new File(appContext.getFilesDir(), "kairo-node");
                    // 注意：forceAndroid 必须保持 false（协议侧按 iOS 主机上报）。
                    // 实测改为 true 后，认证完成发送 Canopus 帧会被手环立刻断开连接；
                    // 这不是调试开关，除非确认固件侧行为已变化，否则不要改。
                    clientHandle = NativeCore.nativeCreateClientWithStorage(
                            authKeyHex,
                            phoneNonce,
                            maxWriteLen,
                            false,
                            storageDir.getAbsolutePath());
                    boolean persistLocal =
                            preferences.getBoolean(PREF_CAPTURE_PERSIST_LOCAL, true);
                    String restored = NativeCore.nativeCaptureConfigure(
                            clientHandle,
                            "{\"persistLocal\":" + persistLocal + "}");
                    lastCaptureJson = restored;
                } catch (RuntimeException error) {
                    clientHandle = 0;
                    protocolState = "init_failed";
                    message = "无法创建独立协议会话：" + error.getMessage();
                }
                if (clientHandle == 0) {
                    connectionState = "error";
                    protocolState = "init_failed";
                    if (message == null || message.isEmpty()) {
                        message = "无法创建独立协议会话";
                    }
                } else {
                    protocolState = "handshake";
                    message = "L1/SAR 握手中，随后进行小米穿戴认证";
                    drainNativeWritesLocked();
                    scheduleProtocolTickLocked();
                    scheduleCaptureTickLocked();
                }
                current = snapshotLocked();
            }
        }
        publish(current);
        schedulePumpWrites();
    }

    private void destroyProtocolLocked() {
        if (clientHandle != 0) {
            try {
                NativeCore.nativeDestroyClient(clientHandle);
            } catch (RuntimeException ignored) {
                // The service may already be tearing down the native library.
            }
            clientHandle = 0;
        }
        protocolHandler.removeCallbacks(protocolTick);
        protocolTickScheduled = false;
        protocolTickDueElapsed = -1L;
        captureHandler.removeCallbacks(captureTick);
        captureTickScheduled = false;
        captureHandler.removeCallbacks(audioTick);
        audioTickScheduled = false;
        audioHandler.removeCallbacks(audioProcess);
        audioProcessScheduled = false;
        stopLinkKeeperLocked();
        lastCaptureJson = null;
        lastModuleJson = null;
        lastDeviceJson = null;
        resetAudioLocked();
        writeQueue.clear();
        writeInFlight = false;
        inFlightWrite = null;
        writeFailures = 0;
        writeCharacteristic = null;
        notifyCharacteristic = null;
        serviceCharacteristic = null;
        notificationsReady = false;
        protocolProbePending = false;
        waitingForBond = false;
        protocolState = "disconnected";
        handshakeComplete = false;
        authenticated = false;
        canopusPackets = 0;
        mtu = 23;
        maxWriteLen = 20;
    }

    private void scheduleProtocolTickLocked() {
        if (clientHandle == 0) {
            if (protocolTickScheduled) {
                protocolHandler.removeCallbacks(protocolTick);
                protocolTickScheduled = false;
                protocolTickDueElapsed = -1L;
            }
            return;
        }
        long dueInMs;
        try {
            dueInMs = NativeCore.nativeClientNextTickInMs(clientHandle);
        } catch (RuntimeException error) {
            dueInMs = -1L;
        }
        if (dueInMs < 0) {
            if (protocolTickScheduled) {
                protocolHandler.removeCallbacks(protocolTick);
                protocolTickScheduled = false;
                protocolTickDueElapsed = -1L;
            }
            return;
        }
        long delay = Math.min(Math.max(dueInMs, 0L), PROTOCOL_TICK_MAX_MS);
        long dueAt = SystemClock.uptimeMillis() + delay;
        if (protocolTickScheduled && protocolTickDueElapsed <= dueAt) {
            return;
        }
        if (protocolTickScheduled) {
            protocolHandler.removeCallbacks(protocolTick);
        }
        protocolTickScheduled = true;
        protocolTickDueElapsed = dueAt;
        protocolHandler.postDelayed(protocolTick, delay);
    }

    private void scheduleCaptureTickLocked() {
        scheduleAudioTickLocked();
        if (clientHandle == 0 || captureTickScheduled) {
            return;
        }
        captureTickScheduled = true;
        captureHandler.postDelayed(captureTick, CAPTURE_TICK_MS);
    }

    private void scheduleAudioTickLocked() {
        if (clientHandle == 0 || audioTickScheduled) {
            return;
        }
        audioTickScheduled = true;
        captureHandler.postDelayed(audioTick, AUDIO_TICK_MS);
    }

    private void scheduleAudioProcessLocked() {
        if (audioProcessScheduled) {
            return;
        }
        audioProcessScheduled = true;
        audioHandler.post(audioProcess);
    }

    private void startLinkKeeperLocked() {
        if (!linkKeeperScheduled && gatt != null
                && (audioRequested || audioActive)) {
            linkKeeperScheduled = true;
            mainHandler.postDelayed(linkKeeper, AUDIO_LINK_KEEPER_MS);
        }
    }

    private void stopLinkKeeperLocked() {
        if (linkKeeperScheduled) {
            mainHandler.removeCallbacks(linkKeeper);
            linkKeeperScheduled = false;
        }
    }

    private boolean drainNativeWritesLocked() {
        if (clientHandle == 0) {
            return false;
        }
        boolean queuedAny = false;
        for (int count = 0; count < 512; count++) {
            byte[] chunk;
            try {
                chunk = NativeCore.nativeClientPopWrite(clientHandle);
            } catch (RuntimeException error) {
                protocolState = "write_failed";
                message = "读取核心输出失败：" + error.getMessage();
                return true;
            }
            if (chunk == null) {
                break;
            }
            writeQueue.addLast(chunk);
            queuedAny = true;
        }
        if (queuedAny) {
            scheduleProtocolTickLocked();
        }
        return queuedAny;
    }

    private void handleNotification(
            BluetoothGatt callbackGatt,
            BluetoothGattCharacteristic characteristic,
            byte[] value) {
        Snapshot current = null;
        boolean pumpNow = false;
        synchronized (lock) {
            if (callbackGatt != gatt || notifyCharacteristic == null
                    || !notifyCharacteristic.getUuid().equals(characteristic.getUuid())
                    || clientHandle == 0) {
                return;
            }
            try {
                String events = NativeCore.nativeClientFeed(clientHandle, value);
                handleProtocolEventsLocked(events);
                boolean drained = drainNativeWritesLocked();
                boolean eventChanged = events != null && !events.isEmpty();
                if (eventChanged || drained) {
                    current = snapshotLocked();
                }
                pumpNow = drained;
            } catch (RuntimeException error) {
                protocolState = "feed_failed";
                message = "协议核心处理通知失败：" + error.getMessage();
                current = snapshotLocked();
                pumpNow = true;
            }
        }
        if (current != null) {
            publish(current);
        }
        if (pumpNow) {
            pumpWritesNow();
        }
    }

    private void handleProtocolEventsLocked(String events) {
        if (events == null || events.isEmpty()) {
            return;
        }
        for (String line : events.split("\\n")) {
            if (line.isEmpty()) {
                continue;
            }
            if (line.startsWith("debug:") || line.startsWith("error:")) {
                Log.i(LOG_TAG, line);
            }
            if ("handshake".equals(line)) {
                handshakeComplete = true;
                protocolState = "auth";
                message = "L1/SAR 握手完成，正在执行小米穿戴认证";
            } else if ("authenticated".equals(line)) {
                authenticated = true;
                protocolState = "authenticated";
                message = "小米穿戴认证完成，加密 L2 / Canopus 通道已就绪";
                rememberConnectedDeviceLocked();
                if (sendTimeSyncLocked()) {
                    message = "小米穿戴认证完成，已自动同步手机时间";
                }
            } else if ("reset".equals(line)) {
                handshakeComplete = false;
                authenticated = false;
                protocolState = "handshake";
                message = "L1/SAR 会话已重置，正在重新握手与认证";
                resetAudioLocked();
            } else if (line.startsWith("canopus_response:")) {
                String[] parts = line.split(":", 5);
                String result = parts.length > 3 ? parts[3] : "Unknown";
                message = "Canopus 响应 · request " + (parts.length > 1 ? parts[1] : "?")
                        + " · " + result;
            } else if (line.startsWith("canopus_timeout:")) {
                String[] parts = line.split(":");
                message = "Canopus 请求超时 · request "
                        + (parts.length > 1 ? parts[1] : "?");
                Log.i(LOG_TAG, line);
            } else if (line.startsWith("canopus_event:")) {
                canopusPackets++;
                message = "收到 Canopus 事件（累计 " + canopusPackets + " 个）";
                handleCanopusEventLineLocked(line);
            } else if (line.startsWith("canopus:")) {
                canopusPackets++;
                message = "已认证 · 收到 Canopus 事件（累计 " + canopusPackets + " 个）";
            } else if (line.startsWith("failed:")) {
                authenticated = false;
                protocolState = "failed";
                message = "协议失败：" + line.substring("failed:".length());
            } else if (line.startsWith("error:")) {
                authenticated = false;
                protocolState = "error";
                message = "协议错误：" + line.substring("error:".length());
            } else if (line.startsWith("account_error:")) {
                message = "小米认证返回错误：" + line.substring("account_error:".length());
            }
        }
    }

    private void schedulePumpWrites() {
        synchronized (lock) {
            if (pumpScheduled) {
                return;
            }
            pumpScheduled = true;
        }
        protocolHandler.post(() -> {
            synchronized (lock) {
                pumpScheduled = false;
            }
            pumpWritesNow();
        });
    }

    private void pumpWritesNow() {
        BluetoothGatt activeGatt;
        BluetoothGattCharacteristic activeCharacteristic;
        byte[] chunk;
        synchronized (lock) {
            if (gatt == null || writeCharacteristic == null || !notificationsReady
                    || writeInFlight || writeQueue.isEmpty()) {
                return;
            }
            activeGatt = gatt;
            activeCharacteristic = writeCharacteristic;
            chunk = writeQueue.removeFirst();
            inFlightWrite = chunk;
            writeInFlight = true;
        }

        boolean written;
        try {
            if (Build.VERSION.SDK_INT >= 33) {
                written = activeGatt.writeCharacteristic(
                        activeCharacteristic,
                        chunk,
                        BluetoothGattCharacteristic.WRITE_TYPE_NO_RESPONSE)
                        == BluetoothStatusCodes.SUCCESS;
            } else {
                activeCharacteristic.setWriteType(
                        BluetoothGattCharacteristic.WRITE_TYPE_NO_RESPONSE);
                activeCharacteristic.setValue(chunk);
                written = activeGatt.writeCharacteristic(activeCharacteristic);
            }
        } catch (SecurityException error) {
            written = false;
        } catch (IllegalArgumentException error) {
            Log.e(LOG_TAG, "write rejected len=" + chunk.length, error);
            synchronized (lock) {
                writeInFlight = false;
                inFlightWrite = null;
                writeQueue.clear();
                protocolState = "write_failed";
                message = "BLE 单包超过系统上限：" + error.getMessage();
            }
            publish(snapshot());
            return;
        }

        if (!written) {
            synchronized (lock) {
                writeInFlight = false;
                inFlightWrite = null;
                if (writeFailures < 5) {
                    writeFailures++;
                    writeQueue.addFirst(chunk);
                } else {
                    protocolState = "write_failed";
                    message = "BLE 写队列持续忙，协议写入失败";
                }
            }
            protocolHandler.postDelayed(this::schedulePumpWrites, 25L);
        }
        if (!written && Log.isLoggable(LOG_TAG, Log.DEBUG)) {
            Log.d(LOG_TAG, "write busy len=" + chunk.length);
        }
    }

    private static String hexHead(byte[] bytes, int max) {
        if (bytes == null) {
            return "null";
        }
        int limit = Math.min(bytes.length, max);
        StringBuilder builder = new StringBuilder(limit * 2 + 3);
        for (int i = 0; i < limit; i++) {
            int value = bytes[i] & 0xff;
            if (value < 0x10) {
                builder.append('0');
            }
            builder.append(Integer.toHexString(value));
        }
        if (bytes.length > max) {
            builder.append("...");
        }
        return builder.toString();
    }

    private static String abbreviateEvents(String events) {
        if (events == null) {
            return "null";
        }
        String singleLine = events.replace('\n', '|');
        if (singleLine.length() <= 400) {
            return singleLine;
        }
        return singleLine.substring(0, 400) + "...(" + singleLine.length() + ")";
    }

    private void updateState(
            String state,
            String nextMessage,
            String address,
            String name,
            int nextServiceCount) {
        Snapshot current;
        synchronized (lock) {
            connectionState = state;
            message = nextMessage;
            connectedAddress = address;
            connectedName = name;
            serviceCount = nextServiceCount;
            current = snapshotLocked();
        }
        publish(current);
    }

    private void stopScanLocked() {
        if (scanning && scanner != null && scanCallback != null) {
            try {
                scanner.stopScan(scanCallback);
            } catch (SecurityException ignored) {
                // The state still needs to become non-scanning.
            }
        }
        scanning = false;
        scanner = null;
        scanCallback = null;
    }

    private boolean adapterEnabledLocked() {
        if (adapter == null) {
            return false;
        }
        try {
            return adapter.isEnabled();
        } catch (SecurityException error) {
            return false;
        }
    }

    private Snapshot snapshotLocked() {
        List<Device> rows = new ArrayList<>();
        long now = SystemClock.elapsedRealtime();
        for (SeenDevice seen : devices.values()) {
            if (!scanning && now - seen.seenAtMs > 30_000L) {
                continue;
            }
            String name = seen.name;
            if (name == null || name.trim().isEmpty()) {
                name = "未命名设备";
            }
            rows.add(new Device(seen.address, name, seen.rssi));
        }
        Collections.sort(rows, Comparator.comparingInt((Device device) -> device.rssi).reversed());
        if (rows.size() > 24) {
            rows = new ArrayList<>(rows.subList(0, 24));
        }
        return new Snapshot(
                adapter != null,
                adapterEnabledLocked(),
                scanning,
                connectionState,
                message,
                connectedAddress,
                connectedName,
                serviceCount,
                protocolState,
                handshakeComplete,
                authenticated,
                authKeyHex != null && !authKeyHex.isEmpty(),
                authKeyHex == null || authKeyHex.length() < 4
                        ? ""
                        : authKeyHex.substring(authKeyHex.length() - 4),
                mtu,
                maxWriteLen,
                canopusPackets,
                Collections.unmodifiableList(rows));
    }

    private void publish(Snapshot snapshot) {
        List<Listener> currentListeners;
        synchronized (lock) {
            currentListeners = new ArrayList<>(listeners);
        }
        for (Listener listener : currentListeners) {
            listener.onStateChanged(snapshot);
        }
    }

    private void publishCapture(String snapshotJson) {
        List<CaptureListener> currentListeners;
        synchronized (lock) {
            currentListeners = new ArrayList<>(captureListeners);
        }
        for (CaptureListener listener : currentListeners) {
            listener.onCaptureChanged(snapshotJson);
        }
    }

    private void publishDevice(String snapshotJson) {
        List<DeviceListener> currentListeners;
        synchronized (lock) {
            currentListeners = new ArrayList<>(deviceListeners);
        }
        for (DeviceListener listener : currentListeners) {
            listener.onDeviceChanged(snapshotJson);
        }
    }

    private void publishModule(String snapshotJson) {
        List<ModuleListener> currentListeners;
        synchronized (lock) {
            currentListeners = new ArrayList<>(moduleListeners);
        }
        for (ModuleListener listener : currentListeners) {
            listener.onModuleChanged(snapshotJson);
        }
    }

    private void publishAudio(String snapshotJson) {
        List<AudioListener> currentListeners;
        synchronized (lock) {
            currentListeners = new ArrayList<>(audioListeners);
        }
        for (AudioListener listener : currentListeners) {
            listener.onAudioChanged(snapshotJson);
        }
    }

    private void handleCanopusEventLineLocked(String line) {
        String[] parts = line.split(":", 3);
        if (parts.length < 3) {
            return;
        }
        int opcode;
        try {
            opcode = Integer.parseInt(parts[1]);
        } catch (NumberFormatException ignored) {
            return;
        }
        if (opcode != AUDIO_STREAM_OPCODE) {
            return;
        }
        byte[] message = decodeHex(parts[2]);
        if (message == null || message.length < 3) {
            return;
        }
        int kind = message[0] & 0xff;
        int idLen = message[1] & 0xff;
        if (idLen <= 0 || idLen > 16 || message.length < 2 + idLen) {
            return;
        }
        String moduleId = new String(message, 2, idLen, StandardCharsets.UTF_8);
        if (!"kairo_probe".equals(moduleId)) {
            return;
        }
        int dataOffset = 2 + idLen;
        if (kind == 2) {
            handleAudioPacketLocked(message, dataOffset, message.length - dataOffset);
        } else if (kind == 1) {
            String text = new String(
                    message, dataOffset, message.length - dataOffset,
                    StandardCharsets.UTF_8);
            handleAudioTextLocked(text);
        }
    }

    private static byte[] decodeHex(String hex) {
        if (hex == null || (hex.length() & 1) != 0) {
            return null;
        }
        byte[] out = new byte[hex.length() / 2];
        for (int i = 0; i < out.length; i++) {
            int hi = Character.digit(hex.charAt(i * 2), 16);
            int lo = Character.digit(hex.charAt(i * 2 + 1), 16);
            if (hi < 0 || lo < 0) {
                return null;
            }
            out[i] = (byte) ((hi << 4) | lo);
        }
        return out;
    }

    private static int audioU16(byte[] data, int offset) {
        return (data[offset] & 0xff) | ((data[offset + 1] & 0xff) << 8);
    }

    private static int audioU32(byte[] data, int offset) {
        return (data[offset] & 0xff)
                | ((data[offset + 1] & 0xff) << 8)
                | ((data[offset + 2] & 0xff) << 16)
                | ((data[offset + 3] & 0xff) << 24);
    }

    private void handleAudioPacketLocked(byte[] message, int offset, int length) {
        if (length <= AUDIO_KAU_HEADER_BYTES
                || message[offset] != 'K'
                || message[offset + 1] != 'A'
                || message[offset + 2] != 'U'
                || message[offset + 3] != '1') {
            audioPacketsBad++;
            audioLastError = "无效的音频包（长度或 KAU1 头错误）";
            return;
        }
        int version = message[offset + 4] & 0xff;
        int codec = message[offset + 5] & 0xff;
        int frameMs = message[offset + 6] & 0xff;
        int channels = message[offset + 18] & 0xff;
        int bits = message[offset + 19] & 0xff;
        int sampleRate = audioU16(message, offset + 16);
        int frameSamples = audioU16(message, offset + 20);
        int payloadLen = audioU16(message, offset + 22);
        if (version != 1 || codec != 1 || channels != 1 || bits != 16
                || sampleRate <= 0 || frameSamples <= 0 || frameSamples > 2048
                || payloadLen <= 0 || payloadLen > AUDIO_KAU_PACKET_BYTES - AUDIO_KAU_HEADER_BYTES
                || AUDIO_KAU_HEADER_BYTES + payloadLen > length) {
            audioPacketsBad++;
            audioLastError = "不支持的音频头（codec=" + codec + "）";
            return;
        }
        int seq = audioU32(message, offset + 12);
        int streamId = audioU32(message, offset + 8);
        String streamKey = Integer.toUnsignedString(streamId);
        if (!streamKey.equals(audioStreamId)) {
            audioStreamId = streamKey;
            audioLastSeq = -1;
            pendingAudioFrames.clear();
            audioFirstPendingAtMs = 0L;
            releaseAudioTrackLocked();
            closeAudioDiagLocked();
            closeAudioSaveLocked();
        }
        if (audioTrack != null && audioSampleRate != sampleRate) {
            releaseAudioTrackLocked();
        }
        if (audioLastSeq >= 0 && Integer.compareUnsigned(seq, audioLastSeq) <= 0) {
            audioPacketsBad++;
            if (audioPacketsBad <= 3 || audioPacketsBad % 25 == 0) {
                Log.w(LOG_TAG, "audio reject stale seq=" + seq + " lastSeq=" + audioLastSeq
                        + " stream=" + streamKey);
            }
            return;
        }
        if (audioLastSeq >= 0 && Integer.compareUnsigned(seq, audioLastSeq + 1) > 0) {
            audioPacketsLost += Math.max(0, seq - audioLastSeq - 1);
        }

        int predicted = (short) audioU16(message, offset + 24);
        int stepIndex = message[offset + 26] & 0xff;
        if (stepIndex < 0 || stepIndex >= ADPCM_STEP_TABLE.length) {
            stepIndex = 0;
        }
        byte[] pcm = new byte[frameSamples * 2];
        int pcmOffset = 0;
        for (int i = 0; i < payloadLen && pcmOffset + 1 < pcm.length; i++) {
            int encoded = message[offset + AUDIO_KAU_HEADER_BYTES + i] & 0xff;
            for (int half = 0; half < 2 && pcmOffset + 1 < pcm.length; half++) {
                int nibble = (half == 0) ? (encoded & 0x0f) : ((encoded >>> 4) & 0x0f);
                int step = ADPCM_STEP_TABLE[stepIndex];
                int diff = step >> 3;
                if ((nibble & 1) != 0) diff += step >> 2;
                if ((nibble & 2) != 0) diff += step >> 1;
                if ((nibble & 4) != 0) diff += step;
                if ((nibble & 8) != 0) predicted -= diff;
                else predicted += diff;
                if (predicted > 32767) predicted = 32767;
                else if (predicted < -32768) predicted = -32768;
                stepIndex += ADPCM_INDEX_TABLE[nibble & 7];
                if (stepIndex < 0) stepIndex = 0;
                else if (stepIndex > 88) stepIndex = 88;
                pcm[pcmOffset++] = (byte) (predicted & 0xff);
                pcm[pcmOffset++] = (byte) ((predicted >> 8) & 0xff);
            }
        }
        if (pcmOffset == 0) {
            audioPacketsBad++;
            return;
        }
        if (pcmOffset < pcm.length) {
            pcm = Arrays.copyOf(pcm, pcmOffset);
        }
        saveAudioDiagLocked(message, offset, length, pcm, sampleRate);
        saveAudioRecordingLocked(pcm, sampleRate);

        audioSampleRate = sampleRate;
        audioChannels = channels;
        audioFrameMs = frameMs > 0 ? frameMs : 80;
        audioLastSeq = seq;
        long packetNow = SystemClock.elapsedRealtime();
        if (audioLastPacketAtMs > 0) {
            int gap = (int) Math.max(0L, packetNow - audioLastPacketAtMs);
            if (gap > audioMaxGapMs) {
                audioMaxGapMs = gap;
            }
        }
        audioLastPacketAtMs = packetNow;
        audioActive = true;
        audioRequested = true;
        audioRequestedAtMs = packetNow;
        audioModuleState = "recording";
        audioPacketsRx++;
        audioPacketsDecoded++;
        audioFramesDecoded += pcmOffset / 2;
        audioLastError = "";
        if (pendingAudioFrames.isEmpty()) {
            audioFirstPendingAtMs = packetNow;
        }
        if (pendingAudioFrames.size() >= AUDIO_PENDING_MAX_FRAMES) {
            pendingAudioFrames.pollFirst();
            audioPacketsDropped++;
        }
        pendingAudioFrames.offerLast(pcm);
        startLinkKeeperLocked();
        if (audioPacketsRx <= 3 || audioPacketsRx % 25 == 0) {
            Log.i(LOG_TAG, "audio rx seq=" + seq
                    + " sr=" + sampleRate
                    + " frameSamples=" + frameSamples
                    + " payload=" + payloadLen
                    + " pcmBytes=" + pcm.length
                    + " pred=" + predicted
                    + " idx=" + stepIndex
                    + " pending=" + pendingAudioFrames.size()
                    + " rx=" + audioPacketsRx
                    + " lost=" + audioPacketsLost
                    + " dropped=" + audioPacketsDropped
                    + " bad=" + audioPacketsBad
                    + " played=" + audioPacketsPlayed
                    + " shortWrites=" + audioWriteShort
                    + " zeroWrites=" + audioWriteZero
                    + " maxGapMs=" + audioMaxGapMs
                    + " diagPcmBytes=" + audioDiagPcmBytes);
        }
        scheduleAudioProcessLocked();
    }

    private void handleAudioTextLocked(String rawText) {
        String text = rawText == null ? "" : rawText.trim();
        if (text.isEmpty()) {
            return;
        }
        audioLastReply = text.length() > 480 ? text.substring(0, 480) : text;
        if (text.startsWith("AUDIO_")) {
            Log.i(LOG_TAG, "audio reply: " + audioLastReply);
            if (text.startsWith("AUDIO_STOPPED")) {
                audioRequested = false;
                stopLinkKeeperLocked();
                audioModuleState = "idle";
                audioActive = false;
                stopAudioSessionLocked();
            } else if (text.contains("state=recording") || text.contains(" audio=recording")) {
                audioModuleState = "recording";
                audioRequested = true;
                startLinkKeeperLocked();
            } else if (text.startsWith("AUDIO_STATUS")
                    || text.startsWith("AUDIO_STARTED")
                    || text.startsWith("AUDIO_ALREADY")) {
                if (text.contains("state=idle")) {
                    audioRequested = false;
                    stopLinkKeeperLocked();
                    audioModuleState = "idle";
                    audioActive = false;
                    stopAudioSessionLocked();
                }
            } else if (text.contains("audio=idle") && !audioActive) {
                audioModuleState = "idle";
            }
        } else if (text.startsWith("ERROR")
                && (audioRequested || audioActive || "starting".equals(audioModuleState))) {
            Log.w(LOG_TAG, "audio command error: " + audioLastReply);
            audioRequested = false;
            stopLinkKeeperLocked();
            audioLastError = audioLastReply;
            stopAudioSessionLocked();
        }
        if (text.startsWith("AUDIO_") || text.startsWith("PONG") || text.startsWith("PING")) {
            // Do not copy stream_id from text replies into audioStreamId here.
            // audioStreamId must change only in handleAudioPacketLocked when a
            // KAU1 packet with a new stream id arrives; otherwise a restarted
            // stream (seq starts at 0) is rejected as stale against the previous
            // stream's audioLastSeq and produces no sound.
            int value = audioTextField(text, "packets");
            if (value >= 0) {
                audioModulePackets = value;
            }
            value = audioTextField(text, "bytes");
            if (value >= 0) {
                audioModuleBytes = value;
            }
            value = audioTextField(text, "dropped");
            if (value >= 0) {
                audioModuleDropped = value;
            }
        }
    }

    private static int audioTextField(String text, String key) {
        String needle = key + "=";
        int start = text.indexOf(needle);
        if (start < 0) {
            return -1;
        }
        start += needle.length();
        int end = start;
        while (end < text.length() && Character.isDigit(text.charAt(end))) {
            end++;
        }
        if (end == start) {
            return -1;
        }
        try {
            return Integer.parseInt(text.substring(start, end));
        } catch (NumberFormatException ignored) {
            return -1;
        }
    }

    private static void putLe16(byte[] out, int offset, int value) {
        out[offset] = (byte) (value & 0xff);
        out[offset + 1] = (byte) ((value >>> 8) & 0xff);
    }

    private static void putLe32(byte[] out, int offset, int value) {
        out[offset] = (byte) (value & 0xff);
        out[offset + 1] = (byte) ((value >>> 8) & 0xff);
        out[offset + 2] = (byte) ((value >>> 16) & 0xff);
        out[offset + 3] = (byte) ((value >>> 24) & 0xff);
    }

    private void openAudioDiagLocked(int sampleRate) {
        File base = appContext.getExternalFilesDir(null);
        if (base == null) {
            base = appContext.getFilesDir();
        }
        File dir = new File(base, "audio-diag");
        if (!dir.exists() && !dir.mkdirs()) {
            audioDiagStreamKey = audioStreamId;
            return;
        }
        String tag = "audio-" + audioStreamId + "-" + (System.currentTimeMillis() / 1000L);
        File wavFile = new File(dir, tag + ".wav");
        File rawFile = new File(dir, tag + ".kau");
        try {
            FileOutputStream wav = new FileOutputStream(wavFile);
            byte[] header = new byte[44];
            header[0] = 'R';
            header[1] = 'I';
            header[2] = 'F';
            header[3] = 'F';
            header[8] = 'W';
            header[9] = 'A';
            header[10] = 'V';
            header[11] = 'E';
            header[12] = 'f';
            header[13] = 'm';
            header[14] = 't';
            header[15] = ' ';
            putLe32(header, 16, 16);
            putLe16(header, 20, 1);
            putLe16(header, 22, 1);
            putLe32(header, 24, sampleRate);
            putLe32(header, 28, sampleRate * 2);
            putLe16(header, 32, 2);
            putLe16(header, 34, 16);
            header[36] = 'd';
            header[37] = 'a';
            header[38] = 't';
            header[39] = 'a';
            wav.write(header);
            audioDiagWav = wav;
            audioDiagWavFile = wavFile;
            audioDiagRaw = new FileOutputStream(rawFile);
            audioDiagPcmBytes = 0;
            audioDiagRawPackets = 0;
            audioDiagStreamKey = audioStreamId;
            Log.i(LOG_TAG, "audio diag open wav=" + wavFile.getAbsolutePath()
                    + " raw=" + rawFile.getAbsolutePath());
        } catch (IOException error) {
            Log.e(LOG_TAG, "audio diag open failed", error);
            audioDiagStreamKey = audioStreamId;
            try {
                if (audioDiagWav != null) audioDiagWav.close();
            } catch (IOException ignored) {
            }
            try {
                if (audioDiagRaw != null) audioDiagRaw.close();
            } catch (IOException ignored) {
            }
            audioDiagWav = null;
            audioDiagRaw = null;
        }
    }

    private void saveAudioDiagLocked(byte[] message, int offset, int length,
                                     byte[] pcm, int sampleRate) {
        final long maxPcmBytes = 16L * 1024L * 1024L;
        if (audioDiagWav == null && !audioDiagStreamKey.equals(audioStreamId)) {
            openAudioDiagLocked(sampleRate);
        }
        if (audioDiagWav != null && audioDiagPcmBytes < maxPcmBytes) {
            try {
                audioDiagWav.write(pcm);
                audioDiagPcmBytes += pcm.length;
            } catch (IOException error) {
                Log.e(LOG_TAG, "audio diag wav write failed", error);
            }
        }
        if (audioDiagRaw != null && audioDiagRawPackets < 60000) {
            try {
                audioDiagRaw.write(message, offset, Math.min(length, AUDIO_KAU_PACKET_BYTES));
                audioDiagRawPackets++;
            } catch (IOException error) {
                Log.e(LOG_TAG, "audio diag raw write failed", error);
            }
        }
    }

    private void closeAudioDiagLocked() {
        long pcmBytes = audioDiagPcmBytes;
        File wavFile = audioDiagWavFile;
        if (audioDiagWav != null) {
            try {
                audioDiagWav.close();
            } catch (IOException ignored) {
            }
        }
        if (audioDiagRaw != null) {
            try {
                audioDiagRaw.close();
            } catch (IOException ignored) {
            }
        }
        audioDiagWav = null;
        audioDiagRaw = null;
        audioDiagWavFile = null;
        audioDiagPcmBytes = 0;
        audioDiagRawPackets = 0;
        audioDiagStreamKey = "";
        if (wavFile != null && pcmBytes > 0) {
            try (RandomAccessFile raf = new RandomAccessFile(wavFile, "rw")) {
                byte[] sizes = new byte[4];
                putLe32(sizes, 0, (int) Math.min(0xffffffffL, pcmBytes + 36));
                raf.seek(4);
                raf.write(sizes);
                putLe32(sizes, 0, (int) Math.min(0xffffffffL, pcmBytes));
                raf.seek(40);
                raf.write(sizes);
                Log.i(LOG_TAG, "audio diag close wav=" + wavFile.getAbsolutePath()
                        + " pcmBytes=" + pcmBytes);
            } catch (IOException error) {
                Log.e(LOG_TAG, "audio diag wav finalize failed", error);
            }
        }
    }

    private static byte[] wavHeader(int sampleRate) {
        byte[] header = new byte[44];
        header[0] = 'R';
        header[1] = 'I';
        header[2] = 'F';
        header[3] = 'F';
        header[8] = 'W';
        header[9] = 'A';
        header[10] = 'V';
        header[11] = 'E';
        header[12] = 'f';
        header[13] = 'm';
        header[14] = 't';
        header[15] = ' ';
        putLe32(header, 16, 16);
        putLe16(header, 20, 1);
        putLe16(header, 22, 1);
        putLe32(header, 24, sampleRate);
        putLe32(header, 28, sampleRate * 2);
        putLe16(header, 32, 2);
        putLe16(header, 34, 16);
        header[36] = 'd';
        header[37] = 'a';
        header[38] = 't';
        header[39] = 'a';
        return header;
    }

    private void openAudioSaveLocked(int sampleRate) {
        File dir = new File(new File(appContext.getFilesDir(), "kairo-node"), "audio");
        if (!dir.exists() && !dir.mkdirs()) {
            audioSaveLocal = false;
            preferences.edit().putBoolean(PREF_AUDIO_SAVE_LOCAL, false).apply();
            audioSaveError = "无法创建音频保存目录";
            return;
        }
        String base = "audio_" + new SimpleDateFormat("yyyyMMdd_HHmmss", Locale.US).format(new Date());
        File target = new File(dir, base + ".wav");
        int suffix = 2;
        while (target.exists() || new File(dir, target.getName() + ".part").exists()) {
            target = new File(dir, base + "_" + suffix + ".wav");
            suffix++;
        }
        File part = new File(dir, target.getName() + ".part");
        FileOutputStream out = null;
        try {
            out = new FileOutputStream(part);
            out.write(wavHeader(sampleRate));
            audioSaveWav = out;
            audioSavePartFile = part;
            audioSaveTargetFile = target;
            audioSaveFileName = target.getName();
            audioSavePcmBytes = 0;
            audioSaveError = "";
            Log.i(LOG_TAG, "audio save open " + part.getAbsolutePath());
        } catch (IOException error) {
            if (out != null) {
                try {
                    out.close();
                } catch (IOException ignored) {
                }
            }
            part.delete();
            audioSaveLocal = false;
            preferences.edit().putBoolean(PREF_AUDIO_SAVE_LOCAL, false).apply();
            audioSaveError = "无法创建音频文件：" + error.getMessage();
            Log.e(LOG_TAG, "audio save open failed", error);
        }
    }

    private void saveAudioRecordingLocked(byte[] pcm, int sampleRate) {
        if (!audioSaveLocal || pcm == null || pcm.length == 0) {
            return;
        }
        if (audioSaveWav == null) {
            openAudioSaveLocked(sampleRate);
        }
        if (audioSaveWav == null) {
            return;
        }
        try {
            audioSaveWav.write(pcm);
            audioSavePcmBytes += pcm.length;
        } catch (IOException error) {
            Log.e(LOG_TAG, "audio save write failed", error);
            closeAudioSaveLocked();
            audioSaveLocal = false;
            preferences.edit().putBoolean(PREF_AUDIO_SAVE_LOCAL, false).apply();
            audioSaveError = "写入音频文件失败：" + error.getMessage();
        }
    }

    private void closeAudioSaveLocked() {
        FileOutputStream out = audioSaveWav;
        audioSaveWav = null;
        if (out != null) {
            try {
                out.close();
            } catch (IOException ignored) {
            }
        }
        File part = audioSavePartFile;
        File target = audioSaveTargetFile;
        long pcmBytes = audioSavePcmBytes;
        audioSavePartFile = null;
        audioSaveTargetFile = null;
        if (part == null || target == null) {
            return;
        }
        if (pcmBytes <= 0) {
            part.delete();
            audioSaveFileName = "";
            audioSavePcmBytes = 0;
            return;
        }
        try (RandomAccessFile raf = new RandomAccessFile(part, "rw")) {
            byte[] sizes = new byte[4];
            putLe32(sizes, 0, (int) Math.min(0xffffffffL, pcmBytes + 36));
            raf.seek(4);
            raf.write(sizes);
            putLe32(sizes, 0, (int) Math.min(0xffffffffL, pcmBytes));
            raf.seek(40);
            raf.write(sizes);
        } catch (IOException error) {
            Log.e(LOG_TAG, "audio save finalize failed", error);
            if (audioSaveError.isEmpty()) {
                audioSaveError = "保存 WAV 失败：" + error.getMessage();
            }
            part.delete();
            audioSaveFileName = "";
            audioSavePcmBytes = 0;
            return;
        }
        if (!part.renameTo(target)) {
            Log.e(LOG_TAG, "audio save rename failed " + part.getAbsolutePath());
            if (audioSaveError.isEmpty()) {
                audioSaveError = "保存 WAV 失败：无法写入文件";
            }
            part.delete();
            audioSaveFileName = "";
            audioSavePcmBytes = 0;
            return;
        }
        Log.i(LOG_TAG, "audio save close " + target.getAbsolutePath()
                + " pcmBytes=" + pcmBytes);
    }

    private void writeAudioPcm(byte[] pcm) {
        AudioTrack track;
        synchronized (lock) {
            if (!audioPlaybackEnabled || clientHandle == 0) {
                return;
            }
            if (audioTrack == null) {
                audioTrack = buildAudioTrackLocked();
            }
            track = audioTrack;
            if (track == null) {
                return;
            }
            if (!audioTrackPlaying) {
                try {
                    track.play();
                    audioTrackPlaying = true;
                } catch (RuntimeException error) {
                    audioLastError = "AudioTrack 启动失败：" + error.getMessage();
                    releaseAudioTrackLocked();
                    return;
                }
            }
        }
        try {
            int written = track.write(
                    pcm, 0, pcm.length, AudioTrack.WRITE_NON_BLOCKING);
            synchronized (lock) {
                if (written > 0) {
                    audioPcmBytes += written;
                    audioPacketsPlayed++;
                    if (written < pcm.length) {
                        audioWriteShort++;
                    }
                } else if (written == 0) {
                    audioWriteZero++;
                } else {
                    audioLastError = "AudioTrack 写入失败：" + written;
                }
            }
        } catch (RuntimeException error) {
            synchronized (lock) {
                audioLastError = "音频播放失败：" + error.getMessage();
                releaseAudioTrackLocked();
            }
        }
    }

    private AudioTrack buildAudioTrackLocked() {
        try {
            int minBuffer = AudioTrack.getMinBufferSize(
                    audioSampleRate,
                    AudioFormat.CHANNEL_OUT_MONO,
                    AudioFormat.ENCODING_PCM_16BIT);
            int bufferBytes = Math.max(minBuffer > 0 ? minBuffer : 0, 9600);
            AudioAttributes attributes = new AudioAttributes.Builder()
                    .setUsage(AudioAttributes.USAGE_MEDIA)
                    .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                    .build();
            AudioFormat format = new AudioFormat.Builder()
                    .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                    .setSampleRate(audioSampleRate)
                    .setChannelMask(AudioFormat.CHANNEL_OUT_MONO)
                    .build();
            AudioTrack created = new AudioTrack.Builder()
                    .setAudioAttributes(attributes)
                    .setAudioFormat(format)
                    .setBufferSizeInBytes(bufferBytes)
                    .setTransferMode(AudioTrack.MODE_STREAM)
                    .build();
            if (created.getState() != AudioTrack.STATE_INITIALIZED) {
                created.release();
                audioLastError = "AudioTrack 初始化失败";
                return null;
            }
            return created;
        } catch (RuntimeException error) {
            audioLastError = "AudioTrack 创建失败：" + error.getMessage();
            return null;
        }
    }

    private void stopAudioSessionLocked() {
        pendingAudioFrames.clear();
        audioFirstPendingAtMs = 0L;
        audioHandler.removeCallbacks(audioProcess);
        audioProcessScheduled = false;
        releaseAudioTrackLocked();
        closeAudioDiagLocked();
        closeAudioSaveLocked();
    }

    private void releaseAudioTrackLocked() {
        if (audioTrack != null) {
            try {
                audioTrack.pause();
                audioTrack.flush();
                audioTrack.stop();
            } catch (RuntimeException ignored) {
            }
            try {
                audioTrack.release();
            } catch (RuntimeException ignored) {
            }
            audioTrack = null;
        }
        audioTrackPlaying = false;
    }

    private void resetAudioLocked() {
        stopLinkKeeperLocked();
        audioHandler.removeCallbacks(audioProcess);
        audioProcessScheduled = false;
        closeAudioDiagLocked();
        closeAudioSaveLocked();
        audioSaveError = "";
        audioSaveFileName = "";
        audioSavePcmBytes = 0;
        releaseAudioTrackLocked();
        pendingAudioFrames.clear();
        audioActive = false;
        audioRequested = false;
        audioRequestedAtMs = 0L;
        audioFirstPendingAtMs = 0L;
        audioWriteShort = 0;
        audioWriteZero = 0;
        audioMaxGapMs = 0;
        audioActive = false;
        audioModuleState = "idle";
        audioStreamId = "";
        audioLastError = "";
        audioLastReply = "";
        audioLastSeq = -1;
        audioSampleRate = AUDIO_SAMPLE_RATE;
        audioChannels = 1;
        audioFrameMs = 80;
        audioPacketsRx = 0;
        audioPacketsDecoded = 0;
        audioPacketsPlayed = 0;
        audioPacketsLost = 0;
        audioPacketsBad = 0;
        audioPacketsDropped = 0;
        audioPcmBytes = 0;
        audioFramesDecoded = 0;
        audioModulePackets = 0;
        audioModuleBytes = 0;
        audioModuleDropped = 0;
        audioLastPacketAtMs = 0;
        lastAudioJson = null;
    }

    private String audioSnapshotJsonLocked() {
        try {
            JSONObject out = new JSONObject();
            out.put("state", audioModuleState);
            out.put("active", audioActive);
            out.put("playbackEnabled", audioPlaybackEnabled);
            out.put("playing", audioTrackPlaying);
            out.put("sampleRate", audioSampleRate);
            out.put("channels", audioChannels);
            out.put("bits", 16);
            out.put("codec", "ima_adpcm");
            out.put("frameMs", audioFrameMs);
            out.put("streamId", audioStreamId);
            out.put("packets", Math.max(audioModulePackets, audioPacketsRx));
            out.put("decoded", audioPacketsDecoded);
            out.put("played", audioPacketsPlayed);
            out.put("lost", audioPacketsLost);
            out.put("bad", audioPacketsBad);
            out.put("localDropped", audioPacketsDropped);
            out.put("moduleDropped", audioModuleDropped);
            out.put("pcmBytes", audioPcmBytes);
            out.put("frames", audioFramesDecoded);
            out.put("moduleBytes", audioModuleBytes);
            out.put("lastReply", audioLastReply);
            out.put("lastError", audioLastError);
            out.put("lastPacketAgeMs", audioActive
                    ? SystemClock.elapsedRealtime() - audioLastPacketAtMs
                    : -1L);
            out.put("saveLocal", audioSaveLocal);
            out.put("saveActive", audioSaveWav != null);
            out.put("saveFileName", audioSaveFileName);
            out.put("savePcmBytes", audioSavePcmBytes);
            out.put("saveError", audioSaveError);
            return out.toString();
        } catch (JSONException error) {
            return null;
        }
    }

    private void schedulePublish() {
        synchronized (lock) {
            if (publishScheduled) {
                return;
            }
            publishScheduled = true;
        }
        mainHandler.postDelayed(() -> {
            synchronized (lock) {
                publishScheduled = false;
            }
            publish(snapshot());
        }, 250L);
    }

    private static void requestHighPriority(BluetoothGatt callbackGatt) {
        if (callbackGatt == null) {
            return;
        }
        try {
            callbackGatt.requestConnectionPriority(
                    BluetoothGatt.CONNECTION_PRIORITY_HIGH);
            Log.d(LOG_TAG, "audio link keepalive: request HIGH priority");
        } catch (SecurityException ignored) {
            // Radio priority is best effort; keep the session alive.
        } catch (RuntimeException ignored) {
            // Some vendor stacks reject priority changes while busy.
        }
    }

    private static void requestBalancedLink(BluetoothGatt callbackGatt) {
        if (callbackGatt == null) {
            return;
        }
        try {
            callbackGatt.requestConnectionPriority(
                    BluetoothGatt.CONNECTION_PRIORITY_BALANCED);
        } catch (SecurityException ignored) {
            // Best effort.
        } catch (RuntimeException ignored) {
            // Best effort.
        }
    }

    private static void requestLowLatencyLink(BluetoothGatt callbackGatt) {
        requestHighPriority(callbackGatt);
        if (Build.VERSION.SDK_INT >= 26) {
            try {
                callbackGatt.setPreferredPhy(
                        BluetoothDevice.PHY_LE_2M_MASK,
                        BluetoothDevice.PHY_LE_2M_MASK,
                        0);
            } catch (SecurityException ignored) {
                // 2M PHY is best effort and requires the radio to negotiate it.
            } catch (RuntimeException ignored) {
                // Fall back to the current PHY.
            }
        }
    }

    private static void closeGatt(BluetoothGatt target) {
        if (target == null) {
            return;
        }
        try {
            target.disconnect();
        } catch (SecurityException ignored) {
            // Closing below still releases the client-side GATT object.
        }
        try {
            target.close();
        } catch (SecurityException ignored) {
            // The client object can no longer be used once permission is revoked.
        } catch (RuntimeException ignored) {
            // The platform may already have closed it.
        }
    }
}
