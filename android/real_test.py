"""Read-only Operator checks. Keep paths and unsanitized logs in memory only."""

if __name__ == "__main__":
    from quest import launch

    launch()

import argparse
import json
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
    return math.radians((2 - index % 5) * 120.4 / 5), math.radians(
        (1 - index // 5 % 3) * 70.4 / 3
    )


def point(c, index, origin=(0, 0, 0)):
    yaw, pitch = angles(index)
    if any(origin):
        x, y, z = origin
        dx = -2 * math.cos(pitch) * math.sin(yaw) - x
        dy = 2 * math.sin(pitch) - y
        dz = -2 * math.cos(pitch) * math.cos(yaw) - z
        yaw, pitch = math.atan2(-dx, -dz), math.atan2(dy, math.hypot(dx, dz))
    a, b = math.cos(yaw / 2), math.sin(yaw / 2)
    d, e = math.cos(pitch / 2), math.sin(pitch / 2)
    c(
        "set_controller_pose",
        hand="right",
        pose_type="aim",
        base_space="view",
        position=origin,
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


def silhouette(rgb, cx, half):
    """Measure one tile's latitude arc against its own chord on black VR."""
    from statistics import median

    w, h = rgb.size
    pixels = rgb.convert("L").load()
    # The outer rows are closer to the camera than the central markers.
    mid = cx + 0.18 * (cx - w / 2)
    span = int(0.82 * half)
    arcs = {}
    for edge, start, step in (("top", 0, 1), ("bottom", h - 1, -1)):
        depths = []
        for i in range(-4, 5):
            x = round(mid + i * span / 4)
            samples = []
            for u in range(x - 4, x + 5):
                for d in range(h * 2 // 5):
                    if all(pixels[u, start + step * (d + k)] > 16 for k in range(3)):
                        samples.append(d)
                        break
            if len(samples) < 6 or min(samples) < 2:
                break
            depths.append(median(samples))
        if len(depths) != 9:
            continue
        left, right = depths[0], depths[-1]
        sag = depths[4] - (left + right) / 2
        # A short latitude arc in perspective is locally quadratic. Reject
        # interrupted silhouettes and isolated dark features inside a tile.
        residual = max(
            abs(d - (left + i * (right - left) / 8 + sag * i * (8 - i) / 16))
            for i, d in enumerate(depths)
        )
        if sag >= 1.5 and residual <= 1.5:
            arcs[edge] = {
                "chord_width_px": 2 * span,
                "sag_px": sag,
                "max_residual_px": round(residual, 3),
            }
    return arcs


def viewpoints(c):
    """Track the four blue selection corners on a stationary headset."""
    from statistics import median

    from PIL import Image

    if "PLAY_AUDIO: ignore" not in adb(
        "shell", "cmd", "appops", "get", "com.oculus.metacam", "PLAY_AUDIO"
    ):
        raise RuntimeError("Muted MetaCam required")
    aim(c, 3, 3)  # Keep the pointer outside the wall.
    centers = {}
    arcs = {}
    for name, dx, dy in (
        ("center", 0, 0),
        ("left", -0.4, 0),
        ("right", 0.4, 0),
        ("up", 0, 0.4),
        ("down", 0, -0.4),
    ):
        axis = "X" if dx else "Y"
        path = OUT / (name + ".png")
        try:
            button(c, axis, dx or dy)
            time.sleep(0.25)
            shot(name)
            with Image.open(path) as capture:
                rgb = capture.convert("RGB")
        finally:
            path.unlink(missing_ok=True)
            button(c, axis, 0)
        # Search near each projected corner. Track the marker hue rather than
        # differences in the underlying videos, which continue to animate.
        w, h = rgb.size
        pixels = rgb.load()
        # MetaCam's optical centre can be offset from the image centre.
        cx, cy = centers.get("center", (0.5, 0.5))
        corners = []
        for i in (-1, 1):
            for j in (-1, 1):
                x = int(w * (cx - dx * 0.3 + i * 0.11))
                y = int(h * (cy + dy * 0.3 + j * 0.11))
                r = int(min(w, h) * 0.09)
                matches = []
                for u in range(x - r, x + r):
                    for v in range(y - r, y + r):
                        red, green, blue = pixels[u, v]
                        if (
                            blue > 211
                            and 49 < green - red < 104
                            and 19 < blue - green < 63
                        ):
                            matches.append((u / w, v / h))
                if len(matches) < 8:
                    raise RuntimeError(f"Missing selection corner {i},{j} at {name}")
                corners.append([median(values) for values in zip(*matches)])
        centers[name] = [round(sum(v) / 4, 4) for v in zip(*corners)]
        left = (corners[0][0] + corners[1][0]) * w / 2
        right = (corners[2][0] + corners[3][0]) * w / 2
        arcs[name] = silhouette(rgb, (left + right) / 2, (right - left) / 2)
    x, y = centers["center"]
    if not (
        centers["left"][0] > x + 0.04
        and centers["right"][0] < x - 0.04
        and centers["up"][1] > y + 0.04
        and centers["down"][1] < y - 0.04
    ):
        raise RuntimeError("Missing off-axis parallax")
    if not all(arcs.values()):
        raise RuntimeError("Inconclusive latitude edges.")
    return {"marker_centers": centers, "latitude_arcs": arcs}


def spatial(c, clips, files, wait, log):
    def action(pattern, fn, *args):
        start = len(log())
        fn(c, *args)
        return wait(pattern, start=start)

    def chord(c, key):
        button(c, "Grip", 1.0)
        try:
            tap(c, key)
        finally:
            button(c, "Grip", 0.0)

    wait("Sphere rows=3 cols=5 page=0 tiles=15 ", 60)
    result = {"hits": [], "playback": []}
    for selected, i in enumerate((7, 5, 9, 2, 12), 1):
        point(c, i, (0.23, -0.14, -0.28))
        hit = action(
            rf"(?s)Hit x=(\S+) y=(\S+) index={i} .*selected={selected} ",
            chord,
            "Trigger",
        )
        result["hits"].append([i, float(hit[1]), float(hit[2])])
        if selected == 1:
            result["synthetic_views"] = viewpoints(c)
    wait(r"Thumbnail show index=\d+ sample=[1-9]", 90)
    samples = {}
    for i, pts in re.findall(
        r"Thumbnail show index=(\d+) sample=\d+ pts_us=(\d+)", log()
    ):
        samples.setdefault(i, set()).add(pts)
    result["rotating_tiles"] = sum(len(times) > 1 for times in samples.values())
    if not result["rotating_tiles"]:
        raise RuntimeError("Missing distinct thumbnail timestamps")
    action(r"tree=true", tap, "A")
    action(r"tree=false", tap, "A")
    if len(files) > 15:
        point(c, 12)
        button(c, "Trigger", 1.0)
        point(c, 2)
        action("Sphere rows=3 cols=5 page=1", button, "Trigger", 0.0)
        action("Sphere rows=3 cols=5 page=0", tap, "Y", 1)
        result["drag_page"] = True
    else:
        print("Uncovered: multiple pages")
    for rows, direction in ((2, 1), (3, -1), (4, -1), (3, 1)):
        action(f"Sphere mesh rows={rows} ", tap, "X", direction)
    action(
        r"CompositionLayerProjection=true .*CompositionLayerPassthroughFB=true",
        tap,
        "ThumbstickClick",
    )
    for layout, layer in (
        ("Quad", "panels=1 cylinders=0"),
        ("Cylinder", "panels=1 cylinders=1"),
        ("Sphere", "panels=0 cylinders=0"),
    ):
        action(
            rf"(?s)Layout {layout}.*CompositionLayerPassthroughFB=true {layer}",
            chord,
            "ThumbstickClick",
        )
    aim(c, 3, 3)
    action(r"(?s)Window create slot=1.*panels=2 ", chord, "A")
    action(r"(?s)Window close slot=1.*Sphere rows=3 cols=5", chord, "B")
    page = 0
    for stereo in (False, True):
        candidates = [i for i in clips if ("180" in files[i]) == stereo]
        if not candidates:
            print("Uncovered:", "VR180" if stereo else "ordinary")
            continue
        index = candidates[0]
        turn(c, index // 15 - page)
        page = index // 15
        wait(f"Thumbnail show index={index} ", 60)
        point(c, index)
        start = len(log())
        tap(c)
        wait("AHB -> XR x2", 20, start)
        click = wait(
            rf"Thumbnail click index={index} sample=(\d+) pts_us=(\d+)", start=start
        )
        shown = re.findall(
            rf"Thumbnail show index={index} sample=(\d+) pts_us=(\d+)",
            log()[: start + click.start()],
        )
        if not shown or shown[-1] != click.groups():
            raise RuntimeError("Displayed thumbnail and click have different PTS")
        if stereo:
            action(
                "(?s)VR180 enabled=true.*CompositionLayerPassthroughFB=false", tap, "A"
            )
            wait("eye_order=0,1", start=start)
            action(
                "(?s)VR180 enabled=false.*CompositionLayerPassthroughFB=true", tap, "A"
            )
        action(rf"(?s)selected=5 .*Sphere rows=3 cols=5 page={page} ", tap, "B")
        result["playback"].append({"stereo": stereo, "matched_thumbnail_pts": True})
    action(
        r"CompositionLayerProjection=true .*CompositionLayerPassthroughFB=false",
        tap,
        "ThumbstickClick",
    )
    result["visible_cjk_names"] = sum(
        bool(re.search(r"[\u3400-\u9fff]", f)) for f in files[:15]
    )
    return result


def playback(c, log, wait, index, stereo, capture, quick=False):
    wait(f"Thumbnail show index={index} ", 60)
    start = len(log())
    point(c, index)
    tap(c)
    wait("AHB -> XR x2", 20, start)
    if quick:
        wait(
            r"Submitted CompositionLayerProjection=true .*projection_front=true",
            5,
            start,
        )
        wait(r"MediaCodec=\S+ hardware=1 ", 5, start)
        wait(r"AHB -> XR x2 frame=60 ", 15, start)
        if stereo:
            tap(c, "A")
            wait("eye_order=0,1", 6, start)
        tap(c)
        wait("paused=1", 5, start)
        tap(c)
        wait("paused=0", 5, start)
        mark = len(log())
        tap(c, "B")
        wait(r"Sphere rows=3 cols=5 .*eyes=2", 8, mark)
        return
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
                if match := re.search(pattern, log()[start:]):
                    return match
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
                if not clips or clips[0] >= 15 or len(files) < 15:
                    raise RuntimeError("Need a full first Movies page including video")
                result = spatial(c, clips, files, wait, log)
            elif suite == "playback":
                if not clips:
                    raise RuntimeError("Uncovered: no Movies videos")
                page = 0
                for stereo in (False,) if args.capture_caption else (False, True):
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
                    playback(
                        c,
                        log,
                        wait,
                        index,
                        stereo,
                        args.capture_caption and not stereo,
                        args.quick,
                    )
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
            if suite == "spatial":
                (OUT / "sphere.json").write_text(
                    json.dumps(result, indent=2) + "\n", encoding="utf8"
                )
            print(suite, "passed")
        finally:
            stream.terminate()
            stream.wait(5)
            reader.join(5)
            safe = [
                s
                for s in lines
                if re.search(
                    r": (Caption |M21 |MediaCodec=|wgpu Vulkan AHB |AV clock_us=|VR180 enabled=|Thumbnail click |seek request|paused=|close imported=|buffer format=|Sphere rows=|Sphere mesh rows=|Sphere released|Layout |Submitted CompositionLayerProjection|MR requested=|Thumbnail show index=)",
                    s,
                )
            ]
            (OUT / "metrics.log").write_text("".join(safe), encoding="utf8")


if __name__ == "__quest__":
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "suite", choices=("hands", "inventory", "smoke", "lock", "spatial", "playback")
    )
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--capture-caption", action="store_true")
    mode.add_argument(
        "--quick", action="store_true", help="Short integrated release check"
    )
    parser.add_argument("--window-index", type=int)
    parser.add_argument("--stereo-index", type=int)
    parser.add_argument("legacy_case", nargs="?")
    args = parser.parse_args(sys.argv[1:])
    if args.legacy_case:
        print("Fixture selectors are retired. Using real media and reporting coverage.")
    run(args)
