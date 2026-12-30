import hashlib
import os
import re
import subprocess as sp
import sys
from pathlib import Path


def launch():
    """Re-enter this script only in the synchronous worker of the pinned XR tool."""
    import tempfile
    import urllib.request

    if Path(sys.argv[0]).name not in {
        "quest.py",
        "real_test.py",
        "configure_smb.py",
        "diagnose_smb.py",
    }:
        raise SystemExit(
            "Fixture-based Quest checks retired. Use task test:xr-media or test:xr-spatial."
        )
    if not os.environ.get("ANDROID_SERIAL"):
        devices = adb("devices", "-l").splitlines()
        matches = [
            row.split()[0]
            for row in devices
            if re.search(r"\sdevice\s.*\bmodel:Quest_3\s+device:eureka\b", row)
        ]
        if len(matches) != 1:
            raise RuntimeError("Select one authorized Quest 3 with ANDROID_SERIAL")
        os.environ["ANDROID_SERIAL"] = matches[0]

    rev = "815aa071a15a1db4cf6b16393103cc629efc65bb"
    sha = "d6a10cb5473ac3f388fe172486af5e5e979903ef5dc459505f09036c7d7ea837"
    tool = Path("dist") / f"quest-test-{rev}.ps1"
    for path in (Path("../xr/quest-test.ps1"), tool):
        if (
            path.is_file()
            and hashlib.sha256(path.read_bytes().replace(b"\r\n", b"\n")).hexdigest()
            == sha
        ):
            tool = path
            break
    else:
        url = f"https://raw.githubusercontent.com/dsoyet/xr/{rev}/quest-test.ps1"
        with urllib.request.urlopen(url, timeout=20) as response:
            source = response.read()
        if hashlib.sha256(source).hexdigest() != sha:
            raise RuntimeError("XR test tool checksum mismatch")
        tool.parent.mkdir(exist_ok=True)
        with tempfile.NamedTemporaryFile(dir=tool.parent, delete=False) as tmp:
            tmp.write(source)
        Path(tmp.name).replace(tool)
    worker = "import sys;sys.path[0]='android';from quest import execute;execute()"
    raise SystemExit(
        sp.call(
            [
                "pwsh",
                "-NoProfile",
                "-File",
                str(tool),
                "-Project",
                "Look",
                "-Executable",
                sys.executable,
                "-c",
                worker,
                *sys.argv,
            ]
        )
    )


def execute():
    import runpy

    script = sys.argv.pop(1)
    if (
        adb("shell", "getprop", "ro.product.model") != "Quest 3"
        or adb("shell", "getprop", "ro.product.device") != "eureka"
    ):
        raise RuntimeError("Expected a Quest 3")
    setup = sys.argv[1:2]
    if setup == ["--install"]:
        sys.argv.pop(1)
        install(False)
    temporary = False
    package = "com.dsoyet.look.test"
    if setup == ["--install-test"]:
        sys.argv.pop(1)
        temporary = not adb("shell", "pm", "list", "packages", package)
        if not temporary and Path(script).name == "real_test.py":
            raise RuntimeError(
                "Existing Look Test preserved. Smoke check needs a clean device."
            )
    try:
        if setup == ["--install-test"]:
            install(True, replace=not temporary)
            if Path(script).name == "real_test.py":
                adb(
                    "shell",
                    "cmd",
                    "appops",
                    "set",
                    "--uid",
                    package,
                    "MANAGE_EXTERNAL_STORAGE",
                    "allow",
                )
        runpy.run_path(script, run_name="__quest__")
    finally:
        if temporary:
            path = adb("shell", "pm", "path", package, "||", "true")
            if path:
                digest = hashlib.sha256(
                    Path("dist/look-test.apk").read_bytes()
                ).hexdigest()
                actual = adb("shell", "sha256sum", path.removeprefix("package:"))
                if actual.split()[0] != digest:
                    raise RuntimeError("Unknown Look Test build. Preserving package.")
                print("Test cleanup", adb("uninstall", package), flush=True)


def adb(*args):
    return sp.check_output(
        ["adb", *args], text=True, encoding="utf8", errors="replace", timeout=90
    ).strip()


def install(test, replace=True):
    apk = "look-test" if test else "look-xr"
    print(adb("install", *(["-r"] if replace else []), f"dist/{apk}.apk"), flush=True)


def codecs():
    jar = "/data/local/tmp/look-quest-codecs.jar"
    if adb("shell", f"if [ -e {jar} ]; then echo occupied; fi"):
        raise RuntimeError("Codec probe path in use")
    try:
        adb("push", "dist/media/codecs.jar", jar)
        result = adb("shell", f"CLASSPATH={jar} app_process /system/bin QuestCodecs")
        Path("dist/media/codecs.json").write_text(result, encoding="utf8")
    finally:
        adb("shell", "rm", "-f", jar)


if __name__ == "__main__":
    launch()
elif __name__ == "__quest__":
    mode = sys.argv[1]
    if mode == "run":
        print(
            adb(
                "shell",
                "am",
                "start",
                "-W",
                "-n",
                "com.dsoyet.look/android.app.NativeActivity",
            )
        )
    elif mode == "codecs":
        codecs()
    elif mode in ("install", "install-test"):
        install(mode == "install-test")
    else:
        raise ValueError(mode)
