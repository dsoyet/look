package com.dsoyet.look;

import android.app.Activity;
import android.app.ActivityManager;
import android.content.ComponentCallbacks2;
import android.content.Context;
import android.content.res.Configuration;
import java.util.concurrent.atomic.AtomicInteger;

/** One callback per process, independent of the current NativeActivity. */
public final class Memory implements ComponentCallbacks2 {
    private static volatile ActivityManager manager;
    private static Context app;

    public static boolean storageLow() {
        return app.registerReceiver(null,
                new android.content.IntentFilter(android.content.Intent.ACTION_DEVICE_STORAGE_LOW)) != null;
    }

    public static String path(Activity activity) {
        return activity.getNoBackupFilesDir().getAbsolutePath();
    }

    public static boolean clearRequested(Activity activity) {
        return activity.getIntent().getComponent() != null
            && activity.getIntent().getComponent().getClassName().equals("com.dsoyet.look.ClearThumbnails");
    }
    private static final AtomicInteger pending = new AtomicInteger();

    public static synchronized void init(Activity activity) {
        if (manager != null) return;
        app = activity.getApplicationContext();
        app.registerComponentCallbacks(new Memory());
        manager = app.getSystemService(ActivityManager.class);
    }

    @Override public void onConfigurationChanged(Configuration config) {}

    @SuppressWarnings("deprecation")
    @Override public void onLowMemory() {
        onTrimMemory(TRIM_MEMORY_COMPLETE);
    }

    @Override public void onTrimMemory(int level) {
        // Moving to the background is not a memory pressure signal.
        if (level != TRIM_MEMORY_UI_HIDDEN) pending.accumulateAndGet(level, Math::max);
    }

    public static int trimLevel() {
        return pending.getAndSet(0);
    }

    public static long availableMemory() {
        ActivityManager service = manager;
        if (service == null) return 0;
        ActivityManager.MemoryInfo info = new ActivityManager.MemoryInfo();
        service.getMemoryInfo(info);
        return info.lowMemory ? -Math.max(1L, info.availMem) : info.availMem;
    }
}
