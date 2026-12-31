import android.os.SystemClock;
import android.view.InputDevice;
import android.view.InputEvent;
import android.view.MotionEvent;
import java.lang.reflect.Method;

/** Shell-only input test. No code or permissions are added to the APK. */
public final class Pinch {
    private final Object manager;
    private final Method inject;
    private final int width, height;
    private final MotionEvent.PointerProperties[] ids = new MotionEvent.PointerProperties[2];
    private final MotionEvent.PointerCoords[] xy = new MotionEvent.PointerCoords[2];
    private long started;

    Pinch(int width, int height) throws Exception {
        this.width = width;
        this.height = height;
        Class<?> api = Class.forName("android.hardware.input.InputManagerGlobal");
        manager = api.getMethod("getInstance").invoke(null);
        inject = api.getMethod("injectInputEvent", InputEvent.class, int.class);
        for (int i = 0; i < 2; i++) {
            ids[i] = new MotionEvent.PointerProperties();
            ids[i].id = i == 0 ? 3 : 7;
            ids[i].toolType = MotionEvent.TOOL_TYPE_FINGER;
            xy[i] = new MotionEvent.PointerCoords();
            xy[i].pressure = 1;
            xy[i].size = .06f;
            xy[i].y = height * .5f;
        }
    }

    private void send(int action, int count) throws Exception {
        MotionEvent event = MotionEvent.obtain(started, SystemClock.uptimeMillis(), action,
                count, ids, xy, 0, 0, 1, 1, 0, 0, InputDevice.SOURCE_TOUCHSCREEN, 0);
        try {
            if (!Boolean.TRUE.equals(inject.invoke(manager, event, 2))) {
                throw new IllegalStateException("Input dispatch rejected");
            }
        } finally {
            event.recycle();
        }
    }

    private void contacts(float center, float span) {
        xy[0].x = (center - span * .5f) * width;
        xy[1].x = (center + span * .5f) * width;
    }

    private void stroke(String mode) throws Exception {
        float initial = mode.equals("shrink") ? .46f : .20f;
        float center = mode.equals("spread") ? .44f : .5f;
        contacts(center, initial);
        started = SystemClock.uptimeMillis();
        send(MotionEvent.ACTION_DOWN, 1);
        send(MotionEvent.ACTION_POINTER_DOWN | (1 << MotionEvent.ACTION_POINTER_INDEX_SHIFT), 2);
        for (int i = 1; i <= 42; i++) {
            SystemClock.sleep(12);
            float t = i / 42.f;
            switch (mode) {
                case "spread": contacts(center, initial + .26f * t); break;
                case "translate": contacts(center + .12f * t, initial); break;
                case "shrink": contacts(center, initial - .14f * t); break;
                case "cycle": contacts(center, initial + .14f * (1 - Math.abs(2 * t - 1))); break;
                case "handoff": break;
                default: throw new IllegalArgumentException("Invalid gesture");
            }
            send(MotionEvent.ACTION_MOVE, 2);
        }
        if (mode.equals("handoff")) {
            // Lift pointer zero. Keep ID 7, with its current absolute coordinates.
            send(MotionEvent.ACTION_POINTER_UP, 2);
            ids[0] = ids[1];
            xy[0] = xy[1];
            float x = xy[0].x;
            for (int i = 1; i <= 24; i++) {
                SystemClock.sleep(12);
                xy[0].x = x - width * .16f * i / 24;
                xy[0].y = height * (.5f + .04f * i / 24);
                send(MotionEvent.ACTION_MOVE, 1);
            }
        } else {
            send(MotionEvent.ACTION_POINTER_UP | (1 << MotionEvent.ACTION_POINTER_INDEX_SHIFT), 2);
        }
        send(MotionEvent.ACTION_UP, 1);
    }

    public static void main(String[] args) throws Exception {
        new Pinch(Integer.parseInt(args[0]), Integer.parseInt(args[1])).stroke(args[2]);
    }
}
