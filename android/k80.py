"""Temporary Look test app on the stock K80 Ultra, inside the XR device mutex."""

import hashlib
import os
import re
import runpy
import shlex
import subprocess
from contextlib import contextmanager
from pathlib import Path

from mobile import TEST, TEST_APK, xr_tool

SERIAL = "DQPV6LCYU88PZPSW"


def adb(*args, timeout=20):
    try:
        proc = subprocess.run(
            ["adb", "-s", SERIAL, *map(str, args)],
            check=False,
            capture_output=True,
            timeout=timeout,
        )
    except subprocess.TimeoutExpired:
        raise RuntimeError("K80 ADB timeout") from None
    if proc.returncode:
        reason = re.search(rb"\bINSTALL_[A-Z_]+\b", proc.stdout + proc.stderr)
        raise RuntimeError(reason[0].decode() if reason else "K80 ADB failure")
    return proc.stdout.decode("utf8", "replace").strip()


def shell(*args, timeout=20):
    return adb("shell", *args, timeout=timeout)


def verify():
    owner = os.environ.get("LOOK_K80_OWNER", "")
    witness = Path(os.environ["TEMP"]) / f"Android-{SERIAL}-Test.owner"
    if not owner.isdecimal() or witness.read_text().strip() != f"{owner} Look":
        raise RuntimeError("Expected the Look K80 XR lock")
    for prop, expected in {
        "ro.serialno": SERIAL,
        "ro.product.model": "25060RK16C",
        "ro.product.device": "dali",
        "ro.soc.model": "MT6991",
        "ro.build.version.sdk": "35",
    }.items():
        if shell("getprop", prop) != expected:
            raise RuntimeError("Unexpected K80 identity")


@contextmanager
def test_package(apk=TEST_APK, *, authorize=False):
    """Install only the isolated test build. The caller handles storage access."""
    verify()
    device = runpy.run_path(str(xr_tool("android_install.py")))["Device"](SERIAL)

    def installed():
        return f"package:{TEST}" in shell("pm", "list", "packages", TEST).splitlines()

    if installed():
        raise RuntimeError("Existing test installation preserved")
    digest = hashlib.sha256(apk.read_bytes()).hexdigest()
    device.wake()
    try:
        device.install(apk, TEST, test=True, authorize=authorize)
        yield digest
    finally:
        if installed():
            path = shell("pm", "path", TEST).removeprefix("package:")
            if shell("sha256sum " + shlex.quote(path)).split()[0] != digest:
                raise RuntimeError("Unknown test installation preserved")
            adb("uninstall", TEST, timeout=60)
            if installed():
                raise RuntimeError("K80 test package cleanup failed")
