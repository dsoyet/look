"""M32 mobile folder checks. The caller owns a fresh authorized test package and lock."""

import io
import re
import subprocess
import time

from grid_order import ordered
from PIL import Image
from scroll_test import (
    FRAME,
    TOUCH,
    capture,
    covers,
    foreground,
    intervals,
    pixels,
    rows,
    wait,
)

from mobile import TEST

ROOT = "/sdcard/Download"
TARGETS = ("Favorites", "Copy")
ORDER = r"M32 order count=(\d+) groups=([\d,]+) violations=(\d+)"
MOSAIC = (
    r"M32 mosaic index=(\d+) source=(cold|children|disk|verified|memory) "
    r"scanned=(\d+) children=(\d+) videos=(\d+) decoded=(\d+) "
    r"composed=(\d+) verified=(\d+) us=(\d+) hits=(\d+)"
)


def expect(events, mark, pattern, seconds=8):
    seen = wait(lambda: rows(events[mark:], pattern), seconds)
    if not seen:
        raise RuntimeError("Missing folder telemetry")
    return seen[0]


def order_result(events, mark, expected):
    _, match = expect(events, mark, ORDER)
    groups = list(map(int, match[2].strip(",").split(",")))
    types = [g for _, g in expected]
    return {
        "entries": int(match[1]),
        "groups": groups,
        "groups_match": len(expected) == int(match[1])
        and groups == [types.count(i) for i in range(9)],
        "violations": int(match[3]),
    }


def record(events, index, start):
    result = []
    for t, m in rows(events, MOSAIC):
        if int(m[1]) != index:
            continue
        result.append(
            {
                "source": m[2],
                "scanned": int(m[3]),
                "children": int(m[4]),
                "videos": int(m[5]),
                "decoded": int(m[6]),
                "composed": int(m[7]),
                "verified": bool(int(m[8])),
                "work_us": int(m[9]),
                "hits": int(m[10]),
                "elapsed_ms": round((t - start) / 1e6, 3),
            }
        )
    return result


def crop(device, pid, location, n):
    foreground(device, pid)
    data = subprocess.check_output(
        ["adb", "-s", device.serial, "exec-out", "screencap", "-p"], timeout=20
    )
    with Image.open(io.BytesIO(data)) as image:
        w, h = image.size
        x, y = location
        # Compare the same central region even when a row is partially visible.
        dx, dy = w * 0.34 / n, h * 0.17 / n
        box = (round(x - dx), round(y - dy), round(x + dx), round(y + dy))
        return image.crop(box).convert("L").resize((96, 96), Image.Resampling.BOX)


def swipe(device, pid, events, delta):
    foreground(device, pid)
    width, height = map(
        int, rows(events, r"Mobile size=\[(\d+), (\d+)\]")[-1][1].groups()
    )
    mark = len(events)
    y = 0.84 if delta > 0 else 0.16
    device.adb(
        "shell",
        f"input swipe {width // 2} {round(height * y)} "
        f"{width // 2} {round(height * (y - delta))} 790",
    )
    expect(events, mark, "M30 touch=Ended")
    stable = time.monotonic()
    deadline = stable + 4
    previous = None
    while time.monotonic() - stable < 0.22:
        if time.monotonic() >= deadline:
            raise RuntimeError("Swipe did not settle")
        time.sleep(0.08)
        frames = rows(events[mark:], FRAME)
        if frames and frames[-1][1][1] != previous:
            stable, previous = time.monotonic(), frames[-1][1][1]
    touches = rows(events[mark:], TOUCH)
    if len(touches) != 2 or not frames:
        raise RuntimeError("Incomplete scroll")
    start, stop = touches[0][0], touches[1][0]
    return intervals([t for t, _ in frames if start <= t <= stop])


def locate(device, pid, events, n, index):
    for _ in range(18):
        frames = rows(events, FRAME)
        if not frames:
            raise RuntimeError("Missing Grid frame")
        page = float(frames[-1][1][1])
        y = (index // n + 0.5) / n - page
        if 0.1 <= y <= 0.9:
            w, h = map(
                int, rows(events, r"Mobile size=\[(\d+), (\d+)\]")[-1][1].groups()
            )
            return (round((index % n + 0.5) * w / n), round(y * h)), page
        swipe(device, pid, events, max(-0.65, min(0.65, y - 0.5)))
    raise RuntimeError("Folder outside bounded navigation range")


def visit(device, pid, events, name, index, n, point, page, image, report):
    path = ROOT + "/" + name
    # Do the independent child listing after the composite appeared.
    expected = ordered(device, path)
    foreground(device, pid)
    mark = len(events)
    device.adb("shell", f"input tap {point[0]} {point[1]}")
    tapped, hit = expect(
        events,
        mark,
        r"Hit x=\S+ y=\S+ index=(\d+) path=" + re.escape(path) + r" grip=false",
    )
    if int(hit[1]) != index:
        raise RuntimeError("Folder hit did not match natural order")
    scan, _ = expect(events, mark, "Scan path=" + re.escape(path) + r" entries=\d+")
    first, _ = expect(
        events,
        mark,
        "Grid path=" + re.escape(path) + r" n=\d+ page=\S+ visible=[1-9]",
        15,
    )
    report["child"] = child = order_result(events, mark, expected)
    child.update(
        hit_matches=True,
        tap_to_scan_ms=round((scan - tapped) / 1e6, 3),
        scan_to_first_ms=round((first - scan) / 1e6, 3),
    )
    if len(expected) > n * n:
        child["swipe_submit"] = swipe(device, pid, events, 0.61)
        child["page"] = float(rows(events, FRAME)[-1][1][1])
    foreground(device, pid)
    backmark = len(events)
    device.adb("shell", "input keyevent BACK")
    back, _ = expect(events, backmark, "M30 back")
    _, grid = expect(
        events, backmark, rf"Grid path={ROOT} n=(\d+) page=(\S+) visible=(\d+)"
    )
    first_after_back = next(
        j for j in range(backmark, len(events)) if events[j][0] >= back
    )
    submit, _ = expect(events, first_after_back, FRAME)
    returned = float(grid[2])
    if abs(returned - page) > 0.001 or int(grid[1]) != n:
        raise RuntimeError("Folder scroll position was not restored")
    time.sleep(0.32)
    diff = pixels(image, crop(device, pid, point, n))
    report["D"] = {
        "back_to_submit_ms": round((submit - back) / 1e6, 3),
        "same_page": True,
        "first_visible": int(grid[3]),
        "pixels": diff,
        "covers": covers(events[backmark:]),
        "mosaic": record(events[backmark:], index, back),
    }
    return backmark


def phase(device, targets, expected, report, images, cold):
    # The authorized default root is Download. Explicit folder extras
    # would start inside one of the children and skip the mosaic.
    pid = device.start(TEST)
    with capture(device, pid) as events:
        scan, _ = expect(events, 0, rf"Scan path={ROOT} entries=\d+", 15)
        _, grid = expect(events, 0, rf"Grid path={ROOT} n=(\d+) page=", 15)
        expect(events, 0, FRAME)
        n = int(grid[1])
        report["cold_order" if cold else "restart_order"] = order_result(
            events, 0, expected
        )
        mark = 0
        parent = []
        for index, name in targets:
            row = report.setdefault(name, {"expected_index": index})
            point, page = locate(device, pid, events, n, index)

            def samples(index=index, mark=mark):
                return record(parent + events[mark:], index, scan)

            first = wait(samples, 18)
            if not cold and first and first[0]["source"] == "disk":
                wait(lambda: any(m["verified"] for m in samples()), 6)
            time.sleep(0.25)
            image = crop(device, pid, point, n)
            row["A" if cold else "C"] = {
                "mosaic": samples(),
                "columns": n,
                "page": round(page, 5),
            }
            if not first:
                row["A" if cold else "C"]["incomplete"] = True
            if cold:
                images[name] = image
                parent.extend(events[mark:])
                mark = visit(
                    device, pid, events, name, index, n, point, page, image, row
                )
            else:
                row["C"]["pixels"] = pixels(images[name], image)
        if cold:
            wait(lambda: rows(events[mark:], r"M30 disk .*?pending=0\b"), 2)


def check(device):
    if device.model not in (
        "25053RT47C",
        "25053RP5CC",
        "25060RK16C",
    ) or not device.granted(TEST):
        raise RuntimeError("Expected an authorized mobile test package")
    expected = ordered(device, ROOT)
    targets = [
        (i, name)
        for i, (name, group) in enumerate(expected)
        if group == 2 and name in TARGETS
    ]
    if len(targets) != 2:
        raise RuntimeError("Missing test directories")
    report, images = {}, {}
    for cold in (True, False):
        try:
            phase(device, targets, expected, report, images, cold)
        finally:
            device.adb("shell", "am", "force-stop", TEST)
    return report
