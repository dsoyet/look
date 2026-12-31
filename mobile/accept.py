"""Run under the XR device mutex. Keep screenshots, names and logcat in memory."""

import argparse
import io
import json
import re
import shlex
import statistics
import subprocess as sp
import time
from pathlib import Path

from PIL import Image, ImageChops

PKG = "com.dsoyet.look.mobile"
SIZE = r"Mobile size=\[(\d+), (\d+)\]"
FRAME = r"AHB -> Surface frame=(\d+) PTS=(\d+)"
CAPTION = r"Caption pts_us=(\d+)"
VIDEO = (".mp4", ".mkv", ".m4v", ".mov", ".webm")


def adb(*args, binary=False):
    res = sp.run(
        ["adb", "-s", serial, *map(str, args)],
        capture_output=True,
        timeout=25,
        check=False,
    )
    if res.returncode:
        raise RuntimeError("ADB command failed")
    return res.stdout if binary else res.stdout.decode("utf8", "replace").strip()


def shell(*args):
    return adb("shell", *args)


def entries(folder):
    import sys
    from types import SimpleNamespace

    sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "android"))
    from grid_order import entries as grid_entries

    return grid_entries(SimpleNamespace(adb=adb), "/sdcard/Download/" + folder)


def log():
    return adb(
        "logcat",
        "-d",
        "-v",
        "raw",
        f"--pid={pid}",
        "LookMobile:I",
        "GalleryXR:I",
        "*:S",
    )


def wait(key, pattern, seconds=8, start=0):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        data = log()
        if re.search(pattern, data[start:]):
            result[key] = True
            return data
        if (
            any(
                msg in data
                for msg in (
                    "panicked at",
                    "Video draw:",
                    "Video open failed:",
                    "No video at requested index",
                )
            )
            or shell(f"pidof {PKG} || true") != pid
        ):
            break
        time.sleep(0.3)
    result[key] = False
    return log()


def launch(folder, index=None):
    global pid
    args = [] if index is None else ["--ei", "index", index]
    shell(
        "am",
        "start",
        "-S",
        "-W",
        "-n",
        PKG + "/android.app.NativeActivity",
        "--es",
        "folder",
        folder,
        *args,
    )
    pid = shell("pidof", PKG)
    if not pid.isdecimal():
        raise RuntimeError("Missing process")


def foreground():
    if PKG not in shell("dumpsys window | grep mCurrentFocus"):
        raise RuntimeError("Lost foreground")


def touch(x, y, end=None, ms=0):
    foreground()
    w, h = map(int, re.findall(SIZE, log())[-1])
    a, b = int(w * x), int(h * y)
    if ms:
        u, v = end or (x, y)
        shell("input", "swipe", a, b, int(w * u), int(h * v), ms)
    else:
        shell("input", "tap", a, b)


def shot():
    image = adb("exec-out", "screencap", "-p", binary=True)
    if not image.startswith(b"\x89PNG"):
        raise RuntimeError("No capture")
    return image


def caption_edges(png):
    # Screen-space evidence only. Count adjacent black/white edges across
    # the subtitle band in memory, never store text, names or image data.
    with Image.open(io.BytesIO(png)) as im:
        w, h = im.size
        band = im.crop((w // 12, int(h * 0.80), w * 11 // 12, int(h * 0.93))).convert(
            "L"
        )
        delta = max(2, round(min(w * 0.044, h * 0.054) / 22))
        diff = ImageChops.difference(band, ImageChops.offset(band, delta, 0))
        return sum(diff.histogram()[210:])


def grid():
    launch("Favorites")
    data = wait("dynamic", r"Thumbnail show index=\d+ sample=[1-9]", 25)
    result["storage"] = "Public storage available=true" in data
    result["columns"] = int(re.findall(r"Grid path=.*? n=(\d+)", data)[-1])
    before = shot()
    touch(0.25, 0.25, ms=850)
    wait("selected", r"selected=1")
    touch(0.5, 0.75, (0.5, 0.2), 550)
    wait("scroll", r"page=(?:0\.[1-9]|[1-9])")
    result["grid_changed"] = before != shot()
    mark = len(log())
    shell("wm user-rotation lock 1")
    data = wait(
        "selection_retained",
        rf"Grid path=.* n=(?!{result['columns']} )\d+ .*selected=1 ",
        start=mark,
    )
    result["rotated_columns"] = int(re.findall(r"Grid path=.*? n=(\d+)", data)[-1])


def timestamps(folder, files, name):
    stem = name.rsplit(".", 1)[0].casefold()
    sub = next(
        (
            f
            for f in files
            if (
                f.casefold().startswith(stem + ".")
                and f.casefold().endswith(".whisperjav.chinese.srt")
            )
            or (folder == "Favorites" and f.casefold() == stem + ".srt")
        ),
        None,
    )
    if not sub:
        return []
    data = shell(
        "head -c 2097152 " + shlex.quote("/sdcard/Download/" + folder + "/" + sub)
    )

    def stamp(t):
        h, m, s, ms = map(int, re.split(r"[:,.]", t))
        return (((h * 60 + m) * 60 + s) * 1000 + ms) * 1000

    ts = r"(\d+:\d\d:\d\d[,.]\d\d\d)"
    return [(stamp(a), stamp(b)) for a, b in re.findall(ts + r"\s*-->\s*" + ts, data)]


def sizes(folder):
    out = {}
    for line in shell(
        f"find /sdcard/Download/{folder}/ -maxdepth 1 -type f -exec stat -c '%s %n' {{}} +"
    ).splitlines():
        size, _, name = line.partition(" ")
        if size.isdigit():
            out[name.rsplit("/", 1)[-1]] = int(size)
    return out


def choose():
    files = entries("Copy")
    # Prefer a real 4K SBS source on both devices. The phone may list
    # 8192-wide samples its hardware decoder rejects at configure time.
    metadata = shell(
        "content query --uri content://media/external/video/media "
        "--projection _display_name:width:height "
        "--where \"relative_path='Download/Copy/'\" || true"
    )
    dims = {
        name: (int(w), int(h))
        for name, w, h in re.findall(
            r"_display_name=(.*), width=(\d+), height=(\d+)", metadata
        )
    }
    lengths = sizes("Copy")

    def rank(i):
        name = files[i]
        w, h = dims.get(name, (0, 0))
        return (
            not (0 < w <= 4096 and 0 < h <= 2304 and 1.8 < w / h < 2.2),
            w > 4096,
            lengths.get(name, 10**15),
        )

    best = None
    for i in sorted(range(len(files)), key=rank):
        name = files[i]
        if not name.lower().endswith(VIDEO) or (
            args.index is not None and args.index != i
        ):
            continue
        cues = timestamps("Copy", files, name)
        if cues:
            score = (
                min(a % 60_000_000 for a, b in cues if a < 600_000_000)
                if cues[0][0] < 600_000_000
                else cues[0][0]
            )
            score = (rank(i)[:2], score)
            if best is None or score < best[0]:
                best = (score, i, cues)
            if score[1] < 5_000_000:
                break
    if best is None:
        raise RuntimeError("No paired subtitle")
    result["indexed_size"] = dims.get(files[best[1]])
    return best[1:]


def playback(folder, index, cues):
    launch(folder, index)
    data = wait("surface", FRAME, 20)
    if not result["surface"]:
        result["open"] = "Video open vr180=" in data
        clip = data.split("Video open vr180=")[-1]
        result["codec"] = bool(re.search(r"(?m)^MediaCodec=\S+ hardware=1", clip))
        result["import"] = "AImage=" in clip
        result["failure_signals"] = [
            key
            for key in (
                "Video open failed",
                "Video draw:",
                "vkCreateGraphicsPipelines",
                "Unsupported:",
                "AMediaCodec_configure",
                "AMediaCodec_start",
                "Video terminal Failed",
                "Vulkan Surface format",
                "panicked at",
                "AImageReader_newWithUsage",
                "vkCreateImageView",
                "M21 execute",
                "MediaCodec/AHardwareBuffer import failed",
            )
            if key in clip
        ]
        return
    result["vr180"] = "Video open vr180=true" in data
    first = int(re.search(FRAME, data)[2])
    tile = re.search(r"Thumbnail click index=\d+ sample=\d+ pts_us=(\d+)", data)
    result["tile_delta_us"] = first - int(tile[1]) if tile else None
    result["pts_start"] = tile is not None and abs(result["tile_delta_us"]) < 100_000
    clip = data.split("Video open vr180=")[-1]
    # A cancelled thumbnail can finish logging after the tap. Accept only
    # playback decoder lines, excluding the "thumb MediaCodec=" prefix.
    duration = re.search(r"(?m)^MediaCodec=\S+ hardware=1 .*?duration_us=(\d+)", clip)
    result["hardware"] = duration is not None
    seconds = int(duration[1]) / 1e6 if duration else 0
    if cues:
        # Choose a nearby 60-second seek whose following seconds contain dialogue.
        def delay(n):
            t = first + n * 60_000_000
            return min([max(0, a - t) for a, b in cues if b > t + 500000] or [10**15])

        n = min(range(11), key=lambda k: delay(k) + k * 1_000_000)
        for _ in range(n):
            touch(0.86, 0.5)
        wait("caption", CAPTION, 13)
    wait("audio", r"AV clock_us=\d+ pts_us=\d+ paused=0", 5)
    touch(0.5, 0.5)
    data = wait("pause", r"paused=1 position_us=")
    before = shot()
    sizes = re.findall(SIZE, data)
    shell("wm user-rotation lock 1")
    time.sleep(1.8)
    data = log()
    result["rotated"] = (int(sizes[-1][0]) > int(sizes[-1][1])) != (
        int(re.findall(SIZE, data)[-1][0]) > int(re.findall(SIZE, data)[-1][1])
    )
    paused = re.findall(r"paused=1 position_us=(\d+)", data)
    if paused and any(a <= int(paused[-1]) < b for a, b in cues):
        result["outline_edges"] = [caption_edges(before), caption_edges(shot())]
        result["visible_in_both_orientations"] = min(result["outline_edges"]) > 50
    result["single_open"] = data.count("Video open vr180=") == 1
    touch(0.5, 0.5)
    data = wait("resume", r"paused=0 position_us=")
    positions = re.findall(r"paused=[01] position_us=(\d+)", data)
    result["pause_retained"] = len(positions) >= 2 and positions[-2] == positions[-1]
    if result["vr180"]:
        touch(0.5, 0.5, (0.65, 0.45), 400)
    result["captures"] = len(before) > 1000 and len(shot()) > 1000
    if folder == "Favorites" and 0 < seconds < 7200:
        # Seek to the real end using the same repeat gesture as playback.
        touch(0.84, 0.5, ms=900 + int(seconds / 60) * 180)
        data = wait("eos", r"Video terminal Ended", 14, len(data))
        start = data.rfind("Video terminal Ended")
        if start < 0:
            foreground()
            start = len(data)
            shell("input keyevent BACK")
    else:
        touch(0.84, 0.5, ms=1350)
        data = wait("scrub", r"M21 draw gen=\d+", 10, len(data))
        time.sleep(2)
        touch(0.14, 0.5)
        time.sleep(2)
        start = len(log())
        foreground()
        shell("input keyevent BACK")
    data = wait("back", r"Grid path=.* visible=[1-9]", 10, start)
    session = data.split("Video open vr180=")[-1]
    result["seeks"] = session.count("M21 request gen=")
    result["settled"] = session.count("M21 settle gen=")
    pts = list(map(int, re.findall(CAPTION, session)))
    result["captions"] = len(pts)
    if cues:
        result["in_cue"] = sum(any(a <= p < b for a, b in cues) for p in pts)
        result["timeline"] = len(pts) > 0 and len(pts) == result["in_cue"]
    av = [
        abs(int(c) - int(p))
        for c, p in re.findall(r"AV clock_us=(\d+) pts_us=(\d+) paused=0", session)
    ]
    result["av_samples"] = len(av)
    result["av_median_us"] = statistics.median(av) if av else None
    result["av_samples_us"] = av[:8] + av[-8:] if len(av) > 16 else av
    result["frames"] = max([int(n) for n, p in re.findall(FRAME, session)] or [0])


def flat():
    files = entries("Favorites")
    lengths = sizes("Favorites")
    indices = [
        i
        for i, name in enumerate(files)
        if name.lower().endswith(VIDEO) and "180" not in name.lower()
    ]
    if not indices:
        raise RuntimeError("No flat sample")
    i = min(indices, key=lambda i: lengths.get(files[i], 10**12))
    playback("Favorites", i, timestamps("Favorites", files, files[i]))


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--serial", required=True)
    parser.add_argument("--package", choices=[PKG, PKG + ".test"], default=PKG)
    parser.add_argument("--phase", choices=["grid", "copy", "flat"])
    parser.add_argument(
        "--index", type=int, help="Zero-based Copy grid index for targeted playback"
    )
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    serial = args.serial
    PKG = args.package
    out = {}
    dest = args.out or Path("dist") / ("accept-" + re.sub(r"\W", "_", serial) + ".json")
    dest.parent.mkdir(exist_ok=True, parents=True)
    old = shell("wm user-rotation")
    if not re.fullmatch(r"free|lock [0-3]", old):
        raise SystemExit("Unknown rotation policy")
    try:
        for phase, run in [
            ("grid", grid),
            ("copy", lambda: playback("Copy", *choose())),
            ("flat", flat),
        ]:
            if args.phase and phase != args.phase:
                continue
            result = out[phase] = {}
            try:
                shell("wm user-rotation lock 0")
                time.sleep(0.7)
                run()
            except (
                OSError,
                RuntimeError,
                IndexError,
                ValueError,
                sp.TimeoutExpired,
            ) as exc:
                result["error"] = type(exc).__name__
                if isinstance(exc, RuntimeError):
                    result["reason"] = str(exc)
            finally:
                shell("am", "force-stop", PKG)
                print(phase, json.dumps(result), flush=True)
                dest.write_text(json.dumps(out, indent=2) + "\n", encoding="utf8")
    finally:
        shell("wm user-rotation " + old)
    if any(
        "error" in row
        or False in [v for k, v in row.items() if type(v) is bool and k != "vr180"]
        for row in out.values()
    ):
        raise SystemExit(1)
