# /// script
# requires-python = ">=3.12,<3.15"
# dependencies = ["psutil>=6", "pywin32>=310"]
# ///
"""Drive a Release window with targeted Win32 messages and collect stage timings."""

import argparse
import json
import math
import os
import re
import subprocess
import threading
import time
from itertools import pairwise
from pathlib import Path

import psutil
import win32api
import win32gui
import win32pdh as pdh
import win32process

ROOT = Path(__file__).resolve().parent
BIN = ROOT / "target/bench/preview.exe"


def window(pid):
    handles = []

    def visit(h, _):
        if (
            win32gui.IsWindowVisible(h)
            and win32process.GetWindowThreadProcessId(h)[1] == pid
            and win32gui.GetWindowText(h) == "Preview"
        ):
            handles.append(h)

    win32gui.EnumWindows(visit, None)
    return handles[0] if handles else None


def wait(process, condition, timeout=30):
    until = time.monotonic() + timeout
    while process.poll() is None and time.monotonic() < until:
        result = condition()
        if result:
            return result
        time.sleep(0.005)
    raise RuntimeError(f"Missing window or frame, exit={process.poll()}")


def key(h, vk, up=False, system=False):
    flags = 1 | (win32api.MapVirtualKey(vk, 0) << 16)
    if 33 <= vk <= 40:
        flags |= 1 << 24
    if system:
        flags |= 1 << 29
    if up:
        flags |= 0xC0000000
    win32gui.PostMessage(h, (260 if system else 256) + up, vk, flags)


def percentiles(values):
    if not values:
        return None
    values = sorted(values)
    return [
        round(values[math.ceil(p * len(values)) - 1], 3) for p in (0.50, 0.95, 0.99)
    ]


def sample(proc, samples, done, interval=0.2):
    query = pdh.OpenQuery()
    counter = None
    try:
        try:
            counter = pdh.AddEnglishCounter(
                query, r"\GPU Process Memory(*)\Dedicated Usage"
            )
        except (pdh.error, AttributeError):
            counter = None
        while not done.is_set():
            dedicated = None
            if counter:
                try:
                    pdh.CollectQueryData(query)
                    data = pdh.GetFormattedCounterArray(counter, pdh.PDH_FMT_LARGE)
                    matches = [
                        v for k, v in data.items() if k.startswith(f"pid_{proc.pid}_")
                    ]
                    if matches:
                        dedicated = round(sum(matches) / 2**20, 1)
                except pdh.error:
                    counter = None
            try:
                samples.append(
                    [
                        round(proc.memory_info().rss / 2**20, 1),
                        dedicated,
                        proc.num_threads(),
                        proc.num_handles(),
                    ]
                )
            except psutil.NoSuchProcess:
                break
            done.wait(interval)
    finally:
        pdh.CloseQuery(query)


class Trace:
    def __init__(self):
        self.events = []
        self.frames = []
        self.content = {}
        self.video = []
        self.upload = 0
        self.mesh = 0
        self.failed = False

    def read(self, stream, raw):
        opened = 0
        current = 0
        valid = False
        for line in stream:
            if raw:
                print(line.rstrip(), flush=True)
            if not re.match(r"^us=\d+ \S+", line):
                self.video.append(line.strip())
                if line.startswith("space_us="):
                    self.content[current] = opened + int(line.split("=")[1])
                continue
            t, kind, *args = line.split()
            us = int(t[3:])
            fields = dict(kv.split("=", 1) for kv in args if "=" in kv)
            if kind == "open":
                current = int(fields["id"])
                opened = us
                valid = False
            elif kind == "gallery":
                opened = us
            elif kind == "draw":
                valid = (
                    fields["kind"] in ("Audio", "Model")
                    or int(fields["labels"]) > 0
                    or int(fields["photos"]) > 0
                )
            elif (
                kind == "present"
                and not valid
                and current
                and not self.content.get(current)
            ):
                # Before a video switch the host clears the previous frame.
                # Gallery starts immediately after this Present.
                opened = us
            elif kind == "present" and valid:
                self.frames.append(us)
                self.content.setdefault(current, us)
            elif kind == "upload":
                self.upload += int(fields["bytes"])
            elif kind == "mesh":
                self.mesh += int(fields["bytes"])
            elif kind == "error":
                self.failed = True
            self.events.append((us, kind, fields))

    def result(self, start):
        first = {}
        stages = {}
        updates = []
        returns = []
        upload = None
        writes = []
        switches = []
        switch = None
        for us, kind, fields in self.events:
            first.setdefault(kind, us)
            if kind == "entry":
                stages["loader_ms"] = (int(fields["unix_us"]) - start) / 1000
            elif kind in ("submit", "present") and int(fields.get("input_us", 0)):
                (updates if kind == "submit" else returns).append(
                    int(fields["input_us"]) / 1000
                )
            elif kind == "upload":
                upload = us
            elif kind == "uploaded" and upload is not None:
                writes.append((us - upload) / 1000)
                upload = None
            elif kind == "switch" and "open" in first:
                switch = us
            elif kind == "open" and switch is not None:
                switches.append((self.content[int(fields["id"])] - switch) / 1000)
                switch = None
            elif kind in ("index", "gpu_draw"):
                stages[kind] = fields
        for kind in (
            "window",
            "device",
            "load",
            "ready",
            "submit",
            "present",
            "audio_write",
            "index",
        ):
            if kind in first:
                stages[kind + "_ms"] = first[kind] / 1000
        stages["launch_to_content_ms"] = round(
            stages["loader_ms"] + self.content[1] / 1000, 3
        )
        stages["switch_ms"] = percentiles(switches)
        stages["max_switch_ms"] = max(switches, default=None)
        stages["texture_write_ms"] = percentiles(writes)
        if "ready" in first and "load" in first:
            stages["first_prepare_ms"] = (first["ready"] - first["load"]) / 1000
        stages["update_to_submit_ms"] = percentiles(updates)
        stages["update_to_present_ms"] = percentiles(returns)
        stages["texture_bytes"] = self.upload
        stages["mesh_bytes"] = self.mesh
        stages["sessions"] = len(self.content)
        stages["video"] = [
            s
            for s in self.video
            if re.match(
                r"^(format=|first_us=|space_us=|submitted=|repeat=|gpu_draw |video=|open_us=)",
                s,
            )
        ]
        return stages


def viewer_env(frames=-1, software=False):
    env = dict(
        os.environ,
        PLAY_FRAMES=str(frames),
        PLAY_SOFT=str(int(software)),
        PLAY_COPY="0",
        PLAY_RING="2",
        PLAY_PAUSE="0",
        VIEW_MS="0",
        SEEK_COUNT="0",
    )
    env["PATH"] = os.pathsep.join(
        [os.environ["SystemRoot"] + r"\System32", os.environ["SystemRoot"]]
    )
    return env


def run(args):
    env = viewer_env(args.frames, args.software)
    start = time.time_ns() // 1000
    cmd = [BIN, args.file.resolve(strict=True)]
    if args.fullscreen:
        cmd.append("--fullscreen")
    p = subprocess.Popen(
        cmd,
        cwd=BIN.parent,
        env=env,
        stderr=subprocess.PIPE,
        text=True,
        errors="replace",
        creationflags=subprocess.CREATE_NO_WINDOW,
    )
    proc = psutil.Process(p.pid)
    trace = Trace()
    samples = []
    done = threading.Event()
    reader = threading.Thread(target=trace.read, args=(p.stderr, args.raw))
    monitor = threading.Thread(target=sample, args=(proc, samples, done))
    reader.start()
    monitor.start()
    try:
        h = wait(p, lambda: window(p.pid))
        visible = (time.time_ns() // 1000 - start) / 1000
        wait(p, lambda: 1 in trace.content or trace.failed)
        if trace.failed:
            raise RuntimeError("Preview failed")
        first = len(trace.frames)
        proc.cpu_percent()
        t = time.perf_counter()
        if args.mode == "switch":
            for i in range(args.count):
                for vk, up in [(18, False), (39, False), (39, True), (18, True)]:
                    key(h, vk, up, True)
                wait(p, lambda i=i: i + 2 in trace.content or trace.failed)
                if trace.failed:
                    raise RuntimeError(f"Switch {i + 1} failed")
                time.sleep(args.dwell)
        elif args.mode == "play":
            wait(
                p,
                lambda: (
                    any(k in ("video", "audio_end") for _, k, _ in trace.events)
                    or time.perf_counter() - t >= args.seconds
                ),
                timeout=args.seconds + 1,
            )
        elif args.mode == "idle":
            time.sleep(args.seconds)
        else:
            if args.mode == "drag":
                win32gui.PostMessage(h, 512, 0, (400 << 16) | 520)
                win32gui.PostMessage(h, 513, 1, (400 << 16) | 520)
            x, y = 520, 400
            while (dt := time.perf_counter() - t) < args.seconds:
                if args.mode == "drag":
                    x = int(520 + 130 * math.sin(dt * 7))
                    y = int(400 + 90 * math.sin(dt * 7))
                    win32gui.PostMessage(h, 512, 1, (y << 16) | x)
                else:
                    n = -120 if int(dt) % 2 == 0 else 120
                    win32gui.PostMessage(h, 522, (n & 65535) << 16, (720 << 16) | 1040)
                time.sleep(0.002)
            if args.mode == "drag":
                win32gui.PostMessage(h, 514, 0, (y << 16) | x)
        elapsed = time.perf_counter() - t
        cpu = proc.cpu_percent() / psutil.cpu_count()
        peak = proc.memory_info().peak_wset / 2**20
        done.set()
        key(h, 81)
        if p.wait(timeout=10):
            raise RuntimeError(f"Abnormal exit {p.returncode}")
    finally:
        if p.poll() is None:
            p.kill()
            p.wait()
        done.set()
        reader.join()
        monitor.join()
    active = trace.frames[first:]
    intervals = [(b - a) / 1000 for a, b in pairwise(active)]
    vram = [s[1] for s in samples if s[1] is not None]
    print(
        json.dumps(
            dict(
                **trace.result(start),
                visible_ms=visible,
                duration_s=round(elapsed, 3),
                cpu_pct=round(cpu, 3),
                peak_ws_mib=round(peak, 1),
                peak_vram_mib=max(vram, default=None),
                samples=samples if args.raw else samples[-1:],
                presents=len(active),
                interval_ms=percentiles(intervals),
                present_hz=round(1000 * len(intervals) / sum(intervals), 2)
                if intervals
                else None,
            )
        )
    )
    if trace.failed or (args.mode == "switch" and len(trace.content) != args.count + 1):
        raise RuntimeError("Viewer failed during benchmark")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("file", type=Path)
    parser.add_argument(
        "--mode", choices=["idle", "play", "switch", "drag", "scroll"], default="idle"
    )
    parser.add_argument("--seconds", type=float, default=10)
    parser.add_argument("--count", type=int, default=100)
    parser.add_argument("--dwell", type=float, default=0.1)
    parser.add_argument("--frames", type=int, default=-1)
    parser.add_argument("--software", action="store_true")
    parser.add_argument("--fullscreen", action="store_true")
    parser.add_argument("--raw", action="store_true")
    run(parser.parse_args())
