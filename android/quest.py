import hashlib
import os
import re
import subprocess as sp
import sys
from pathlib import Path


def launch():
    """Re-enter this script only in the synchronous worker of the pinned XR tool."""
    if Path(sys.argv[0]).name not in {
        "quest.py",
        "real_test.py",
        "xr_startup.py",
        "configure_smb.py",
        "diagnose_smb.py",
    }:
        raise SystemExit(
            "Fixture-based Quest checks retired. Use task test:xr-media or test:xr-spatial."
        )
    if not os.environ.get("ANDROID_SERIAL"):
        devices = sp.check_output(["adb", "devices", "-l"], text=True).splitlines()
        matches = [
            row.split()[0]
            for row in devices
            if re.search(r"\sdevice\s.*\bmodel:Quest_3\s+device:eureka\b", row)
        ]
        if len(matches) != 1:
            raise RuntimeError("Select one authorized Quest 3 with ANDROID_SERIAL")
        os.environ["ANDROID_SERIAL"] = matches[0]

    worker = "import sys;sys.path[0]='android';from quest import execute;execute()"
    raise SystemExit(
        sp.call(
            [
                "pwsh",
                "-NoProfile",
                "-File",
                str(lock_path()),
                "-Project",
                "Look",
                "-Device",
                os.environ["ANDROID_SERIAL"],
                "-Executable",
                sys.executable,
                "-B",
                "-c",
                worker,
                *sys.argv,
            ]
        )
    )


def lock_path():
    return xr_tool("quest-test.ps1")


def xr_tool(name):
    import tempfile
    import urllib.request

    rev = "3ebcedf146730d062c6741477a679c15a035a77b"
    sha = {
        "quest-test.ps1": "62ef4f2d81568343bf7678a013c60c8221d6a4766a466af9263a8f1322557a0c",
        "android_install.py": "a63e3e2cab838b9e342f063ae96bb2b5f09e588fd61b0e4691049f2a77a6bfc5",
    }[name]
    tool = Path("dist") / f"{rev}-{name}"
    for path in (Path("../xr") / name, tool):
        if (
            path.is_file()
            and hashlib.sha256(path.read_bytes().replace(b"\r\n", b"\n")).hexdigest()
            == sha
        ):
            tool = path
            break
    else:
        url = f"https://raw.githubusercontent.com/dsoyet/xr/{rev}/{name}"
        with urllib.request.urlopen(url, timeout=20) as response:
            source = response.read()
        if hashlib.sha256(source).hexdigest() != sha:
            raise RuntimeError("XR tool checksum mismatch")
        tool.parent.mkdir(exist_ok=True)
        with tempfile.NamedTemporaryFile(dir=tool.parent, delete=False) as tmp:
            tmp.write(source)
        Path(tmp.name).replace(tool)
    return tool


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
    baseline = False
    real_media = Path(script).name in {"real_test.py", "xr_startup.py"}
    package = "com.dsoyet.look.test"
    if setup == ["--install-test"]:
        sys.argv.pop(1)
        temporary = not adb("shell", "pm", "list", "packages", package)
        if not temporary and real_media:
            raise RuntimeError(
                "Existing Look Test preserved. Smoke check needs a clean device."
            )
    try:
        if setup == ["--install-test"]:
            baseline = Path(script).name == "xr_startup.py" and sys.argv[1:] == [
                "original",
                "--baseline",
            ]
            if baseline:
                print(adb("install", "target/m31-baseline.apk"), flush=True)
            else:
                install(True, replace=not temporary)
            if real_media:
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
                allowed = {digest}
                if baseline:
                    allowed.add(
                        hashlib.sha256(
                            Path("target/m31-baseline.apk").read_bytes()
                        ).hexdigest()
                    )
                if actual.split()[0] not in allowed:
                    raise RuntimeError("Unknown Look Test build. Preserving package.")
                print("Test cleanup", adb("uninstall", package), flush=True)


def adb(*args):
    return sp.check_output(
        ["adb", "-s", os.environ["ANDROID_SERIAL"], *args],
        text=True,
        encoding="utf8",
        errors="replace",
        timeout=90,
    ).strip()


def install(test, replace=True):
    apk = "look-test" if test else "look-xr"
    print(adb("install", *(["-r"] if replace else []), f"dist/{apk}.apk"), flush=True)


def sample_index():
    import json
    from uuid import uuid4

    tool = "/data/local/tmp/look-index-" + uuid4().hex
    adb("shell", f"test ! -e {tool} && test ! -L {tool}")
    try:
        adb("push", "target/m31-sample-index", tool)
        adb("shell", "chmod", "700", tool)
        data = json.loads(adb("shell", tool))
        Path("dist/m31-index.json").write_text(json.dumps(data, indent=2) + "\n")
    finally:
        adb("shell", f"rm -f {tool} && test ! -e {tool}")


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
    if sys.argv[1:] == ["--lock"]:
        print(lock_path())
    else:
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
    elif mode == "sample-index":
        sample_index()
    elif mode == "codecs":
        codecs()
    elif mode in ("install", "install-test"):
        install(mode == "install-test")
    else:
        raise ValueError(mode)
