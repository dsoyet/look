# /// script
# dependencies = ["pillow"]
# ///
"""Unattended Quest 3 acceptance for the installed Look release APK."""

if __name__ == "__main__":
    from quest import launch

    launch()

import hashlib
import json
import os
import re
import subprocess
import time
from pathlib import Path

from PIL import Image, ImageChops, ImageStat

PACKAGE = "com.dsoyet.look"
OUT = Path("dist") / time.strftime("grid-%Y%m%d-%H%M%S")


def run(*args):
    return subprocess.check_output(
        args, text=True, encoding="utf-8", timeout=60
    ).strip()


def check_grid(path):
    image = Image.open(path).convert("RGB")
    # Exclude compression noise on the compositor's black background.
    bounds = image.convert("L").point(lambda v: 255 if v > 12 else 0).getbbox()
    if not bounds:
        raise ValueError("Black capture")
    grid = image.crop(bounds)
    if grid.width < image.width / 2 or abs(grid.width / grid.height - 4 / 3) > 0.04:
        raise ValueError(f"Unexpected screen bounds {bounds}")
    grid = grid.resize((320, 240))
    for strip in [(159, 0, 161, 240), (0, 119, 320, 121)]:
        if ImageStat.Stat(grid.crop(strip).convert("L")).mean[0] > 45:
            raise ValueError("Missing center divider")
    errors = {}
    for i, name in enumerate(("sun", "peaks", "sail", "moon")):
        x, y = i % 2 * 160, i // 2 * 120
        tile = grid.crop((x, y, x + 160, y + 120))
        ref = (
            Image.open(Path(__file__).with_name(name + ".png"))
            .convert("RGB")
            .resize(tile.size)
        )
        rgb = ImageStat.Stat(ImageChops.difference(tile, ref)).mean
        luma = ImageStat.Stat(
            ImageChops.difference(tile.convert("L"), ref.convert("L"))
        )
        errors[name] = {
            "rgb_mae": round(sum(rgb) / 3, 2),
            "luma_rmse": round(luma.rms[0], 2),
        }
        # Allow MetaCam color conversion and resampling at high-contrast edges.
        if sum(rgb) / 3 > 21 or luma.rms[0] > 18:
            raise ValueError(f"Unexpected {name} at cell {i}: {errors[name]}")
    return {"bounds": bounds, "cells": errors}


def test():
    serial = run("adb", "get-serialno")

    def adb(*args):
        return run("adb", "-s", serial, *args)

    model = adb("shell", "getprop", "ro.product.model")
    if model != "Quest 3":
        raise RuntimeError(f"Expected Quest 3, got {model}")
    meta = Path(os.environ["XDG_DATA_HOME"]) / "metavr/bin/metavr.exe"
    adb("shell", "am", "force-stop", PACKAGE)
    root = f"/sdcard/Android/data/{PACKAGE}/files"
    adb("shell", "mkdir", "-p", root)
    if adb("shell", "ls", "-A", root):
        raise RuntimeError("Grid smoke test requires an empty Look files directory")
    deployed = []
    try:
        for i, name in enumerate(("sun", "peaks", "sail", "moon")):
            dest = f"{root}/{i}.png"
            adb("push", Path(__file__).with_name(name + ".png"), dest)
            deployed.append(dest)
        start = adb(
            "shell", "am", "start", "-W", "-n", PACKAGE + "/android.app.NativeActivity"
        )
        if "Status: ok" not in start:
            raise RuntimeError(start)
        pid = adb("shell", "pidof", PACKAGE)

        def logs():
            data = adb("logcat", "-d", "--pid=" + pid, "LookXR:I", "*:E")
            (OUT / "runtime.log").write_text(data + "\n", encoding="utf-8")
            return data

        deadline = time.monotonic() + 20
        while time.monotonic() < deadline:
            data = logs()
            if "Session FOCUSED" in data and "Stereo frames=180 " in data:
                break
            time.sleep(0.5)
        else:
            raise RuntimeError("Missing focus or stereo frames")
        path = OUT / "grid.png"
        capture = json.loads(
            run(
                meta,
                "--device",
                serial,
                "--json",
                "capture",
                "screenshot",
                "--method",
                "metacam",
                "-o",
                path.resolve(),
            )
        )
        if capture["method_used"] != "metacam":
            raise RuntimeError("MetaCam required")
        data = logs()
        sessions = re.findall(r"Session ([A-Z_]+)", data)
        if (
            not sessions
            or sessions[-1] != "FOCUSED"
            or adb("shell", "pidof", PACKAGE) != pid
        ):
            raise RuntimeError("Lost focus or process during capture")
        if re.search(
            r" [EF] .*?(LookXR|Vulkan|OpenXR|XR_ERROR|VK_ERROR|AndroidRuntime|libc\b)",
            data,
            re.IGNORECASE,
        ):
            raise RuntimeError("Graphics or runtime error in logcat")
        if "n=2 page=0 visible=4" not in data:
            raise RuntimeError("Missing four populated Grid cells")
        adapter = re.search(
            r'AdapterInfo .*?name: "(Adreno [^"]+)".*backend: Vulkan', data
        )
        stereo = re.search(r"Stereo swapchain (\d+x\d+x2)", data)
        if not adapter or not stereo:
            raise RuntimeError("Missing Vulkan adapter or stereo swapchain")
        return {
            "result": "pass",
            "model": model,
            "gpu": adapter[1],
            "backend": "Vulkan",
            "session": sessions[-1],
            "swapchain": stereo[1],
            "visible": 4,
            "apk_sha256": hashlib.sha256(
                Path("dist/look-xr.apk").read_bytes()
            ).hexdigest(),
            "metacam": check_grid(path),
        }
    finally:
        adb("shell", "am", "force-stop", PACKAGE)
        for dest in deployed:
            adb("shell", "rm", dest)


if __name__ == "__quest__":
    OUT.mkdir()
    print(f"Evidence in {OUT}", flush=True)
    try:
        result = test()
    except Exception as exc:
        result = {"result": "fail", "error": str(exc)}
        raise
    finally:
        report = json.dumps(result, indent=2)
        (OUT / "result.json").write_text(report + "\n", encoding="utf-8")
        print(report)
