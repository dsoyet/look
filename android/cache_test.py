"""Read-only mobile cache observations, using the active process's event stream."""

import re
import time


def cache(device, pid, events, folder):
    text = "\n".join(line for _, line in events)
    inserted = re.findall(
        r"Thumbnail index=(\d+) sample=(\d+) pts_us=(-?\d+) size=(\d+x\d+)", text
    )
    samples = [
        dict(re.findall(r"(\w+)=([\w-]+)", line))
        for _, line in events
        if "M30 memory " in line
    ]
    out = {
        "video_insertions": len(inserted),
        "repeat_insertions": len(inserted) - len(set(inserted)),
    }
    if samples:
        for field in (
            "count",
            "resident",
            "inflight",
            "retiring",
            "budget",
            "decoder",
            "available",
            "gpu_budget",
            "gpu_usage",
            "evictions",
            "growth",
        ):
            out[field + "_peak"] = max(int(row.get(field, 0)) for row in samples)
        out["reasons"] = sorted({row["reason"] for row in samples if "reason" in row})
    if compare := re.search(r"M30 compare Comparison \{[^\r\n]+", text):
        out["format_trials"] = compare[0]
    if writes := [line for _, line in events if "M30 disk " in line]:
        out["l2"] = {k: int(v) for k, v in re.findall(r"(\w+)=(\d+)", writes[-1])}
    names = sorted(
        x.rsplit("/", 1)[-1]
        for x in device.adb(
            "shell",
            r"find /sdcard/Download/ -mindepth 1 -maxdepth 1 \( -type f -o -type d \) -print0",
        ).split("\0")
        if x
    )
    if folder not in names:
        out["round_trip"] = "No directory entry"
        return out

    def shell(*args):
        if device.adb(
            "shell", "pidof", "com.dsoyet.look.mobile.test"
        ) != pid or "com.dsoyet.look.mobile.test/" not in device.adb(
            "shell", "dumpsys window | grep mCurrentFocus"
        ):
            raise RuntimeError("Lost test window")
        device.adb("shell", "input", *map(str, args))

    def find(pattern, start, timeout=6):
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            for t, msg in events[start:]:
                if m := re.search(pattern, msg):
                    return t, m
            time.sleep(0.08)
        raise RuntimeError("Directory navigation timeout")

    mark = len(events)
    shell("keyevent", "BACK")
    _, m = find(r"Grid path=/sdcard/Download n=(\d+) page=", mark)
    n = int(m[1])
    i = names.index(folder)
    w, h = map(int, re.findall(r"Mobile size=\[(\d+), (\d+)\]", text)[-1])
    bounds = device.adb(
        "shell",
        "dumpsys window windows | grep -A 60 -F 'com.dsoyet.look.mobile.test/android.app.NativeActivity'",
    )
    x, y = map(int, re.search(r"frame=\[(\d+),(\d+)\]", bounds).groups())
    target = (i // n + 0.5) / n
    for _ in range(8):
        time.sleep(0.5)
        page = float(
            [
                m[1]
                for _, msg in events[mark:]
                if (
                    m := re.search(
                        r"Grid path=/sdcard/Download n=\d+ page=([\d.]+)", msg
                    )
                )
            ][-1]
        )
        if 0.04 < target - page < 0.96:
            break
        shell("swipe", x + w // 2, y + int(h * 0.8), x + w // 2, y + int(h * 0.2), 900)
    else:
        out["round_trip"] = "Outside short browse range"
        return out
    time.sleep(0.6)
    mark = len(events)
    shell("tap", int(x + (i % n + 0.5) * w / n), int(y + (target - page) * h))
    scan, _ = find("Scan path=/sdcard/Download/" + folder + " ", mark)
    t, m = find(
        "Grid path=/sdcard/Download/" + folder + r" n=\d+ page=([\d.]+) visible=(\d+)",
        mark,
    )
    out.update(
        round_trip=True,
        restored_page=float(m[1]),
        first_draw_visible=int(m[2]),
        scan_to_redraw_ms=round((t - scan) / 1e6, 3),
    )
    return out
