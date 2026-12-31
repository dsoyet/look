# /// script
# requires-python = ">=3.12,<3.15"
# dependencies = ["psutil>=6", "pywin32>=310", "pillow>=11"]
# ///
"""Exercise the instrumented Windows grid using links and a fresh cache."""

import argparse
import ctypes
import json
import os
import re
import subprocess
import tempfile
import threading
import time
from collections import Counter
from contextlib import contextmanager
from itertools import pairwise
from pathlib import Path

import win32gui
from PIL import ImageChops, ImageGrab, ImageStat

from bench import key, percentiles, wait, window
from windows_cache import clips, fields, measure


def expected(path):
    # Independent reference for the formats represented in the source folders.
    groups = ("mp4 wmv", "jpg png", "", "docx pdf", "txt", "wav", "zip", "obj")
    group = (
        2
        if path.is_dir()
        else next(
            (
                i
                for i, types in enumerate(groups)
                if path.suffix[1:].lower() in types.split()
            ),
            8,
        )
    )
    name = path.name
    natural = []
    for token in re.findall(r"[0-9]+|[^0-9]+", name.lower()):
        if token[0] in "0123456789":
            digits = token.lstrip("0")
            natural.append(("0", len(digits), digits))
        else:
            natural.extend((c,) for c in token)
    return group, natural, len(name.encode()), name


def order(binary, root):
    paths = list(root.iterdir())
    records = b"".join(
        (b"d" if p.is_dir() else b"f") + p.name.encode() + b"\0" for p in paths
    )
    run = subprocess.run(
        [binary, "--grid-order"],
        input=records,
        capture_output=True,
        timeout=15,
        check=True,
    )
    actual = [tuple(map(int, row.split())) for row in run.stdout.splitlines()]
    wanted = [
        (i, expected(paths[i])[0])
        for i in sorted(range(len(paths)), key=lambda i: expected(paths[i]))
    ]
    return {
        "entries": len(paths),
        "groups": dict(sorted(Counter(g for _, g in actual).items())),
        "exact": actual == wanted,
    }


def setup(args, temp):
    # Only the temporary directory owns links. The applications open existing originals.
    flat = clips(args.favorites, (3840, 4096), args.probe)[:4]
    stereo = clips(args.copy, (8192,), args.probe)[:4]
    photo = next(args.mixed.glob("*.jpg"))
    overview = temp / "overview"
    children = []
    for label, items in zip(
        ("组2", "组02", "组10", "组100000000000000000000"),
        (
            [flat[0]],
            [flat[1], photo],
            [*flat[2:], photo],
            [*stereo, photo, next(args.mixed.glob("*.txt"))],
        ),
        strict=True,
    ):
        folder = overview / label
        folder.mkdir(parents=True)
        children.append(folder)
        for i, src in enumerate(items):
            # Place the non-video names first lexically to check video priority.
            stem = "z" if src.suffix.lower() == ".mp4" else "a"
            (folder / f"{stem}{i}{src.suffix}").symlink_to(src.resolve())
    mixed = temp / "types"
    mixed.mkdir()
    for p in args.mixed.iterdir():
        if p.is_file() and p.suffix.lower() != ".mp4":
            (mixed / p.name).symlink_to(p.resolve())
    for i, video in zip((10, 2), flat, strict=False):
        (mixed / f"clip{i}.mp4").symlink_to(video.resolve())
    (mixed / children[0].name).symlink_to(children[0], target_is_directory=True)
    (mixed / "0.srt").symlink_to(next(args.favorites.glob("*.srt")).resolve())
    for label, src in (("4k", flat[0]), ("8k", stereo[0])):
        (temp / label).mkdir()
        (temp / label / "0.mp4").symlink_to(src.resolve())
    return overview, mixed


def drop_composites(cache):
    count = 0
    for path in (cache / "gallery" / "thumbnails").glob("*/*.thumb"):
        if path.is_symlink() or not path.resolve().is_relative_to(cache.resolve()):
            raise RuntimeError("Unexpected temporary cache layout")
        with path.open("rb") as f:
            header = f.read(48)
        if (
            header[16:24] == b"GLRYT01\0"
            and int.from_bytes(header[44:48], "little") & 8
        ):
            path.unlink()
            count += 1
    return count


class Grid:
    def __init__(self, process):
        self.p = process
        self.events = []

    def read(self):
        for line in self.p.stderr:
            # Remove source text immediately. The first us is time since Rust entry.
            if m := re.match(
                r"us=(\d+) (grid|tile|mosaic|entries|key|click)\b(.*)", line
            ):
                tail = m[3]
                row = fields(tail)
                if m[2] == "entries":
                    row = fields("entries" + tail)
                if source := re.search(r"source=(\w+)", tail):
                    row["source"] = source[1]
                if "idle=" in tail:
                    row["idle"] = "idle=true" in tail
                self.events.append((int(m[1]), m[2], row))
            elif line.startswith(("l2 extract=", "l2 upload_us=", "l2 stats ")):
                self.events.append((0, "l2", fields(line)))

    def rows(self, kind, mark=0):
        return [(t, r) for t, k, r in self.events[mark:] if k == kind]

    def page(self, mark=0, page=0, visible=4, idle=False):
        return wait(
            self.p,
            lambda: next(
                (
                    t
                    for t, r in self.rows("grid", mark)
                    if r["page"] == page
                    and r["visible"] == r["total"] == visible
                    and (not idle or r.get("idle"))
                ),
                None,
            ),
        )

    def tap(self, vk):
        mark = len(self.events)
        key(self.h, vk)
        key(self.h, vk, True)
        return mark

    def mouse(self, msg, x, y, held=False):
        w, h = win32gui.GetClientRect(self.h)[2:]
        pos = (round(h * y) << 16) | round(w * x)
        win32gui.PostMessage(self.h, msg, int(msg == 513 or held), pos)

    def click(self, index):
        mark = len(self.events)
        for msg in (512, 513, 514):
            self.mouse(msg, (index % 2 + 0.5) / 2, (index // 2 + 0.5) / 2)
            time.sleep(0.03)
        return mark

    def snapshot(self, corners=False):
        time.sleep(0.1)
        if win32gui.GetForegroundWindow() != self.h:
            return None
        x, y = win32gui.ClientToScreen(self.h, (0, 0))
        w, h = win32gui.GetClientRect(self.h)[2:]
        with ImageGrab.grab((x, y, x + w, y + h), all_screens=True) as image:
            if corners:
                # Count the four light-blue brackets of each selected tile.
                results = []
                for i in range(4):
                    left = i % 2 * (w // 2)
                    top = i // 2 * (h // 2)
                    count = 0
                    for dx in (0, w // 2 - 80):
                        for dy in (0, h // 2 - 80):
                            x, y = left + dx, top + dy
                            patch = image.crop((x, y, x + 80, y + 80))
                            count += (
                                sum(
                                    n
                                    for n, rgb in patch.getcolors(6400)
                                    if all(
                                        abs(a - b) < 5
                                        for a, b in zip(
                                            rgb, (135, 215, 255), strict=False
                                        )
                                    )
                                )
                                >= 16
                            )
                    results.append(count)
                return results
            return image.convert("L").resize((256, 160))

    def summary(self, mark=0):
        events = self.rows("mosaic", mark)
        data = {
            "phases": [dict(row, at_us=t) for t, row in events],
            "extract_decoded": sum(
                x.get("decoded", 0) for _, x in self.rows("l2", mark)
            ),
            "upload_calls": sum("upload_us" in x for _, x in self.rows("l2", mark)),
        }
        for field in ("scanned", "decoded", "composed", "verified", "hits"):
            data[field] = sum(row.get(field, 0) for _, row in events)
        return data


@contextmanager
def application(binary, directory, cache):
    env = dict(os.environ, XDG_CACHE_HOME=str(cache), CACHE_TEST="1", PLAY_FRAMES="0")
    p = subprocess.Popen(
        [binary, directory, "--interval", "0.3"],
        env=env,
        stderr=subprocess.PIPE,
        stdout=subprocess.DEVNULL,
        encoding="utf8",
        errors="replace",
    )
    grid = Grid(p)
    thread = threading.Thread(target=grid.read)
    thread.start()
    try:
        grid.h = wait(p, lambda: window(p.pid))
        yield grid
        win32gui.PostMessage(grid.h, 16, 0, 0)
        if p.wait(timeout=30):
            raise RuntimeError("Grid exited with an error")
    finally:
        if p.poll() is None:
            p.kill()
        p.wait()
        thread.join()


def difference(a, b):
    if a is not None and b is not None:
        return round(ImageStat.Stat(ImageChops.difference(a, b)).mean[0], 3)


def overview_pass(args, directory, cache, report):
    baseline = None
    for label in ("A", "B", "C"):
        print("Overview", label, flush=True)
        with application(args.look, directory, cache) as grid:
            first = wait(
                grid.p,
                lambda: next((t for t, r in grid.rows("grid") if r["visible"]), None),
            )
            full = grid.page()
            # A partially populated folder can already count as a visible tile.
            # Capture full composition separately from first usable content.
            wait(
                grid.p,
                lambda: (
                    len(
                        {
                            row["index"]
                            for _, row in grid.rows("mosaic")
                            if row["source"] in ("cold", "children", "disk")
                        }
                    )
                    == 4
                ),
                20,
            )
            finished = max(
                t
                for t, row in grid.rows("mosaic")
                if row["source"] in ("cold", "children", "disk")
            )
            complete = wait(
                grid.p,
                lambda finished=finished: next(
                    (
                        t
                        for t, r in grid.rows("grid")
                        if t >= finished and r["visible"] == 4
                    ),
                    None,
                ),
            )
            if label == "C":
                deadline = time.monotonic() + 6
                while time.monotonic() < deadline:
                    verified = {
                        r["index"] for _, r in grid.rows("mosaic") if r.get("verified")
                    }
                    if len(verified) == 4:
                        break
                    time.sleep(0.05)
            shot = grid.snapshot()
            if label == "A":
                baseline = shot
            row = report[label] = grid.summary()
            row.update(
                first_ms=first / 1000,
                full_ms=full / 1000,
                final_layout_ms=complete / 1000,
                luma_diff_A=difference(baseline, shot),
            )
            if label == "C":
                mark = grid.click(0)
                inside = grid.page(mark, visible=1)
                scan = next(t for t, _ in grid.rows("entries", mark))
                child = grid.summary(mark)
                mark = grid.tap(27)
                back = grid.page(mark)
                trigger = next(t for t, _ in grid.rows("key", mark))
                restored = grid.snapshot()
                report["D"] = dict(
                    grid.summary(mark),
                    child_scan_to_full_ms=(inside - scan) / 1000,
                    child=child,
                    return_ms=(back - trigger) / 1000,
                    luma_diff_C=difference(shot, restored),
                )
                key(grid.h, 17)
                grid.tap(65)
                key(grid.h, 17, True)
                report["D"]["selection_corners"] = grid.snapshot(corners=True)
        disk = [r for _, r in grid.rows("l2") if "written_bytes" in r]
        if disk:
            row["disk"] = disk[-1]
        if label == "A":
            row["removed_test_composites"] = drop_composites(cache)


def mixed_pass(binary, folder, cache):
    print("Mixed", flush=True)
    with application(binary, folder, cache) as grid:
        first = grid.page()
        grid.page(idle=True)
        video_indices = sorted(
            {r["index"] for _, r in grid.rows("tile") if r["sample"] > 0}
        )
        # Test folder hit detection independently of the preceding drag state.
        mark = grid.click(3)
        grid.page(mark, visible=1)
        grid.page(grid.tap(27))
        mark = grid.tap(34)
        next_page = grid.page(mark, 1)
        next_trigger = next(t for t, _ in grid.rows("key", mark))
        grid.page(mark, 1, idle=True)
        mark = grid.tap(33)
        back = grid.page(mark)
        pressed = next(t for t, _ in grid.rows("key", mark))
        # Send a real pointer sequence through the window's normal input path.
        mark = len(grid.events)
        grid.mouse(512, 0.5, 0.85)
        grid.mouse(513, 0.5, 0.85)
        for i in range(1, 81):
            grid.mouse(512, 0.5, 0.85 - i * 0.008, held=True)
            time.sleep(0.005)
        grid.mouse(514, 0.5, 0.21)
        grid.page(mark, 1)
        times = [t for t, r in grid.rows("grid", mark) if 0 < r["page"] < 1]
        grid.page(grid.tap(33))
        return {
            "first_full_ms": first / 1000,
            "next_full_ms": (next_page - next_trigger) / 1000,
            "hot_back_ms": (back - pressed) / 1000,
            "folder_at_index_3": True,
            "drag_frames": len(times),
            "drag_interval_ms": percentiles(
                [(b - a) / 1000 for a, b in pairwise(times)]
            ),
            "video_indices": video_indices,
        }


def run(args, temp):
    ctypes.windll.user32.SetThreadDpiAwarenessContext(ctypes.c_void_p(-4))
    data = {}

    def save():
        args.out.write_text(json.dumps(data, indent=2) + "\n", encoding="utf8")

    data["order"] = {
        name: order(args.look, getattr(args, name))
        for name in ("favorites", "copy", "mixed")
    }
    save()
    if args.only_order:
        if not all(row["exact"] for row in data["order"].values()):
            raise RuntimeError("Directory order mismatch")
        return
    folders, mixed = setup(args, temp)
    data["order"]["layouts"] = order(args.look, folders)
    data["order"]["linked_mixed"] = order(args.look, mixed)
    stage = "overview"
    try:
        overview_pass(args, folders, temp / "cache", data)
        save()
        stage = "mixed"
        data["mixed"] = mixed_pass(args.look, mixed, temp / "cache")
        save()
        for size, apps in (("4k", ("gallery", "look")), ("8k", ("look", "gallery"))):
            first = {}
            for app in apps:
                stage = app + "_" + size
                print("Playback", app, size, flush=True)
                row = measure(
                    getattr(args, app),
                    temp / size,
                    temp / "playback",
                    app == "gallery",
                    play=True,
                )
                pts = row.pop("pts")
                if not first:
                    first = pts
                else:
                    row["shared_pts"] = sum(first.get(k) == v for k, v in pts.items())
                data[stage] = row
                save()
        stage = "validation"
        validate(data)
    except (
        RuntimeError,
        OSError,
        subprocess.SubprocessError,
        KeyError,
        StopIteration,
    ) as error:
        data["failure"] = {"stage": stage, "error": type(error).__name__}
        raise
    finally:
        save()


def validate(data):
    if not all(row["exact"] for row in data["order"].values()):
        raise RuntimeError("Directory order mismatch")
    for label in "ABC":
        layouts = {
            row["index"]: (row["children"], row["videos"])
            for row in data[label]["phases"]
            if row["source"] in ("cold", "children", "disk")
        }
        if layouts != {0: (1, 1), 1: (2, 1), 2: (3, 2), 3: (4, 4)}:
            raise RuntimeError("Unexpected folder candidate sequence")
    if data["A"]["removed_test_composites"] != 4 or data["B"]["decoded"]:
        raise RuntimeError("Missing or repeated child generation")
    if any(
        row["scanned"] or row["decoded"] or row["composed"]
        for row in data["C"]["phases"]
        if row["source"] != "verified"
    ):
        raise RuntimeError("Unexpected work on composite restore")
    verified = {row["index"] for row in data["C"]["phases"] if row["verified"]}
    if len(verified) != 4 or data["D"]["composed"] or data["D"]["decoded"]:
        raise RuntimeError("Missing verification or duplicate composition")
    for size in ("4k", "8k"):
        for app in ("gallery", "look"):
            p = data[app + "_" + size]
            if not (
                p["returned"]
                and p["direct_srv"]
                and p["hw"]
                and p["submitted"] == 120
                and not (
                    p["gpu_copy_bytes"] or p["upload_bytes"] or p["pts_error_ticks"]
                )
            ):
                raise RuntimeError("Playback handoff or zero-copy check failed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    for name in ("look", "gallery", "probe", "favorites", "copy", "mixed", "out"):
        parser.add_argument("--" + name, type=Path, required=True)
    parser.add_argument("--only-order", action="store_true")
    args = parser.parse_args()
    args.out.parent.mkdir(parents=True, exist_ok=True)
    try:
        with tempfile.TemporaryDirectory() as work:
            run(args, Path(work))
    except (
        OSError,
        RuntimeError,
        StopIteration,
        KeyError,
        ValueError,
        subprocess.SubprocessError,
    ) as error:
        # Exceptions from the OS or tools can include private names.
        message = (
            str(error) if isinstance(error, RuntimeError) else type(error).__name__
        )
        raise SystemExit(f"Folder check failed ({message})") from None
