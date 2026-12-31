"""M33. Call check(device) in the mobile test package's physical-device lock."""

import os
import secrets
import subprocess
import tempfile
import time
from contextlib import contextmanager
from pathlib import Path

from fullscreen_checks import indexed, require, window
from scroll_test import (
    GRID,
    capture,
    foreground,
    intervals,
    latency,
    memory,
    pixels,
    rows,
    snapshot,
    surface,
    wait,
)
from xr_report import stats

from mobile import TEST

PRESENT = (
    r"M33 present pts=(-?\d+) state=(\w+) zoom=(\S+) x=(\S+) y=(\S+) "
    r"yaw=(\S+) pitch=(\S+) fov=(\S+) gen=(\d+) input_us=(-?\d+)"
)
TRACK = r"^MediaCodec=(\S+) hardware=1 (video/\w+) (\d+)x(\d+) duration_us=(\d+) profile=(-?\d+) level=-?\d+ fps=(\S+)"


def build(folder):
    sdk = Path(os.environ["ANDROID_HOME"])
    api = sdk / "platforms/android-36/android.jar"
    jar = folder / "pinch.jar"
    subprocess.run(
        [
            "javac",
            "--release",
            "11",
            "-classpath",
            api,
            "-d",
            folder,
            Path(__file__).with_name("Pinch.java"),
        ],
        check=True,
        timeout=30,
    )
    subprocess.run(
        [
            "java",
            "-cp",
            sdk / "build-tools/36.0.0/lib/d8.jar",
            "com.android.tools.r8.D8",
            "--min-api",
            "30",
            "--lib",
            api,
            "--output",
            jar,
            folder / "Pinch.class",
        ],
        check=True,
        timeout=30,
    )
    return jar


@contextmanager
def injector(device):
    remote = "/data/local/tmp/look-pinch-" + secrets.token_hex(16) + ".jar"
    with tempfile.TemporaryDirectory() as work:
        jar = build(Path(work))
        try:
            device.adb("push", str(jar), remote)
            device.adb("shell", "chmod", "444", remote)

            def gesture(pid, w, h, mode):
                foreground(device, pid)
                device.adb(
                    "shell",
                    f"CLASSPATH={remote} app_process /system/bin Pinch {w} {h} {mode}",
                )

            yield gesture
        finally:
            device.adb("shell", f"rm -f {remote} && test ! -e {remote}")


def choose(device):
    from grid_order import entries

    names = {
        folder: entries(device, "/sdcard/Download/" + folder)
        for folder in ("Favorites", "Copy")
    }
    helpers = {
        "entries": names.get,
        "shell": lambda cmd: device.adb("shell", cmd),
        "VIDEO": (".mp4", ".mkv", ".webm", ".mov", ".m4v"),
    }

    def candidates(folder, size):
        files, indices = indexed(helpers, folder, size)
        # M30's indices preceded type-aware ordering. Use that order only to
        # select the same sample, then open its current physical Grid index.
        return sorted(indices, key=lambda i: files[i])

    flat = [
        i
        for i in candidates("Favorites", (1920, 1080))
        if "180" not in names["Favorites"][i]
    ] or candidates("Favorites", None)
    vr = candidates("Copy", (4096, 2048))
    cases = {}
    if flat:
        cases["flat"] = ("Favorites", flat[0])
    if vr:
        cases["vr180"] = ("Copy", vr[0])
    if device.model in ("25053RP5CC", "25060RK16C"):
        eight = candidates("Copy", (8192, 4096))
        old = sorted(names["Copy"])
        ordered = [names["Copy"].index(old[i]) for i in (3, 15) if i < len(old)]
        if (
            device.model == "25053RP5CC"
            and len(ordered) == 2
            and all(i in eight for i in ordered)
        ):
            eight = ordered
        elif len(eight) >= 4:
            eight = [eight[0], eight[3]]
        for label, i in zip(("8k_main", "8k_main10"), eight, strict=False):
            cases[label] = ("Copy", i)
    return cases


def transform(frame):
    return dict(
        zip(
            ("zoom", "x", "y", "yaw", "pitch", "fov"),
            (round(float(frame[i]), 5) for i in range(3, 9)),
            strict=True,
        )
    )


def playback(device, inject, folder, index, report):
    pid = device.start(TEST, "--es", "folder", folder, "--ei", "index", str(index))
    with capture(device, pid) as events:

        def until(pattern, mark=0, timeout=12):
            def poll():
                data = events[mark:]
                require(
                    not rows(
                        data,
                        r"panicked at|Video draw:|Video open failed|Video terminal Failed|No video at requested index",
                    ),
                    "Video unavailable",
                )
                return rows(data, pattern)

            return require(wait(poll, timeout), "Missing signal " + pattern)[0]

        first, frame = until(r"AHB -> Surface frame=1 PTS=(-?\d+)", timeout=30)
        click, tile = until(rf"Thumbnail click index={index} sample=\d+ pts_us=(-?\d+)")
        _, track = until(TRACK)
        _, opened = until(r"Video open vr180=(true|false)")
        vr = opened[1] == "true"
        report.update(
            extent=[int(track[3]), int(track[4])],
            profile=int(track[6]),
            hardware=True,
            codec=track[2],
            vr180=vr,
            source_fps=float(track[7]),
            click_to_draw_ms=round((first - click) / 1e6, 3),
            pts_delta_us=int(frame[1]) - int(tile[1]),
        )
        require(vr == (folder == "Copy"), "Unexpected projection")
        w, h = window(device, pid, events)["display_px"]
        report["surface_px"] = [w, h]
        until(r"AHB -> Surface frame=60 ", timeout=20)

        def tap(x):
            foreground(device, pid)
            device.adb("shell", f"input tap {round(w * x)} {h // 2}")

        def gesture(mode):
            mark = len(events)
            inject(pid, w, h, mode)
            _, pair = until(r"M33 pinch first=(\d+) second=(\d+)", mark, 3)
            require(pair[1] != pair[2], "Pointer IDs collapsed")
            _, last = until(r"M33 remaining=(\d+)", mark, 3)
            require(
                last[1] == pair[2 if mode == "handoff" else 1],
                "Unexpected surviving pointer",
            )
            time.sleep(0.15)
            data = events[mark:]
            require(
                not rows(
                    data,
                    r"Mobile touch=|M21 request |M21 execute |Video terminal |M30 back|Video open ",
                ),
                "Unexpected gesture side effect",
            )
            frames = rows(data, PRESENT)
            require(frames, "No update after gesture")
            return frames

        layer = surface(device)
        control = len(events)
        time.sleep(2.4)
        control_frames = rows(events[control:], PRESENT)
        report["control_submits"] = intervals(
            [t for t, m in control_frames if m[2] == "Playing"]
        )
        report["control_updates"] = intervals(
            [
                t
                for i, (t, m) in enumerate(control_frames)
                if i == 0 or m[1] != control_frames[i - 1][1][1]
            ]
        )
        before = len(events)
        cycling = gesture("cycle")
        submissions = [t for t, m in cycling if m[2] == "Playing"]
        require(len(submissions) > 2, "No playing frames")
        report["playing_submits"] = intervals(submissions)
        distinct = []
        pts = None
        for t, m in cycling:
            if m[1] != pts:
                distinct.append(t)
                pts = m[1]
        report["video_updates"] = intervals(distinct)
        report["actual_present"] = None
        if layer:
            _, ring = latency(device, layer)
            report["actual_present"] = intervals(
                sorted(t for t in ring if submissions[0] <= t <= submissions[-1])
            )
        report["playing_memory"] = memory(device, pid)

        mark = len(events)
        tap(0.5)
        until(r"paused=1 position_us=", mark)
        until(r"M33 present pts=-?\d+ state=Paused", mark)
        time.sleep(0.15)
        paused = rows(events[mark:], PRESENT)[-1][1]
        still = paused[1]
        previous = snapshot(device)[1]
        initial = transform(paused)
        report["initial"] = initial
        modes = (
            ("spread", "handoff", "shrink")
            if vr
            else ("spread", "translate", "handoff", "shrink")
        )
        for mode in modes:
            frames = gesture(mode)
            require(
                all(
                    m[1] == still and m[2] == "Paused" and m[9] == paused[9]
                    for _, m in frames
                ),
                "Paused timestamp or generation changed",
            )
            current = snapshot(device)[1]
            report[mode] = {
                "view": transform(frames[-1][1]),
                "pixels": pixels(previous, current),
                "submits": intervals([t for t, _ in frames]),
            }
            previous = current
        idle = len(events)
        time.sleep(0.35)
        report["idle_draws"] = len(rows(events[idle:], PRESENT))
        moving = events[before:idle]
        report["input_to_submit_ms"] = stats(
            int(m[10]) / 1000 for _, m in rows(moving, PRESENT) if int(m[10]) >= 0
        )
        report["two_id_gestures"] = len(rows(moving, r"M33 pinch first="))
        report["unexpected_seeks"] = len(rows(moving, "M21 request "))
        report["unexpected_flushes"] = len(rows(moving, "M21 execute "))
        report["paused_pts_held"] = True
        spread = report["spread"]["view"]
        hand = report["handoff"]["view"]
        final = report["shrink"]["view"]
        if vr:
            require(
                0.5235 <= spread["fov"] < initial["fov"]
                and spread["fov"] < final["fov"] <= 2.0945,
                "FOV did not follow span",
            )
            require(hand["yaw"] > spread["yaw"], "Remaining finger did not rotate")
        else:
            moved = report["translate"]["view"]
            require(
                spread["zoom"] > 2 and 1 < final["zoom"] < spread["zoom"],
                "Flat scale did not follow span",
            )
            report["anchor_error_px"] = round(
                abs(spread["x"] - 0.12 * (spread["zoom"] - 1)) * w / 2, 2
            )
            report["translate_error_px"] = round(
                abs(moved["x"] - spread["x"] - 0.24) * w / 2, 2
            )
            require(
                moved["x"] > spread["x"] and hand["x"] < moved["x"], "Flat pan failed"
            )
        require(
            all(report[mode]["pixels"]["mean_abs_luma"] > 0 for mode in modes),
            "No paused pixel change",
        )

        mark = len(events)
        tap(0.84 if int(track[5]) - int(still) > 65_000_000 else 0.16)
        until("M21 request ", mark)
        settled, _ = until("M21 settle ", mark, 20)
        require(
            wait(
                lambda: any(
                    t >= settled and m[2] == "Paused"
                    for t, m in rows(events[mark:], PRESENT)
                ),
                4,
            ),
            "Paused seek did not settle",
        )
        at_seek = rows(events[mark:], PRESENT)[-1][1]
        report["seek_elapsed_ms"] = round(
            (settled - rows(events[mark:], "M21 request ")[0][0]) / 1e6, 3
        )
        report["seek_retained"] = (
            transform(at_seek) == final and at_seek[9] != paused[9]
        )
        mark = len(events)
        tap(0.5)
        require(
            wait(lambda: len(rows(events[mark:], PRESENT)) >= 24, 8), "Resume timeout"
        )
        resumed = rows(events[mark:], PRESENT)[-1][1]
        report["resume_retained"] = (
            transform(resumed) == final
            and resumed[2] == "Playing"
            and resumed[9] == at_seek[9]
        )
        report["av_abs_ms"] = stats(
            round(abs(int(m[1]) - int(m[2])) / 1000, 3)
            for _, m in rows(events, r"AV clock_us=(\d+) pts_us=(\d+) paused=0")
        )
        report["opens"] = len(rows(events, "Video open vr180="))
        report["initializations"] = len(rows(events, TRACK))
        report["seek_count"] = len(rows(events, "M21 request "))
        report["caption_updates"] = len(rows(events, "Caption pts_us="))
        foreground(device, pid)
        mark = len(events)
        device.adb("shell", "input keyevent BACK")
        _, close = until(
            r"^close imported=(\d+) rendered=(\d+) decoded=(\d+) dropped=(\d+) preroll=(\d+)",
            mark,
        )
        report["resources"] = dict(
            zip(
                ("imported", "rendered", "decoded", "dropped", "preroll"),
                map(int, close.groups()),
                strict=True,
            )
        )
        _, grid = until(GRID, mark)
        report["returned"] = grid[1] == folder
        require(
            report["returned"]
            and report["opens"]
            == report["initializations"]
            == report["seek_count"]
            == 1
            and report["seek_retained"]
            and report["resume_retained"],
            "Playback continuity failed",
        )


def check(device, cases=None):
    require(
        device.model in ("25053RT47C", "25053RP5CC", "25060RK16C")
        and device.granted(TEST),
        "Expected authorized test app",
    )
    automatic = cases is None
    cases = cases if cases is not None else choose(device)
    report = {}
    with injector(device) as inject:
        for label, (folder, index) in cases.items():
            result = report[label] = {}
            try:
                require(folder in ("Favorites", "Copy"), "Unknown sample directory")
                playback(device, inject, folder, index, result)
                if label.startswith("8k_"):
                    require(
                        result["extent"] == [8192, 4096]
                        and result["codec"] == "video/hevc"
                        and result["profile"] == (2 if label == "8k_main10" else 1),
                        "Requested HEVC profile missing",
                    )
            except (
                OSError,
                ValueError,
                RuntimeError,
                IndexError,
                subprocess.SubprocessError,
            ) as e:
                result["error"] = (
                    str(e) if isinstance(e, RuntimeError) else type(e).__name__
                )
            finally:
                device.adb("shell", "am", "force-stop", TEST)
    if automatic:
        for label in ("flat", "vr180", "8k_main", "8k_main10"):
            if label not in report:
                reason = (
                    "Codec rejects 8192-wide HEVC"
                    if label.startswith("8k_") and device.model == "25053RT47C"
                    else "No matching indexed sample"
                )
                report[label] = {"uncovered": reason}
    return report
