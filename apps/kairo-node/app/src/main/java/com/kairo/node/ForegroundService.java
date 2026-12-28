package com.kairo.node;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.os.Build;
import android.os.IBinder;

/**
 * Single foreground service that keeps the process alive while either the band
 * connection or the relay worker is active. Both features share one ongoing
 * notification so the user does not see duplicate entries.
 */
public final class ForegroundService extends Service {
    private static final String CHANNEL_ID = "kairo_node_foreground";
    private static final int NOTIFICATION_ID = 1001;
    private static final int LEGACY_RELAY_NOTIFICATION_ID = 1002;
    private static final String ACTION_ENSURE = "com.kairo.node.action.FOREGROUND_ENSURE";

    private final BleHub.Listener bleListener = snapshot -> refreshNotification();
    private final RelayManager.Listener relayListener = status -> refreshNotification();
    private boolean listenersRegistered;

    static void ensureRunning(Context context) {
        Intent intent = new Intent(context, ForegroundService.class).setAction(ACTION_ENSURE);
        context.startForegroundService(intent);
    }

    static void releaseIfIdle(Context context) {
        if (!BleHub.get(context).hasActiveWork() && !RelayManager.isEnabled(context)) {
            context.stopService(new Intent(context, ForegroundService.class));
        }
    }

    @Override
    public void onCreate() {
        super.onCreate();
        NotificationManager manager = getSystemService(NotificationManager.class);
        if (manager != null) {
            NotificationChannel channel = new NotificationChannel(
                    CHANNEL_ID,
                    "手环连接与同步",
                    NotificationManager.IMPORTANCE_LOW);
            channel.setDescription("保持手环连接与云端同步在后台运行");
            manager.createNotificationChannel(channel);
            manager.deleteNotificationChannel("kairo_ble");
            manager.deleteNotificationChannel("kairo_node_relay");
            manager.cancel(LEGACY_RELAY_NOTIFICATION_ID);
        }
        startForegroundCompat(buildNotification());
        BleHub.get(this).addListener(bleListener);
        RelayManager.get(this).addListener(relayListener);
        listenersRegistered = true;
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        if (!BleHub.get(this).hasActiveWork() && !RelayManager.isEnabled(this)) {
            stopSelf();
            return START_NOT_STICKY;
        }
        refreshNotification();
        return START_NOT_STICKY;
    }

    @Override
    public void onDestroy() {
        if (listenersRegistered) {
            BleHub.get(this).removeListener(bleListener);
            RelayManager.get(this).removeListener(relayListener);
            listenersRegistered = false;
        }
        BleHub.get(this).shutdown();
        super.onDestroy();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    private void startForegroundCompat(Notification notification) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            int types = ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC;
            if (BlePermissions.requiredGranted(this)) {
                types |= ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE;
            }
            startForeground(NOTIFICATION_ID, notification, types);
        } else {
            startForeground(NOTIFICATION_ID, notification);
        }
    }

    private void refreshNotification() {
        NotificationManager manager = getSystemService(NotificationManager.class);
        if (manager != null) {
            manager.notify(NOTIFICATION_ID, buildNotification());
        }
    }

    private Notification buildNotification() {
        BleHub.Snapshot snapshot = BleHub.get(this).snapshot();
        boolean relayEnabled = RelayManager.isEnabled(this);
        String content = connectionText(snapshot, relayEnabled);

        Intent open = new Intent(this, MainActivity.class);
        PendingIntent pending = PendingIntent.getActivity(
                this,
                0,
                open,
                PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);

        return new Notification.Builder(this, CHANNEL_ID)
                .setSmallIcon(android.R.drawable.ic_dialog_info)
                .setContentTitle("Kairo Node")
                .setContentText(content)
                .setContentIntent(pending)
                .setOngoing(true)
                .build();
    }

    private static String connectionText(BleHub.Snapshot snapshot, boolean relayEnabled) {
        String state = snapshot.connectionState == null ? "" : snapshot.connectionState;
        String text;
        if ("connected".equals(state)) {
            text = snapshot.authenticated ? "已连接到手环" : "已连接到手环，正在认证";
        } else if ("connecting".equals(state)
                || "discovering".equals(state)
                || snapshot.scanning) {
            text = "正在连接手环";
        } else if (relayEnabled) {
            text = "等待连接手环";
        } else {
            text = "正在连接手环";
        }
        if (relayEnabled) {
            text += " · 云端同步已启用";
        }
        return text;
    }
}
