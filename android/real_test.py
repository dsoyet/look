"""Read-only Operator checks. Keep paths and unsanitized logs in memory only."""

if __name__ == "__main__":
    from quest import launch

    launch()

import argparse
import math
import os
import re
import subprocess as sp
import sys
import threading
import time

from operator_test import OUT, PKG, adb, aim, button, operator, shot, tap

VIDEO = (".mp4", ".webm", ".mkv", ".m4v", ".mov")
PICTURE = (".jpg", ".jpeg", ".png", ".webp", ".heic")


def entries(path):
    raw = adb(
        "shell",
        f"find {path}/ -mindepth 1 -maxdepth 1 \\( -type f -o -type d \\) -print0",
    )
    return sorted(x.rsplit("/", 1)[-1] for x in raw.split("\0") if x)


def angles(index):
    return math.radians((2 - index % 5) * 24), math.radians(
        (1 - index // 5 % 3) * 70 / 3
    )


def point(c, index):
    yaw, pitch = angles(index)
    a, b = math.cos(yaw / 2), math.sin(yaw / 2)
    d, e = math.cos(pitch / 2), math.sin(pitch / 2)
    c(
        "set_controller_pose",
        hand="right",
        pose_type="aim",
        base_space="view",
        position=[0, 0, 0],
        orientation=[a * e, b * d, -b * e, a * d],
    )
    time.sleep(0.16)


def pinch(c, index):
    from hand_test import local_point

    pose = c("get_head_pose", base_space="local")
    head = pose.get("pose", pose)
    yaw, pitch = angles(index)
    z = -2 * math.cos(pitch)
    target = local_point(
        head, z * math.sin(yaw), 2 * math.sin(pitch), z * math.cos(yaw)
    )
    for gesture, args in [
        (
            "aim",
            {"wrist_position": local_point(head, 0.1, -0.1, -0.4), "target": target},
        ),
        ("pinch", {}),
        ("open", {}),
    ]:
        c("hand_gesture", hand="right", gesture=gesture, base_space="local", **args)
        time.sleep(0.25)


def turn(c, pages):
    for _ in range(abs(pages)):
        tap(c, "Y", -1 if pages > 0 else 1)


def spatial(c, index, files, wait):
    point(c, index)
    button(c, "Grip", 1.0)
    tap(c)
    button(c, "Grip", 0.0)
    wait("selected=1")
    wait(r"Thumbnail show index=\d+ sample=[1-9]", 90)
    tap(c, "A")
    wait("tree=true")
    tap(c, "A")
    if len(files) > 15:
        tap(c, "Y", -1)
        wait("Sphere rows=3 cols=5 page=1")
        tap(c, "Y", 1)
    else:
        print("Uncovered: multiple pages")
    tap(c, "X", 1)
    wait("Sphere rows=2 cols=3")
    tap(c, "X", -1)
    tap(c, "X", -1)
    wait("Sphere rows=4 cols=7")
    tap(c, "X", 1)
    tap(c, "ThumbstickClick")
    wait("MR requested=true")

    def chord(key):
        button(c, "Grip", 1.0)
        tap(c, key)
        button(c, "Grip", 0.0)

    for layout in ("Quad", "Cylinder", "Sphere"):
        chord("ThumbstickClick")
        wait("Layout " + layout)
    aim(c, 3, 3)
    chord("A")
    wait("Window create slot=1")
    chord("B")
    wait("Window close slot=1")
    point(c, index)
    tap(c)
    wait("AHB -> XR x2", 15)
    tap(c, "A")
    wait("VR180 enabled=true")
    tap(c, "A")
    wait("VR180 enabled=false")
    tap(c, "B")
    wait(r"(?s)VR180 enabled=false.*selected=1.*Sphere rows=3")
    tap(c, "ThumbstickClick")
    wait("MR requested=false")


def playback(c, log, wait, index, stereo, capture):
    wait(f"Thumbnail show index={index} ", 60)
    start = len(log())
    point(c, index)
    tap(c)
    wait("AHB -> XR x2", 20, start)
    if capture:
        if "PLAY_AUDIO: ignore" not in adb(
            "shell", "cmd", "appops", "get", "com.oculus.metacam", "PLAY_AUDIO"
        ):
            raise RuntimeError("Muted MetaCam required")
        if "Caption source=probe" in log()[start:]:
            raise RuntimeError("Expected a real sidecar")
        if "Caption pts_us=" not in log()[start:]:
            tap(c, "X")
        wait("Caption pts_us=", 18, start)
        tap(c)
        wait("paused=1", 5, start)
        try:
            shot("caption")
        finally:
            (OUT / "caption.png").unlink(missing_ok=True)
        tap(c)
        wait("paused=0", 5, start)
        tap(c, "B")
        wait("Sphere rows=", 8, start)
        return
    time.sleep(1.1)
    if stereo:
        tap(c, "A")
        wait("eye_order=0,1", 6, start)
    for direction in (1.0, -1.0):
        button(c, "X", direction)
        time.sleep(1.04)
        button(c, "X", 0.0)
        time.sleep(0.95)
    for direction in (1.0, -1.0, 1.0, -1.0):
        button(c, "X", direction)
        button(c, "X", 0.0)
    time.sleep(1.2)
    tap(c)
    mark = len(log())
    tap(c, "X")
    wait(r"M21 settle", 15, mark)
    wait(r"paused=1", 5, mark)
    tap(c)
    wait(r"paused=0", 5, mark)
    time.sleep(1.5)
    tap(c, "B")
    wait("Sphere rows=", 8, mark)
    data = log()[start:]
    if "hardware=1" not in data or "M21 draw" not in data or "M21 xr" not in data:
        raise RuntimeError("Missing hardware seek evidence")
    if "Caption source=probe" in data:
        mode = "true" if stereo else "false"
        if not re.search(r"Caption pts_us=\d+ stereo=" + mode, data):
            raise RuntimeError("Missing probe layer in target projection")
        print("Caption render probe passed, stereo", mode)
    print(
        "Requests / executed / drawn",
        data.count("M21 request"),
        data.partition("M21 request")[2].count("M21 execute"),
        data.count("M21 draw"),
    )


def run(args):
    suite = args.suite
    if suite == "inventory":
        for d in ("Movies", "Pictures", "DCIM", "Download"):
            if d in entries("/sdcard"):
                names = [f.lower() for f in entries("/sdcard/" + d)]
                print(
                    d,
                    "video candidates",
                    sum(f.endswith(VIDEO) for f in names),
                    "image candidates",
                    sum(f.endswith(PICTURE) for f in names),
                )
        return
    folder = entries("/sdcard").index("Movies")
    files = entries("/sdcard/Movies")
    clips = [i for i, f in enumerate(files) if f.lower().endswith(VIDEO)]
    with operator(
        extras=("--ef", "interval", ".75" if suite == "spatial" else "60")
    ) as c:
        pid = adb("shell", "pidof", PKG)
        lines = []

        def log():
            return "".join(lines)

        stream = sp.Popen(
            [
                "adb",
                "-s",
                os.environ["ANDROID_SERIAL"],
                "logcat",
                "-v",
                "epoch",
                "--pid=" + pid,
                "LookXR:I",
                "GalleryXR:I",
                "*:S",
            ],
            stdout=sp.PIPE,
            text=True,
            encoding="utf8",
            errors="replace",
        )
        reader = threading.Thread(
            target=lines.extend, args=(stream.stdout,), daemon=True
        )
        reader.start()

        def wait(pattern, timeout=10, start=0):
            end = time.monotonic() + timeout
            while time.monotonic() < end:
                if re.search(pattern, log()[start:]):
                    return
                time.sleep(0.2)
            raise RuntimeError("Missing " + pattern)

        try:
            wait("Public storage available=true")
            wait("Sphere rows=3 cols=5 .*eyes=2")
            if folder >= 15:
                aim(c, 0.5, 0.5)
                turn(c, folder // 15)
            time.sleep(0.7)
            if suite == "hands":
                pinch(c, folder)
            else:
                point(c, folder)
                tap(c)
            wait(r"Scan path=/sdcard/Movies ")
            if suite == "lock":
                if "PLAY_AUDIO: ignore" not in adb(
                    "shell", "cmd", "appops", "get", "com.oculus.metacam", "PLAY_AUDIO"
                ):
                    raise RuntimeError("Muted MetaCam required")
                shot("lock")
            elif suite == "spatial":
                if not clips or clips[0] >= 15:
                    raise RuntimeError("Uncovered: no video on the first Movies page")
                index = clips[0]
                wait(f"Thumbnail show index={index} ", 60)
                spatial(c, index, files, wait)
            elif suite == "playback":
                if not clips:
                    raise RuntimeError("Uncovered: no Movies videos")
                page = 0
                for stereo in ((False,) if args.capture_caption else (False, True)):
                    candidates = [i for i in clips if ("180" in files[i]) == stereo]
                    explicit = args.stereo_index if stereo else args.window_index
                    if explicit is not None:
                        if explicit not in clips:
                            raise ValueError("Expected a video at this grid index")
                        candidates = [explicit]
                    if not candidates:
                        print("Uncovered:", "VR180" if stereo else "ordinary")
                        continue
                    index = max(
                        candidates,
                        key=lambda i: "8k" in files[i].lower() if stereo else False,
                    )
                    turn(c, index // 15 - page)
                    page = index // 15
                    playback(c, log, wait, index, stereo, args.capture_caption and not stereo)
                for name, pattern in (
                    ("AV1", r": MediaCodec=.*video/av01 "),
                    ("10-bit", r": buffer format=\S+ bits=10 "),
                    ("PQ", r": track .*transfer=6\b"),
                    ("HLG", r": track .*transfer=7\b"),
                ):
                    if not re.search(pattern, log()):
                        print("Uncovered in this playback run:", name)
            if re.search(
                r"panicked at|Video terminal Failed|Sphere draw:|Video draw:", log()
            ):
                raise RuntimeError("Runtime error during " + suite)
            print(suite, "passed")
        finally:
            stream.terminate()
            stream.wait(5)
            reader.join(5)
            safe = [
                s
                for s in lines
                if re.search(
                    r": (Caption |M21 |MediaCodec=|wgpu Vulkan AHB |AV clock_us=|VR180 enabled=|Thumbnail click |seek request|paused=|close imported=|buffer format=|Sphere rows=|Sphere released|Layout |MR requested=|Thumbnail show index=)",
                    s,
                )
            ]
            (OUT / "metrics.log").write_text("".join(safe), encoding="utf8")


if __name__ == "__quest__":
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "suite", choices=("hands", "inventory", "smoke", "lock", "spatial", "playback")
    )
    parser.add_argument("--capture-caption", action="store_true")
    parser.add_argument("--window-index", type=int)
    parser.add_argument("--stereo-index", type=int)
    parser.add_argument("legacy_case", nargs="?")
    args = parser.parse_args(sys.argv[1:])
    if args.legacy_case:
        print("Fixture selectors are retired. Using real media and reporting coverage.")
    run(args)
