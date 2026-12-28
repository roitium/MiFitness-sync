package com.kairo.node;

import android.content.Context;
import android.content.SharedPreferences;
import android.os.Handler;
import android.os.Looper;
import java.util.ArrayList;
import java.util.Iterator;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import org.json.JSONArray;
import org.json.JSONObject;

final class AccountHub {
    interface Callback {
        void onResult(Map<String, Object> result);
    }

    private static final class Web2faBridge {
        final String cookieHeader;
        final String userAgent;

        Web2faBridge(String cookieHeader, String userAgent) {
            this.cookieHeader = cookieHeader == null ? "" : cookieHeader;
            this.userAgent = userAgent == null ? "" : userAgent;
        }
    }

    private static final String PREFS_NAME = "kairo_node_account";
    private static final String KEY_TOKEN = "token";
    private static final String KEY_PROFILE = "profile";
    private static final String KEY_PENDING = "pending_2fa";

    private static AccountHub instance;

    static synchronized AccountHub get(Context context) {
        if (instance == null) {
            instance = new AccountHub(context.getApplicationContext());
        }
        return instance;
    }

    private final SharedPreferences preferences;
    private final ExecutorService executor = Executors.newSingleThreadExecutor();
    private final Handler mainHandler = new Handler(Looper.getMainLooper());
    private volatile Web2faBridge web2faBridge;

    private AccountHub(Context context) {
        preferences = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE);
    }

    Map<String, Object> status() {
        Map<String, Object> out = new LinkedHashMap<>();
        JSONObject token = parseObject(preferences.getString(KEY_TOKEN, null));
        JSONObject profile = parseObject(preferences.getString(KEY_PROFILE, null));
        JSONObject pending = parseObject(preferences.getString(KEY_PENDING, null));
        out.put("loggedIn", token != null);
        out.put("needs2fa", pending != null);
        out.put("userId", token == null ? "" : token.optString("user_id", ""));
        out.put("region", token == null ? "" : token.optString("region", ""));
        out.put(
                "hasPassToken",
                token != null && !token.optString("pass_token", "").trim().isEmpty());
        out.put("profile", profile == null ? null : jsonToJava(profile));
        out.put("url", pending == null ? "" : pending.optString("notification_url", ""));
        return out;
    }

    String userAgent() {
        return NativeCore.nativeAccountUserAgent();
    }

    void setWeb2faBridge(String cookieHeader, String userAgent) {
        web2faBridge = new Web2faBridge(cookieHeader, userAgent);
    }

    void login(String username, String password, String userAgent, Callback callback) {
        executor.execute(() -> {
            Map<String, Object> result = new LinkedHashMap<>();
            try {
                String normalizedUserAgent = userAgent == null ? "" : userAgent.trim();
                String rawText =
                        normalizedUserAgent.isEmpty()
                                ? NativeCore.nativeAccountLogin(username, password)
                                : NativeCore.nativeAccountLoginWithUa(
                                        username, password, normalizedUserAgent);
                JSONObject raw = parseObject(rawText);
                if (raw == null || !raw.optBoolean("ok", false)) {
                    result.put("ok", false);
                    result.put(
                            "error",
                            raw == null ? "登录失败" : raw.optString("error", "登录失败"));
                    deliver(callback, result);
                    return;
                }
                if ("needs_2fa".equals(raw.optString("status", ""))) {
                    web2faBridge = null;
                    JSONObject pending = raw.optJSONObject("pending");
                    if (pending == null) {
                        result.put("ok", false);
                        result.put("error", "小米账号要求二次验证，但未返回验证会话");
                        deliver(callback, result);
                        return;
                    }
                    preferences.edit().putString(KEY_PENDING, pending.toString()).apply();
                    result.put("ok", true);
                    result.put("status", "needs_2fa");
                    result.put("url", raw.optString("url", ""));
                    deliver(callback, result);
                    return;
                }
                saveSession(raw);
                result.put("ok", true);
                result.put("status", "ok");
                result.put("profile", jsonToJava(raw.opt("profile")));
            } catch (RuntimeException error) {
                result.put("ok", false);
                result.put("error", error.getMessage() == null ? "登录失败" : error.getMessage());
            }
            deliver(callback, result);
        });
    }

    void completeWeb2fa(Callback callback) {
        executor.execute(() -> {
            Map<String, Object> result = new LinkedHashMap<>();
            String pending = preferences.getString(KEY_PENDING, null);
            Web2faBridge bridge = web2faBridge;
            if (pending == null || pending.trim().isEmpty()) {
                result.put("ok", false);
                result.put("error", "没有待完成的二次验证会话");
                deliver(callback, result);
                return;
            }
            if (bridge == null) {
                result.put("ok", false);
                result.put("error", "没有可用的应用内验证会话");
                deliver(callback, result);
                return;
            }
            try {
                JSONObject raw = parseObject(
                        NativeCore.nativeAccountCompleteWeb2fa(
                                pending, bridge.cookieHeader, bridge.userAgent));
                if (raw == null || !raw.optBoolean("ok", false)) {
                    result.put("ok", false);
                    result.put(
                            "error",
                            raw == null
                                    ? "二次验证会话换取登录态失败"
                                    : raw.optString("error", "二次验证会话换取登录态失败"));
                    deliver(callback, result);
                    return;
                }
                saveSession(raw);
                result.put("ok", true);
                result.put("profile", jsonToJava(raw.opt("profile")));
            } catch (RuntimeException error) {
                result.put("ok", false);
                result.put(
                        "error",
                        error.getMessage() == null
                                ? "二次验证会话换取登录态失败"
                                : error.getMessage());
            }
            deliver(callback, result);
        });
    }

    void complete2fa(String stsUrl, Callback callback) {
        executor.execute(() -> {
            Map<String, Object> result = new LinkedHashMap<>();
            String pending = preferences.getString(KEY_PENDING, null);
            if (pending == null || pending.trim().isEmpty()) {
                result.put("ok", false);
                result.put("error", "没有待完成的二次验证会话");
                deliver(callback, result);
                return;
            }
            try {
                JSONObject raw = parseObject(
                        NativeCore.nativeAccountComplete2fa(pending, stsUrl == null ? "" : stsUrl));
                if (raw == null || !raw.optBoolean("ok", false)) {
                    result.put("ok", false);
                    result.put(
                            "error",
                            raw == null
                                    ? "二次验证失败"
                                    : raw.optString("error", "二次验证失败"));
                    deliver(callback, result);
                    return;
                }
                saveSession(raw);
                result.put("ok", true);
                result.put("profile", jsonToJava(raw.opt("profile")));
            } catch (RuntimeException error) {
                result.put("ok", false);
                result.put("error", error.getMessage() == null ? "二次验证失败" : error.getMessage());
            }
            deliver(callback, result);
        });
    }

    void refresh(Callback callback) {
        executor.execute(() -> {
            Map<String, Object> result = runTokenOperation("nativeAccountRefresh", "刷新令牌失败");
            deliver(callback, result);
        });
    }

    void userInfo(Callback callback) {
        executor.execute(() -> {
            Map<String, Object> result = runTokenOperation("nativeAccountUserInfo", "读取账号信息失败");
            deliver(callback, result);
        });
    }

    void syncDevices(Callback callback) {
        executor.execute(() -> {
            Map<String, Object> result = runTokenOperation("nativeAccountSyncDevices", "同步设备失败");
            deliver(callback, result);
        });
    }

    void logout() {
        web2faBridge = null;
        preferences.edit().remove(KEY_TOKEN).remove(KEY_PROFILE).remove(KEY_PENDING).apply();
    }

    private Map<String, Object> runTokenOperation(String method, String fallbackError) {
        Map<String, Object> result = new LinkedHashMap<>();
        String tokenJson = preferences.getString(KEY_TOKEN, null);
        if (tokenJson == null || tokenJson.trim().isEmpty()) {
            result.put("ok", false);
            result.put("error", "请先登录小米账号");
            return result;
        }
        try {
            String rawText;
            switch (method) {
                case "nativeAccountRefresh":
                    rawText = NativeCore.nativeAccountRefresh(tokenJson);
                    break;
                case "nativeAccountUserInfo":
                    rawText = NativeCore.nativeAccountUserInfo(tokenJson);
                    break;
                case "nativeAccountSyncDevices":
                    rawText = NativeCore.nativeAccountSyncDevices(tokenJson);
                    break;
                default:
                    throw new IllegalArgumentException("unknown account operation: " + method);
            }
            JSONObject raw = parseObject(rawText);
            if (raw == null || !raw.optBoolean("ok", false)) {
                result.put("ok", false);
                result.put(
                        "error",
                        raw == null ? fallbackError : raw.optString("error", fallbackError));
                return result;
            }
            result.put("ok", true);
            if (raw.has("profile")) {
                result.put("profile", jsonToJava(raw.opt("profile")));
            }
            if (raw.has("devices")) {
                result.put("devices", jsonToJava(raw.opt("devices")));
            }
            saveSession(raw);
        } catch (RuntimeException error) {
            result.put("ok", false);
            result.put("error", error.getMessage() == null ? fallbackError : error.getMessage());
        }
        return result;
    }

    private void saveSession(JSONObject raw) {
        JSONObject token = raw.optJSONObject("token");
        JSONObject profile = raw.optJSONObject("profile");
        web2faBridge = null;
        SharedPreferences.Editor editor = preferences.edit();
        if (token != null) {
            editor.putString(KEY_TOKEN, token.toString());
        }
        if (profile != null) {
            editor.putString(KEY_PROFILE, profile.toString());
        }
        editor.remove(KEY_PENDING).apply();
    }

    private void deliver(Callback callback, Map<String, Object> result) {
        mainHandler.post(() -> callback.onResult(result));
    }

    private static JSONObject parseObject(String text) {
        if (text == null || text.trim().isEmpty()) {
            return null;
        }
        try {
            return new JSONObject(text);
        } catch (Exception error) {
            return null;
        }
    }

    private static Object jsonToJava(Object value) {
        if (value == null || value == JSONObject.NULL) {
            return null;
        }
        if (value instanceof JSONObject) {
            JSONObject object = (JSONObject) value;
            Map<String, Object> out = new LinkedHashMap<>();
            Iterator<String> keys = object.keys();
            while (keys.hasNext()) {
                String key = keys.next();
                out.put(key, jsonToJava(object.opt(key)));
            }
            return out;
        }
        if (value instanceof JSONArray) {
            JSONArray array = (JSONArray) value;
            List<Object> out = new ArrayList<>(array.length());
            for (int index = 0; index < array.length(); index++) {
                out.add(jsonToJava(array.opt(index)));
            }
            return out;
        }
        return value;
    }
}
