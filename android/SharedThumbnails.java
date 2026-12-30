package com.dsoyet.look;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.os.SystemClock;

/** Request a single read-only cache check on the next normal XR launch. */
public final class SharedThumbnails extends BroadcastReceiver {
    private static volatile long deadline;

    @Override public void onReceive(Context context, Intent intent) {
        deadline = SystemClock.elapsedRealtime() + 10000;
    }

    public static boolean consume() {
        long until = deadline;
        deadline = 0;
        return SystemClock.elapsedRealtime() < until;
    }
}
