"""M30 checks inside the existing device lock and authorized test install."""

import io
import re
import runpy
import subprocess
import time
from pathlib import Path

from PIL import Image
from scroll_test import (
    FRAME,
    GRID,
    capture,
    covers,
    foreground,
    memory,
    pixels,
    rows,
    wait,
)

from mobile import TEST

SIZE = r"Mobile size=\[(\d+), (\d+)\]"
SURFACE = r"AHB -> Surface frame=(\d+) PTS=(-?\d+)"
ACTIVITY = TEST + "/android.app.NativeActivity"


def require(value, message):
    if not value:
        raise RuntimeError(message)
    return value


def bars(text):
    def visible(kind):
        found = re.findall(rf"\btype={kind}\b[^\n]*?\bvisible=(true|false)", text)
        # A gesture-only device can omit the navigation source entirely.
        return "true" in found if found else None

    return {
        "status_visible": visible("statusBars"),
        "navigation_visible": visible("navigationBars"),
        "transient": bool(
            re.search(
                r"mShowingTransientTypes=[^\n]*(?:statusBars|navigationBars)", text
            )
        ),
    }


def display(device):
    return device.adb(
        "shell",
        "dumpsys window displays | grep -E "
        "'mDisplayFrame=Rect|mDisplayCutout=|mShowingTransientTypes=|"
        "InsetsSource.*type=(statusBars|navigationBars)'",
    )


def window(device, pid, events, landscape=None):
    state = {}

    def ready():
        info = display(device)
        screen = re.search(r"mDisplayFrame=Rect\(0, 0 - (\d+), (\d+)\)", info)
        sizes = rows(events, SIZE)
        if not screen or not sizes:
            return False
        w, h = map(int, screen.groups())
        if landscape is not None and (w > h) != landscape:
            return False
        surface = list(map(int, sizes[-1][1].groups()))
        windows = device.adb(
            "shell", f"dumpsys window windows | grep -F -A 75 '{ACTIVITY}' || true"
        )
        frame = re.search(
            r"Frames:[^\n]*?\bframe=\[(-?\d+),(-?\d+)\]\[(\d+),(\d+)\]", windows
        )
        if not frame:
            return False
        rect = list(map(int, frame.groups()))
        state.update(
            bars(info),
            display_px=[w, h],
            frame_px=rect,
            surface_px=surface,
            full_bounds=rect == [0, 0, w, h] and surface == [w, h],
        )
        cutout = re.search(
            r"mDisplayCutout=DisplayCutout\{insets=Rect\((\d+), (\d+) - (\d+), (\d+)\)",
            info,
        )
        if cutout:
            state["cutout_insets_px"] = list(map(int, cutout.groups()))
        return (
            state["full_bounds"]
            and state["status_visible"] is False
            and state["navigation_visible"] is not True
            and not state["transient"]
        )

    state["immersive"] = bool(wait(ready, 6))
    foreground(device, pid)
    require("display_px" in state, "Missing display, window or Surface geometry")
    return state


def lifecycle(device, result):
    pid = device.start(TEST, "--es", "folder", "Favorites")

    def focus(name):
        return name in device.adb(
            "shell", "dumpsys window | grep mCurrentFocus || true"
        )

    with capture(device, pid) as events:
        require(wait(lambda: rows(events, GRID), 15), "Grid did not start")
        result["launch"] = window(device, pid, events, False)
        device.adb("shell", "wm user-rotation lock 1")
        result["landscape"] = window(device, pid, events, True)
        device.adb("shell", "wm user-rotation lock 0")
        result["portrait"] = window(device, pid, events, False)
        foreground(device, pid)
        device.adb("shell", "input keyevent HOME")
        require(wait(lambda: not focus(TEST), 4), "Home did not hide the test app")
        time.sleep(0.7)
        require(device.start(TEST) == pid, "Process changed on resume")
        require(wait(lambda: focus(TEST), 6), "No foreground on resume")
        result["resume"] = window(device, pid, events)
        # The pre-authorized package has no grant button. Visit its settings
        # directly and leave the existing toggle untouched.
        device.adb(
            "shell",
            "am start -W -a android.settings.MANAGE_APP_ALL_FILES_ACCESS_PERMISSION "
            f"-d package:{TEST}",
        )
        require(
            wait(lambda: focus("com.android.settings"), 6),
            "Missing permission settings",
        )
        device.adb("shell", "input keyevent BACK")
        require(wait(lambda: focus(TEST), 6), "Settings did not return to Look")
        result["settings_return"] = window(device, pid, events)
        result["grant_retained"] = device.granted(TEST)


def edge_swipe(device, pid, events, helpers, w, h):
    def top():
        foreground(device, pid)
        with Image.open(io.BytesIO(helpers["shot"]())) as image:
            return image.crop((0, 0, w, h // 20)).convert("L")

    # Pause the flat video first so changes at the edge can be compared.
    before = top()
    mark = len(events)
    device.adb("shell", f"input swipe {w // 3} 0 {w // 3} {h // 10} 170")
    shown = bars(display(device))
    focus = device.adb("shell", "dumpsys window | grep mCurrentFocus || true")
    if "NotificationShade" in focus:
        device.adb("shell", "cmd statusbar collapse")
        time.sleep(0.6)
        shown["shade_opened"] = True
    during = pixels(before, top())
    time.sleep(3.6)
    restored = window(device, pid, events)
    after = pixels(before, top())
    return {
        "during": shown,
        "shown": shown["transient"]
        or shown["status_visible"] is True
        or (
            not shown.get("shade_opened")
            and during["changed_16_pct"] > 0.1
            and after["changed_16_pct"] < during["changed_16_pct"] / 2
        ),
        "during_top": during,
        "restored_top": after,
        "restored": restored,
        "surface_size_changed": any(
            list(map(int, m.groups())) != [w, h] for _, m in rows(events[mark:], SIZE)
        ),
    }


def indexed(helpers, folder, size):
    files = helpers["entries"](folder)
    meta = helpers["shell"](
        "content query --uri content://media/external/video/media "
        "--projection _display_name:width:height "
        f"--where \"relative_path='Download/{folder}/'\" || true"
    )
    dimensions = {
        name: (int(w), int(h))
        for name, w, h in re.findall(
            r"_display_name=(.*), width=(\d+), height=(\d+)", meta
        )
    }
    candidates = [
        i
        for i, name in enumerate(files)
        if name.lower().endswith(helpers["VIDEO"])
        and (
            dimensions.get(name) == size
            if size
            else "180" not in name and 0 < dimensions.get(name, (0, 0))[0] <= 4096
        )
    ]
    return files, candidates


def select(helpers, folder, size):
    files, candidates = indexed(helpers, folder, size)
    lengths = helpers["sizes"](folder)
    fallback = None
    best_delay = float("inf")
    for i in sorted(candidates, key=lambda n: lengths.get(files[n], 1 << 60)):
        if size == (8192, 4096):
            return i, []
        cues = helpers["timestamps"](folder, files, files[i])
        # Favor natural playback or a nearby whole-minute tap into a real cue.
        delay = min(
            (a % 60_000_000 for a, _ in cues if a < 600_000_000),
            default=cues[0][0] if cues else float("inf"),
        )
        if fallback is None or delay < best_delay:
            fallback = i, cues
            best_delay = delay
            if delay < 5_000_000:
                break
    return fallback


def playback(device, helpers, folder, size, result, choice=None):
    choice = choice or select(helpers, folder, size)
    if choice is None:
        result["uncovered"] = "No matching indexed sample"
        return
    index, cues = choice
    pid = device.start(TEST, "--es", "folder", folder, "--ei", "index", str(index))
    with capture(device, pid) as events:

        def until(pattern, seconds=10, mark=0):
            def found():
                data = events[mark:]
                require(
                    not rows(
                        data,
                        r"panicked at|Video draw:|Video open failed|Video terminal Failed|No video at requested index",
                    ),
                    "Player or decoder failed",
                )
                return rows(data, pattern)

            return require(wait(found, seconds), "Missing signal " + pattern)[0]

        first, frame = until(r"AHB -> Surface frame=1 PTS=(-?\d+)", 25)
        click, tile = until(r"Thumbnail click index=(\d+) sample=\d+ pts_us=(-?\d+)")
        require(int(tile[1]) == index, "Wrong tile opened")
        _, codec = until(
            r"^MediaCodec=\S+ hardware=1 (video/\w+) (\d+)x(\d+) .*?profile=(-?\d+)"
        )
        _, opened = until(r"Video open vr180=(true|false)")
        actual = (int(codec[2]), int(codec[3]))
        result.update(
            hardware=True,
            codec=codec[1],
            profile=int(codec[4]),
            extent=actual,
            vr180=opened[1] == "true",
            click_to_first_ms=round((first - click) / 1e6, 3),
            pts_delta_us=int(frame[1]) - int(tile[2]),
        )
        require(size is None or actual == size, "Indexed dimensions changed")
        require(result["vr180"] == (size is not None), "Unexpected projection")
        result["window"] = window(device, pid, events)
        w, h = result["window"]["display_px"]
        until(r"AHB -> Surface frame=60 ", 15)
        result["playing_memory"] = memory(device, pid)

        def touch(x):
            foreground(device, pid)
            device.adb("shell", f"input tap {round(w * x)} {h // 2}")

        if size != (8192, 4096):
            if cues and not rows(events, helpers["CAPTION"]):
                position = int(rows(events, SURFACE)[-1][1][2])

                def delay(n):
                    target = position + n * 60_000_000
                    return (
                        min(
                            (
                                max(0, a - target)
                                for a, b in cues
                                if b > target + 500_000
                            ),
                            default=10**15,
                        )
                        + n * 1_000_000
                    )

                for _ in range(min(range(11), key=delay)):
                    touch(0.86)
                wait(lambda: rows(events, helpers["CAPTION"]), 13)
            touch(0.5)
            _, paused = until(r"paused=1 position_us=(\d+)")
            pts = int(paused[1])
            if any(a <= pts < b for a, b in cues):
                result["subtitle_band_edges"] = helpers["caption_edges"](
                    helpers["shot"]()
                )
            if size:
                device.adb("shell", "wm user-rotation lock 1")
                result["rotated"] = window(device, pid, events, True)
                w, h = result["rotated"]["display_px"]
                foreground(device, pid)
                device.adb(
                    "shell",
                    f"input swipe {w // 2} {h // 2} {w * 2 // 3} {h * 2 // 5} 300",
                )
            else:
                result["edge"] = edge_swipe(device, pid, events, helpers, w, h)
            mark = len(events)
            touch(0.5)
            _, resumed = until(r"paused=0 position_us=(\d+)", mark=mark)
            result["pause_retained"] = int(resumed[1]) == pts
            captions = rows(events, helpers["CAPTION"])
            result.update(
                subtitle_source=bool(cues),
                captions=len(captions),
                in_cue=sum(
                    any(a <= int(m[1]) < b for a, b in cues) for _, m in captions
                ),
                single_open=len(rows(events, "Video open vr180=")) == 1,
            )
        result["surface_frames_at_least"] = int(rows(events, SURFACE)[-1][1][1])
        foreground(device, pid)
        mark = len(events)
        device.adb("shell", "input keyevent BACK")
        back, _ = until("M30 back", mark=mark)
        until("Video terminal Stopped", mark=mark)
        returned, _ = until(FRAME, mark=mark)
        _, grid = until(GRID, mark=mark)
        result.update(
            same_grid=grid[1] == folder,
            back_to_grid_ms=round((returned - back) / 1e6, 3),
            returned_window=window(device, pid, events),
            return_covers=covers(events[mark:]),
            returned_memory=memory(device, pid),
        )


def k80(device, helpers, report):
    # MediaStore identifies the dimensions. Only the playback decoder's track
    # profile identifies Main or Main10. Never infer bit depth from a name.
    missing = {1: "vr180_8k_main", 2: "vr180_8k_main10"}
    size = (8192, 4096)
    attempts = 0
    for folder in ("Copy", "Favorites"):
        _, candidates = indexed(helpers, folder, size)
        for index in candidates[:4]:
            result = {}
            attempts += 1
            try:
                playback(device, helpers, folder, size, result, (index, []))
            except (
                RuntimeError,
                ValueError,
                IndexError,
                OSError,
                subprocess.SubprocessError,
            ) as error:
                result["error"] = (
                    str(error)
                    if isinstance(error, RuntimeError)
                    else type(error).__name__
                )
            finally:
                device.adb("shell", "am", "force-stop", TEST)
            profile = result.get("profile")
            if (
                result.get("codec") == "video/hevc"
                and result.get("extent") == size
                and profile in missing
            ):
                report[missing.pop(profile)] = result
            elif "error" in result:
                report.setdefault("other_8k_errors", []).append(result["error"])
            if not missing:
                break
        if not missing:
            break
    report["k80_8k_attempts"] = attempts
    for label in missing.values():
        report[label] = {"uncovered": "No matching HEVC profile observed"}


def check(device):
    require(
        device.model in ("25053RT47C", "25053RP5CC", "25060RK16C"),
        "Unexpected mobile target",
    )
    require(device.granted(TEST), "Expected an authorized test installation")
    helpers = runpy.run_path(
        str(Path(__file__).resolve().parents[1] / "mobile" / "accept.py"),
        init_globals={"serial": device.serial},
    )
    original = device.adb("shell", "wm user-rotation")
    require(re.fullmatch(r"free|lock [0-3]", original), "Unknown rotation policy")
    report = {}
    cases = [
        ("grid", None, None),
        ("flat", "Favorites", None),
        ("vr180", "Copy", (4096, 2048)),
    ]
    if device.model == "25053RP5CC":
        cases.append(("vr180_8k", "Copy", (8192, 4096)))
    try:
        for label, folder, size in cases:
            result = report[label] = {}
            try:
                device.adb("shell", "wm user-rotation lock 0")
                if folder is None:
                    lifecycle(device, result)
                else:
                    playback(device, helpers, folder, size, result)
            except (
                RuntimeError,
                ValueError,
                IndexError,
                OSError,
                subprocess.SubprocessError,
            ) as error:
                result["error"] = (
                    str(error)
                    if isinstance(error, RuntimeError)
                    else type(error).__name__
                )
            finally:
                device.adb("shell", "am", "force-stop", TEST)
        if device.model == "25060RK16C":
            device.adb("shell", "wm user-rotation lock 0")
            k80(device, helpers, report)
    finally:
        device.adb("shell", "wm user-rotation " + original)
        require(
            device.adb("shell", "wm user-rotation") == original,
            "Rotation restore failed",
        )
    return report


def tablet_regression(device, positions=(3, 7, 11, 15)):
    """Retry the four failing Copy positions, with no synthetic media."""
    require(device.model == "25053RP5CC", "Unexpected tablet")
    report = []
    for i in positions:
        result = {"position": i}
        report.append(result)
        try:
            pid = device.start(TEST, "--es", "folder", "Copy", "--ei", "index", str(i))
            with capture(device, pid) as events:

                def match(pattern, timeout=18, offset=0):
                    return require(
                        wait(lambda: rows(events[offset:], pattern), timeout),
                        "Missing " + pattern,
                    )[0]

                click, item = match(
                    rf"Thumbnail click index={i} sample=(\d+) pts_us=(\d+)"
                )
                result["actual_cover"] = bool(
                    rows(events, rf"Thumbnail (?:show )?index={i} sample=0 pts_us=")
                )
                _, track = match(
                    r"^MediaCodec=(\S+) hardware=1 video/hevc 8192x4096 duration_us=(\d+) profile=(\d+)"
                )
                first, frame = match("AHB -> Surface frame=1 PTS=(\\d+)")
                result.update(
                    codec=track[1],
                    duration_us=int(track[2]),
                    profile=int(track[3]),
                    first_ms=round((first - click) / 1e6, 3),
                    delta_us=int(frame[1]) - int(item[2]),
                )
                match("AHB -> Surface frame=60 ")
                result["draws_min"] = 60
                result["seek_gap_us"] = [
                    int(m[1]) - int(m[2])
                    for _, m in rows(events, r"seek request_us=(\d+) sync_us=(\d+)")
                ]
                result["vr180"] = bool(rows(events, "Video open vr180=true"))
                _, im = snapshot_for_check(device, pid)
                result["video_luma_range"] = list(im.getextrema())
                mark = len(events)
                device.adb("shell", "input keyevent BACK")
                match(FRAME, 10, mark)
                result["returned"] = True
                _, shown = match(
                    rf"Thumbnail show index={i} sample=([1-9]) pts_us=(\d+)", 28, mark
                )
                result["rotation"] = int(shown[1])
                result["timeout_count"] = len(
                    rows(events, rf"Thumbnail failed index={i} .*timeout")
                )
        except (RuntimeError, ValueError, IndexError) as e:
            result["error"] = (
                str(e) if isinstance(e, RuntimeError) else type(e).__name__
            )
        finally:
            device.adb("shell", "am", "force-stop", TEST)
        print("Tablet retry", result, flush=True)
    return report


def snapshot_for_check(device, pid):
    from scroll_test import snapshot

    foreground(device, pid)
    return snapshot(device)


def in_app_settings(device):
    require(not device.granted(TEST), "Expected fresh, ungranted package")
    pid = device.start(TEST)
    with capture(device, pid) as events:
        require(
            wait(lambda: rows(events, r"Grid path=\S+/files n="), 12), "No private Grid"
        )
        time.sleep(0.7)
        w, _ = map(int, rows(events, SIZE)[-1][1].groups())
        scale = float(
            rows(events, r"Mobile size=\[\d+, \d+\] scale=([\d.]+)")[-1][1][1]
        )
        foreground(device, pid)
        device.adb("shell", f"input tap {w // 2} {int(min(scale, w / 280) * 64)}")
        require(wait(lambda: rows(events, "Storage settings opened"), 6), "No intent")
        require(
            wait(
                lambda: (
                    "com.android.settings/"
                    in device.adb(
                        "shell", "dumpsys window | grep mCurrentFocus || true"
                    )
                ),
                6,
            ),
            "Missing Settings",
        )
        time.sleep(1.0)
        mark = len(events)
        device.adb("shell", "input keyevent BACK")
        require(wait(lambda: rows(events[mark:], FRAME), 8), "No redraw after return")
        restored = window(device, pid, events)
        require(restored["immersive"], "System bars remained visible")
        return {"same_process": True, "via_link": True, "restored": restored}
