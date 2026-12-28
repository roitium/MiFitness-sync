package com.kairo.node;

import android.annotation.SuppressLint;
import android.app.Activity;
import android.app.AlertDialog;
import android.content.Context;
import android.content.Intent;
import android.graphics.Color;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowInsets;
import android.webkit.CookieManager;
import android.webkit.JavascriptInterface;
import android.webkit.WebChromeClient;
import android.webkit.WebResourceRequest;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.TextView;
import java.util.LinkedHashMap;
import java.util.Map;

public final class XiaomiAuthActivity extends Activity {
    static final String EXTRA_NOTIFICATION_URL = "notification_url";
    static final String EXTRA_COOKIE_HEADER = "cookie_header";
    static final String EXTRA_FINAL_URL = "final_url";
    static final String EXTRA_USER_AGENT = "user_agent";
    static final String EXTRA_HAS_COOKIES = "has_cookies";

    private WebView webView;
    private boolean finishing;

    static Intent createIntent(Context context, String notificationUrl) {
        Intent intent = new Intent(context, XiaomiAuthActivity.class);
        intent.putExtra(EXTRA_NOTIFICATION_URL, notificationUrl);
        return intent;
    }

    @SuppressLint("SetJavaScriptEnabled")
    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        SystemBars.edgeToEdge(this, Color.WHITE);

        LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setBackgroundColor(Color.WHITE);
        root.setOnApplyWindowInsetsListener((view, insets) -> {
            if (Build.VERSION.SDK_INT >= 30) {
                android.graphics.Insets bars = insets.getInsets(
                        WindowInsets.Type.systemBars() | WindowInsets.Type.displayCutout());
                android.graphics.Insets ime = insets.getInsets(WindowInsets.Type.ime());
                view.setPadding(bars.left, bars.top, bars.right, Math.max(bars.bottom, ime.bottom));
                return WindowInsets.CONSUMED;
            }
            view.setPadding(
                    insets.getSystemWindowInsetLeft(),
                    insets.getSystemWindowInsetTop(),
                    insets.getSystemWindowInsetRight(),
                    insets.getSystemWindowInsetBottom());
            return insets.consumeSystemWindowInsets();
        });

        LinearLayout header = new LinearLayout(this);
        header.setOrientation(LinearLayout.HORIZONTAL);
        header.setGravity(Gravity.CENTER_VERTICAL);
        header.setPadding(dp(16), dp(10), dp(10), dp(10));

        TextView title = new TextView(this);
        title.setText("小米账号验证");
        title.setTextColor(Color.rgb(28, 25, 23));
        title.setTextSize(18);
        title.setTypeface(null, android.graphics.Typeface.BOLD);
        header.addView(
                title,
                new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));

        Button cancel = new Button(this);
        cancel.setText("取消");
        cancel.setAllCaps(false);
        cancel.setOnClickListener(view -> finishCancelled());
        header.addView(cancel);

        Button complete = new Button(this);
        complete.setText("完成验证");
        complete.setAllCaps(false);
        complete.setOnClickListener(view -> finishWithCookies());
        header.addView(complete);
        root.addView(header);

        webView = new WebView(this);
        WebSettings settings = webView.getSettings();
        settings.setJavaScriptEnabled(true);
        settings.setDomStorageEnabled(true);
        settings.setJavaScriptCanOpenWindowsAutomatically(true);
        settings.setSupportMultipleWindows(false);
        settings.setAllowFileAccess(false);
        settings.setAllowContentAccess(false);
        settings.setMixedContentMode(WebSettings.MIXED_CONTENT_NEVER_ALLOW);
        settings.setSafeBrowsingEnabled(true);

        CookieManager cookieManager = CookieManager.getInstance();
        cookieManager.setAcceptCookie(true);
        cookieManager.setAcceptThirdPartyCookies(webView, true);

        webView.setWebChromeClient(new WebChromeClient() {
            @Override
            public boolean onJsAlert(
                    WebView view,
                    String url,
                    String message,
                    android.webkit.JsResult result) {
                new AlertDialog.Builder(XiaomiAuthActivity.this)
                        .setMessage(message)
                        .setPositiveButton("确定", (dialog, which) -> result.confirm())
                        .setOnCancelListener(dialog -> result.cancel())
                        .show();
                return true;
            }
        });
        webView.setWebViewClient(new WebViewClient() {
            @Override
            public boolean shouldOverrideUrlLoading(WebView view, WebResourceRequest request) {
                return handleNavigation(request.getUrl());
            }

            @Override
            @SuppressWarnings("deprecation")
            public boolean shouldOverrideUrlLoading(WebView view, String url) {
                return handleNavigation(Uri.parse(url));
            }

            @Override
            public void onPageFinished(WebView view, String url) {
                super.onPageFinished(view, url);
                if (isHealthStsCallback(url) && !finishing) {
                    view.postDelayed(XiaomiAuthActivity.this::finishWithCookies, 350);
                }
            }
        });
        root.addView(
                webView,
                new LinearLayout.LayoutParams(
                        ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f));

        TextView hint = new TextView(this);
        hint.setText("完成小米验证后会自动返回应用；若页面已成功但未自动返回，请点右上角“完成验证”。");
        hint.setTextColor(Color.rgb(87, 83, 78));
        hint.setTextSize(12);
        hint.setPadding(dp(16), dp(8), dp(16), dp(14));
        root.addView(hint);

        setContentView(root);

        String url = getIntent().getStringExtra(EXTRA_NOTIFICATION_URL);
        if (url == null || url.trim().isEmpty()) {
            finishCancelled();
            return;
        }
        webView.loadUrl(url.trim());
    }

    private boolean handleNavigation(Uri uri) {
        String scheme = uri.getScheme();
        return !("https".equalsIgnoreCase(scheme) || "http".equalsIgnoreCase(scheme));
    }

    private static boolean isHealthStsCallback(String url) {
        if (url == null) {
            return false;
        }
        Uri uri = Uri.parse(url);
        return "sts-hlth.io.mi.com".equalsIgnoreCase(uri.getHost())
                && uri.getPath() != null
                && uri.getPath().startsWith("/healthapp/sts");
    }

    private void finishWithCookies() {
        if (finishing) {
            return;
        }
        finishing = true;
        String finalUrl = webView == null || webView.getUrl() == null ? "" : webView.getUrl();
        String cookieHeader = collectCookies(finalUrl);
        Intent data = new Intent();
        data.putExtra(EXTRA_COOKIE_HEADER, cookieHeader);
        data.putExtra(EXTRA_FINAL_URL, finalUrl);
        data.putExtra(
                EXTRA_USER_AGENT,
                webView == null ? "" : webView.getSettings().getUserAgentString());
        data.putExtra(EXTRA_HAS_COOKIES, !cookieHeader.isEmpty());
        setResult(RESULT_OK, data);
        finish();
    }

    private void finishCancelled() {
        if (finishing) {
            return;
        }
        finishing = true;
        setResult(RESULT_CANCELED);
        finish();
    }

    private static String collectCookies(String finalUrl) {
        CookieManager cookieManager = CookieManager.getInstance();
        cookieManager.flush();
        Map<String, String> cookies = new LinkedHashMap<>();
        String[] urls = {
            "https://mi.com/",
            "https://xiaomi.com/",
            "https://account.xiaomi.com/",
            "https://sts-hlth.io.mi.com/",
            finalUrl
        };
        for (String url : urls) {
            if (url == null || url.trim().isEmpty()) {
                continue;
            }
            addCookies(cookies, cookieManager.getCookie(url));
        }
        StringBuilder header = new StringBuilder();
        for (Map.Entry<String, String> entry : cookies.entrySet()) {
            if (header.length() > 0) {
                header.append("; ");
            }
            header.append(entry.getKey()).append('=').append(entry.getValue());
        }
        return header.toString();
    }

    private static void addCookies(Map<String, String> target, String cookieHeader) {
        if (cookieHeader == null || cookieHeader.trim().isEmpty()) {
            return;
        }
        for (String part : cookieHeader.split(";")) {
            String item = part.trim();
            int separator = item.indexOf('=');
            if (separator <= 0) {
                continue;
            }
            String name = item.substring(0, separator).trim();
            String value = item.substring(separator + 1).trim();
            if (!name.isEmpty()) {
                target.put(name, value);
            }
        }
    }

    @Override
    @SuppressWarnings("deprecation")
    public void onBackPressed() {
        if (webView != null && webView.canGoBack()) {
            webView.goBack();
            return;
        }
        finishCancelled();
    }

    @Override
    protected void onDestroy() {
        if (webView != null) {
            webView.stopLoading();
            webView.setWebViewClient(null);
            webView.setWebChromeClient(null);
            webView.destroy();
            webView = null;
        }
        super.onDestroy();
    }

    private int dp(int value) {
        return Math.round(value * getResources().getDisplayMetrics().density);
    }
}
