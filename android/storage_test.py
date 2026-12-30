"""Exercise the actual Android settings screen on a fresh K80 test install."""

import json
import re
import secrets
import time
import xml.etree.ElementTree as ET
from pathlib import Path

from k80 import TEST, adb, shell, test_package


def require(condition, stage):
    if not condition:
        raise RuntimeError(stage)


def wait(check, stage, timeout=12):
    until = time.monotonic() + timeout
    while time.monotonic() < until:
        result = check()
        if result:
            return result
        time.sleep(0.25)
    raise RuntimeError(stage)


def foreground(package):
    return package + "/" in shell("dumpsys window | grep mCurrentFocus")


def granted():
    mode = shell("cmd", "appops", "get", "--uid", TEST, "MANAGE_EXTERNAL_STORAGE")
    return "MANAGE_EXTERNAL_STORAGE: allow" in mode


def settings_switch():
    require(foreground("com.android.settings"), "Expected system settings")
    xml = "/data/local/tmp/look-" + secrets.token_hex(12) + ".xml"
    try:
        time.sleep(0.7)
        shell("uiautomator", "dump", xml)
        root = ET.fromstring(shell("cat", xml))
    finally:
        shell("rm", "-f", xml)
    nodes = list(root.iter("node"))
    require(
        f"act=android.settings.MANAGE_APP_ALL_FILES_ACCESS_PERMISSION dat=package:{TEST} "
        in shell("dumpsys activity activities"),
        "Expected the test package settings",
    )
    switches = [
        n
        for n in nodes
        if n.get("package") == "com.android.settings"
        and n.get("checkable") == "true"
        and n.get("checked") == "false"
        and n.get("enabled") == "true"
    ]
    require(len(switches) == 1, "Expected one disabled grant")
    x, y, a, b = map(int, re.findall(r"\d+", switches[0].get("bounds")))
    return (x + a) // 2, (y + b) // 2


def check():
    require(not granted(), "Expected an ungranted fresh install")
    activity = TEST + "/android.app.NativeActivity"
    shell("am", "start", "-W", "-n", activity, "--es", "folder", "Favorites")
    pid = shell("pidof", TEST)
    require(pid.isdecimal(), "Missing application")

    def logs():
        return adb(
            "logcat",
            "-d",
            "-v",
            "raw",
            "--pid=" + pid,
            "LookMobile:I",
            "GalleryXR:I",
            "*:S",
        )

    def until(pattern, stage, start=0, timeout=12):
        return wait(
            lambda: re.search(pattern, logs()[start:], re.DOTALL), stage, timeout
        )

    private = r"Grid path=\S*/" + re.escape(TEST) + "/files "
    until(r"Public storage available=false.*" + private, "No private Grid")
    w, h, scale = map(
        float,
        re.search(r"Mobile size=\[(\d+), (\d+)\] scale=([\d.]+)", logs()).groups(),
    )
    frames = shell(f"dumpsys window windows | grep -A 60 -F '{activity}'")
    left, top = map(int, re.search(r"frame=\[(\d+),(\d+)\]", frames).groups())
    for allow in (False, True):
        time.sleep(0.6)
        require(foreground(TEST), "Look lost foreground")
        start = len(logs())
        shell(
            "input",
            "tap",
            str(int(left + w / 2)),
            str(int(top + 64 * min(scale, w / 280))),
        )
        until(
            "Storage settings opened action=android.settings.MANAGE_APP_ALL_FILES_ACCESS_PERMISSION",
            "Did not open package settings",
            start,
        )
        wait(lambda: foreground("com.android.settings"), "Settings not visible")
        x, y = settings_switch()
        if allow:
            shell("input", "tap", str(x), str(y))
            wait(granted, "System grant not effective")
        require(foreground("com.android.settings"), "Settings lost foreground")
        start = len(logs())
        shell("input", "keyevent", "BACK")
        wait(lambda: foreground(TEST), "Did not return to Look")
        require(pid == shell("pidof", TEST), "Look restarted")
        if not allow:
            until(
                r"Public storage available=false.*" + private,
                "No fallback after denial",
                start,
            )
            require(not granted(), "Unexpected grant after denial")
    public = r"Grid path=/sdcard/Download/Favorites "
    until("Public storage available=true.*" + public, "No refresh after grant", start)
    # First cell on the test phone is a real flat AVC clip.
    require(foreground(TEST), "Lost focus before playback")
    shell("input", "tap", str(int(left + w / 4)), str(int(top + h / 4)))
    until("AHB -> Surface frame=60 ", "No public video presentation", start, 30)
    require(foreground(TEST), "Lost focus during playback")
    shell("input", "keyevent", "BACK")
    until("Video terminal Stopped.*" + public, "Playback did not return", start)
    shell("am", "force-stop", TEST)
    shell("am", "start", "-W", "-n", activity)
    pid = shell("pidof", TEST)
    until(
        "Public storage available=true.*Grid path=/sdcard/Download ",
        "Granted cold launch failed",
    )
    require(
        "Storage settings opened" not in logs() and foreground(TEST), "Repeated prompt"
    )
    return {
        "first_launch_private": True,
        "app_settings_visits": 2,
        "denial_private": True,
        "granted_via_system_ui": True,
        "same_pid_refresh": True,
        "public_playback_frames_min": 60,
        "returned_to_grid": True,
        "granted_cold_start": True,
    }


if __name__ == "__main__":
    with test_package() as digest:
        data = check()
        data["test_sha256"] = digest
    data["test_package_removed"] = True
    Path("dist/m29.json").write_text(json.dumps(data, indent=2) + "\n")
    print(json.dumps(data))
