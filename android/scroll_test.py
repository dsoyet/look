# /// script
# requires-python = ">=3.11"
# dependencies = ["pillow>=11"]
# ///
"""M30 mobile measurements. Run one worker inside each pinned XR device lock."""

import argparse
import csv
import hashlib
import io
import json
import math
import os
import re
import runpy
import secrets
import shlex
import subprocess
import tempfile
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from itertools import pairwise
from pathlib import Path

from PIL import Image, ImageChops, ImageStat
from xr_report import stats

from mobile import TEST, TEST_APK, xr_tool

TRACE = Path("../gallery/target/trace.exe")

GRID = (
    r"Grid path=/sdcard/Download/(Favorites|Copy) n=(\d+) page=(\S+) "
    r"visible=(\d+) selected=(\d+) tree=\w+ cached=(\d+) bytes=(\d+) budget=(\d+)"
)
FRAME = r"M30 frame page=(\S+) render_us=(\d+) acquire_us=(\d+)"
TOUCH = r"M30 touch=(\w+) page=(\S+) y=(\S+)"
SHOW = r"Thumbnail show index=(\d+) sample=(\d+) pts_us=(-?\d+)"
# Fractions refer to the physical display. The pre-immersive window may be smaller.
GESTURES = (
    ("slow", 0.81, 0.18, 1250),
    ("return", 0.13, 0.87, 1150),
    ("fast", 0.82, 0.18, 110),
    ("reverse", 0.18, 0.82, 110),
    ("brake", 0.82, 0.18, 110),
)


@contextmanager
def capture(device, pid, epoch=False):
    # Keep a process-local stream so a long decode cannot roll early events
    # out of logcat's ring. Never write messages or captured images to disk.
    events = []
    with subprocess.Popen(
        [
            "adb",
            "-s",
            device.serial,
            "logcat",
            "-v",
            "threadtime",
            "-v",
            "epoch" if epoch else "monotonic",
            "-v",
            "usec",
            "--pid=" + pid,
            "LookMobile:I",
            "GalleryXR:I",
            "*:S",
        ],
        stdout=subprocess.PIPE,
        text=True,
        encoding="utf8",
        errors="replace",
    ) as stream:

        def read():
            for line in stream.stdout:
                if m := re.match(
                    r"\s*(\d+\.\d+)\s+\d+\s+\d+\s+\w\s+(?:LookMobile|GalleryXR)\s*: (.+)",
                    line,
                ):
                    events.append((round(float(m[1]) * 1e9), m[2]))

        reader = threading.Thread(target=read, daemon=True)
        reader.start()
        try:
            yield events
        finally:
            stream.terminate()
            reader.join(5)


def rows(events, pattern):
    regex = re.compile(pattern)
    return [(t, m) for t, msg in events if (m := regex.search(msg))]


def wait(check, timeout):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if value := check():
            return value
        time.sleep(0.1)


def foreground(device, pid):
    if device.adb("shell", "pidof", TEST) != pid or TEST + "/" not in device.adb(
        "shell", "dumpsys window | grep mCurrentFocus"
    ):
        raise RuntimeError("Test process or foreground changed")


def snapshot(device):
    png = subprocess.check_output(
        ["adb", "-s", device.serial, "exec-out", "screencap", "-p"], timeout=20
    )
    with Image.open(io.BytesIO(png)) as image:
        w, h = image.size
        region = image.crop((w // 8, h // 10, w - w // 8, h - h // 10))
        return image.size, region.convert("L").resize((192, 384), Image.Resampling.BOX)


def pixels(before, after):
    diff = ImageChops.difference(before, after)
    return {
        "changed_16_pct": round(
            100 * sum(diff.histogram()[16:]) / (diff.width * diff.height), 2
        ),
        "mean_abs_luma": round(ImageStat.Stat(diff).mean[0], 2),
    }


def memory(device, pid):
    pss = device.adb("shell", "dumpsys", "meminfo", "-s", pid)
    ram = device.adb("shell", "cat", "/proc/meminfo")
    total = re.search(r"TOTAL PSS:\s+(\d+)", pss)
    available = re.search(r"MemAvailable:\s+(\d+)", ram)
    return {
        "pss_kib": int(total[1]) if total else None,
        "available_kib": int(available[1]) if available else None,
    }


def latency(device, layer):
    output = device.adb(
        "shell", "dumpsys SurfaceFlinger --latency " + shlex.quote(layer)
    )
    period = re.match(r"\d+", output)
    # Column two is the actual present fence timestamp. Ignore pending fences.
    times = {
        int(t)
        for t in re.findall(r"(?m)^\s*\d+[ \t]+(\d+)[ \t]+\d+", output)
        if 0 < int(t) < 2**63 - 1
    }
    return int(period[0]) if period else 0, times


def surface(device):
    layers = device.adb("shell", "dumpsys SurfaceFlinger --list").splitlines()
    candidates = []
    for layer in layers:
        if TEST + "/" in layer:
            _, times = latency(device, layer)
            if times:
                candidates.append((max(times), len(times), layer))
    return max(candidates)[2] if candidates else None


def intervals(times):
    ms = [(b - a) / 1e6 for a, b in pairwise(times)]
    return {
        "frames": len(times),
        "span_ms": round(sum(ms), 3),
        "fps": round(1000 * len(ms) / sum(ms), 2) if sum(ms) else None,
        "interval_ms": stats(round(dt, 3) for dt in ms),
    }


def frame_times(path, pid):
    # Surface slices end at app completion. Match the app's display token to
    # the end of SurfaceFlinger's actual display frame and count each once.
    sql = f"""
    WITH app AS (
      SELECT DISTINCT display_frame_token
      FROM actual_frame_timeline_slice a JOIN process p USING(upid)
      WHERE p.pid={int(pid)} AND a.surface_frame_token IS NOT NULL
            AND a.dur>0 AND a.present_type!='Dropped Frame'
    ), clock AS (
      SELECT min(clock_value-ts) AS offset_ns, max(clock_value-ts)-min(clock_value-ts) AS spread
      FROM clock_snapshot WHERE clock_name='REALTIME'
    )
    SELECT DISTINCT d.ts+d.dur+offset_ns AS present_ns,
                    app.display_frame_token IS NOT NULL AS linked, spread
    FROM actual_frame_timeline_slice d LEFT JOIN app USING(display_frame_token), clock
    WHERE d.surface_frame_token IS NULL AND d.dur>0 AND d.present_type!='Dropped Frame'
    ORDER BY present_ns
    """
    result = subprocess.run(
        [str(TRACE), "query", "--quiet", "--format", "csv", str(path), sql],
        capture_output=True,
        timeout=30,
        check=True,
        text=True,
        encoding="utf8",
    )
    parsed = list(csv.DictReader(io.StringIO(result.stdout)))
    if not parsed:
        raise RuntimeError("No Perfetto display frames")
    spread = int(parsed[0]["spread"])
    if spread > 2_000_000:
        raise RuntimeError("Unstable FrameTimeline to logcat clock offset")
    display = {int(row["present_ns"]) for row in parsed}
    linked = {int(row["present_ns"]) for row in parsed if row["linked"] == "1"}
    return display, linked, spread


@contextmanager
def timeline(device, pid, report, height):
    # No logs, screenshots or media are captured by this trace.
    token = "look-" + secrets.token_hex(16)
    remote = f"/data/misc/perfetto-traces/{token}.pftrace"
    config = (
        "buffers: { size_kb: 16384 fill_policy: RING_BUFFER } "
        'data_sources: { config { name: "android.surfaceflinger.frametimeline" } } '
        "duration_ms: 65000"
    )
    windows = {}
    try:
        worker = device.adb(
            "shell",
            f"printf %s {shlex.quote(config)} | perfetto --background-wait --txt -c - -o {remote}",
            timeout=35,
        )
        if not worker.isdigit():
            raise RuntimeError("Missing Perfetto session")
        try:
            yield windows
        finally:
            device.adb(
                "shell",
                f"if grep -q {token} /proc/{worker}/cmdline; then kill -INT {worker}; fi; "
                f"while test -e /proc/{worker}; do sleep .05; done",
                timeout=70,
            )
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "frames.pftrace"
            device.adb("pull", remote, str(path))
            display, linked, spread = frame_times(path, pid)
    finally:
        device.adb("shell", f"rm -f {remote} && test ! -e {remote}")
    report["latency_layer"] = (
        "FrameTimeline process" if linked else "FrameTimeline display only"
    )
    report["clock_spread_us"] = round(spread / 1000, 3)
    for name, events in windows.items():
        result = report[name]
        data = summarize(events, linked or display, height, name == "brake")
        for field in ("actual", "drag_actual", "release_actual", "tail_ms"):
            result[field] = data[field]
        result["display_actual"] = summarize(events, display, height, name == "brake")[
            "actual"
        ]
    if windows and not report["slow"]["actual"]["frames"]:
        raise RuntimeError("FrameTimeline has no frames in the drag window")


def covers(events):
    records = rows(
        events, r"M30 covers hits=(\d+) total=(\d+) dynamic=(\d+) videos=(\d+)"
    )
    hits = sum(int(m[1]) for _, m in records)
    total = sum(int(m[2]) for _, m in records)
    dynamic = sum(int(m[3]) for _, m in records)
    videos = sum(int(m[4]) for _, m in records)
    return {
        "hits": hits,
        "total": total,
        "percent": round(100 * hits / total, 2) if total else None,
        "dynamic": dynamic,
        "videos": videos,
        "dynamic_pct": round(100 * dynamic / videos, 2) if videos else None,
    }


def summarize(events, times, height, brake):
    touches = rows(events, TOUCH)
    expected = ["Started", "Ended"] * (2 if brake else 1)
    if [m[1] for _, m in touches] != expected:
        raise RuntimeError("Missing or interrupted touch sequence")
    (down, start), (up, end) = touches[:2]
    frames = [(t, m) for t, m in rows(events, FRAME) if t >= down]
    if not frames:
        raise RuntimeError("Missing render timings")
    page, moving_until = float(end[2]), up
    for t, frame in frames:
        if t > up and float(frame[1]) != page:
            page, moving_until = float(frame[1]), t
    drag = float(end[2]) - float(start[2])
    fling = page - float(end[2])
    moving = [(t, m) for t, m in frames if t <= moving_until]
    presented = sorted(t for t in times if down <= t <= moving_until)
    data = {
        "touch_ms": round((up - down) / 1e6, 2),
        "finger_px": round(float(start[3]) - float(end[3]), 1),
        "start_page": float(start[2]),
        "release_page": float(end[2]),
        "stop_page": page,
        "drag_pages": round(drag, 5),
        "drag_px": round(height * drag, 1),
        "release_pages": round(fling, 5),
        "release_px": round(height * fling, 1),
        "release_ms": round((moving_until - up) / 1e6, 2),
        "actual": intervals(presented),
        "window_ms": round((moving_until - down) / 1e6, 3),
        "tail_ms": round((moving_until - presented[-1]) / 1e6, 3)
        if presented
        else None,
        "app_submit": intervals([t for t, _ in moving]),
        "drag_actual": intervals([t for t in presented if t <= up]),
        "release_actual": intervals([t for t in presented if t > up]),
        "render_ms": stats(int(m[2]) / 1000 for _, m in moving),
        "acquire_ms": stats(int(m[3]) / 1000 for _, m in moving),
        "covers": covers(events),
        "cancellations": len(rows(events, r"Thumbnail cancel index=")),
        "opened_or_selected": bool(
            rows(
                events,
                r"Thumbnail click |Video open |Mobile touch=select| selected=[1-9]",
            )
        ),
    }
    if brake:
        stop, touch = touches[2]
        second = float(touch[2])
        drift = [abs(float(m[1]) - second) for t, m in frames if t >= stop]
        data["brake"] = {
            "gap_ms": round((stop - up) / 1e6, 2),
            "travel_before_px": round((second - float(end[2])) * height, 1),
            "last_change_before_ms": round((stop - moving_until) / 1e6, 2),
            "max_drift_px": round(
                max(drift + [abs(float(touches[3][1][2]) - second)]) * height, 2
            ),
        }
    return data


def gesture(device, events, layer, display, height, action):
    name, y1, y2, duration = action
    w, h = display
    cmd = f"input swipe {w // 2} {round(h * y1)} {w // 2} {round(h * y2)} {duration}"
    if name == "brake":
        # A horizontal second touch has zero Y displacement, and also avoids
        # opening an item on the baseline which has no inertial movement.
        cmd += f" && input swipe {w * 4 // 10} {h // 2} {w * 6 // 10} {h // 2} 150"
    start = len(events)
    times, periods = set(), set()
    overflow = False
    previous = latency(device, layer)[1] if layer else set()
    with ThreadPoolExecutor(max_workers=1) as pool:
        swipe = pool.submit(device.adb, "shell", cmd)
        last, page = time.monotonic(), None
        deadline = last + duration / 1000 + 5
        while time.monotonic() < deadline:
            time.sleep(0.24)
            if layer:
                period, ring = latency(device, layer)
                if period:
                    periods.add(period)
                if previous and len(ring) >= 125 and not previous.intersection(ring):
                    overflow = True
                previous = ring
                times.update(ring)
            frames = rows(events[start:], FRAME)
            if frames and frames[-1][1][1] != page:
                page, last = frames[-1][1][1], time.monotonic()
            if swipe.done() and time.monotonic() - last >= 0.65:
                break
        else:
            raise RuntimeError("Scroll failed to settle")
        swipe.result()
    result = summarize(events[start:], times, height, name == "brake")
    result["refresh_hz"] = sorted(round(1e9 / p, 2) for p in periods)
    result["ring_gap"] = overflow
    return result


def rotation(events, page, n):
    # Require two different real samples of the same visible video while
    # stationary. Merely advancing the global sample counter is insufficient.
    first = math.floor(page * n) * n
    last = (math.ceil(page * n) + n) * n
    seen = {}
    for t, m in rows(events, SHOW):
        i, sample, pts = map(int, m.groups())
        if first <= i < last:
            if i in seen:
                start, previous, old_pts = seen[i]
                if previous != sample and sample and old_pts != pts:
                    return {"changed": True, "gap_ms": round((t - start) / 1e6, 2)}
            seen[i] = t, sample, pts


def measure(device, folder, report, timing_only=False):
    pid = device.start(TEST, "--es", "folder", folder)
    if timing_only and not TRACE.is_file():
        raise RuntimeError("Missing FrameTimeline trace processor")
    with capture(device, pid, epoch=TRACE.is_file()) as events:
        scan = wait(
            lambda: rows(events, rf"Scan path=/sdcard/Download/{folder} entries=(\d+)"),
            12,
        )
        if not scan or not rows(events, "Public storage available=true"):
            raise RuntimeError("Missing public directory scan")
        start, entry_count = scan[-1]
        count = int(entry_count[1])
        if not count:
            report["entries"] = 0
            return

        def cold():
            return [
                (t, m) for t, m in rows(events, GRID) if t >= start and m[1] == folder
            ]

        if not wait(lambda: any(int(m[4]) > 0 for _, m in cold()), 20):
            raise RuntimeError("No visible covers")
        first = next(t for t, m in cold() if int(m[4]))
        full = wait(
            lambda: next(
                (t for t, m in cold() if int(m[4]) >= min(count, int(m[2]) ** 2)), None
            ),
            18,
        )
        n = int(cold()[-1][1][2])
        size = list(
            map(int, rows(events, r"Mobile size=\[(\d+), (\d+)\]")[-1][1].groups())
        )
        report.update(
            entries=count,
            columns=n,
            surface_px=size,
            limit_pages=round(max(0, math.ceil(count / n) - n) / n, 5),
            scan_to_first_ms=round((first - start) / 1e6, 2),
            scan_to_full_ms=round((full - start) / 1e6, 2) if full else None,
            cold_memory=None if timing_only else memory(device, pid),
            cold_covers=covers(events),
        )
        wait(lambda: rows(events, r"Thumbnail show index=\d+ sample=[1-9]"), 5)
        foreground(device, pid)
        if timing_only:
            display = tuple(
                map(
                    int,
                    re.findall(r"(\d+)x(\d+)", device.adb("shell", "wm", "size"))[-1],
                )
            )
            if (display[0] > display[1]) != (size[0] > size[1]):
                display = display[::-1]
        else:
            display, before = snapshot(device)
        report["display_px"] = display
        layer = None if TRACE.is_file() else surface(device)
        report["latency_layer"] = (
            ("SurfaceView" if "SurfaceView" in layer else "window") if layer else None
        )
        from contextlib import nullcontext

        trace = (
            timeline(device, pid, report, size[1])
            if TRACE.is_file()
            else nullcontext({})
        )
        with trace as windows:
            for action in GESTURES if report["limit_pages"] else ():
                name = action[0]
                foreground(device, pid)
                mark = len(events)
                data = gesture(device, events, layer, display, size[1], action)
                report[name] = data
                windows[name] = events[mark:]
                if name == "slow" and not timing_only:
                    foreground(device, pid)
                    data["pixels"] = pixels(before, snapshot(device)[1])
                    mark = len(events)
                    data["rotation"] = wait(
                        lambda mark=mark, page=data["stop_page"]: rotation(
                            events[mark:], page, n
                        ),
                        10,
                    ) or {"changed": False}
                if name == "fast" and not timing_only:
                    report["fast_memory"] = memory(device, pid)
        foreground(device, pid)
        if timing_only:
            return
        grids = cold()
        report.update(
            warm_memory=memory(device, pid),
            peak_tiles=max(int(m[6]) for _, m in grids),
            peak_bytes=max(int(m[7]) for _, m in grids),
            budget_bytes=sorted({int(m[8]) for _, m in grids}),
            covers=covers(events),
            cancellations=len(rows(events, r"Thumbnail cancel index=")),
        )
        import cache_test

        report["cache"] = cache_test.cache(device, pid, events, folder)
        foreground(device, pid)


def run(args):
    device = runpy.run_path(str(xr_tool("android_install.py")))["Device"](args.serial)
    witness = Path(os.environ["TEMP"]) / f"Android-{device.physical}-Test.owner"
    owner = os.environ.get("LOOK_TEST_OWNER", "")
    if not owner.isdecimal() or witness.read_text().strip() != f"{owner} Look":
        raise RuntimeError("Run under the Look physical device lock")
    path = args.out or Path(f"dist/m30-{args.suite}-{args.phase}-{device.model}.json")
    path.parent.mkdir(parents=True, exist_ok=True)
    digest = hashlib.sha256(args.apk.read_bytes()).hexdigest()
    results = {"phase": args.phase, "apk_sha256": digest, "removed": False}

    def installed():
        return (
            f"package:{TEST}"
            in device.adb("shell", "pm", "list", "packages", TEST).splitlines()
        )

    def save():
        path.write_text(json.dumps(results, indent=2) + "\n", encoding="utf8")

    if installed():
        raise RuntimeError("Existing test installation preserved")
    device.wake()
    try:
        results["install"] = device.install(
            args.apk, TEST, test=True, authorize=args.suite != "settings"
        )
        if args.suite in ("folders", "pinch", "integrated"):
            import folder_test
            import pinch_test

            for name, run_check in (
                ("folders", folder_test.check),
                ("pinch", pinch_test.check),
            ):
                if args.suite not in (name, "integrated"):
                    continue
                try:
                    if name == "pinch" and args.eight_only:
                        cases = {
                            k: v
                            for k, v in pinch_test.choose(device).items()
                            if k.startswith("8k_")
                        }
                        if not cases:
                            raise RuntimeError("No matching indexed clips")
                        results[name] = run_check(device, cases)
                    else:
                        results[name] = run_check(device)
                except (
                    OSError,
                    ValueError,
                    RuntimeError,
                    IndexError,
                    subprocess.SubprocessError,
                ) as e:
                    results[name] = {
                        "error": str(e)
                        if isinstance(e, RuntimeError)
                        else type(e).__name__
                    }
                finally:
                    save()
                    print(name, "complete", flush=True)
                    device.adb("shell", "am", "force-stop", TEST)
        for folder in args.folders if args.suite in ("scroll", "disk") else ():
            report = results[folder] = {}
            try:
                if args.suite == "disk":
                    import disk_test

                    report.update(disk_test.run(device, folder))
                else:
                    measure(device, folder, report, args.timing_only)
            except (
                OSError,
                RuntimeError,
                IndexError,
                ValueError,
                subprocess.SubprocessError,
            ) as error:
                report["error"] = (
                    str(error)
                    if isinstance(error, RuntimeError)
                    else type(error).__name__
                )
            finally:
                save()
                print(folder, json.dumps(report), flush=True)
                device.adb("shell", "am", "force-stop", TEST)
        if args.suite == "settings":
            import fullscreen_checks

            results["settings"] = fullscreen_checks.in_app_settings(device)
        if args.suite == "tablet":
            import fullscreen_checks

            results["tablet"] = fullscreen_checks.tablet_regression(
                device, args.positions
            )
        if (
            args.phase == "after"
            and args.suite in ("disk", "fullscreen")
            and not args.timing_only
        ):
            import fullscreen_checks

            results["fullscreen"] = fullscreen_checks.check(device)
    finally:
        save()
        if installed():
            apk = device.adb("shell", "pm", "path", TEST).removeprefix("package:")
            if (
                device.adb("shell", "sha256sum " + shlex.quote(apk)).split()[0]
                != digest
            ):
                raise RuntimeError("Unknown test installation preserved")
            device.adb("uninstall", TEST, timeout=90)
            if installed():
                raise RuntimeError("Test package cleanup failed")
        results["removed"] = True
        save()
        print(path, flush=True)
    return int(
        any(
            "error" in results.get(folder, {})
            for folder in ("Favorites", "Copy", "folders", "pinch")
        )
        or any(
            "error" in row
            for row in results.get("pinch", {}).values()
            if isinstance(row, dict)
        )
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--serial", required=True)
    parser.add_argument("--phase", choices=("before", "after"), required=True)
    parser.add_argument("--apk", type=Path, default=TEST_APK)
    parser.add_argument("--out", type=Path)
    parser.add_argument(
        "--folders",
        choices=["Favorites", "Copy"],
        nargs="+",
        default=["Favorites", "Copy"],
    )
    parser.add_argument("--positions", type=int, nargs="+", default=[3, 7, 11, 15])
    parser.add_argument(
        "--suite",
        choices=[
            "scroll",
            "disk",
            "fullscreen",
            "tablet",
            "settings",
            "integrated",
            "folders",
            "pinch",
        ],
        default="scroll",
    )
    parser.add_argument("--eight-only", action="store_true")
    parser.add_argument("--timing-only", action="store_true")
    raise SystemExit(run(parser.parse_args()))
