# /// script
# dependencies = ["pillow"]
# ///
"""Unattended Quest checks for the installed test APK and SBS eye order."""

if __name__ == "__main__":
    from quest import launch

    launch()

import json
import os
import subprocess as sp
import sys
import time
from pathlib import Path

from operator_test import (
    OUT,
    PKG,
    ROOT,
    adb,
    aim,
    button,
    deploy,
    logs,
    operator,
    shot,
    tap,
)
from PIL import Image, ImageStat


def capture(name, order=None):
    path = OUT / (name + ".png")
    with path.open("wb") as f:
        sp.run(["adb", "exec-out", "screencap", "-p"], stdout=f, check=True, timeout=20)
    with Image.open(path) as image:
        image = image.convert("RGB")
        w, h = image.size
        samples = [
            ImageStat.Stat(image.crop((i * w // 2, 0, (i + 1) * w // 2, h))).mean
            for i in range(2)
        ]
    if order:
        for (red, _, blue), expected in zip(samples, order, strict=True):
            if (red - blue if expected == "R" else blue - red) < 30:
                raise RuntimeError(f"{name}: expected {order}, got {samples}")
    return samples


def fixtures():
    ff = Path(os.environ["FFMPEG_DIR"]) / "bin/ffmpeg.exe"
    for name, seconds, args in [
        ("5-flat.mp4", 24, ["-f", "lavfi", "-i", "testsrc2=size=640x360:rate=24"]),
        (
            "6-stereo.mp4",
            45,
            [
                "-loop",
                "1",
                "-framerate",
                "24",
                "-i",
                "android/stereo.png",
                "-vf",
                "scale=1024:512,drawbox=x=0:y=50:w=1024:h=8:color=white:t=fill,drawgrid=width=512:height=128:thickness=1:color=white@0.15,eq=brightness=0.08*sin(2*t):eval=frame",
            ],
        ),
    ]:
        sp.run(
            [
                ff,
                "-nostdin",
                "-loglevel",
                "error",
                "-y",
                *args,
                "-t",
                str(seconds),
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-g",
                "24",
                "-pix_fmt",
                "yuv420p",
                "dist/" + name,
            ],
            check=True,
        )
        adb("push", "dist/" + name, ROOT + "/")


def test(static):
    if not static:
        deploy()
        fixtures()
    with operator() as c:
        pid = adb("shell", "pidof", PKG)
        result = {}
        try:
            if c("get_session_info")["state"]["name"] != "XR_SESSION_STATE_FOCUSED":
                raise RuntimeError("No focus")
            if static:
                result["static"] = capture("static", "LR")
                shot("static-meta")
                required = ["static eye=0", "static eye=1"]
            else:
                aim(c, 0.25, 0.25)
                tap(c, "X", -1)
                aim(c, 0.8, 0.5)
                tap(c)
                time.sleep(1.6)
                if "AHB -> XR x2" not in logs(pid):
                    raise RuntimeError("No imported frame")
                tap(c)
                shot("paused")
                tap(c)
                time.sleep(0.8)
                tap(c, "X", -1.0)
                time.sleep(1.2)
                result["flat"] = capture("flat")
                tap(c, "B")
                time.sleep(0.6)
                aim(c, 0.15, 0.82)
                tap(c)
                time.sleep(1.0)
                tap(c, "A")
                time.sleep(1.2)
                result["stereo"] = capture("stereo", "LR")
                shot("vr180")
                tap(c, "A")
                time.sleep(1)
                result["window"] = capture("window")
                button(c, "Grip", 1.0)
                tap(c, "A")
                button(c, "Grip", 0.0)
                time.sleep(1)
                result["swap"] = capture("swap", "RL")
                tap(c, "B")
                time.sleep(0.6)
                required = [
                    "hardware=1",
                    "AHB format=",
                    "fence=acquireNextImage",
                    "paused=1",
                    "paused=0",
                    "seek request_us=0",
                    "eye_order=-1,-1",
                    "eye_order=0,1",
                    "eye_order=1,0",
                ]
        finally:
            data = logs(pid)
        missing = [s for s in required if s not in data]
        if (
            missing
            or "Video terminal Failed" in data
            or (not static and data.count("close imported=") != 2)
        ):
            raise RuntimeError(f"Playback or projection failed, missing {missing}")
    (OUT / "result.json").write_text(
        json.dumps({"checks": required, "eye_rgb": result}, indent=2) + "\n"
    )


if __name__ == "__quest__":
    test("--static" in sys.argv)
