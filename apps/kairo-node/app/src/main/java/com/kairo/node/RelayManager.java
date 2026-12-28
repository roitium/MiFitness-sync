package com.kairo.node;

import android.content.Context;
import android.content.SharedPreferences;
import android.os.Handler;
import android.os.Looper;
import android.util.Log;
import java.io.File;
import java.text.SimpleDateFormat;
import java.util.ArrayList;
import java.util.Date;
import java.util.Iterator;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.Objects;
import java.util.TimeZone;
import java.util.concurrent.CopyOnWriteArrayList;
import java.util.concurrent.Executors;
import java.util.concurrent.ScheduledExecutorService;
import java.util.concurrent.TimeUnit;
import org.json.JSONArray;
import org.json.JSONObject;

/**
 * Thin Android lifecycle adapter around the portable Rust relay client.
 *
 * <p>The Rust core owns the durable outbox, wire protocol, WebSocket/TLS,
 * reconnect and ack state machine. This class only persists configuration,
 * forwards BLE/capture observations and drives the foreground service.
 */
final class RelayManager {
    interface Listener {
        void onRelayChanged(Map<String, Object> status);
    }

    private static final String TAG = "KairoRelay";
    private static final String PREFS_NAME = "kairo_node_relay";
    private static final String KEY_ENDPOINT = "endpoint";
    private static final String KEY_TOKEN = "token";
    private static final String KEY_ENABLED = "enabled";

    private static RelayManager instance;

    static synchronized RelayManager get(Context context) {
        if (instance == null) {
            instance = new RelayManager(context.getApplicationContext());
        }
        return instance;
    }

    private final Context appContext;
    private final SharedPreferences preferences;
    private final String storageDir;
    private final Handler mainHandler = new Handler(Looper.getMainLooper());
    private final List<Listener> listeners = new CopyOnWriteArrayList<>();
    private final Object lock = new Object();
    // Relay observations must not depend on an Activity being visible: the
    // foreground service keeps the Rust worker alive after MainActivity stops.
    private final BleHub.Listener bleObserver = this::observeBle;
    private final BleHub.CaptureListener captureObserver = this::observeCapture;
    private final BleHub.DeviceListener deviceObserver = this::observeDevice;

    private long handle;
    private String initError = "";
    private boolean initialized;
    private boolean lastBleConnected;
    private boolean lastAuthenticated;
    private Double lastBattery;
    private Boolean lastCharging;
    private Boolean lastWorn;
    // Start idle so a restart clears a stale cadence left in the durable outbox
    // until a fresh pedometer frame arrives.
    private String lastActivity = "idle";
    private Integer lastCadenceSpm = 0;
    private Integer lastHrBpm;
    private Integer lastHrZone;
    private Long lastHrSourceTs;
    private Integer lastStressScore;
    private String lastStressStatus;
    private Long lastStressSourceTs;
    private Integer lastVitalityScore;
    private Integer lastSpo2Pct;
    private Long lastSpo2SourceTs;
    private Double lastTempBoardC;
    private Double lastTempBatC;
    private Integer lastSteps;
    private Double lastDistanceM;
    private Double lastCaloriesKcal;
    private Integer lastExerciseMin;
    private Integer lastStandCount;
    private Integer lastHrMaxToday;
    private Integer lastHrMinToday;
    private Integer lastHrRestingToday;
    private String lastLocalDate;
    private Integer lastTzOffsetMin;
    private String lastDeviceName = "";
    private ScheduledExecutorService commandPoller;
    private volatile String activeCommandId = "";
    private volatile String activeDeviceCommandId = "";
    private volatile long activeCommandReceivedAtMs;
    private long lastDeviceEventSequence;

    private RelayManager(Context context) {
        appContext = context;
        preferences = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE);
        storageDir = new File(context.getFilesDir(), "kairo-node-relay").getAbsolutePath();
        BleHub hub = BleHub.get(appContext);
        hub.addListener(bleObserver);
        hub.addCaptureListener(captureObserver);
        hub.addDeviceListener(deviceObserver);
        ensureClientLocked();
        startCommandPollerLocked();
    }

    void addListener(Listener listener) {
        listeners.add(listener);
    }

    void removeListener(Listener listener) {
        listeners.remove(listener);
    }

    static boolean isEnabled(Context context) {
        return context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
                .getBoolean(KEY_ENABLED, false);
    }

    void ensureServiceIfEnabled() {
        if (preferences.getBoolean(KEY_ENABLED, false)) {
            try {
                ForegroundService.ensureRunning(appContext);
            } catch (RuntimeException error) {
                Log.w(TAG, "Unable to start foreground service", error);
            }
        }
    }

    Map<String, Object> status() {
        synchronized (lock) {
            return statusLocked();
        }
    }

    Map<String, Object> configure(String endpoint, String token, boolean enabled) {
        String trimmedEndpoint = endpoint == null ? "" : endpoint.trim();
        String trimmedToken = token == null ? "" : token.trim();
        Map<String, Object> result = new LinkedHashMap<>();
        Map<String, Object> published = null;
        synchronized (lock) {
            ensureClientLocked();
            if (handle == 0) {
                result.put("ok", false);
                result.put("error", initError.isEmpty() ? "中继客户端未初始化" : initError);
                return result;
            }
            try {
                String raw = NativeCore.nativeRelayConfigure(
                        handle, trimmedEndpoint, trimmedToken, enabled);
                JSONObject root = parseObject(raw);
                if (root == null || !root.optBoolean("ok", false)) {
                    result.put("ok", false);
                    result.put(
                            "error",
                            root == null
                                    ? "中继配置失败"
                                    : root.optString("error", "中继配置失败"));
                    return result;
                }
                JSONObject status = root.optJSONObject("status");
                String effectiveEndpoint = status != null
                        ? status.optString("endpoint", trimmedEndpoint)
                        : trimmedEndpoint;
                SharedPreferences.Editor editor = preferences.edit()
                        .putBoolean(KEY_ENABLED, enabled);
                if (!effectiveEndpoint.isEmpty()) {
                    editor.putString(KEY_ENDPOINT, effectiveEndpoint);
                }
                if (!trimmedToken.isEmpty()) {
                    editor.putString(KEY_TOKEN, trimmedToken);
                }
                editor.apply();
                initError = "";
                activeCommandId = "";
                activeDeviceCommandId = "";
                activeCommandReceivedAtMs = 0;
                result.put("ok", true);
                result.put("queueReset", root.optBoolean("queueReset", false));
                published = statusLocked();
                result.put("status", published);
            } catch (RuntimeException error) {
                result.put("ok", false);
                result.put(
                        "error",
                        error.getMessage() == null ? "中继配置失败" : error.getMessage());
                return result;
            }
        }
        try {
            if (enabled) {
                ForegroundService.ensureRunning(appContext);
            } else {
                ForegroundService.releaseIfIdle(appContext);
            }
        } catch (RuntimeException error) {
            Log.w(TAG, "Unable to update foreground service", error);
        }
        if (published != null) {
            notifyListeners(published);
        }
        return result;
    }

    void observeBle(BleHub.Snapshot snapshot) {
        if (snapshot == null) {
            return;
        }
        Map<String, Object> published;
        synchronized (lock) {
            ensureClientLocked();
            if (handle == 0) {
                return;
            }
            String name = snapshot.connectedName == null ? "" : snapshot.connectedName.trim();
            if (!name.isEmpty() && !name.equals(lastDeviceName)) {
                if (applyDeviceLocked(name)) {
                    lastDeviceName = name;
                }
            }
            lastBleConnected = "connected".equals(snapshot.connectionState);
            lastAuthenticated = snapshot.authenticated;
            published = applyObservationLocked();
        }
        if (published != null) {
            notifyListeners(published);
        }
    }

    void observeDevice(String snapshotJson) {
        if (snapshotJson == null || snapshotJson.trim().isEmpty()) {
            return;
        }
        JSONArray events;
        try {
            JSONObject snapshot = new JSONObject(snapshotJson);
            events = snapshot.optJSONArray("events");
        } catch (Exception ignored) {
            return;
        }
        if (events == null) {
            return;
        }
        List<Map<String, Object>> fresh = new ArrayList<>();
        synchronized (lock) {
            for (int index = 0; index < events.length(); index++) {
                JSONObject event = events.optJSONObject(index);
                if (event == null) {
                    continue;
                }
                long sequence = event.optLong("sequence", 0L);
                if (sequence <= lastDeviceEventSequence) {
                    continue;
                }
                lastDeviceEventSequence = sequence;
                String kind = event.optString("kind", "");
                if (kind.isEmpty()) {
                    continue;
                }
                Map<String, Object> data = new LinkedHashMap<>();
                data.put("kind", kind);
                data.put("notificationId", event.optLong("notificationId", 0L));
                if (event.has("actionId") && !event.isNull("actionId")) {
                    data.put("actionId", event.optString("actionId", ""));
                }
                data.put("atMs", event.optLong("atMs", 0L));
                data.put("sequence", sequence);
                fresh.add(data);
            }
        }
        for (Map<String, Object> data : fresh) {
            enqueueEvent("notify.event", data);
        }
    }

    Map<String, Object> enqueueEvent(String name, Map<String, Object> data) {
        Map<String, Object> result = new LinkedHashMap<>();
        Map<String, Object> published = null;
        synchronized (lock) {
            ensureClientLocked();
            if (handle == 0) {
                result.put("ok", false);
                result.put("error", initError.isEmpty() ? "中继客户端未初始化" : initError);
                return result;
            }
            try {
                String raw = NativeCore.nativeRelayEnqueueEvent(
                        handle, name == null ? "" : name, new JSONObject(data).toString());
                JSONObject root = parseObject(raw);
                if (root == null || !root.optBoolean("ok", false)) {
                    result.put("ok", false);
                    result.put(
                            "error",
                            root == null
                                    ? "中继事件入队失败"
                                    : root.optString("error", "中继事件入队失败"));
                    return result;
                }
                boolean queued = root.optBoolean("queued", false);
                result.put("ok", true);
                result.put("queued", queued);
                if (queued) {
                    published = statusLocked();
                    result.put("status", published);
                }
            } catch (RuntimeException error) {
                result.put("ok", false);
                result.put(
                        "error",
                        error.getMessage() == null ? "中继事件入队失败" : error.getMessage());
                return result;
            }
        }
        if (published != null) {
            notifyListeners(published);
        }
        return result;
    }

    void observeCapture(String snapshotJson) {
        if (snapshotJson == null || snapshotJson.trim().isEmpty()) {
            return;
        }
        Double battery = null;
        Boolean charging = null;
        JSONObject live = null;
        try {
            JSONObject snapshot = new JSONObject(snapshotJson);
            JSONObject metrics = snapshot.optJSONObject("metrics");
            if (metrics != null) {
                if (metrics.has("battery") && !metrics.isNull("battery")) {
                    double value = metrics.optDouble("battery", Double.NaN);
                    if (Double.isFinite(value)) {
                        battery = value;
                    }
                }
                if (metrics.has("charging") && !metrics.isNull("charging")) {
                    charging = metrics.optInt("charging", 0) != 0;
                }
            }
            live = snapshot.optJSONObject("live");
        } catch (Exception error) {
            Log.w(TAG, "Unable to parse capture metrics for relay", error);
            return;
        }
        Map<String, Object> published;
        synchronized (lock) {
            ensureClientLocked();
            if (handle == 0) {
                return;
            }
            lastBattery = battery;
            lastCharging = charging;
            if (live != null) {
                applyLiveSnapshotLocked(live);
            }
            published = applyObservationLocked();
        }
        if (published != null) {
            notifyListeners(published);
        }
    }

    private boolean applyDeviceLocked(String name) {
        try {
            String raw = NativeCore.nativeRelaySetDevice(handle, name);
            JSONObject root = parseObject(raw);
            return root != null && root.optBoolean("ok", false);
        } catch (RuntimeException error) {
            Log.w(TAG, "Relay setDevice failed", error);
            return false;
        }
    }

    private void applyLiveSnapshotLocked(JSONObject live) {
        Integer hrBpm = optionalInt(live, "hrBpm");
        if (hrBpm != null) {
            lastHrBpm = hrBpm;
        }
        Integer hrZone = optionalInt(live, "hrZone");
        if (hrZone != null) {
            lastHrZone = hrZone;
        }
        if (live.has("hrSourceTs")) {
            lastHrSourceTs = optionalLong(live, "hrSourceTs");
        }
        Integer stress = optionalInt(live, "stressScore");
        if (stress != null) {
            lastStressScore = stress;
        }
        if (live.has("stressSourceTs")) {
            lastStressSourceTs = optionalLong(live, "stressSourceTs");
        }
        String stressStatus = optionalString(live, "stressStatus");
        if (stressStatus != null) {
            lastStressStatus = stressStatus;
            if ("no_data".equals(stressStatus)) {
                lastStressScore = null;
                lastStressSourceTs = null;
            }
        }
        Integer vitality = optionalInt(live, "vitalityScore");
        if (vitality != null) {
            lastVitalityScore = vitality;
        }
        Integer spo2 = optionalInt(live, "spo2Pct");
        if (spo2 != null) {
            lastSpo2Pct = spo2;
        }
        if (live.has("spo2SourceTs")) {
            lastSpo2SourceTs = optionalLong(live, "spo2SourceTs");
        }
        Double tempBoard = optionalDouble(live, "tempBoardC");
        if (tempBoard != null) {
            lastTempBoardC = tempBoard;
        }
        Double tempBat = optionalDouble(live, "tempBatC");
        if (tempBat != null) {
            lastTempBatC = tempBat;
        }
        Boolean worn = optionalBoolean(live, "worn");
        if (worn != null) {
            lastWorn = worn;
        }
        String activity = optionalString(live, "activity");
        if (activity != null) {
            lastActivity = activity;
        }
        Integer cadence = optionalInt(live, "cadenceSpm");
        if (cadence != null) {
            lastCadenceSpm = cadence;
        }
        Integer steps = optionalInt(live, "steps");
        Double distance = optionalDouble(live, "distanceM");
        Double calories = optionalDouble(live, "caloriesKcal");
        Integer exercise = optionalInt(live, "exerciseMin");
        Integer stand = optionalInt(live, "standCount");
        JSONObject dailyReport = live.optJSONObject("dailyReport");
        boolean hasDailyHr = dailyReport != null;
        Integer hrMaxToday = hasDailyHr ? optionalInt(dailyReport, "maxHrBpm") : null;
        Integer hrMinToday = hasDailyHr ? optionalInt(dailyReport, "minHrBpm") : null;
        Integer hrRestingToday = hasDailyHr ? optionalInt(dailyReport, "restingHrBpm") : null;
        boolean dailyHrChanged = hasDailyHr
                && (!Objects.equals(hrMaxToday, lastHrMaxToday)
                || !Objects.equals(hrMinToday, lastHrMinToday)
                || !Objects.equals(hrRestingToday, lastHrRestingToday));
        boolean dailyChanged = (steps != null && !steps.equals(lastSteps))
                || (distance != null && !distance.equals(lastDistanceM))
                || (calories != null && !calories.equals(lastCaloriesKcal))
                || (exercise != null && !exercise.equals(lastExerciseMin))
                || (stand != null && !stand.equals(lastStandCount))
                || dailyHrChanged;
        if (dailyChanged) {
            if (steps != null) {
                lastSteps = steps;
            }
            if (distance != null) {
                lastDistanceM = distance;
            }
            if (calories != null) {
                lastCaloriesKcal = calories;
            }
            if (exercise != null) {
                lastExerciseMin = exercise;
            }
            if (stand != null) {
                lastStandCount = stand;
            }
            if (hasDailyHr) {
                lastHrMaxToday = hrMaxToday;
                lastHrMinToday = hrMinToday;
                lastHrRestingToday = hrRestingToday;
            }
            long now = System.currentTimeMillis();
            lastLocalDate = new SimpleDateFormat("yyyy-MM-dd", Locale.US).format(new Date(now));
            lastTzOffsetMin = TimeZone.getDefault().getOffset(now) / 60000;
        }
    }

    private static Integer optionalInt(JSONObject object, String key) {
        if (!object.has(key) || object.isNull(key)) {
            return null;
        }
        Object value = object.opt(key);
        return value instanceof Number ? ((Number) value).intValue() : null;
    }

    private static Long optionalLong(JSONObject object, String key) {
        if (!object.has(key) || object.isNull(key)) {
            return null;
        }
        Object value = object.opt(key);
        if (!(value instanceof Number)) {
            return null;
        }
        long number = ((Number) value).longValue();
        return number > 0 ? number : null;
    }

    private static Double optionalDouble(JSONObject object, String key) {
        if (!object.has(key) || object.isNull(key)) {
            return null;
        }
        Object value = object.opt(key);
        if (!(value instanceof Number)) {
            return null;
        }
        double number = ((Number) value).doubleValue();
        return Double.isFinite(number) ? number : null;
    }

    private static String optionalString(JSONObject object, String key) {
        if (!object.has(key) || object.isNull(key)) {
            return null;
        }
        Object value = object.opt(key);
        if (!(value instanceof String)) {
            return null;
        }
        String text = (String) value;
        return text.isEmpty() ? null : text;
    }

    private static Boolean optionalBoolean(JSONObject object, String key) {
        if (!object.has(key) || object.isNull(key)) {
            return null;
        }
        Object value = object.opt(key);
        return value instanceof Boolean ? (Boolean) value : null;
    }

    private Map<String, Object> applyObservationLocked() {
        try {
            JSONObject observation = new JSONObject();
            observation.put("bleConnected", lastBleConnected);
            observation.put("authenticated", lastAuthenticated);
            if (lastBattery != null) {
                observation.put("batteryPct", lastBattery);
            }
            if (lastCharging != null) {
                observation.put("charging", lastCharging);
            }
            if (lastWorn != null) {
                observation.put("worn", lastWorn);
            }
            if (lastActivity != null) {
                observation.put("activity", lastActivity);
            }
            if (lastCadenceSpm != null) {
                observation.put("cadenceSpm", lastCadenceSpm);
            }
            if (lastHrBpm != null) {
                observation.put("hrBpm", lastHrBpm);
            }
            if (lastHrZone != null) {
                observation.put("hrZone", lastHrZone);
            }
            if (lastHrSourceTs != null) {
                observation.put("hrSourceTs", lastHrSourceTs);
            }
            if (lastStressScore != null) {
                observation.put("stressScore", lastStressScore);
            }
            if (lastStressStatus != null) {
                observation.put("stressStatus", lastStressStatus);
            }
            if (lastStressSourceTs != null) {
                observation.put("stressSourceTs", lastStressSourceTs);
            }
            if (lastVitalityScore != null) {
                observation.put("vitalityScore", lastVitalityScore);
            }
            if (lastSpo2Pct != null) {
                observation.put("spo2Pct", lastSpo2Pct);
            }
            if (lastSpo2SourceTs != null) {
                observation.put("spo2SourceTs", lastSpo2SourceTs);
            }
            if (lastTempBoardC != null) {
                observation.put("tempBoardC", lastTempBoardC);
            }
            if (lastTempBatC != null) {
                observation.put("tempBatC", lastTempBatC);
            }
            if (lastSteps != null) {
                observation.put("steps", lastSteps);
            }
            if (lastDistanceM != null) {
                observation.put("distanceM", lastDistanceM);
            }
            if (lastCaloriesKcal != null) {
                observation.put("caloriesKcal", lastCaloriesKcal);
            }
            if (lastExerciseMin != null) {
                observation.put("exerciseMin", lastExerciseMin);
            }
            if (lastStandCount != null) {
                observation.put("standCount", lastStandCount);
            }
            if (lastHrMaxToday != null) {
                observation.put("hrMaxToday", lastHrMaxToday);
            }
            if (lastHrMinToday != null) {
                observation.put("hrMinToday", lastHrMinToday);
            }
            if (lastHrRestingToday != null) {
                observation.put("hrRestingToday", lastHrRestingToday);
            }
            if (lastLocalDate != null) {
                observation.put("localDate", lastLocalDate);
            }
            if (lastTzOffsetMin != null) {
                observation.put("tzOffsetMin", lastTzOffsetMin);
            }
            String raw = NativeCore.nativeRelayObserveTelemetry(handle, observation.toString());
            JSONObject root = parseObject(raw);
            if (root == null || !root.optBoolean("ok", false)) {
                if (root != null) {
                    Log.w(TAG, "Relay observe failed: " + root.optString("error", "unknown"));
                }
                return null;
            }
            return root.optBoolean("changed", false) ? statusLocked() : null;
        } catch (Exception error) {
            Log.w(TAG, "Relay observeTelemetry failed", error);
            return null;
        }
    }

    private void ensureClientLocked() {
        if (initialized) {
            return;
        }
        initialized = true;
        String endpoint = preferences.getString(KEY_ENDPOINT, "");
        String token = preferences.getString(KEY_TOKEN, "");
        boolean enabled = preferences.getBoolean(KEY_ENABLED, false);
        try {
            handle = NativeCore.nativeRelayCreate(storageDir, endpoint, token, enabled);
            if (handle == 0) {
                initError = "无法初始化中继客户端";
            }
        } catch (RuntimeException error) {
            initError = error.getMessage() == null ? "无法初始化中继客户端" : error.getMessage();
            Log.w(TAG, "Relay create failed", error);
            try {
                handle = NativeCore.nativeRelayCreate(storageDir, "", "", false);
            } catch (RuntimeException ignored) {
                handle = 0;
            }
        }
    }

    private void startCommandPollerLocked() {
        if (commandPoller != null) {
            return;
        }
        commandPoller = Executors.newSingleThreadScheduledExecutor(runnable -> {
            Thread thread = new Thread(runnable, "KairoRelayCommands");
            thread.setDaemon(true);
            return thread;
        });
        commandPoller.scheduleWithFixedDelay(
                this::pollServerCommand,
                300L,
                120L,
                TimeUnit.MILLISECONDS);
    }

    private void pollServerCommand() {
        try {
            long currentHandle;
            synchronized (lock) {
                ensureClientLocked();
                startCommandPollerLocked();
                currentHandle = handle;
            }
            if (currentHandle == 0 || !preferences.getBoolean(KEY_ENABLED, false)) {
                return;
            }
            BleHub hub = BleHub.get(appContext);
            // Health records enter the durable relay outbox before the capture core removes them.
            // Polling also retries a temporarily full outbox when the capture stream has stopped.
            JSONObject health = parseObject(hub.flushRelayHealth(currentHandle));
            if (health != null && health.optInt("queued", 0) > 0) {
                notifyListeners(status());
            }
            String activeId = activeCommandId;
            if (!activeId.isEmpty()) {
                monitorActiveCommand(currentHandle, hub, activeId);
                return;
            }
            String raw;
            synchronized (lock) {
                if (handle == 0) {
                    return;
                }
                raw = NativeCore.nativeRelayNextCommand(currentHandle);
            }
            if (raw == null || raw.trim().isEmpty()) {
                return;
            }
            JSONObject command = new JSONObject(raw);
            String commandId = command.optString("id", "");
            if (commandId.isEmpty()) {
                return;
            }
            long now = System.currentTimeMillis();
            long expiresAt = command.optLong("expires_at", 0L);
            if (expiresAt > 0 && expiresAt <= now) {
                ackServerCommand(currentHandle, commandId, false, "expired", 0L);
                return;
            }
            BleHub.Snapshot snapshot = hub.snapshot();
            if (snapshot == null
                    || !"connected".equals(snapshot.connectionState)
                    || !snapshot.authenticated) {
                // Watch is offline or not yet authenticated; keep the command
                // active in the Rust mailbox and retry on the next tick.
                return;
            }
            JSONObject action = command.optJSONObject("action");
            if (action == null) {
                ackServerCommand(currentHandle, commandId, false, "missing action", 0L);
                return;
            }
            activeCommandId = commandId;
            activeDeviceCommandId = "";
            activeCommandReceivedAtMs = System.currentTimeMillis();
            try {
                String snapshotJson = hub.deviceAction(action.toString());
                String deviceId = extractDeviceCommandId(snapshotJson);
                if (deviceId.isEmpty()) {
                    activeCommandId = "";
                    ackServerCommand(currentHandle, commandId, false, "device queue failed", 0L);
                    return;
                }
                activeDeviceCommandId = deviceId;
                Log.i(TAG, "Relay command " + commandId + " -> device " + deviceId);
            } catch (IllegalStateException notReady) {
                activeCommandId = "";
                // Bluetooth session may still be starting; retry next tick.
                Log.d(TAG, "Relay command deferred: " + notReady.getMessage());
            } catch (RuntimeException error) {
                activeCommandId = "";
                String message = error.getMessage() == null ? "device action failed" : error.getMessage();
                ackServerCommand(currentHandle, commandId, false, message, 0L);
            }
            notifyStatusChanged();
        } catch (Throwable error) {
            Log.w(TAG, "Relay command poll failed", error);
        }
    }

    private void monitorActiveCommand(long currentHandle, BleHub hub, String commandId) {
        String deviceId = activeDeviceCommandId;
        if (deviceId.isEmpty()) {
            return;
        }
        String snapshotJson;
        try {
            snapshotJson = hub.deviceSnapshotJson();
        } catch (RuntimeException error) {
            snapshotJson = null;
        }
        if (snapshotJson == null || snapshotJson.isEmpty()) {
            return;
        }
        JSONObject result = findDeviceResult(snapshotJson, deviceId);
        if (result == null) {
            if (System.currentTimeMillis() - activeCommandReceivedAtMs > 30000L) {
                activeCommandId = "";
                activeDeviceCommandId = "";
                ackServerCommand(currentHandle, commandId, false, "timeout", 0L);
            }
            return;
        }
        boolean ok = result.optBoolean("ok", false);
        String error = ok ? "" : result.optString("error", "device action failed");
        long rttMs = result.optLong("completedAtMs", 0L) - result.optLong("startedAtMs", 0L);
        if (rttMs < 0) {
            rttMs = 0;
        }
        activeCommandId = "";
        activeDeviceCommandId = "";
        ackServerCommand(currentHandle, commandId, ok, error, rttMs);
        Log.i(TAG, "Relay command " + commandId + " finished ok=" + ok
                + (ok ? "" : " error=" + error));
    }

    private static JSONObject findDeviceResult(String snapshotJson, String deviceCommandId) {
        try {
            JSONObject snapshot = new JSONObject(snapshotJson);
            JSONObject last = snapshot.optJSONObject("lastResult");
            if (last != null && deviceCommandId.equals(last.optString("id", ""))) {
                return last;
            }
            org.json.JSONArray results = snapshot.optJSONArray("results");
            if (results != null) {
                for (int index = results.length() - 1; index >= 0; index--) {
                    JSONObject item = results.optJSONObject(index);
                    if (item != null && deviceCommandId.equals(item.optString("id", ""))) {
                        return item;
                    }
                }
            }
        } catch (Exception ignored) {
            return null;
        }
        return null;
    }

    private static String extractDeviceCommandId(String snapshotJson) {
        try {
            JSONObject snapshot = new JSONObject(snapshotJson);
            return snapshot.optString("activeId", "");
        } catch (Exception ignored) {
            return "";
        }
    }

    private void ackServerCommand(
            long currentHandle, String commandId, boolean ok, String error, long rttMs) {
        try {
            String raw = NativeCore.nativeRelayAckCommand(
                    currentHandle,
                    commandId,
                    ok,
                    error == null ? "" : error,
                    rttMs);
            JSONObject root = parseObject(raw);
            if (root == null || !root.optBoolean("ok", false) || !root.optBoolean("acked", false)) {
                Log.w(TAG, "Relay command ack not accepted: " + commandId + " " + raw);
            }
        } catch (RuntimeException failure) {
            Log.w(TAG, "Relay command ack failed", failure);
        }
        notifyStatusChanged();
    }

    private void notifyStatusChanged() {
        Map<String, Object> published;
        synchronized (lock) {
            published = statusLocked();
        }
        notifyListeners(published);
    }

    private Map<String, Object> statusLocked() {
        Map<String, Object> out = new LinkedHashMap<>();
        out.put("enabled", preferences.getBoolean(KEY_ENABLED, false));
        out.put("endpoint", preferences.getString(KEY_ENDPOINT, ""));
        out.put("hasToken", !preferences.getString(KEY_TOKEN, "").isEmpty());
        out.put("connected", false);
        out.put("lastError", null);
        out.put("retryAtMs", null);
        out.put("lastConnectedAt", null);
        out.put("lastAckedAt", null);
        out.put("pendingCount", 0);
        out.put("pendingEvents", 0);
        out.put("pendingBytes", 0);
        out.put("sessionId", "");
        out.put("deviceName", "");
        out.put("available", false);
        out.put("pendingCommands", 0);
        out.put("activeCommandId", activeCommandId);
        out.put("activeDeviceCommandId", activeDeviceCommandId);
        ensureClientLocked();
        if (handle != 0) {
            try {
                String raw = NativeCore.nativeRelayStatus(handle);
                JSONObject root = parseObject(raw);
                if (root != null && root.optBoolean("ok", false)) {
                    JSONObject status = root.optJSONObject("status");
                    if (status != null) {
                        Object converted = jsonToJava(status);
                        if (converted instanceof Map<?, ?>) {
                            for (Map.Entry<?, ?> entry : ((Map<?, ?>) converted).entrySet()) {
                                if (entry.getKey() instanceof String) {
                                    out.put((String) entry.getKey(), entry.getValue());
                                }
                            }
                        }
                    }
                    out.put("available", true);
                } else if (root != null && root.has("error")) {
                    out.put("lastError", root.optString("error"));
                }
            } catch (RuntimeException error) {
                out.put(
                        "lastError",
                        error.getMessage() == null ? "读取中继状态失败" : error.getMessage());
            }
        } else if (!initError.isEmpty()) {
            out.put("lastError", initError);
        }
        boolean endpointPresent = !String.valueOf(out.get("endpoint")).trim().isEmpty();
        boolean hasToken = Boolean.TRUE.equals(out.get("hasToken"));
        out.put("configured", endpointPresent && hasToken);
        return out;
    }

    private void notifyListeners(Map<String, Object> status) {
        if (listeners.isEmpty()) {
            return;
        }
        mainHandler.post(() -> {
            for (Listener listener : listeners) {
                try {
                    listener.onRelayChanged(status);
                } catch (RuntimeException error) {
                    Log.w(TAG, "Relay listener failed", error);
                }
            }
        });
    }

    private static JSONObject parseObject(String raw) {
        if (raw == null || raw.trim().isEmpty()) {
            return null;
        }
        try {
            return new JSONObject(raw);
        } catch (Exception error) {
            Log.w(TAG, "Unable to parse relay response", error);
            return null;
        }
    }

    private static Object jsonToJava(Object value) {
        if (value == null || value == JSONObject.NULL) {
            return null;
        }
        if (value instanceof JSONObject) {
            Map<String, Object> out = new LinkedHashMap<>();
            JSONObject object = (JSONObject) value;
            Iterator<String> keys = object.keys();
            while (keys.hasNext()) {
                String key = keys.next();
                out.put(key, jsonToJava(object.opt(key)));
            }
            return out;
        }
        if (value instanceof JSONArray) {
            List<Object> out = new java.util.ArrayList<>();
            JSONArray array = (JSONArray) value;
            for (int index = 0; index < array.length(); index++) {
                out.add(jsonToJava(array.opt(index)));
            }
            return out;
        }
        return value;
    }
}
