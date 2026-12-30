"""Probe only the installed profile, using the same locked Quest launcher as install."""

if __name__ == "__main__":
    from quest import launch

    launch()

import json
import re
import sys
import time
from pathlib import Path

from quest import adb


def diagnose():
    package = "com.dsoyet.look"
    adb("shell", "am", "force-stop", package)
    try:
        adb(
            "shell",
            "am",
            "start",
            "-W",
            "-n",
            package + "/android.app.NativeActivity",
            "--ez",
            "smbDiagnose",
            "true",
        )
        pid = adb("shell", "pidof", "-s", package)
        deadline = time.monotonic() + 60
        seen = 0
        while time.monotonic() < deadline:
            logs = adb("logcat", "-d", "-v", "raw", f"--pid={pid}", "LookXR:I", "*:S")
            # Java emits the bare marker. android_logger adds the Rust module path.
            rows = re.findall(
                r"^(?:look_xr[\w:]*: )?(SMB_CHECK .+)$", logs, re.MULTILINE
            )
            for line in rows[seen:]:
                print(line, flush=True)
                if line == "SMB_CHECK PASS":
                    return
                if line.startswith("SMB_CHECK FAIL"):
                    raise SystemExit(1)
            seen = len(rows)
            if not seen and time.monotonic() > deadline - 50:
                raise SystemExit(
                    "No diagnostic output. Install the current release APK."
                )
            time.sleep(0.4)
        raise SystemExit("SMB diagnostic timeout after the last reported stage")
    finally:
        adb("shell", "am", "force-stop", package)


def cache():
    """Exercise one real remote video via the installed app's existing profile."""
    package = "com.dsoyet.look"
    initial = {}
    results = []
    try:
        for attempt in range(2):
            adb("shell", "am", "force-stop", package)
            adb(
                "shell",
                "am",
                "broadcast",
                "--include-stopped-packages",
                "-n",
                package + "/com.dsoyet.look.SharedThumbnails",
            )
            adb(
                "shell",
                "am",
                "start",
                "-W",
                "-n",
                package + "/android.app.NativeActivity",
            )
            pid = adb("shell", "pidof", "-s", package)
            deadline = time.monotonic() + 70
            complete = None
            while time.monotonic() < deadline:
                logs = adb(
                    "logcat",
                    "-d",
                    "-v",
                    "raw",
                    "--pid=" + pid,
                    "LookXR:I",
                    "GalleryXR:I",
                    "*:S",
                )
                if (
                    time.monotonic() > deadline - 55
                    and "Submitted CompositionLayerProjection=true" not in logs
                ):
                    raise RuntimeError("No OpenXR projection submitted")
                if "SMB_CACHE no eligible video" in logs:
                    raise RuntimeError(
                        "No accessible video within the diagnostic search"
                    )
                if "SMB_CACHE selected=1" not in logs and "Grid path=/sdcard " in logs:
                    raise RuntimeError("No configured server")
                pts = {
                    int(i): int(p)
                    for i, p in re.findall(
                        r"Thumbnail index=0 sample=(\d+) pts_us=(\d+)", logs
                    )
                }
                if len(pts) == 10 and complete is None:
                    complete = time.monotonic()
                if (
                    complete
                    and time.monotonic() - complete > 1
                    and re.search(r"Thumbnail show index=0 sample=[1-9]", logs)
                ):
                    break
                time.sleep(0.25)
            row = {
                "slots": len(pts),
                "decoder_opens": logs.count("thumb MediaCodec="),
                "file_opens": logs.count("SMB media size="),
                "file_reads": logs.count("SMB media first_read"),
                "selected": "SMB_CACHE selected=1" in logs,
                "projection": "Submitted CompositionLayerProjection=true" in logs,
                "rotated": bool(
                    re.search(r"Thumbnail show index=0 sample=[1-9]", logs)
                ),
                "failed_batches": logs.count("Thumbnail failed:"),
            }
            if attempt:
                row["same_pts"] = len(pts) == 10 and pts == initial
            else:
                initial = pts
            results.append(row)
            print(json.dumps(row), flush=True)
            if (
                not row["selected"]
                or not row["projection"]
                or not row["rotated"]
                or len(pts) != 10
            ):
                raise RuntimeError("Incomplete remote video samples")
        if (
            not results[1]["same_pts"]
            or results[1]["file_reads"]
            or results[1]["file_opens"]
            or results[1]["decoder_opens"]
        ):
            raise RuntimeError("Incomplete remote cache reuse")
    finally:
        Path("dist/m30-smb.json").write_text(json.dumps(results, indent=2) + "\n")
        adb("shell", "am", "force-stop", package)


if __name__ == "__quest__":
    if "--cache" in sys.argv:
        cache()
    else:
        diagnose()
