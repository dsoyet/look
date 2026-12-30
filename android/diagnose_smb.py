"""Probe only the installed profile, using the same locked Quest launcher as install."""

if __name__ == "__main__":
    from quest import launch

    launch()

import re
import time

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


if __name__ == "__quest__":
    diagnose()
