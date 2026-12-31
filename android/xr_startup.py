"""Quest timings. Run the signed Operator package only inside the shared lock."""

if __name__ == "__main__":
    from quest import launch

    launch()

import argparse
import json
import math
import os
import re
import subprocess
import sys
import threading
import time
from contextlib import contextmanager

from operator_test import OUT, PKG, adb, aim, button, operator, tap
from real_test import entries, turn
from xr_report import (
    report_grid,
    report_play,
    report_samples,
    report_shared,
    sequence,
    summary,
)


def point(c, index, rows):
    cols = rows * 2 - 1
    yaw = math.radians(((cols - 1) / 2 - index % cols) * 120 / cols)
    pitch = math.radians(((rows - 1) / 2 - index // cols % rows) * 70 / rows)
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
    time.sleep(0.13)


def collect(stream, events):
    for line in stream:
        # Logcat monotonic timestamp plus thread ID. No paths or original text.
        match = re.match(r"\s*(\d+\.\d+)\s+\d+\s+(\d+)\s+\w\s+\w+\s*: (.+)", line)
        if not match:
            continue
        when, tid, message = match.groups()
        message = re.sub(r"^(?:look_xr|xr_runtime)(?:::\w+)*: ", "", message)
        if message.startswith("Scan path=/sdcard/Movies "):
            message = "Movies"
        elif hit := re.match(r"Hit .*? index=(\d+) ", message):
            message = "Hit " + hit[1]
        elif message.startswith(("Video draw:", "Video open failed:", "Thumbnail ")):
            if not re.match(r"Thumbnail (?:click |cancel |show |)index=\d+ ", message):
                message = "Failure" if ":" in message else "Other"
        elif not message.startswith(
            (
                "M27 ",
                "M30 ",
                "M31 ",
                "M32 ",
                "M21 ",
                "MediaCodec=",
                "thumb MediaCodec=",
                "open mono_ns=",
                "thumb buffer format=",
                "stream track=",
                "AV clock_us=",
                "AImage=",
                "buffer format=",
                "wgpu Vulkan AHB ->",
                "Submitted CompositionLayerProjection=",
                "Audio codec=",
                "AAudio rate=",
                "thumb close ",
                "close imported=",
                "seek request_us=",
                "paused=",
                "Back",
                "Sphere rows=",
                "Layout ",
                "Window create ",
                "Window close ",
                "Video terminal ",
                "VR180 enabled=",
                "Grid static=",
                "Public storage available=",
            )
        ):
            continue
        events.append((round(float(when) * 1e6), int(tid), message))


def wait(events, pattern, start=0, limit=8):
    end = time.monotonic() + limit
    while time.monotonic() < end:
        frozen = len(events)
        for i in range(start, frozen):
            if re.search(pattern, events[i][2]):
                return i
        start = frozen
        time.sleep(0.04)
    raise TimeoutError(pattern)


@contextmanager
def session(name):
    folder = entries("/sdcard", legacy=name.startswith("before")).index("Movies")
    with operator() as c:
        pid = adb("shell", "pidof", PKG)
        stream = subprocess.Popen(
            [
                "adb",
                "-s",
                os.environ["ANDROID_SERIAL"],
                "logcat",
                "-v",
                "threadtime",
                "-v",
                "monotonic",
                "-v",
                "usec",
                "--pid=" + pid,
                "LookXR:I",
                "GalleryXR:I",
                "*:S",
            ],
            stdout=subprocess.PIPE,
            text=True,
            encoding="utf8",
            errors="replace",
        )
        events = []
        reader = threading.Thread(
            target=collect, args=(stream.stdout, events), daemon=True
        )
        reader.start()
        try:
            wait(events, "Sphere rows=3 cols=5")
            wait(events, "M27 frame")
            turn(c, folder // 15)
            time.sleep(0.4)
            point(c, folder, 3)
            tap(c)
            wait(events, "^Movies$")
            yield c, events
        finally:
            stream.terminate()
            stream.wait(5)
            reader.join(5)
            (OUT / (name + ".json")).write_text(json.dumps(events), encoding="utf8")
            print(name, len(events), "events", flush=True)


def grid():
    with session("grid") as (c, events):
        if len(entries("/sdcard/Movies")) <= 30:
            raise RuntimeError(
                "The paging sequence requires at least three 3x5 Movies pages"
            )

        def page(rows, number, start, count, limit=55):
            i = wait(
                events,
                f"M27 cache .*visible={count} rows={rows} page={number} ",
                start,
                limit,
            )
            print(
                "Page",
                rows,
                number,
                round((events[i][0] - events[start][0]) / 1000),
                "ms",
                flush=True,
            )

        page(3, 0, wait(events, "^Movies$"), 15)
        for number in (1, 0, 1, 0):
            mark = len(events)
            tap(c, "Y", 1 if number == 0 else -1)
            page(3, number, mark, 15)
        turn(c, 2)
        turn(c, -2)
        mark = len(events)
        tap(c, "X", 1)
        page(2, 0, mark, 6)
        wait(events, r"Thumbnail index=\d+ sample=9 ", mark, 80)
        wait(events, r"Thumbnail show index=\d+ sample=[1-9]", mark)
        mark = len(events)
        tap(c, "X", -1)
        tap(c, "X", -1)
        page(4, 0, mark, 28, 90)

        def chord(key):
            button(c, "Grip", 1.0)
            tap(c, key)
            button(c, "Grip", 0.0)

        for layout in ("Quad", "Cylinder", "Sphere"):
            chord("ThumbstickClick")
            wait(events, "Layout " + layout, mark)
        aim(c, 3, 3)
        chord("A")
        wait(events, "Window create", mark)
        time.sleep(0.8)
        chord("B")
        wait(events, "Window close", mark)
        cjk = {
            i
            for i, name in enumerate(entries("/sdcard/Movies"))
            if re.search(r"[\u3400-\u9fff]", name)
        }
        shown = {
            int(m[1])
            for _, _, text in events
            if (m := re.match(r"Thumbnail show index=(\d+) ", text))
        }
        print("CJK total, shown", len(cjk), len(cjk & shown), flush=True)
    (OUT / "grid_samples.json").write_text(
        json.dumps(report_samples(events)), encoding="utf8"
    )
    (OUT / "grid_summary.json").write_text(
        json.dumps(report_grid(events), indent=2), encoding="utf8"
    )


def shared():
    from spatial_test import rotate, windows

    with session("shared") as (c, events):
        wait(
            events,
            "M27 cache .*visible=15 rows=3 page=0 slot=0",
            wait(events, "^Movies$"),
            45,
        )
        tap(c, "X", -1)
        wait(events, "M27 cache .*visible=28 rows=4 page=0 slot=0", limit=45)
        aim(c, 3, 3)
        button(c, "Grip", 1.0)
        tap(c, "A")
        button(c, "Grip", 0.0)
        start = wait(events, "Window create slot=1")
        panel = windows(events[start][2], "create", 1)[0]
        q = panel["rotation"]
        width = panel["width"]

        def panel_point(i):
            offset = rotate(
                q, ((i % 4 - 1.5) * width / 4, (1.5 - i // 4) * 0.75 * width / 4, 0.5)
            )
            c(
                "set_controller_pose",
                hand="right",
                pose_type="aim",
                base_space="local",
                position=[a + b for a, b in zip(panel["center"], offset)],
                orientation=q,
            )
            time.sleep(0.16)

        folder = entries("/sdcard").index("Movies")
        panel_point(5)
        tap(c, "X", -1)
        wait(events, "M27 cache .*rows=4 page=0 slot=1", start)
        turn(c, folder // 16)
        time.sleep(2)
        panel_point(folder % 16)
        tap(c)
        start = wait(events, "^Movies$", start)
        wait(events, "M27 insert .*shared=true slot=1", start, 6)
        wait(events, "M27 cache .*visible=16 rows=4 page=0 slot=1", start, 10)
        aim(c, 3, 3)
        button(c, "Grip", 1.0)
        tap(c, "B")
        button(c, "Grip", 0.0)
        wait(events, "Window close slot=1", start)
    (OUT / "shared_summary.json").write_text(
        json.dumps(report_shared(events), indent=2), encoding="utf8"
    )


def playback(rows, clips):
    plan = sequence(rows, clips)
    with session(f"play{rows}") as (c, events):
        if rows == 4:
            tap(c, "X", -1)
            wait(events, "Sphere rows=4")
        page = first = 0
        attempts = []
        try:
            for n, trial in enumerate(plan):
                index = trial["index"]
                trial["start"] = len(events)
                attempts.append(trial)
                try:
                    if not trial["cancel"]:
                        target = index // (rows * (rows * 2 - 1))
                        if n == 3:
                            turn(c, 2)
                            turn(c, -2)
                            page = 0
                        turn(c, target - page)
                        page = target
                        wait(events, f"Thumbnail show index={index} ", first, 80)
                    point(c, index, rows)
                    start = len(events)
                    button(c, "Trigger", 1.0)
                    if trial["cancel"]:
                        c(
                            "set_controller_input",
                            hand="right",
                            component="Trigger",
                            value=0.0,
                        )
                        time.sleep(0.035)
                        c(
                            "set_controller_input",
                            hand="right",
                            component="B",
                            value=1.0,
                        )
                        try:
                            wait(events, "Back", start, 3)
                        finally:
                            c(
                                "set_controller_input",
                                hand="right",
                                component="B",
                                value=0.0,
                            )
                        first = wait(events, "Video terminal", start, 4)
                        wait(events, "Sphere rows=", first)
                        continue
                    button(c, "Trigger", 0.0)
                    hit = wait(events, f"^Hit {index}$", start, 2)
                    frame = wait(events, r"wgpu Vulkan AHB -> XR x2 frame=1 ", hit, 12)
                    end = wait(
                        events,
                        r"Submitted CompositionLayerProjection=true .*projection_front=true",
                        frame,
                        2,
                    )
                    print(
                        rows,
                        n,
                        index,
                        "submitted_ms",
                        round((events[end][0] - events[hit][0]) / 1000),
                        flush=True,
                    )
                    if index in clips[2:]:
                        tap(c, "A")
                        wait(events, "VR180 enabled=true", end)
                    wait(events, "M27 settled", hit, 12)
                    wait(
                        events,
                        r"AV clock_us=.*source=(timestamp|read) played=[1-9]",
                        hit,
                        4,
                    )
                    wait(events, r"wgpu Vulkan AHB -> XR x2 frame=\d{2,} ", hit, 4)
                    if n == 1:
                        tap(c)
                        wait(events, "paused=1", end, 3)
                        tap(c)
                        wait(events, "paused=0", end, 3)
                        tap(c, "X")
                        wait(events, "M21 settle", end, 10)
                except TimeoutError as e:
                    trial["timeout"] = str(e)
                    print("Timeout", rows, n, e, flush=True)
                    if not any(
                        m.startswith("Thumbnail click")
                        for _, _, m in events[trial["start"] :]
                    ):
                        continue
                first = len(events)
                tap(c, "B")
                wait(events, "Sphere rows=", first)
        finally:
            (OUT / f"attempts{rows}.json").write_text(
                json.dumps(attempts), encoding="utf8"
            )
            trials = report_play(events, attempts)
            (OUT / f"timing{rows}.json").write_text(json.dumps(trials), encoding="utf8")
    return trials


def cache_pass(name, total):
    from xr_report import frames

    with session(name) as (c, events):
        origin = wait(events, "^Movies$")
        result = {"pages": []}
        pages = math.ceil(total / 15)

        def page(number, mark, delta):
            if delta:
                turn(c, delta)
            lo = wait(
                events,
                rf"^M27 cache .*visible=[1-9]\d* rows=3 page={number} ",
                mark,
                55,
            )
            hi = wait(
                events,
                rf"^M27 cache .*visible={min(15, total - number * 15)} rows=3 page={number} ",
                lo,
                55,
            )
            plan = wait(events, rf"^M27 plan rows=3 page={number} ", mark, 3)
            result["pages"].append(
                [
                    number,
                    round((events[lo][0] - events[plan][0]) / 1000, 3),
                    round((events[hi][0] - events[plan][0]) / 1000, 3),
                ]
            )
            return hi

        for number in range(pages):
            complete = page(
                number, origin if not number else len(events), int(number > 0)
            )
            if number == 0:
                try:
                    wait(events, r"^Thumbnail index=\d+ sample=9 ", origin, 35)
                    wait(events, r"^Thumbnail show index=\d+ sample=[1-9]", origin, 12)
                    result["rotation"] = True
                except TimeoutError:
                    result["rotation"] = False
            if args.disk:
                # The two traversals use the same readiness rule. Cover-ready
                # time is recorded before waiting for background writes.
                wall_until = time.monotonic() + 38
                while time.monotonic() < wall_until:
                    records = [
                        (int(m[1]), int(m[2]))
                        for _, _, text in events[origin:]
                        if (m := re.match(r"Thumbnail index=(\d+) sample=(\d+) ", text))
                    ]
                    keys = {(i, f) for i, f in records if i // 15 == number}
                    terminal = any(
                        (int(m[3]) and int(m[3]) <= int(m[1]) + int(m[2]))
                        for _, _, text in events[complete:]
                        if (
                            m := re.match(
                                r"M31 grid .*valid=(\d+) failed=(\d+) target=(\d+)",
                                text,
                            )
                        )
                    )
                    if terminal or (
                        keys
                        and len(keys) == 10 * len({i for i, f in keys})
                        and all(
                            frozenset(range(10))
                            == frozenset(k for j, k in keys if j == i)
                            for i in {j for j, _ in keys}
                        )
                    ):
                        break
                    time.sleep(0.2)
                result.setdefault("samples_per_page", []).append(len(keys))
        result["directory_ms"] = round(
            (events[complete][0] - events[origin][0]) / 1000, 3
        )
        for number in reversed(range(pages - 1)):
            page(number, len(events), -1)
        result["browse"] = frames(events[origin:])
        result["committed_before_backtrack"] = sum(
            m.startswith("M30 restore ") for t, _, m in events[origin : complete + 1]
        )
        result["codec_opens_to_complete"] = sum(
            m.startswith("thumb MediaCodec=")
            for t, _, m in events[origin : complete + 1]
        )
        result["preplay"] = len(events)
        target = original_position()
        page(target // 15, len(events), target // 15)
        point(c, target, 3)
        mark = len(events)
        tap(c)
        hit = wait(events, f"^Hit {target}$", mark)
        click = wait(events, f"Thumbnail click index={target} ", hit)
        first = wait(events, "AHB -> XR x2 frame=1 ", click, 15)
        submit = wait(
            events,
            "Submitted CompositionLayerProjection=true .*projection_front=true",
            first,
        )
        exact = wait(events, "M27 settled", first - 15, 12)
        result["video_ms"] = round((events[submit][0] - events[hit][0]) / 1000, 3)
        result["delta_us"] = int(events[exact][2].split("=")[-1]) - int(
            events[click][2].split("=")[-1]
        )
        result["hardware_8k"] = any(
            re.search(r"^MediaCodec=.*hardware=1 video/hevc 8192x4096 ", m)
            for _, _, m in events[hit:submit]
        )
        tap(c, "A")
        wait(events, "eye_order=0,1", submit, 8)
        mark = len(events)
        tap(c, "B")
        wait(events, f"Sphere rows=3 cols=5 page={target // 15} ", mark)
        mark = len(events)
        tap(c, "B")
        wait(events, "Sphere rows=3 cols=5 page=0 ", mark)
        folder = entries("/sdcard").index("Movies")
        point(c, folder, 3)
        mark = len(events)
        tap(c)
        entered = wait(events, "^Movies$", mark)
        wait(events, r"M27 cache .*visible=15 rows=3 page=0 ", entered, 55)
        result["directory_return"] = True
        pss = adb("shell", "dumpsys", "meminfo", "-s", adb("shell", "pidof", PKG))
        m = re.search(r"TOTAL PSS:\s+(\d+)", pss)
        result["pss_kib"] = int(m[1]) if m else None
        result["available_kib"] = int(
            re.search(r"MemAvailable:\s+(\d+)", adb("shell", "cat", "/proc/meminfo"))[1]
        )
        time.sleep(1.0)
        result["stats"] = report_grid(events)
        result["memory"] = [
            m for _, _, m in events if m.startswith(("M30 memory ", "M30 disk "))
        ][-4:]
        result["format_trials"] = next(
            (m for _, _, m in events if m.startswith("M30 compare ")), None
        )
        result["peak"] = {
            field: max(
                (
                    int(m[1])
                    for _, _, text in events
                    if text.startswith("M30 memory ")
                    and (m := re.search(rf"\b{field}=(\d+)", text))
                ),
                default=None,
            )
            for field in (
                "count",
                "resident",
                "budget",
                "inflight",
                "retiring",
                "gpu_budget",
                "gpu_usage",
                "available",
                "decoder",
                "evictions",
            )
        }
        result["restores"] = sum(
            m.startswith("M30 restore ")
            for _, _, m in events[origin : result["preplay"]]
        )
        result["upload_us"] = sum(
            int(m[1])
            for _, _, text in events[origin : result["preplay"]]
            if (m := re.search(r"M30 restore .*upload_us=(\d+)", text))
        )
        result["uploads_bytes"] = sum(
            int(m[1])
            for _, _, text in events[origin : result["preplay"]]
            if (m := re.search(r"M30 restore .*bytes=(\d+)", text))
        )
    (OUT / (name + "-summary.json")).write_text(json.dumps(result, indent=2))
    print(name, result["pages"], result["video_ms"], result["delta_us"], flush=True)
    return events[origin:click]


def verify_restores(cold, restart):
    """Match titles by stable Grid order over an unchanged test directory."""

    def samples(events, pattern):
        return {
            (int(m[1]), int(m[2])): int(m[3])
            for _, _, text in events
            if (m := re.match(pattern, text))
        }

    expected = samples(cold, r"Thumbnail index=(\d+) sample=(\d+) pts_us=(\d+)")
    restored = samples(restart, r"M30 restore index=(\d+) sample=(\d+) .*pts=(\d+)")
    matches = sum(restored.get(key) == pts for key, pts in expected.items())
    repeats = sum(
        (int(m[1]), int(m[2])) in restored
        for _, _, text in restart
        if (m := re.match(r"M27 sample index=(\d+) first=(\d+)", text))
    )
    report = {
        "generated": len(expected),
        "exact": matches,
        "restored": len(restored),
        "repeated_requests": repeats,
        "complete_sets": sum(
            all((i, k) in restored for k in range(10)) for i in {i for i, _ in restored}
        ),
    }
    (OUT / "cache-verification.json").write_text(json.dumps(report, indent=2))
    if not expected or matches != len(expected) or repeats:
        raise RuntimeError(
            "Review incomplete writes, changed samples or duplicate decode requests"
        )


def original_position():
    names = entries("/sdcard/Movies")
    return names.index(sorted(names)[25])


def original_clip(name, idx, partial):
    from xr_report import frames

    with session(name) as (c, events):
        home = wait(events, "^Movies$")
        turn(c, idx // 15)
        plan = wait(events, rf"^M27 plan rows=3 page={idx // 15} ", home, 5)
        first = wait(events, rf"^Thumbnail index={idx} sample=0 ", home, 40)
        if partial:
            try:
                wait(events, rf"^Thumbnail index={idx} sample=6 ", home, 21)
            except TimeoutError:
                wait(events, rf"^Thumbnail index={idx} sample=3 ", home, 10)
            time.sleep(2)
        else:
            wait(events, rf"^Thumbnail index={idx} sample=7 ", home, 45)
            wait(events, rf"^M31 slot index={idx} sample=9 ", home, 12)
        wait(events, rf"^Thumbnail show index={idx} sample=[1-9]", home, 9)
        time.sleep(0.7)
        ready = len(events)
        point(c, idx, 3)
        tap(c)
        hit = wait(events, f"^Hit {idx}$", ready)
        click = wait(events, f"Thumbnail click index={idx} ", hit)
        first_video = wait(events, "AHB -> XR x2 frame=1 ", click, 12)
        submit = wait(
            events,
            "Submitted CompositionLayerProjection=true .*projection_front=true",
            first_video,
        )
        exact = wait(events, "M27 settled", max(click, first_video - 30), 12)
        assert any(
            "MediaCodec=" in m
            and "hardware=1 video/hevc 8192x4096 duration_us=819285133 profile=2" in m
            for _, _, m in events[hit:submit]
        ), "Wrong target"
        tap(c, "B")
        wait(events, f"Sphere rows=3 cols=5 page={idx // 15} ", submit)
        report = {
            "index": idx,
            "cpu": frames(events[plan:hit]),
            "first_cover_ms": (events[first][0] - events[home][0]) / 1000,
            "click_to_stereo_ms": (events[submit][0] - events[hit][0]) / 1000,
            "pts_us": int(events[click][2].split("=")[-1]),
            "settled_us": int(events[exact][2].split("=")[-1]),
        }
        assert report["pts_us"] == report["settled_us"]
        samples = {}
        for _, _, m in events[home:ready]:
            if found := re.match(
                rf"Thumbnail index={idx} sample=(\d+) pts_us=(\d+)", m
            ):
                samples[int(found[1])] = int(found[2])
        assert len(set(samples.values())) == len(samples)
        from sample_report import summarize

        report.update(summarize(events, idx))
        report["samples"] = samples
        print(
            name,
            len(samples),
            "usable slots",
            report["click_to_stereo_ms"],
            "ms",
            flush=True,
        )
        (OUT / (name + "-summary.json")).write_text(json.dumps(report, indent=2))
        return report


if __name__ == "__quest__":
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "suite", choices=["grid", "play", "shared", "all", "cache", "original"]
    )
    parser.add_argument(
        "--clips", type=int, nargs=4, metavar=("FLAT_A", "FLAT_B", "SBS_A", "SBS_B")
    )
    parser.add_argument("--disk", action="store_true")
    parser.add_argument("--baseline", action="store_true")
    args = parser.parse_args(sys.argv[1:])
    if args.suite == "original":
        if args.baseline:
            original_clip("before", 25, True)
            print(adb("install", "-r", "dist/look-test.apk"), flush=True)
        target = original_position()
        repaired = original_clip("after", target, False)
        warm = original_clip("restart", target, False)
        if (
            set(repaired["samples"]) != set(range(8))
            or warm["restored"] != repaired["samples"]
            or warm["initialized"]
            or warm["decoded"]
        ):
            raise RuntimeError(
                "Partial cache did not restore the eight accessible timestamps"
            )
        if not {8, 9}.issubset(
            {f["sample"] for f in warm["faults"] if f["deferred"] == "true"}
        ):
            raise RuntimeError("Missing slot cooldown was not retained")
    if args.suite == "cache":
        total = len(entries("/sdcard/Movies"))
        cold = cache_pass("cold", total)
        if args.disk:
            verify_restores(cold, cache_pass("restart", total))
        shared()
    if args.suite in ("play", "all") and not args.clips:
        parser.error("Choose two 4K and two Main10 8K Movies indices")
    if args.suite in ("grid", "all"):
        grid()
    if args.suite in ("shared", "all"):
        shared()
    if args.suite in ("play", "all"):
        trials = []
        for rows in (3, 4):
            trials.extend(playback(rows, args.clips))
        result = summary(trials, args.clips)
        (OUT / "play_summary.json").write_text(
            json.dumps(result, indent=2), encoding="utf8"
        )
        print(json.dumps(result))
        if any("failure" in trial for trial in trials):
            raise RuntimeError("Failed playback attempts. See anonymous trial timings.")
