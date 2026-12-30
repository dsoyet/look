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
    folder = entries("/sdcard").index("Movies")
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


if __name__ == "__quest__":
    parser = argparse.ArgumentParser()
    parser.add_argument("suite", choices=["grid", "play", "shared", "all"])
    parser.add_argument(
        "--clips", type=int, nargs=4, metavar=("FLAT_A", "FLAT_B", "SBS_A", "SBS_B")
    )
    args = parser.parse_args(sys.argv[1:])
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
