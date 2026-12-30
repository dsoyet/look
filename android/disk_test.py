"""M30 mobile A/C/B sweep. Caller owns the XR lock and a fresh test package."""

import math
import re
import time
from itertools import pairwise

from scroll_test import (
    FRAME,
    GRID,
    SHOW,
    TEST,
    TOUCH,
    capture,
    covers,
    foreground,
    memory,
    pixels,
    rows,
    snapshot,
    stats,
    wait,
)

VISIBLE = r"M30 visible first=(\d+) end=(\d+) ready=(\d+) total=(\d+)"
INSERT = r"Thumbnail index=(\d+) sample=(\d+) pts_us=(-?\d+) size="
RESTORE = (
    r"M30 restore index=(\d+) sample=(\d+) bytes=(\d+) upload_us=(\d+) pts=(-?\d+)"
)
OPEN = r"M27 sample index=(\d+) first=(\d+) width="
FAILED = r"Thumbnail failed index=(\d+)"


def fields(msg):
    return {k: int(v) for k, v in re.findall(r"(\w+)[=:] *(\d+)", msg)}


def samples(events, pattern, pts=3):
    return {(int(m[1]), int(m[2])): int(m[pts]) for _, m in rows(events, pattern)}


def screen(events, count):
    inserted = samples(events, INSERT)
    videos = {i for i, f in inserted if f == 0 and i < count}
    complete = {i for i in videos if all((i, f) in inserted for f in range(10))}
    return inserted, videos, complete


def ready(events, count):
    return next(
        (
            t
            for t, m in rows(events, VISIBLE)
            if int(m[4]) == count
            and int(m[2]) > int(m[1])
            and int(m[3]) == int(m[2]) - int(m[1])
        ),
        None,
    )


def first_screen(device, pid, folder, events):
    scan = wait(
        lambda: rows(events, rf"Scan path=/sdcard/Download/{folder} entries=(\d+)"), 14
    )
    if not scan or not rows(events, "Public storage available=true"):
        raise RuntimeError("Missing public directory scan")
    start, match = scan[-1]
    count = int(match[1])
    if not count:
        raise RuntimeError("Empty directory")
    first = wait(
        lambda: next(
            (
                t
                for t, m in rows(events, VISIBLE)
                if t >= start and int(m[4]) == count and int(m[3])
            ),
            None,
        ),
        20,
    )
    if not first:
        raise RuntimeError("No visible covers")
    full = wait(lambda: ready(events, count), 18)
    grid = [m for t, m in rows(events, GRID) if t >= start and m[1] == folder]
    if not grid:
        raise RuntimeError("Missing grid dimensions")
    n = int(grid[-1][2])
    initial = min(count, n * n)

    # A failed decoder may leave an incomplete batch. Keep that in the report.
    def persisted():
        _, videos, complete = screen(events, initial)
        if complete != videos:
            return False
        disk = rows(events, r"M30 disk (.*)")
        if not disk:
            return False
        info = fields(disk[-1][1][1])
        return info.get("pending") == 0 and info.get("writes", 0) + info.get(
            "hits", 0
        ) >= initial + 9 * len(videos)

    drained = bool(wait(persisted, 25))
    inserted, videos, complete = screen(events, initial)
    if complete:
        wait(
            lambda: any(
                int(m[1]) in complete and int(m[2]) > 0 for _, m in rows(events, SHOW)
            ),
            4,
        )
    foreground(device, pid)
    opened = {int(m[1]) for _, m in rows(events, OPEN) if int(m[1]) < initial}
    info = {
        "entries": count,
        "columns": n,
        "initial_items": initial,
        "scan_to_first_ms": round((first - start) / 1e6, 3),
        "scan_to_full_ms": round((full - start) / 1e6, 3) if full else None,
        "initial_videos": len(videos),
        "initial_ten": len(complete),
        "initial_decode_requests": len(rows(events, OPEN)),
        "initial_video_indices_decoded": len(opened),
        "initial_persistence_observed": drained,
        "initial_show_dynamic": len(
            {
                int(m[1])
                for _, m in rows(events, SHOW)
                if int(m[1]) < initial and int(m[2]) > 0
            }
        ),
        "memory": memory(device, pid),
    }
    return start, info, {k: v for k, v in inserted.items() if k[0] < initial}


def sweep(device, pid, events, info, reverse):
    n, count = info["columns"], info["entries"]
    limit = max(0, math.ceil(count / n) - n) / n
    (width, height), image = snapshot(device)
    y = (0.12, 0.88) if reverse else (0.88, 0.12)
    expected = 0 if reverse else limit
    steps = []
    gaps = []
    drift = []
    timeouts = 0
    page = float(rows(events, FRAME)[-1][1][1])
    cutoff = time.monotonic() + 15 + math.ceil(limit / 0.7) * 4
    while abs(page - expected) > 0.002 and time.monotonic() < cutoff:
        foreground(device, pid)
        mark = len(events)
        device.adb(
            "shell",
            "input",
            "swipe",
            str(width // 2),
            str(round(height * y[0])),
            str(width // 2),
            str(round(height * y[1])),
            "760",
        )
        stable = time.monotonic()
        prior = page
        end = stable + 3
        while time.monotonic() < end:
            time.sleep(0.08)
            part = events[mark:]
            frames = rows(part, FRAME)
            if not frames:
                continue
            current = float(frames[-1][1][1])
            if current != page:
                page, stable = current, time.monotonic()
            visible = rows(part, VISIBLE)
            if visible and time.monotonic() - stable > 0.16:
                last = visible[-1][1]
                if int(last[3]) == int(last[2]) - int(last[1]):
                    break
        else:
            timeouts += 1
        touches = rows(part, TOUCH)
        if len(touches) != 2 or not frames or not visible:
            raise RuntimeError("Missing scroll telemetry")
        if abs(page - prior) < 0.001:
            break
        last = visible[-1][1]
        complete = next(
            (
                t
                for t, m in visible
                if m[1] == last[1]
                and m[2] == last[2]
                and int(m[3]) == int(m[2]) - int(m[1])
            ),
            None,
        )
        down = touches[0][0]
        steps.append(round((complete - down) / 1e6, 3) if complete else None)
        drift.append(round(abs(page - prior), 4))
        stop = max(touches[1][0], next(t for t, m in frames if float(m[1]) == page))
        gaps.extend(
            round((b - a) / 1e6, 3)
            for a, b in pairwise(t for t, _ in frames if down <= t <= stop)
        )
        if len(steps) == 1:
            foreground(device, pid)
            info["neighbor_pixels"] = pixels(image, snapshot(device)[1])
    info.update(
        reached_boundary=abs(page - expected) <= 0.002,
        swipes=len(steps),
        page_timeouts=timeouts,
        travel_pages=stats(drift),
        first_neighbor_ms=steps[0] if steps else None,
        adjacent_ms=stats(t for t in steps if t is not None),
        scroll_submit_interval_ms=stats(gaps),
        scroll_submit_fps=round(1000 * len(gaps) / sum(gaps), 2) if sum(gaps) else None,
    )


def totals(events, start, info, base):
    count = info["entries"]
    seen = set()
    full = None
    for t, m in rows(events, VISIBLE):
        first, end, ready_count, total = map(int, m.groups())
        if t >= start and total == count and ready_count == end - first:
            seen.update(range(first, end))
            if len(seen) == count:
                full = t
                break
    restores = rows(events, RESTORE)
    closed = rows(events, r"thumb close decoded=(\d+) rendered=(\d+)")
    opened = rows(events, OPEN)
    show = samples(events, SHOW)
    info.update(
        full_ranges_items=len(seen),
        directory_ms=round((full - start) / 1e6, 3) if full else None,
        failed_indices=len({m[1] for _, m in rows(events, FAILED)}),
        codec_inits=len(rows(events, "thumb MediaCodec=")),
        codec_closes=len(closed),
        decoded_frames=sum(int(m[1]) for _, m in closed),
        decode_requests=len(opened),
        dynamic_requests=sum(int(m[2]) > 0 for _, m in opened),
        restores=len(restores),
        dynamic_restores=sum(int(m[2]) > 0 for _, m in restores),
        upload_bytes=sum(int(m[3]) for _, m in restores),
        upload_enqueue_us=sum(int(m[4]) for _, m in restores),
        upload_enqueue_ms=stats(int(m[4]) / 1000 for _, m in restores),
        covers=covers(events),
        shown_slots=len(show),
        cancellations=len(rows(events, "Thumbnail cancel index=")),
        opened_or_selected=bool(
            rows(
                events,
                r"Thumbnail click |Video open |Mobile touch=select| selected=[1-9]",
            )
        ),
    )
    disk = rows(events, r"M30 disk (.*)")
    if disk:
        last = fields(disk[-1][1][1])
        info["disk"] = last
        for field in (
            "hits",
            "dynamic",
            "misses",
            "reads",
            "read_bytes",
            "read_us",
            "decode_us",
            "writes",
            "written_bytes",
            "write_us",
            "encode_us",
            "raw_bytes",
            "evicted",
            "dropped",
            "errors",
            "corrupt",
        ):
            if field in last:
                last[field] -= base.get(field, 0)
    mem = [fields(m[1]) for _, m in rows(events, r"M30 memory (.*)")]
    if mem:
        info["memory_peak"] = {
            k: max(row[k] for row in mem if k in row) for k in mem[0]
        }
    compare = rows(events, r"M30 compare (.*)")
    if compare:
        trials = [
            fields(trial)
            for trial in re.findall(r"Trial \{([^}]+)\}", compare[-1][1][1])
        ]
        info["compare"] = {"raw": trials[:3], "zstd": trials[3:]}


def run(device, folder):
    if folder not in ("Favorites", "Copy"):
        raise ValueError("Invalid benchmark directory")
    report = {}
    for phase in ("A", "B"):
        device.adb("shell", "am", "force-stop", TEST)
        pid = device.start(TEST, "--es", "folder", folder)
        with capture(device, pid) as events:
            start, info, initial = first_screen(device, pid, folder, events)
            report[phase] = info
            if phase == "A":
                previous = initial
            else:
                restored = samples(events, RESTORE, 5)
                requests = {(int(m[1]), int(m[2])) for _, m in rows(events, OPEN)}
                info.update(
                    initial_expected_slots=len(previous),
                    initial_restored_slots=len(previous.keys() & restored.keys()),
                    initial_pts_matches=sum(
                        restored.get(k) == v == initial.get(k)
                        for k, v in previous.items()
                    ),
                    initial_repeated_requests=len(previous.keys() & requests),
                )
            sweep(device, pid, events, info, False)
            totals(events, start, info, {})
            if phase == "A":
                mark = len(events)
                warm = report["C"] = {
                    "columns": info["columns"],
                    "entries": info["entries"],
                }
                sweep(device, pid, events, warm, True)
                part = events[mark:]
                if part:
                    # The bottom viewport is already displayed when C starts.
                    start = part[0][0]
                    last = next(
                        (
                            msg
                            for _, msg in reversed(events[:mark])
                            if re.search(VISIBLE, msg)
                        ),
                        None,
                    )
                    if last:
                        part.insert(0, (start, last))
                    totals(part, start, warm, info.get("disk", {}))
            foreground(device, pid)
    return report
