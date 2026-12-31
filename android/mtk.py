"""M26.3. Keep all user names, sidecar contents and raw logs out of the report."""

import json
import re
import shlex
import time
import uuid
from pathlib import Path

import hevc_play
from k80 import TEST, adb, shell, test_package, verify

REPORT = Path("dist/m26-3-mtk.json")


def check(ok, reason):
    if not ok:
        raise RuntimeError(reason)


def probe():
    verify()
    jar = "/data/local/tmp/look-mtk-" + uuid.uuid4().hex + ".jar"

    def read(command):
        return json.loads(
            shell(f"CLASSPATH={jar} app_process /system/bin {command}", timeout=60)
        )

    shell(f"test ! -e {jar} && test ! -L {jar}")
    try:
        adb("push", "target/hevc/mtk.jar", jar)
        result = read("HevcProbe")
        inventory = read("HevcProbe inventory")
        result["unreadable"] = inventory["unreadable"]
        samples = {}
        for video in inventory["videos"]:
            w, h = video["width"], video["height"]
            mime = video["mime"]
            if (
                mime == "video/hevc"
                or mime == "video/av01"
                or (mime == "video/avc" and w == 1920)
            ):
                key = (mime, w, h, video["bit_depth"])
                samples.setdefault(key, video)
        result["samples"] = []
        for video in samples.values():
            row = {k: v for k, v in video.items() if k not in ("folder", "index")}
            if video["mime"] == "video/hevc":
                folder, index = video["folder"], int(video["index"])
                check(folder in ("Copy", "Favorites"), "Unexpected folder")
                row["surface"] = read(f"MtkProbe {folder} {index}")
            result["samples"].append(row)
        return result, list(samples.values())
    finally:
        shell(f"rm -f {jar} && test ! -e {jar}")


def cue_times(video):
    # Only timestamp pairs leave the device from the selected SRT.
    root = "/sdcard/Download/" + video["folder"] + "/"
    names = sorted(
        p.rsplit("/", 1)[-1]
        for p in shell(
            rf"find {root} -mindepth 1 -maxdepth 1 \( -type f -o -type d \) -print0"
        ).split("\0")
        if p
    )
    stem = names[video["index"]].rsplit(".", 1)[0].casefold()
    for name in names:
        lower = name.casefold()
        if "/" not in name and (
            lower == stem + ".srt"
            or (lower.startswith(stem + ".") and lower.endswith(".chinese.srt"))
        ):
            stamp = "[0-9]+:[0-9]{2}:[0-9]{2}[,.][0-9]{3}"
            times = shell(
                f"test ! -L {shlex.quote(root + name)} && head -c 2097152 {shlex.quote(root + name)} | "
                f"grep -Eo '{stamp} +--> +{stamp}' || true"
            )

            def us(text):
                h, m, s, ms = map(int, re.split("[:,.]", text))
                return (((h * 60 + m) * 60 + s) * 1000 + ms) * 1000

            return [
                (us(a), us(b))
                for a, b in re.findall(f"({stamp}) +--> +({stamp})", times)
            ]
    return []


def play(video):
    folder, index = video["folder"], video["index"]
    check(folder in ("Favorites", "Copy") and type(index) is int, "Invalid source")
    cues = cue_times(video)
    import grid_order
    import k80

    names = grid_order.entries(k80, "/sdcard/Download/" + folder)
    index = names.index(sorted(names)[index])
    video = dict(video, index=index)
    shell(
        "am",
        "start",
        "-W",
        "-n",
        TEST + "/android.app.NativeActivity",
        "--es",
        "folder",
        folder,
        "--ei",
        "index",
        index,
    )
    pid = shell("pidof", TEST)
    check(pid.isdecimal(), "No test process")

    def wait(pattern, previous="", seconds=12):
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            log = adb(
                "logcat",
                "-d",
                "-v",
                "raw",
                "--pid=" + pid,
                "LookMobile:I",
                "GalleryXR:I",
                "*:S",
            )
            for failure in (
                "Video open failed",
                "Video draw:",
                "panicked at",
                "Video terminal Failed",
            ):
                check(failure not in log, failure)
            match = re.search(pattern, log[len(previous) :])
            if match:
                return log, match
            time.sleep(0.18)
        raise RuntimeError("Missing signal " + pattern)

    def send(*args):
        check(
            TEST + "/" in shell("dumpsys window | grep mCurrentFocus"),
            "Lost foreground",
        )
        shell("input", *args)

    frame = r"AHB -> Surface frame=60 "
    log, _ = wait(frame, seconds=20)
    row = hevc_play._session(log, video, 1)
    check(row and row["stage"] == "presented", "Missing player evidence")
    check(row["vr180"] == video["vr180"], "Unexpected projection")
    session = log.split("open mono_ns=")[-1]

    def fields(pattern):
        found = re.search(pattern, session)
        check(found, "Missing AHB evidence")
        return list(map(int, found.groups()))

    row["ahb"]["stride"], row["ahb"]["bytes"], row["standard"], row["range"] = fields(
        r"stride=(\d+) bytes=(\d+) standard=(\d+) range=(\d+)"
    )
    row["crop"] = fields(r"fence=acquireNextImage crop=(\d+),(\d+) (\d+)x(\d+)")
    row["vk_format"], row["external"], row["model"], row["vk_range"], *row["chroma"] = (
        fields(
            r"AHB format=(\d+) external=(\d+) model=(\d+) range=(\d+) chroma=(\d+),(\d+)"
        )
    )
    w, h = map(int, re.findall(hevc_play._SIZE, log)[-1])
    send("tap", w // 2, h // 2)
    log, paused = wait(r"paused=1 position_us=(\d+)", log)
    if row["vr180"]:
        send("swipe", w // 2, h // 2, w * 2 // 3, h * 2 // 5, 250)
    send("tap", w // 2, h // 2)
    log, resumed = wait(r"paused=0 position_us=(\d+)", log)
    check(paused[1] == resumed[1], "Pause PTS mismatch")
    send("tap", w * 9 // 10, h // 2)
    log, _ = wait(r"M21 settle gen=", log)
    check("M21 draw gen=" in log, "No seek image")
    if cues and "Caption pts_us=" not in log:
        time.sleep(1.5)
    send("keyevent", "BACK")
    log, grid = wait(r"Grid path=/sdcard/Download/\w+ n=(\d+) page=([\d.]+)", log)
    session = log.split("open mono_ns=")[-1]
    row["captions"] = len(pts := re.findall(r"Caption pts_us=(\d+)", session))
    row["in_cue"] = (
        sum(any(a <= int(p) < b for a, b in cues) for p in pts) if cues else None
    )
    row["closed"] = "Video terminal Stopped" in session and "close imported=" in session
    check(row["closed"], "Decoder did not close")
    if row["in_cue"] is not None:
        check(row["captions"] == row["in_cue"], "Caption outside sampled SRT cues")
    row.update(pause_resume=True, seek=True, returned=True)
    show = rf"Thumbnail show index={index} sample=([1-9]\d*) pts_us=(\d+)"
    log, sample = wait(show, log, 20)
    n, page = int(grid[1]), float(grid[2])
    x, y = (index % n + 0.5) / n, (index // n + 0.5) / n - page
    check(0 < y < 1, "Tile outside viewport")
    send("tap", int(w * x), int(h * y))
    log, _ = wait(frame, log, 20)
    second = hevc_play._session(log, video, 2)
    check(
        second and re.findall(hevc_play._CLICK, log)[1][1:] == sample.groups(),
        "Dynamic click mismatch",
    )
    row.update(
        dynamic_sample=second["clicked_sample"],
        dynamic_click_delta_us=second["click_delta_us"],
    )
    send("keyevent", "BACK")
    log, _ = wait(r"Grid path=", log)
    row["dropped"] = list(
        map(int, re.findall(r"^close .*? dropped=(\d+)", log, re.MULTILINE))
    )
    return row


def main():
    report, videos = probe()
    with test_package(authorize=True) as digest:
        report["test_sha256"] = digest
        for row, video in zip(report["samples"], videos, strict=True):
            try:
                row["look"] = play(video)
            except RuntimeError as err:
                row["failure"] = str(err)
            finally:
                shell("am", "force-stop", TEST)
            print(json.dumps(row), flush=True)
            REPORT.write_text(json.dumps(report, indent=2) + "\n", encoding="utf8")
    report["cleaned"] = True
    REPORT.write_text(json.dumps(report, indent=2) + "\n", encoding="utf8")
    check(
        videos and all("look" in r for r in report["samples"]),
        "Missing playback evidence",
    )
    check(
        all(
            r["surface"]["stage"] == "frame_available"
            for r in report["samples"]
            if r["mime"] == "video/hevc"
        ),
        "Missing HEVC Surface frame",
    )


if __name__ == "__main__":
    main()
