# /// script
# requires-python = ">=3.12,<3.15"
# dependencies = ["psutil>=6", "pywin32>=310"]
# ///
"""Compare two instrumented Release builds using links to existing media."""

import argparse
import ctypes
import json
import os
import re
import subprocess
import tempfile
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from itertools import pairwise
from pathlib import Path

import psutil
import win32gui

from bench import key, percentiles, sample, wait, window


def clips(folder, widths, probe):
    choices = []
    for path in sorted(folder.glob("*.mp4"), key=lambda p: p.stat().st_size):
        result = subprocess.run(
            [
                probe,
                "-v",
                "quiet",
                "-select_streams",
                "v:0",
                "-show_entries",
                "stream=width,height,r_frame_rate,pix_fmt",
                "-of",
                "json",
                path,
            ],
            timeout=10,
            check=False,
            capture_output=True,
        )
        if result.returncode:
            continue
        video = json.loads(result.stdout)["streams"][0]
        if video["width"] in widths:
            fast = video["r_frame_rate"] in ("60000/1001", "60/1")
            choices.append((not fast, video["pix_fmt"] != "yuv420p10le", path))
        if len(choices) >= 4 and any(not item[0] for item in choices):
            return [item[-1] for item in sorted(choices)]
    raise RuntimeError("Need four matched videos, including one at 60 fps")


def fields(line):
    return {
        k: float(v) if "." in v else int(v)
        for k, v in re.findall(r"(\w+)(?:=|: )(-?\d+(?:\.\d+)?)", line)
    }


def measure(binary, folder, root, gallery, play=False, stop=False, browse=False):
    env = dict(
        os.environ,
        XDG_CACHE_HOME=str(root),
        CACHE_TEST="1",
        DRAG_MS="1000",
        RAPID_STEPS="2",
        PLAY_FRAMES="120" if play else "0",
    )
    args = [binary, folder, "--interval", "0.20"]
    if gallery:
        args += ["--animated"]
    started = time.monotonic()
    p = subprocess.Popen(
        args,
        env=env,
        stderr=subprocess.PIPE,
        stdout=subprocess.DEVNULL,
        text=True,
        encoding="utf8",
        errors="replace",
    )
    proc = psutil.Process(p.pid)
    samples, events, done = [], [], threading.Event()
    cpu = []

    def read():
        last = 0
        for line in p.stderr:
            if time.monotonic() - last > 0.1:
                try:
                    cpu.append(sum(proc.cpu_times()[:2]))
                except psutil.NoSuchProcess:
                    pass
                last = time.monotonic()
            if line.startswith(
                (
                    "us=",
                    "l1 ",
                    "l2 ",
                    "tex=",
                    "tile ",
                    "files=",
                    "page_ms=",
                    "warm_ms=",
                    "hit_us=",
                    "hot_start=",
                    "rapid_page_ms=",
                    "settle_ms=",
                    "drag_n=",
                    "format=",
                    "first_us=",
                    "repeat=",
                    "submitted=",
                    "space_us=",
                    "preview_restored=",
                )
            ):
                events.append(line.strip())

    def rows(prefix, mark=0):
        return [fields(line) for line in events[mark:] if prefix in line]

    reader = threading.Thread(target=read)
    monitor = threading.Thread(target=sample, args=(proc, samples, done))
    reader.start()
    monitor.start()
    out = {}
    try:
        if stop:
            wait(p, lambda: rows("tile index="))
            p.kill()
            return {"interrupted": True}
        if not gallery:
            h = wait(p, lambda: window(p.pid))

            def tap(vk):
                key(h, vk)
                key(h, vk, True)

            def full(mark, page, settled=False):
                return next(
                    (
                        d
                        for d in rows(" grid page=", mark)
                        if d["page"] == page
                        and d["visible"]
                        and d["visible"] == d["total"]
                        and (not settled or d.get("cached", 0) >= d["total"] * 10)
                    ),
                    None,
                )

            initial = wait(p, lambda: full(0, 0))
            out["first_ms"] = (
                next(d["us"] for d in rows(" grid page=") if d["visible"]) / 1000
            )
            out["page_ms"] = initial["us"] / 1000

            def click():
                w, height = win32gui.GetClientRect(h)[2:]
                pos = (height // 4 << 16) | w // 4
                for msg in (512, 513, 514):
                    win32gui.PostMessage(h, msg, int(msg == 513), pos)
                    time.sleep(0.04)

            if browse:
                # The parent has a directory tile and one PNG. The child has
                # four videos. Observe the same versions on the return visit.
                def visit(count):
                    mark = len(events)
                    if count == 4:
                        click()
                    else:
                        tap(27)
                    wait(
                        p,
                        lambda: any(
                            f"grid page=0 visible={count} total={count} " in line
                            and "idle=true" in line
                            for line in events[mark:]
                        ),
                    )
                    return mark

                visit(4)
                visit(2)
                mark = visit(4)
                scan = rows(" entries=4", mark)[0]
                restored = next(
                    r for r in rows(" grid page=", mark) if r["visible"] == 4
                )
                out["directory_us"] = restored["us"] - scan["us"]
                out["revisit_uploads"] = len(rows("tex=", mark))
                out["revisit_decoded"] = sum(
                    d["decoded"] for d in rows("l2 extract=", mark)
                )
            elif play:
                # The real grid click hands its displayed PTS to the player.
                wait(p, lambda: full(0, 0, True))
                mark = len(events)
                click()
                wait(p, lambda: rows("submitted=", mark))
                mark = len(events)
                tap(27)
                wait(p, lambda: full(mark, 0))
                out["returned"] = True
            else:
                wait(
                    p,
                    lambda: any(
                        "idle=true" in line
                        and "grid page=0 " in line
                        and "visible=4 " in line
                        for line in events
                    ),
                )
                for page, vk in ((1, 34), (0, 33)):
                    mark = len(events)
                    tap(vk)
                    frame = wait(p, lambda page=page, mark=mark: full(mark, page))
                    pressed = next(d["us"] for d in rows(" key=Page", mark))
                    out["return_us" if page == 0 else "hit_us"] = frame["us"] - pressed
                    if page:
                        wait(
                            p,
                            lambda mark=mark: any(
                                "idle=true" in line and "grid page=1 " in line
                                for line in events[mark:]
                            ),
                        )
                        hot = len(events)
                mark = len(events)
                tap(119)
                time.sleep(1)
                tap(119)
                times = [d["us"] for d in rows(" grid page=", mark)]
                out["drag_n"] = len(times)
                out["drag_us"] = percentiles([b - a for a, b in pairwise(times)])
                if not binary.stem.endswith("-before"):
                    out["hot_decoded"] = sum(
                        d["decoded"] for d in rows("l2 extract=", hot)
                    )
                out["hot_uploads"] = len(rows("tex=", hot))
            win32gui.PostMessage(h, 16, 0, 0)
        p.wait(timeout=55)
        if p.returncode:
            raise RuntimeError(f"Benchmark exited with code {p.returncode}")
    finally:
        done.set()
        if p.poll() is None:
            p.kill()
        p.wait()
        reader.join()
        monitor.join()
    out["elapsed_ms"] = round((time.monotonic() - started) * 1000)
    out["cpu_s"] = round(cpu[-1], 3) if cpu else None
    out["peak_mib"] = [
        max((s[i] or 0 for s in samples), default=0) or None for i in [0, 1]
    ]
    for line in events:
        if line.startswith(
            (
                "files=",
                "page_ms=",
                "warm_ms=",
                "hit_us=",
                "hot_start=",
                "rapid_page_ms=",
                "settle_ms=",
                "drag_n=",
                "format=",
                "first_us=",
                "repeat=",
                "submitted=",
                "space_us=",
            )
        ):
            out.update(fields(line.split(" mean_us")[0]))
    if gallery:
        hot = next(
            (i for i, line in enumerate(events) if line.startswith("hot_start=")), None
        )
        if hot:
            out["hot_decoded"] = sum(d["decoded"] for d in rows("l2 extract=", hot))
            out["hot_uploads"] = len(rows("tex=", hot))
        if play:
            out["returned"] = "preview_restored=true" in events
    stats = rows("l2 stats ")
    if stats:
        out["disk"] = stats[-1]
        decoded = rows("l2 extract=")
        out["extract_calls"] = len(decoded)
        out["decoded"] = sum(d["decoded"] for d in decoded)
        uploads = rows("l2 upload_us=")
        out["restore_upload_us"] = percentiles([d["upload_us"] for d in uploads])
        out["restored_bytes"] = sum(d["bytes"] for d in uploads)
    tiles = rows("tile index=")
    out["uploads"] = len(rows("tex="))
    if tiles:
        out["rotation_slots"] = len({d["sample"] for d in tiles})
    out["pts"] = {(d["index"], d["sample"]): d["pts"] for d in tiles}
    memory = rows("l1 resident=") + rows(" cache resident=")
    for line in events:
        if m := re.search(
            r"dxgi local=Some\(\((\d+), (\d+)\)\) nonlocal=Some\(\((\d+), (\d+)\)\) available=(\d+)",
            line,
        ):
            memory.append(
                dict(
                    zip(
                        ("local", "used", "nonlocal", "shared", "available"),
                        map(int, m.groups()),
                        strict=True,
                    )
                )
            )
    out["memory_peaks"] = (
        {
            k: max(d.get(k, 0) for d in memory)
            for k in (
                "resident",
                "retiring",
                "budget",
                "target",
                "staging",
                "inflight",
                "local",
                "used",
                "nonlocal",
                "shared",
                "available",
            )
        }
        if memory
        else {}
    )
    return out


def directories(binary, group, temp):
    root = temp / "tree"
    child = root / "0"
    child.mkdir(parents=True)
    for i, path in enumerate(sorted(group.glob("*.mp4"))[:4]):
        (child / f"{i}.mp4").symlink_to(path.resolve())
    (root / "1.png").symlink_to(Path(__file__).resolve().parent / "android/moon.png")
    cache = temp / "directories"
    result = {}
    for name in ("directory_cold", "directory_restart"):
        data = measure(binary, root, cache, False, browse=True)
        data.pop("pts")
        result[name] = data
    subprocess.run(
        [binary, "--clear-thumbnail-cache"],
        env=dict(os.environ, XDG_CACHE_HOME=str(cache)),
        check=True,
        timeout=12,
    )
    result["cleared"] = not any(cache.rglob("*.thumb"))
    return result


def validate(data):
    for name in (
        "A",
        "B",
        "D",
        "look_cold",
        "look_restart",
        "E",
        "F_gallery",
        "F_look",
    ):
        row = data[name]
        if row["same_pts"] != 80 or row["hot_decoded"] or row["hot_uploads"]:
            raise RuntimeError(f"Unexpected PTS or process-hot work in {name}")
    for name in ("B", "D", "look_restart", "E"):
        if data[name]["decoded"] or data[name]["disk"]["hits"] != 80:
            raise RuntimeError(f"Incomplete disk reuse in {name}")
    if data["F_gallery"]["decoded"] + data["F_look"]["decoded"] != 80:
        raise RuntimeError("Unexpected concurrent decode count")
    for app in ("gallery", "look"):
        for size in ("4k", "8k"):
            playback = data[app + "_" + size]
            if not (
                playback["returned"]
                and playback["hw"]
                and playback["direct_srv"]
                and playback["submitted"] == 120
                and not playback["pts_error_ticks"]
                and not playback["gpu_copy_bytes"]
                and not playback["upload_bytes"]
            ):
                raise RuntimeError(
                    f"Playback or surface handoff failed for {app} {size}"
                )
    if data["corruption"]["decoded"] != 1 or data["recovery"]["same_pts"] != 80:
        raise RuntimeError("Unexpected recovery after corruption or interruption")
    directories = data["directories"]
    if not directories["cleared"] or directories["directory_restart"]["decoded"]:
        raise RuntimeError("Unexpected directory reload or cleanup")


def run(args, temp):
    ctypes.windll.user32.SetThreadDpiAwarenessContext(ctypes.c_void_p(-4))
    group = temp / "mix"
    group.mkdir()
    for label, source, widths in (
        ("4k", args.flat, (3840, 4096)),
        ("8k", args.stereo, (8192,)),
    ):
        for i, path in enumerate(clips(source, widths, args.probe)):
            (group / f"{i * 2 + int(label == '8k')}.mp4").symlink_to(path.resolve())
            if not i:
                (temp / label).mkdir()
                (temp / label / "0.mp4").symlink_to(path.resolve())
    all_data = {}
    reference = {}

    def record(label, data):
        pts = data.pop("pts", {})
        if label == "A":
            reference.update(pts)
        if pts and reference and not data.get("first_us"):
            data["same_pts"] = sum(reference.get(k) == v for k, v in pts.items())
        all_data[label] = data
        args.out.write_text(json.dumps(all_data, indent=2) + "\n", encoding="utf8")
        print(
            label,
            data.get("page_ms"),
            data.get("decoded"),
            data.get("same_pts"),
            flush=True,
        )

    if args.before:
        for name in ("gallery", "look"):
            record(
                name + "_before",
                measure(
                    args.before / f"{name}-before.exe",
                    group,
                    temp / "before",
                    name == "gallery",
                ),
            )
    for label, app, area in (
        ("A", "gallery", "gallery"),
        ("B", "gallery", "gallery"),
        ("D", "look", "gallery"),
        ("look_cold", "look", "look"),
        ("look_restart", "look", "look"),
        ("E", "gallery", "look"),
    ):
        record(label, measure(getattr(args, app), group, temp / area, app == "gallery"))
    with ThreadPoolExecutor(max_workers=2) as pool:
        jobs = {
            app: pool.submit(
                measure, getattr(args, app), group, temp / "shared", app == "gallery"
            )
            for app in ("gallery", "look")
        }
        for app, job in jobs.items():
            record("F_" + app, job.result())
    for label in ("4k", "8k"):
        for app in ("gallery", "look"):
            record(
                app + "_" + label,
                measure(
                    getattr(args, app),
                    temp / label,
                    temp / "gallery",
                    app == "gallery",
                    play=True,
                ),
            )
    corrupt = next((temp / "look").rglob("*.thumb"))
    corrupt.write_bytes(b"interrupted")
    record("corruption", measure(args.gallery, group, temp / "look", True))
    record(
        "interrupted", measure(args.gallery, group, temp / "restart", True, stop=True)
    )
    record("recovery", measure(args.gallery, group, temp / "restart", True))
    record("directories", directories(args.look, group, temp))
    validate(all_data)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    for arg in ("gallery", "look", "probe", "flat", "stereo", "out"):
        parser.add_argument("--" + arg, type=Path, required=True)
    parser.add_argument("--before", type=Path)
    args = parser.parse_args()
    args.out.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as work:
        run(args, Path(work))
