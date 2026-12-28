package com.kairo.node;

import android.app.Activity;
import android.graphics.Color;
import android.graphics.drawable.ColorDrawable;
import android.os.Build;
import android.view.View;
import android.view.Window;
import android.view.WindowInsetsController;
import android.view.WindowManager;

/** Configures edge-to-edge drawing and system-bar contrast. */
final class SystemBars {
    private SystemBars() {}

    static void edgeToEdge(Activity activity, int backgroundColor) {
        Window window = activity.getWindow();
        View decor = window.getDecorView();
        window.setBackgroundDrawable(new ColorDrawable(backgroundColor));
        decor.setBackgroundColor(backgroundColor);

        boolean systemEdgeToEdge = Build.VERSION.SDK_INT >= 35
                && activity.getApplicationInfo().targetSdkVersion >= 35;
        if (!systemEdgeToEdge) {
            if (Build.VERSION.SDK_INT >= 30) {
                window.setDecorFitsSystemWindows(false);
            } else {
                decor.setSystemUiVisibility(decor.getSystemUiVisibility() | 0x700);
            }
            setBarColorsTransparent(window);
            if (Build.VERSION.SDK_INT >= 29) {
                window.setNavigationBarContrastEnforced(false);
            }
            if (Build.VERSION.SDK_INT >= 28) {
                WindowManager.LayoutParams attributes = window.getAttributes();
                attributes.layoutInDisplayCutoutMode =
                        WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES;
                window.setAttributes(attributes);
            }
        }
        applyContrast(window, backgroundColor);
    }

    @SuppressWarnings("deprecation")
    private static void setBarColorsTransparent(Window window) {
        window.setStatusBarColor(Color.TRANSPARENT);
        window.setNavigationBarColor(Color.TRANSPARENT);
    }

    @SuppressWarnings("deprecation")
    static void applyContrast(Window window, int backgroundColor) {
        boolean light = Color.luminance(backgroundColor) > 0.5;
        View decor = window.getDecorView();
        if (Build.VERSION.SDK_INT >= 30) {
            WindowInsetsController controller = window.getInsetsController();
            if (controller != null) {
                int appearance = WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS
                        | WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS;
                controller.setSystemBarsAppearance(light ? appearance : 0, appearance);
            }
            return;
        }
        int mask = View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR;
        if (Build.VERSION.SDK_INT >= 26) {
            mask |= View.SYSTEM_UI_FLAG_LIGHT_NAVIGATION_BAR;
        }
        int flags = decor.getSystemUiVisibility();
        decor.setSystemUiVisibility(light ? flags | mask : flags & ~mask);
    }
}
