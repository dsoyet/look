# /// script
# requires-python = ">=3.12,<3.15"
# dependencies = ["psutil>=6", "pywin32>=310"]
# ///
"""Measure the instrumented Release window through application Present."""

import argparse
import ctypes
import itertools
import json
import math
import re
import subprocess
import threading
import time
from collections import defaultdict
from pathlib import Path

import psutil
import win32gui
import win32pdh as pdh

from bench import BIN, key, percentiles, sample, wait, window


def engines(pid, values, done):
    query = pdh.OpenQuery()
    try:
        counter = pdh.AddEnglishCounter(query, r"\GPU Engine(*)\Utilization Percentage")
        pdh.CollectQueryData(query)
        while not done.wait(0.35):
            pdh.CollectQueryData(query)
            data = pdh.GetFormattedCounterArray(counter, pdh.PDH_FMT_DOUBLE)
            matches = [
                v
                for k, v in data.items()
                if k.startswith(f"pid_{pid}_") and k.endswith("engtype_3D")
            ]
            if matches:
                values.append(sum(matches))
    except (pdh.error, AttributeError):
        pass
    finally:
        pdh.CloseQuery(query)


def run(args):
    ctypes.windll.user32.SetThreadDpiAwarenessContext(ctypes.c_void_p(-4))
    opts = ["--grid", args.grid] + (["--static"] if args.static else [])
    if not args.directory.is_dir() or not any(args.directory.iterdir()):
        raise ValueError("Select a nonempty directory")
    start = time.time_ns() // 1000
    p = subprocess.Popen(
        [BIN, args.directory, *opts],
        stderr=subprocess.PIPE,
        text=True,
        errors="replace",
    )
    records, samples = [], []
    done = threading.Event()

    def read():
        for line in p.stderr:
            fields = line.split()
            if len(fields) >= 2 and fields[0].startswith("us="):
                records.append(
                    (
                        int(fields[0][3:]),
                        fields[1],
                        dict(re.findall(r"(\w+)=([^ ]+)", line.strip())),
                    )
                )
            elif line.startswith("tex="):
                records.append(
                    (0, "video_upload", dict(re.findall(r"(\w+)=(\d+)", line)))
                )

    proc = psutil.Process(p.pid)
    reader = threading.Thread(target=read)
    reader.start()
    monitor = threading.Thread(target=sample, args=(proc, samples, done))
    monitor.start()
    utilization = []
    gpu = threading.Thread(target=engines, args=(p.pid, utilization, done))
    gpu.start()
    try:
        h = wait(p, lambda: window(p.pid))

        def frames(start=0):
            return [
                (t, d)
                for t, k, d in records[start:]
                if k == "grid" and int(d["visible"])
            ]

        def full(start=0):
            return next(
                (t for t, d in frames(start) if d["visible"] == d["total"]), None
            )

        page = wait(p, full)
        loader = int(records[0][2]["unix_us"]) - start
        result = {
            "loader_ms": loader / 1000,
            "first_ms": (loader + frames()[0][0]) / 1000,
            "page_ms": (loader + page) / 1000,
        }
        count = next(
            int(k.split("=")[1]) for _, k, _ in records if k.startswith("entries=")
        )
        n = int(args.grid[0]) ** 2

        def warm():
            return next(
                (
                    t
                    for t, d in frames()
                    if d.get("idle") == "true" and d["visible"] == d["total"]
                ),
                None,
            )

        end = wait(p, warm, 20)
        result["warm_ms"] = (loader + end) / 1000
        stages = defaultdict(list)
        counts = defaultdict(int)
        for t, k, d in records:
            if k == "decoded" and t <= end:
                name = d.get("ext") or "no_extension"
                stages[name].append(int(d["us_decode"]) / 1000)
                counts[name] += 3 if d["sample"] != "0" else 1
        result["decode_batch_ms"] = {k: percentiles(v) for k, v in stages.items()}
        result["samples_per_worker_s"] = {
            k: round(counts[k] * 1000 / sum(v), 2) for k, v in stages.items() if sum(v)
        }
        result["tiles_s"] = round(
            sum(k == "tile" for _, k, _ in records) * 1e6 / (loader + end), 1
        )

        def turn(vk):
            key(h, vk)
            key(h, vk, True)

        def latency(i):
            a = wait(
                p,
                lambda: next(
                    (
                        t
                        for t, k, d in records[i:]
                        if k == "key=PageDown" and d.get("down") == "true"
                    ),
                    None,
                ),
            )
            t = wait(
                p,
                lambda: next(
                    (t for t, d in frames(i) if t >= a and d["visible"] == d["total"]),
                    None,
                ),
            )
            return (t - a) / 1000

        if count > n:
            i = len(records)
            turn(34)
            result["hit_ms"] = latency(i)

            def mouse(msg, y):
                win32gui.PostMessage(h, msg, int(msg != 514), (y << 16) | 320)

            i = len(records)
            if args.mouse:
                height = win32gui.GetClientRect(h)[3]
                mouse(512, int(height * 0.05))
                mouse(513, int(height * 0.05))
                begin = time.monotonic()
                while (dt := time.monotonic() - begin) < args.drag:
                    mouse(512, int(height * (0.5 - 0.444 * math.cos(5 * dt))))
                    time.sleep(0.001)
                mouse(514, int(height * 0.05))
            else:
                turn(119)
                time.sleep(args.drag)
                turn(119)
            times = [t for t, d in frames(i)]
            result["drag_n"] = len(times)
            result["drag_ms"] = percentiles(
                [(b - a) / 1000 for a, b in itertools.pairwise(times)]
            )
            time.sleep(0.1)
            for _ in range(2):
                for vk in (34, 33):
                    for _ in range(min(12, (count - 1) // n)):
                        turn(vk)
                        time.sleep(0.015)
            # Measure from the final key of a burst to a complete destination.
            for _ in range(min(11, (count - 1) // n - 1)):
                turn(34)
                time.sleep(0.015)
            i = len(records)
            turn(34)
            result["recover_ms"] = latency(i)
        result["texture_mib"] = round(
            sum(
                int(d.get("upload_bytes", d.get("bytes", 0)))
                for _, k, d in records
                if k in ("upload", "video_upload")
            )
            / 2**20,
            2,
        )
        result["peak_mib"] = [
            max((s[i] or 0 for s in samples), default=0) or None for i in [0, 1]
        ]
        result["cpu_s"] = round(sum(proc.cpu_times()[:2]), 3)
        result["gpu_3d_percent"] = percentiles(utilization)
        result["fallbacks"] = sum(
            k == "tile" and d["fallback"] == "true" for _, k, d in records
        )
        result["startup_texture_mib"] = round(
            sum(
                int(d.get("upload_bytes", d.get("bytes", 0)))
                for _, k, d in records[
                    : next(
                        i
                        for i, (t, k, _) in enumerate(records)
                        if t == end and k == "grid"
                    )
                ]
                if k in ("upload", "video_upload")
            )
            / 2**20,
            2,
        )

        print(json.dumps(result), flush=True)
    finally:
        done.set()
        if p.poll() is None:
            if handle := window(p.pid):
                win32gui.PostMessage(handle, 16, 0, 0)
            try:
                p.wait(2)
            except subprocess.TimeoutExpired:
                p.kill()
        reader.join()
        monitor.join()
        gpu.join()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--grid", choices=["2x2", "3x3"], default="2x2")
    parser.add_argument("--static", action="store_true")
    parser.add_argument(
        "--mouse",
        action="store_true",
        help="Post Win32 pointer messages instead of driving the Gallery cosine sweep",
    )
    parser.add_argument("--drag", type=float, default=10)
    run(parser.parse_args())
