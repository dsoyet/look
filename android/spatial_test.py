# /// script
# dependencies = ["pillow"]
# ///
"""M17 on a stationary Quest with Look Test, an empty local root and no SMB profile."""

if __name__ == "__main__":
    from quest import launch

    launch()

import json
import math
import re
import shutil
import tempfile
import time
from pathlib import Path

from media_test import MEDIA, save, session
from operator_test import OUT, button, shot, tap

CLICK = "ThumbstickClick"


def pose(c, x, y, z=-0.3, yaw=0.0):
    """Right aim in VIEW metres. Negative yaw in radians points right."""
    reply = c(
        "set_controller_pose",
        hand="right",
        pose_type="aim",
        base_space="view",
        position=[x, y, z],
        orientation=[0, math.sin(yaw / 2), 0, math.cos(yaw / 2)],
    )
    if not reply["success"]:
        raise RuntimeError(reply)
    time.sleep(0.12)


def chord(c, key, value=1.0):
    button(c, "Grip", 1.0)
    try:
        tap(c, key, value)
    finally:
        button(c, "Grip", 0.0)


def drag(c, x, y, z=-0.3, yaw=0.0):
    """Grab at the current pose, move to the given pose and release."""
    button(c, "Grip", 1.0)
    try:
        button(c, CLICK, 1.0)
        try:
            pose(c, x, y, z, yaw)
        finally:
            button(c, CLICK, 0.0)
    finally:
        button(c, "Grip", 0.0)


def windows(data, action, slot=0):
    pattern = (
        rf"Window {re.escape(action)} slot={slot} focus=(\d+) center=(\[.*?\]) "
        r"rotation=(\[.*?\]) width=(\S+) curve=(\S+) immersive=(true|false)"
    )
    return [
        {
            "focus": int(focus),
            "center": json.loads(center),
            "rotation": json.loads(rotation),
            "width": float(width),
            "curve": float(curve),
            "immersive": immersive == "true",
        }
        for focus, center, rotation, width, curve, immersive in re.findall(
            pattern, data
        )
    ]


def wait(log, mark, pattern, timeout=6):
    deadline = time.monotonic() + timeout
    while True:
        with log.open("rb") as stream:
            stream.seek(mark)
            data = stream.read().decode(errors="replace")
        if re.search(pattern, data):
            return data
        if time.monotonic() > deadline:
            raise RuntimeError(f"Missing {pattern!r} after byte {mark}\n{data[-900:]}")
        time.sleep(0.08)


def delta(before, after):
    from PIL import Image, ImageChops, ImageStat

    a, b = [Image.open(OUT / f"{name}.png").convert("RGB") for name in (before, after)]
    return round(sum(ImageStat.Stat(ImageChops.difference(a, b)).mean) / 3, 3)


def rotate(q, p):
    x, y, z, w = q
    a, b, c = p
    i, j, k = 2 * (y * c - z * b), 2 * (z * a - x * c), 2 * (x * b - y * a)
    return (
        a + w * i + y * k - z * j,
        b + w * j + z * i - x * k,
        c + w * k + x * j - y * i,
    )


def target(base, state, index):
    """Forward-project a 2x2 cell centre to VIEW. Rust tests the inverse."""
    width, angle = state["width"], state["curve"]
    u, v = index % 2 * 0.5 - 0.25, 0.25 - index // 2 * 0.5
    x, z = u * width, 0
    if angle:
        radius = width / angle
        x = radius * math.sin(u * angle)
        z = radius * (1 - math.cos(u * angle))
    p = rotate(state["rotation"], (x, v * width * 0.75, z))
    offset = [a + b - c for a, b, c in zip(p, state["center"], base["center"])]
    x, y, z, w = base["rotation"]
    return rotate((-x, -y, -z, w), offset)[:2]


def run(c, log, result):
    def change(action, fn, *args):
        mark = log.stat().st_size
        fn(c, *args)
        data = wait(log, mark, rf"Window {action} slot=0 .*immersive=\w+")
        return windows(data, action)[-1]

    def snap(name):
        pose(c, -3, 0)
        shot(name)

    pose(c, 0, 0)
    base = result["base"] = change("reset", chord, "B")
    assert base["width"] == 2.4 and base["curve"] == 0
    bias = [0, 0]
    result["hits"] = []

    def click(state, index, filename):
        x, y = target(base, state, index)
        pose(c, x - bias[0], y - bias[1])
        mark = log.stat().st_size
        tap(c)
        pattern = rf"Hit x=(\S+) y=(\S+) index={index} path=.*/{re.escape(filename)} grip=false"
        hit = re.search(pattern, wait(log, mark, pattern))
        px, py = map(float, hit.groups())
        result["hits"].append({"index": index, "file": filename, "xy": [px, py]})
        dx = px - (320 + (index % 2) * 640)
        dy = py - (240 + (index // 2) * 480)
        if state is base:
            # A stationary Operator VIEW can differ from the initial binocular
            # anchor. Calibrate once on the flat panel, never on a test target.
            bias[:] = [dx * 2.4 / 1280, -dy * 1.8 / 960]
        else:
            assert max(abs(dx), abs(dy)) < 96, (dx, dy)
        return mark

    mark = click(base, 0, "00.png")
    wait(log, mark, r"Preview path=.*/00.png kind=Picture")
    tap(c, "B")
    snap("flat")
    pose(c, 0, 0)
    moved = result["drag"] = change("transform", drag, 0.04, 0.12, -0.3, -0.13)
    assert math.dist(base["center"], moved["center"]) > 0.1
    dot = abs(sum(a * b for a, b in zip(base["rotation"], moved["rotation"])))
    assert abs(2 * math.acos(min(1, dot)) - 0.13) < 0.03
    scaled = result["scale"] = change("transform", chord, "X", -1)
    assert (
        scaled["width"] < moved["width"] - 0.05 and scaled["center"] == moved["center"]
    )
    far = result["distance"] = change("transform", chord, "Y")
    assert (
        math.dist(far["center"], scaled["center"]) > 0.05
        and far["width"] == scaled["width"]
    )
    snap("transformed")
    result["transform_rgb_delta"] = delta("flat", "transformed")
    assert result["transform_rgb_delta"] > 2
    mark = click(far, 2, "02.png")
    wait(log, mark, r"Preview path=.*/02.png kind=Picture")
    tap(c, "B")

    mark = log.stat().st_size
    curved = result["curved"] = change("transform", chord, CLICK)
    assert curved["curve"] > 0 and curved["width"] == far["width"]
    mode = r"cylinders=1|mesh=true"
    data = wait(log, mark, mode)
    result["layer"] = "cylinder" if "cylinders=1" in data else "projection mesh"
    pose(c, -3, 0)
    mark = log.stat().st_size
    shot("curved")
    if result["layer"] == "cylinder":
        retained = (
            r"(?s)quad_updates=(\d+) .*?cylinders=1.*?quad_updates=\1 .*?cylinders=1"
        )
        data = wait(log, mark, retained, timeout=8)
        result["retained_update_count"] = int(re.search(retained, data)[1])
    result["curve_rgb_delta"] = delta("transformed", "curved")
    assert result["curve_rgb_delta"] > 0.5
    mark = click(curved, 1, "01-folder")
    wait(log, mark, r"Grid path=.*/01-folder n=2")
    mark = click(curved, 0, "sail.png")
    wait(log, mark, r"Preview path=.*/sail.png kind=Picture")
    snap("picture")
    tap(c, "B")
    mark = log.stat().st_size
    tap(c, "B")
    wait(log, mark, r"Grid path=.*/files n=2")

    # Capture only VR frames. Passthrough is verified with composition logs.
    mark = log.stat().st_size
    tap(c, CLICK)
    wait(log, mark, "CompositionLayerPassthroughFB=true")
    mark = click(curved, 3, "03.mp4")
    wait(log, mark, r"AHB -> XR x2 .*eye_order=-1,-1")
    tap(c)
    wait(log, mark, r"paused=1 position_us=")
    enter = log.stat().st_size
    tap(c, "A")
    wait(log, enter, r"CompositionLayerProjection=true .*PassthroughFB=false panels=0")
    wait(log, enter, "eye_order=0,1")
    shot("vr180")
    leave = log.stat().st_size
    tap(c, "A")
    wait(log, leave, "CompositionLayerProjection=true .*PassthroughFB=true")
    wait(log, leave, "eye_order=-1,-1")
    mark = log.stat().st_size
    tap(c, "B")
    wait(log, mark, rf"PassthroughFB=true .*(?:{mode})")
    mark = log.stat().st_size
    tap(c, CLICK)
    wait(log, mark, rf"PassthroughFB=false .*(?:{mode})")
    data = log.read_text(encoding="utf8", errors="replace")
    states = result["immersive"] = windows(data, "immersive")
    assert states == [dict(curved, immersive=True), curved]
    result["adapters"] = data.count("xr_runtime::gpu: wgpu AdapterInfo")
    result["sessions"] = data.count("xr_runtime::runtime: Session created")
    assert result["adapters"] == result["sessions"] == 1
    snap("returned")
    result["return_rgb_delta"] = delta("curved", "returned")
    assert result["return_rgb_delta"] < result["transform_rgb_delta"]
    pose(c, 0, 0)
    flat = result["flat_again"] = change("transform", chord, CLICK)
    assert flat["curve"] == 0
    assert change("reset", chord, "B") == base
    snap("reset")
    result["reset_rgb_delta"] = delta("flat", "reset")
    assert result["reset_rgb_delta"] < result["transform_rgb_delta"]


def main():
    result = {"status": "incomplete", "log": "m17.log"}
    try:
        with tempfile.TemporaryDirectory() as tmp:
            shutil.copyfile("android/sail.png", Path(tmp) / "sail.png")
            files = {
                "00.png": Path("android/sun.png"),
                "01-folder": Path(tmp),
                "02.png": Path("android/peaks.png"),
                "03.mp4": MEDIA / "vr-marker.mp4",
            }
            with session("m17", files, extras=("--ez", "static", "true")) as (
                c,
                _,
                log,
            ):
                run(c, log, result)
        result["status"] = "pass"
    finally:
        save("m17", result)


if __name__ == "__quest__":
    main()
