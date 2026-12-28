# /// script
# requires-python = ">=3.12,<3.15"
# dependencies = ["psutil>=6", "pywin32>=310"]
# ///
"""Measure independent launches through the first content Present."""

import argparse
import ctypes
import json
import shutil
import subprocess
import tempfile
import threading
import time
from pathlib import Path

import psutil
import win32gui

from bench import BIN, ROOT, Trace, percentiles, sample, viewer_env, wait, window

MIX = ROOT / "target/fixtures/mixed"


def launch(path, cells=0):
    cmd = [BIN, path]
    if cells:
        side = int(cells**0.5)
        cmd += ["--grid", f"{side}x{side}"]
    trace = Trace()
    samples = []
    done = threading.Event()

    def ready():
        if trace.failed:
            raise RuntimeError("Viewer failed")
        if cells:
            return any(
                k == "grid" and int(f["visible"]) == cells for _, k, f in trace.events
            )
        return 1 in trace.content

    with subprocess.Popen(
        cmd,
        cwd=BIN.parent,
        env=viewer_env(),
        stderr=subprocess.PIPE,
        text=True,
        errors="replace",
        creationflags=subprocess.CREATE_NO_WINDOW,
    ) as p:
        # Windows FILETIME uses 100 ns units since 1601. Match Rust's Unix µs.
        times = (ctypes.c_uint64 * 4)()
        if not ctypes.windll.kernel32.GetProcessTimes(
            ctypes.c_void_p(int(p._handle)),
            *(ctypes.byref(times, i * 8) for i in range(4)),
        ):
            p.kill()
            raise ctypes.WinError()
        start = times[0] // 10 - 11644473600000000
        proc = psutil.Process(p.pid)
        reader = threading.Thread(target=trace.read, args=(p.stderr, False))
        monitor = threading.Thread(target=sample, args=(proc, samples, done, 0.02))
        reader.start()
        monitor.start()
        try:
            h = wait(p, lambda: window(p.pid))
            visible = time.time_ns() // 1000 - start
            wait(p, ready)
            time.sleep(0.1)
            peak = proc.memory_info().peak_wset
            done.set()
            win32gui.PostMessage(h, 16, 0, 0)
            if p.wait(timeout=10):
                raise RuntimeError(f"Exit {p.returncode}")
        finally:
            if p.poll() is None:
                p.kill()
            done.set()
            reader.join()
            monitor.join()

    t = {}
    for us, kind, fields in trace.events:
        t.setdefault(kind.split("=")[0], us)
        if kind == "entry":
            loader = int(fields["unix_us"]) - start
        if kind == "tile" and fields["fallback"] == "true":
            raise RuntimeError("Grid fallback in benchmark")
        if kind == "grid" and int(fields["visible"]):
            t.setdefault("first", us)
            if int(fields["visible"]) == cells:
                t.setdefault("full", us)
    if not cells:
        t["first"] = trace.content[1]
    metrics = {
        "loader": loader,
        "visible": visible,
        "main_content": t["first"],
        "content": loader + t["first"],
        "dx12": t["configured"] - t["instance_begin"],
    }
    if cells:
        metrics["first_decode"] = t["decoded"] - t["window"]
        metrics["complete"] = loader + t["full"]
    for line in trace.video:
        if line.startswith("open_us="):
            for pair in line.split():
                name, value = pair.split("=")
                metrics["video_" + name.removesuffix("_us")] = int(value)
            break
    for label, a, b in [
        ("window", "window_begin", "window"),
        ("instance", "instance_begin", "instance_end"),
        ("surface", "surface_begin", "surface"),
        ("selection", "adapter_begin", "adapter"),
        ("device_queue", "adapter", "queue"),
        ("swap", "configure", "configured"),
        ("shader", "shader_begin", "shader_end"),
        ("pipeline", "shader_end", "pipeline"),
        ("fonts", "font_begin", "font_end"),
        ("atlas", "atlas_begin", "atlas"),
        ("text_pipeline", "atlas", "text_pipeline"),
        ("grid_pipeline", "grid_pipeline_begin", "grid_pipeline"),
        ("prepare", "load", "ready"),
        ("upload", "upload", "uploaded"),
        ("gallery_first", "gallery", "first"),
        ("post_config", "configured", "first"),
    ]:
        if a in t and b in t:
            metrics[label] = t[b] - t[a]
    result = {k: v / 1000 for k, v in metrics.items()}
    result["ws_mib"] = peak / 2**20
    result["vram_mib"] = max((x[1] for x in samples if x[1] is not None), default=None)
    return result


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--runs", type=int, default=10)
    args = parser.parse_args()
    if args.runs < 1:
        parser.error("--runs must be positive")
    names = ("0.jpg", "1.mp4", "2.pdf", "3.txt")
    with tempfile.TemporaryDirectory() as folder:
        grid = Path(folder)
        for i in range(4):
            for name in names:
                shutil.copyfile(MIX / name, grid / f"{i}-{name}")
        cases = {p.suffix[1:]: (p,) for p in map(MIX.joinpath, names)}
        cases.update(grid4=(grid, 4), grid16=(grid, 16))
        print(json.dumps({"warmup": launch(*cases["jpg"])}), flush=True)
        rows = {name: [] for name in cases}
        for _ in range(args.runs):
            for name, case in cases.items():
                row = launch(*case)
                rows[name].append(row)
                print(json.dumps({name: row}), flush=True)
        for name, data in rows.items():
            print(
                json.dumps(
                    {
                        "case": name,
                        "n": len(data),
                        "stats": {
                            k: percentiles([r[k] for r in data])
                            for k in data[0]
                            if all(r.get(k) is not None for r in data)
                        },
                    }
                )
            )


if __name__ == "__main__":
    main()
