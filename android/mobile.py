# /// script
# requires-python = ">=3.11"
# dependencies = ["pillow>=11"]
# ///
"""Run synchronously inside the pinned XR physical-device lock."""

import argparse
import hashlib
import json
import re
import runpy
import secrets
import subprocess
import sys
import time
from pathlib import Path

from quest import xr_tool

APP = "com.dsoyet.look.mobile"
TEST = APP + ".test"
APK = Path("dist/look-android.apk")
TEST_APK = Path("dist/look-android-test.apk")


def wait_log(device, pid, pattern, timeout=15):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        data = device.adb(
            "logcat",
            "-d",
            "-v",
            "raw",
            "--pid=" + pid,
            "LookMobile:I",
            "GalleryXR:I",
            "*:S",
        )
        if re.search(pattern, data):
            return
        if "panicked at" in data or "Video open failed" in data:
            break
        time.sleep(0.25)
    raise RuntimeError("Missing app evidence for " + pattern)


def start_public(device, package, *extras):
    pid = device.start(package, "--es", "folder", "Favorites", *extras)
    wait_log(device, pid, "Public storage available=true")
    wait_log(device, pid, r"Scan path=/sdcard/Download/Favorites entries=[1-9]")
    return pid


def smoke(device, package):
    # Match the Grid's lexical indices, without copying media or printing names.
    root = "/sdcard/Download/Favorites/"
    names = sorted(
        x.rsplit("/", 1)[-1]
        for x in device.adb(
            "shell",
            f"find {root} -mindepth 1 -maxdepth 1 "
            + r"\( -type f -o -type d \) -print0",
        ).split("\0")
        if x
    )
    sizes = {}
    for line in device.adb(
        "shell", f"find {root} -maxdepth 1 -type f -exec stat -c '%s %n' {{}} +"
    ).splitlines():
        n, _, name = line.partition(" ")
        if n.isdigit():
            sizes[name.rsplit("/", 1)[-1]] = int(n)
    choices = [
        i
        for i, name in enumerate(names)
        if name.lower().endswith((".mp4", ".mkv", ".mov", ".webm"))
        and "180" not in name.lower()
    ]
    if not choices:
        raise RuntimeError("No existing flat video in Favorites")
    index = min(choices, key=lambda i: sizes.get(names[i], sys.maxsize))
    pid = start_public(device, package, "--ei", "index", str(index))
    wait_log(device, pid, "AHB -> Surface frame=60 ", 25)
    if package not in device.adb("shell", "dumpsys window | grep mCurrentFocus"):
        raise RuntimeError("Lost foreground before Back")
    device.adb("shell", "input", "keyevent", "BACK")
    wait_log(
        device,
        pid,
        r"(?s)Video terminal Stopped.*Grid path=/sdcard/Download/Favorites ",
    )
    return {"public_scan": True, "video_frames_at_least": 60, "exit_to_grid": True}


def check_release(device):
    info = {"first": device.install(APK, APP)}
    try:
        start_public(device, APP)
        device.adb("shell", "am", "force-stop", APP)
        info["replace"] = device.install(APK, APP)
        if info["replace"]["storage"] != "existing":
            raise RuntimeError("Release authorization did not survive replacement")
        info.update(smoke(device, APP))
    finally:
        device.adb("shell", "am", "force-stop", APP)
    if not device.granted(APP):
        raise RuntimeError("Missing release authorization")
    return dict(info, permission_retained=True)


def run(args):
    device = runpy.run_path(str(xr_tool("android_install.py")))["Device"](args.serial)
    device.wake()
    if args.install:
        print(json.dumps(device.install(APK, APP)))
        return 0
    if args.launch:
        device.start(APP)
        return 0

    def installed():
        return (
            f"package:{TEST}"
            in device.adb("shell", "pm", "list", "packages", TEST).splitlines()
        )

    if installed():
        raise SystemExit("Existing Look Mobile Test installation preserved")
    digest = hashlib.sha256(TEST_APK.read_bytes()).hexdigest()
    record = {}
    if args.check_install:
        record["release"] = check_release(device)
    try:
        first = device.install(TEST_APK, TEST, test=True)
        if args.check_install:
            start_public(device, TEST)
            # Only the fresh test package owns this marker.
            token = secrets.token_hex(16)
            marker = f"/sdcard/Android/data/{TEST}/files/.check-{token}"
            try:
                device.adb("shell", f"printf %s {token} > {marker}")
                if device.adb("shell", "cat", marker) != token:
                    raise RuntimeError("Cannot create test marker")
                device.adb("shell", "am", "force-stop", TEST)
                replace = device.install(TEST_APK, TEST, test=True)
                if device.adb("shell", "cat", marker) != token:
                    raise RuntimeError("Replacement lost test data")
                start_public(device, TEST)
            finally:
                device.adb("shell", "rm", "-f", marker)
            record["test"] = {
                "first": first,
                "replace": replace,
                "launches": 2,
                "preserved": True,
                "apk_sha256": digest,
            }
        else:
            return subprocess.call(
                [
                    sys.executable,
                    "mobile/accept.py",
                    "--serial",
                    args.serial,
                    "--package",
                    TEST,
                ]
            )
    finally:
        if installed():
            path = device.adb("shell", "pm", "path", TEST).removeprefix("package:")
            if device.adb("shell", "sha256sum", path).split()[0] != digest:
                raise RuntimeError("Unknown Look Mobile Test build preserved")
            device.adb("uninstall", TEST, timeout=90)
            if installed():
                raise RuntimeError("Test package cleanup failed")
    record["test"]["removed"] = True
    record["release"]["apk_sha256"] = hashlib.sha256(APK.read_bytes()).hexdigest()
    print(json.dumps(record))
    return 0


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--serial", required=True)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--install", action="store_true")
    mode.add_argument("--launch", action="store_true")
    mode.add_argument("--check-install", action="store_true")
    raise SystemExit(run(parser.parse_args()))
