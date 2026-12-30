"""M16. Inject synthetic joints on an awake Quest using the Look Test package."""

if __name__ == "__main__":
    from quest import launch

    launch()

import json
import math
import re
import time
from pathlib import Path

from media_test import save, session
from operator_test import OUT, adb, shot


def local_point(head, x, y, z):
    """Rotate a view-space offset by the initial OpenXR head quaternion."""
    a, b, c, w = head["orientation"]
    u, v, t = 2 * (b * z - c * y), 2 * (c * x - a * z), 2 * (a * y - b * x)
    dx, dy, dz = head["position"]
    return [
        dx + x + w * u + b * t - c * v,
        dy + y + w * v + c * u - a * t,
        dz + z + w * t + a * v - b * u,
    ]


def exercise(call, log, checks):
    def check(name, pattern):
        for _ in range(15):
            if re.search(pattern, log.read_text(encoding="utf8", errors="replace")):
                checks[name] = True
                return
            time.sleep(0.1)
        checks[name] = False

    check(
        "trackers", r"XR_EXT_hand_tracking=true supported=true .*created=\[true, true\]"
    )
    check("locate", r"xrLocateHandJointsEXT hand=[01] active=Ok")
    call("get_hand_state")
    head = call("get_head_pose", base_space="local")
    head = head.get("pose", head)

    def point(x, y, z):
        return local_point(head, x, y, z)

    def gesture(hand, shape, **kwargs):
        result = call(
            "hand_gesture", hand=hand, gesture=shape, base_space="local", **kwargs
        )
        time.sleep(0.14)
        return result

    def move(hand, x, y, orientation):
        call(
            "set_hand_pose",
            hand=hand,
            base_space="local",
            wrist_position=point(x, y, -0.4),
            wrist_orientation=orientation,
            duration_seconds=0.25,
        )
        time.sleep(0.35)

    # The aim solver preserves the wrist orientation across a pinch. Move
    # vertically by more than half a panel, keeping the ray inside the Grid.
    wrist = point(0.2, -0.2, -0.4)
    aim = gesture("right", "aim", wrist_position=wrist, target=point(0.6, -0.55, -2))
    check("right_active", r"xrLocateHandJointsEXT hand=1 active=Ok\(true\)")
    shot("hand-aim")
    gesture("right", "pinch")
    call("get_hand_state", hand="right")
    move("right", 0.2, 0.90, aim["wrist_orientation"])
    gesture("right", "open")
    check("scroll", r"Grid .*page=1 visible=[1-4]")
    shot("hand-scroll")
    gesture("right", "aim", wrist_position=wrist, target=point(-0.6, 0.45, -2))
    gesture("right", "pinch")
    gesture("right", "open")
    check("hit", r"Hit .*index=4 .*4\.png grip=false")
    check("preview", r"Preview path=.*4\.png kind=Picture")
    shot("hand-preview")

    for hand, x in [("left", -0.2), ("right", 0.2)]:
        gesture(
            hand,
            "open",
            wrist_position=point(x, -0.2, -0.4),
            wrist_orientation=head["orientation"],
        )
    check("left_active", r"xrLocateHandJointsEXT hand=0 active=Ok\(true\)")

    def transform(shape, x, y):
        gesture("left", shape)
        gesture("right", shape)
        call("get_hand_state")
        move("right", x, y, head["orientation"])
        gesture("right", "open")
        gesture("left", "open")
        shot("hand-" + shape)

    transform("pinch", 0.40, -0.2)
    transform("fist", 0.40, 0.02)
    data = log.read_text(encoding="utf8", errors="replace")
    changes = re.findall(
        r"Window transform slot=0 .*center=(\[.*?\]) rotation=(\[.*?\]) width=(\S+)",
        data,
    )
    checks["scale"] = bool(changes and float(changes[0][2]) > 2.5)
    checks["move_rotate"] = len(changes) >= 2 and all(
        math.dist(json.loads(changes[0][i]), json.loads(changes[-1][i])) > 0.025
        for i in (0, 1)
    )
    checks["single_hit"] = data.count("Hit x=") == 1


def main():
    checks = {}
    result = {
        "input": "Meta XR Operator synthetic joints and FB aim",
        "physical_hands": "not tested",
        "limitations": "No separate middle or ring pinch presets. Check those mappings with deterministic poses.",
        "checks": checks,
        "status": "incomplete",
    }
    files = {
        f"{i}.png": Path("android") / (name + ".png")
        for i, name in enumerate(("sun", "peaks", "sail", "moon") * 2)
    }
    try:
        if "Quest 3" not in adb("shell", "getprop", "ro.product.model"):
            raise RuntimeError("Expected a Quest 3")
        with (
            session("hands", files, extras=("--ez", "static", "true")) as (
                rpc,
                _,
                log,
            ),
            (OUT / "hand-operator.jsonl").open("w", encoding="utf8") as trace,
        ):

            def call(tool, **params):
                response = rpc(tool, **params)
                event = {"tool": tool, "params": params, "reply": response}
                print(json.dumps(event), file=trace, flush=True)
                if response.get("success") is False:
                    raise RuntimeError(response)
                return response

            try:
                exercise(call, log, checks)
            finally:
                for hand in ("left", "right"):
                    try:
                        call("hand_gesture", hand=hand, gesture="open")
                    except RuntimeError as e:
                        result["cleanup_warning"] = str(e)
        result["status"] = "pass" if all(checks.values()) else "failed"
    except Exception as e:
        result["error"] = str(e)
        raise
    finally:
        save("m16", result)
    if result["status"] != "pass":
        raise SystemExit("One or more hand checks failed")


if __name__ == "__quest__":
    main()
