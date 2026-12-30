# /// script
# dependencies = ["pillow"]
# ///
"""Serial Quest media acceptance with the test-only APK and a clean test directory."""

if __name__ == "__main__":
    from quest import launch

    launch()

import itertools
import json
import re
import statistics
import subprocess as sp
import sys
import time
from contextlib import contextmanager
from pathlib import Path

from operator_test import OUT, PKG, ROOT, adb, aim, operator, shot, tap

MEDIA = Path("dist/media")


def save(name, obj):
    print(name, obj, flush=True)
    (OUT / (name + ".json")).write_text(json.dumps(obj, indent=2) + "\n")


def pct(values):
    ordered = sorted(values)
    return (
        [round(ordered[round((len(ordered) - 1) * p)], 3) for p in (0.5, 0.95, 0.99)]
        if ordered
        else None
    )


def av(data):
    error = [
        (int(pts) - int(clock)) / 1000
        for clock, pts in re.findall(
            r"AV clock_us=(\d+) pts_us=(\d+) paused=0 source=timestamp", data
        )
    ]
    if not error:
        return None
    n = max(1, len(error) // 4)
    return {
        "samples": len(error),
        "signed_ms": pct(error),
        "abs_ms": pct(map(abs, error)),
        "drift_ms": round(
            statistics.median(error[-n:]) - statistics.median(error[:n]), 3
        ),
        "max_xruns": max(map(int, re.findall(r"xruns=(\d+)", data))),
    }


@contextmanager
def session(name, files, trace=False, extras=()):
    if adb("shell", "getprop", "ro.product.model") != "Quest 3":
        raise RuntimeError("Expected a Quest 3")
    prop = "log.tag.GalleryXR"
    old = adb("shell", "getprop", prop)
    created = []
    adb("shell", "mkdir", "-p", ROOT)
    if adb("shell", "ls", "-A", ROOT):
        raise RuntimeError("Use an empty Look Test media root")
    log = OUT / (name + ".log")
    try:
        if trace:
            adb("shell", "setprop", prop, "D")
        for dest, src in files.items():
            if not re.fullmatch(r"[\w-]+(?:\.\w+)?", dest):
                raise ValueError(dest)
            created.append(ROOT + "/" + dest)
            adb("push", str(src), created[-1])
            if src.is_dir():
                adb("shell", "chmod", "755", created[-1])
        with operator(extras=extras) as c:
            pid = adb("shell", "pidof", PKG)
            assert c("get_session_info")["state"]["name"] == "XR_SESSION_STATE_FOCUSED"
            with log.open("wb") as out:
                proc = sp.Popen(
                    ["adb", "logcat", "--pid=" + pid, "LookXR:I", "GalleryXR:I", "*:E"],
                    stdout=out,
                )
                try:
                    yield c, pid, log
                finally:
                    time.sleep(0.35)
                    proc.terminate()
                    proc.wait(5)
    finally:
        if trace:
            adb("shell", f"setprop {prop} '{old}'")
        if created:
            adb("shell", "rm", "-rf", *created)


def capture(name):
    with (OUT / (name + ".png")).open("wb") as f:
        sp.run(["adb", "exec-out", "screencap", "-p"], stdout=f, check=True, timeout=15)


def audio():
    files = {
        f"{i}.mp4": MEDIA / (name + ".mp4")
        for i, name in enumerate(["marker", "vr-marker", "silent"])
    }
    with session("audio", files, extras=("--ef", "interval", "60")) as (c, pid, log):
        aim(c, 0.25, 0.25)
        tap(c)
        time.sleep(2.1)
        tracks = adb("shell", "dumpsys", "media.audio_flinger")
        lines = [
            s
            for s in tracks.splitlines()
            if re.search(r"^\s*\d+\s+yes\s+" + pid + r"\s", s)
            or "Active Client Session" in s
        ]
        assert any("yes" in line and "48000" in line for line in lines)
        (OUT / "flinger.log").write_text("\n".join(dict.fromkeys(lines)) + "\n")
        capture("flat")
        tap(c)
        time.sleep(0.8)
        tap(c)
        time.sleep(1.7)
        tap(c, "X", -1)
        time.sleep(2.0)
        capture("seek")
        tap(c, "B")
        time.sleep(0.6)
        aim(c, 0.75, 0.25)
        tap(c)
        tap(c, "A")
        time.sleep(1.8)
        capture("vr")
        time.sleep(11.6)
        aim(c, 0.25, 0.75)
        tap(c)
        time.sleep(1.2)
        capture("silent")
        time.sleep(4)
    data = log.read_text(encoding="utf8")
    flat, vr, silent = data.split("Video open ")[1:]
    before, after = flat.split("Audio reset")
    start, resume = before.split("paused=0 position_us=")
    paused = re.findall(r"AV clock_us=(\d+) pts_us=(\d+) paused=1", start)
    results = {
        "start": av(start),
        "resume": av(resume),
        "seek": av(after),
        "vr": av(vr),
    }
    save("audio", results)
    assert all(results.values()) and len(paused) >= 2 and len(set(paused)) == 1
    assert "Audio failed" not in data and flat.count("Audio codec=") == 2
    assert "Audio drained" in vr and "Video terminal Ended" in vr
    assert (
        "eye_order=0,1" in vr
        and "Audio absent" in silent
        and "AAudio rate=" not in silent
    )
    assert "Video terminal Ended" in silent and data.count("close imported=") == 3


def compare_grid(n):
    from PIL import Image, ImageChops, ImageStat

    a, b = [Image.open(OUT / f"grid{n}-{side}.png").convert("RGB") for side in "ab"]

    # Interior of the first two cells in the fixed Look screen on MetaCam.
    def delta(i):
        box = tuple(
            map(
                int,
                [
                    156 + (i + 0.12) * 730 / n,
                    173 + 0.12 * 550 / n,
                    156 + (i + 0.88) * 730 / n,
                    173 + 0.88 * 550 / n,
                ],
            )
        )
        rgb = ImageStat.Stat(ImageChops.difference(a.crop(box), b.crop(box))).mean
        return round(statistics.mean(rgb), 3)

    video, still = delta(0), delta(1)
    assert video > max(8, still * 3)
    return {"video": video, "picture": still}


def grid():
    from shutil import copyfile

    folder = MEDIA / "folder"
    folder.mkdir(exist_ok=True)
    copyfile(MEDIA / "silent.mp4", folder / "0.mp4")
    copyfile("android/sail.png", folder / "1.png")
    files = {
        "00.mp4": MEDIA / "marker.mp4",
        "01.png": Path("android/sun.png"),
        "02.mp4": MEDIA / "silent.mp4",
        "03-folder": folder,
    }
    for i in range(4, 16):
        if i % 3 == 1:
            files[f"{i:02}.png"] = Path("android/peaks.png")
        else:
            files[f"{i:02}.mp4"] = MEDIA / ("silent.mp4" if i % 2 else "vr-marker.mp4")
    with session("grid", files) as (c, _pid, log):
        aim(c, 0.25, 0.25)
        tap(c, "X", -1)
        tap(c, "X", -1)
        aim(c, 0.875, 0.125)
        tap(c)
        time.sleep(0.6)
        tap(c, "B")
        time.sleep(0.5)
        tap(c, "X", 1)
        tap(c, "X", 1)
        tap(c, "Y", -1)
        tap(c, "Y", 1)
        for n in range(2, 5):
            if n != 2:
                tap(c, "X", -1)
            time.sleep(2.5)

            shot(f"grid{n}-a")
            time.sleep(3.2)
            shot(f"grid{n}-b")
        aim(c, 0.125, 0.125)
        tap(c)
        time.sleep(1.3)
        capture("selected")
        tap(c, "B")
        time.sleep(0.8)
    data = log.read_text(encoding="utf8")
    present, play = data.split("Video open ")
    shown = re.findall(r"Thumbnail show index=0 sample=(\d+) pts_us=(\d+)", present)
    click = re.search(
        r"Thumbnail click index=0 sample=(\d+) pts_us=(\d+)", present
    ).groups()
    first = re.search(r"frame=1 PTS=(\d+)", play)[1]
    budgets = re.findall(r"cached=(\d+) bytes=(\d+) budget=(\d+)", data)
    assert all(int(b) <= int(limit) for _, b, limit in budgets)
    balance = peak = 0
    for action in re.findall(r"GalleryXR: (?:thumb )?(MediaCodec=|close )", data):
        balance += 1 if action == "MediaCodec=" else -1
        peak = max(peak, balance)
    samples = sorted(
        set(map(int, re.findall(r"Thumbnail index=0 sample=(\d+)", present)))
    )
    results = {
        "layouts": sorted(set(re.findall(r" n=(\d) page=", data))),
        "samples": samples,
        "shown": shown[-1],
        "clicked": click,
        "first_pts_us": first,
        "cancels": data.count("Thumbnail cancel"),
        "decoder_peak": peak,
        "decoder_balance": balance,
        "peak_tiles": max(int(c) for c, b, l in budgets),
        "peak_bytes": max(int(b) for c, b, l in budgets),
        "budget": int(budgets[-1][2]),
    }
    for n in (2, 3, 4):
        results[f"grid{n}_rgb_mean_abs_diff"] = compare_grid(n)
    save("grid", results)
    assert results["layouts"] == ["2", "3", "4"] and samples == list(range(10))
    assert "Audio codec=" not in present and "Thumbnail cancel" in present
    assert "Thumbnail mosaic index=3 videos=1" in present and "03-folder n=" in present
    assert (
        click == shown[-1]
        and first == click[1]
        and int(first) > 0
        and balance == 0
        and peak == 1
    )


def options():
    results = {}
    for key, extras in [
        ("fixed", ("--ez", "static", "true")),
        ("rotate", ("--ef", "interval", "1.5")),
    ]:
        with session(key, {"0.mp4": MEDIA / "marker.mp4"}, extras=extras) as (
            c,
            _pid,
            log,
        ):
            time.sleep(2)
            aim(c, 0.25, 0.25)
            tap(c)
            time.sleep(0.7)
            tap(c, "B")
        data = log.read_text(encoding="utf8")
        before, play = data.split("Video open ")
        click = re.search(
            r"Thumbnail click index=0 sample=(\d+) pts_us=(\d+)", before
        ).groups()
        shows = re.findall(r"Thumbnail show index=0 sample=(\d+) pts_us=(\d+)", before)
        generated = before.count("Thumbnail index=0 ")
        first = re.search(r"frame=1 PTS=(\d+)", play)[1]
        assert "Failed to get JNIEnv" not in data
        assert shows[-1] == click and first == click[1]
        assert (
            generated == 1 and len(shows) == 1
            if key == "fixed"
            else generated == 10 and int(click[0]) > 0
        )
        results[key] = {
            "generated": generated,
            "shows": shows,
            "click": click,
            "first_pts_us": first,
        }
    save("options", results)


def cadence(ns):
    gaps = [(b - a) / 1e6 for a, b in itertools.pairwise(ns)]
    return {
        "frames": len(ns),
        "fps": round(1000 * len(gaps) / sum(gaps), 3) if sum(gaps) else None,
        "interval_ms": pct(gaps),
    }


CASES = ["avc", "main", "main10", "eight30", "eight60", "av1", "av1-10", "vr30", "vr60"]


def matrix(name):
    with session(name, {name + ".mp4": MEDIA / (name + ".mp4")}, True) as (c, pid, log):
        aim(c, 0.25, 0.25)
        tap(c)
        if name.startswith("vr"):
            tap(c, "A")
        time.sleep(1.4)
        mem = adb("shell", "dumpsys", "meminfo", pid)
        stats = adb(
            "shell",
            f"cd /sys/class/kgsl/kgsl/proc/{pid} && for f in gpumem_mapped imported_mem kernel user; do echo $f=$(cat $f); done",
        )
        (OUT / (name + ".mem")).write_text(mem + "\n" + stats + "\n")
        capture(name)
        deadline = time.monotonic() + 9
        while "Video terminal " not in log.read_text(encoding="utf8", errors="ignore"):
            if time.monotonic() > deadline:
                break
            time.sleep(0.2)
    save(name, measure(name, log, mem + "\n" + stats))


def measure(name, log, mem):
    data = log.read_text(encoding="utf8").split("Video open ")[-1]
    draws = [
        tuple(map(int, row))
        for row in re.findall(
            r"draw pts_us=(\d+) predicted_ns=(\d+) mono_ns=(\d+) eye=(-?\d+)", data
        )
    ]
    dec = [
        tuple(map(int, row))
        for row in re.findall(r"decode pts_us=(\d+) mono_ns=(\d+)", data)
    ]
    if not draws or not dec:
        return {"status": "no draw or decode trace", "log": log.name}
    begin = int(re.search(r"open mono_ns=(\d+)", data)[1])
    codec = re.search(r"MediaCodec=(\S+) hardware=1", data)[1]
    buffer = re.search(r"buffer format=(\S+) bits=(\d+).*?bytes=(\d+)", data)
    assert buffer and "Audio failed" not in data
    actual = [d for i, d in enumerate(draws) if not i or draws[i - 1][0] != d[0]]
    precount = sum(pts < actual[0][0] for pts, ts in dec)
    shown = actual[0][0]
    scheduled = [d for d in dec if d[0] >= shown]
    counts = re.search(
        r"close imported=(\d+) rendered=(\d+) decoded=(\d+) dropped=(\d+) preroll=(\d+)",
        data,
    )
    if counts:
        _imported, rendered, decoded, dropped, preroll = map(int, counts.groups())
        assert len(dec) == decoded and len(draws) == rendered and preroll == precount
    else:
        dropped = preroll = None

    def number(pattern, text):
        match = re.search(pattern, text)
        return int(match[1]) if match else None

    sample = json.loads((MEDIA / "samples.json").read_text())[name]["streams"][0]
    result = {
        "status": "ended" if "Video terminal Ended" in data else "incomplete",
        # The measured fixtures start decoding at the first sync point.
        "missing_source_frames": int(sample["nb_frames"]) - len(dec)
        if number(r" sync_us=(\d+)", data) in (0, None)
        else None,
        "external_format": number(r"AHB format=\d+ external=(\d+)", data),
        "vr_video": cadence([d[2] for d in actual if d[3] >= 0])
        if name.startswith("vr")
        else None,
        "steady_video": cadence(
            [d[2] for d in actual if d[2] >= draws[0][2] + 500_000_000]
        ),
        "gpu_imported_bytes": number(r"imported_mem=(\d+)", mem),
        "stream": sample,
        "codec": codec,
        "ahb": buffer[1],
        "bits": int(buffer[2]),
        "buffer_bytes": int(buffer[3]),
        "first_ms": round((draws[0][2] - begin) / 1e6, 3),
        "first_pts_us": shown,
        "last_pts_us": actual[-1][0],
        "decode": cadence([d[1] for d in scheduled]),
        "video": cadence([d[2] for d in actual]),
        "xr": cadence([d[2] for d in draws]),
        "predicted_video": cadence([d[1] for d in actual]),
        "vr_draws": sum(d[3] >= 0 for d in draws),
        "preroll": preroll,
        "scheduler_drops": dropped,
        "duplicate_decoder_pts": len(dec) - len({p for p, t in dec}),
        "xr_reuses": len(draws) - len(actual),
        "unshown": len(scheduled) - len(actual),
        "pss_kib": number(r"TOTAL PSS:\s+(\d+)", mem),
        "graphics_kib": number(r"Graphics:\s+(\d+)", mem),
        "gpu_mapped_bytes": number(r"gpumem_mapped=(\d+)", mem),
        "av": av(data),
    }
    return result


if __name__ == "__quest__":
    stages = sys.argv[1:] or ["m8", "m9", "m10"]
    for stage in stages:
        if stage == "m8":
            audio()
        elif stage == "m9":
            grid()
            options()
        elif stage == "m10":
            for case in CASES:
                matrix(case)
        elif stage in CASES:
            matrix(stage)
        else:
            raise SystemExit(f"Unknown media check {stage}")
