package com.dsoyet.look;

import android.app.Activity;
import android.graphics.Color;
import android.view.Display;
import android.view.Window;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.view.WindowManager.LayoutParams;

/** Window policy for the mobile NativeActivity. */
public final class Immersive {
    // Called on the main looper at launch, resume, focus and size changes.
    @SuppressWarnings("deprecation")
    public static void apply(Activity activity) {
        if (activity.isDestroyed() || activity.isFinishing()) return;
        Window window = activity.getWindow();
        window.setDecorFitsSystemWindows(false);
        window.setStatusBarColor(Color.TRANSPARENT);
        window.setNavigationBarColor(Color.TRANSPARENT);
        window.setNavigationBarContrastEnforced(false);
        WindowInsetsController controller = window.getInsetsController();
        if (controller != null) {
            controller.setSystemBarsBehavior(
                    WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
            controller.hide(WindowInsets.Type.systemBars());
        }

        LayoutParams params = window.getAttributes();
        int mode = fastestMode(activity.getDisplay());
        // Avoid another layout when responding to the resulting resize.
        if (params.layoutInDisplayCutoutMode != LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS
                || params.preferredDisplayModeId != mode) {
            params.layoutInDisplayCutoutMode = LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS;
            params.preferredDisplayModeId = mode;
            window.setAttributes(params);
        }
    }

    private static int fastestMode(Display display) {
        if (display == null) return 0;
        Display.Mode best = display.getMode();
        for (Display.Mode mode : display.getSupportedModes()) {
            if (mode.getPhysicalWidth() == best.getPhysicalWidth()
                    && mode.getPhysicalHeight() == best.getPhysicalHeight()
                    && mode.getRefreshRate() > best.getRefreshRate()) {
                best = mode;
            }
        }
        return best.getModeId();
    }
}
