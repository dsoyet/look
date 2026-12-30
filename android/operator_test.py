if __name__ == "__main__":
    from quest import launch

    launch()

import json
import os
import subprocess as sp
import time
from contextlib import contextmanager
from pathlib import Path
from urllib.request import Request, urlopen

META = Path(os.environ["XDG_DATA_HOME"]) / "metavr/bin/metavr.exe"
PKG = "com.dsoyet.look.test"
OUT = Path("dist") / time.strftime("quest-%Y%m%d-%H%M%S")
OUT.mkdir()
print(OUT, flush=True)


def run(*cmd):
    return sp.check_output(cmd, text=True, encoding="utf8", timeout=60).strip()


def adb(*args):
    return run("adb", "-s", os.environ["ANDROID_SERIAL"], *args)


@contextmanager
def operator(pkg=PKG, extras=()):
    prop = "debug.oculus.experimentalEnabled"
    old = adb("shell", "getprop", prop)
    port = None
    headers = {
        "Content-Type": "application/json",
        "Accept": "application/json, text/event-stream",
    }

    def rpc(method, params):
        data = json.dumps(
            {"jsonrpc": "2.0", "id": 1, "method": method, "params": params}
        ).encode()
        with urlopen(
            Request(f"http://127.0.0.1:{port}/mcp", data, headers), timeout=5
        ) as res:
            if session := res.headers.get("Mcp-Session-Id"):
                headers["Mcp-Session-Id"] = session
            raw = res.read().decode()
            if raw.startswith(("event:", "data:")):
                raw = raw.split("data:", 1)[1].strip()
            if "result" not in json.loads(raw):
                raise RuntimeError(raw)
            return json.loads(raw)["result"]

    def call(tool, **args):
        r = rpc("tools/call", {"name": "openxr_" + tool, "arguments": args})
        if r.get("isError"):
            raise RuntimeError(r)
        return json.loads(r["content"][0]["text"])

    try:
        if old != "1":
            adb("shell", "setprop", prop, "1")
        adb("shell", "am", "force-stop", pkg)
        print(
            adb(
                "shell",
                "am",
                "start",
                "-W",
                "-n",
                pkg + "/android.app.NativeActivity",
                *extras,
            ),
            flush=True,
        )
        port = adb("forward", "tcp:0", "tcp:8720")
        time.sleep(2)
        rpc(
            "initialize",
            {
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "look", "version": "1"},
            },
        )
        with urlopen(
            Request(
                f"http://127.0.0.1:{port}/mcp",
                b'{"jsonrpc":"2.0","method":"notifications/initialized"}',
                headers,
            ),
            timeout=5,
        ):
            pass

        yield call
    finally:
        try:
            if "Mcp-Session-Id" in headers:
                call("release_input_devices")
        finally:
            try:
                adb("shell", "am", "force-stop", pkg)
            finally:
                try:
                    if port:
                        adb("forward", "--remove", "tcp:" + port)
                finally:
                    if old != "1":
                        adb("shell", f"setprop {prop} '{old}'")


ROOT = "/sdcard/Android/data/" + PKG + "/files"


def deploy():
    adb("shell", "mkdir", "-p", ROOT)
    for i, name in enumerate(("sun", "peaks", "sail", "moon")):
        adb("push", "android/" + name + ".png", ROOT + f"/{i}.png")
    adb("push", "target/xr-previews/.", ROOT + "/4-docs/")
    # Some adb versions preserve a host-only group on pushed sample folders.
    adb("shell", "chmod", "755", ROOT + "/4-docs")


def aim(c, x, y):
    r = c(
        "set_controller_pose",
        hand="right",
        pose_type="aim",
        base_space="view",
        position=[(x - 0.5) * 2.4, (0.5 - y) * 1.8, -0.3],
        orientation=[0, 0, 0, 1],
    )
    if not r["success"]:
        raise RuntimeError(r)
    time.sleep(0.12)


def button(c, key, value):
    if key in ("X", "Y"):
        r = c(
            "set_controller_input",
            hand="right",
            component="Thumbstick",
            sub_component=key,
            value=value,
        )
    else:
        r = c("set_controller_input", hand="right", component=key, value=value)
    if not r["success"]:
        raise RuntimeError(r)
    time.sleep(0.1)


def tap(c, key="Trigger", value=1.0):
    button(c, key, value)
    button(c, key, 0.0)
    time.sleep(0.22)


def logs(pid):
    data = adb("logcat", "-d", "--pid=" + pid, "LookXR:I", "GalleryXR:I", "*:E")
    path = OUT / "runtime.log"
    if path.exists():
        data = "\n".join(
            dict.fromkeys((path.read_text(encoding="utf8") + data).splitlines())
        )
    path.write_text(data + "\n", encoding="utf8")
    return data


def shot(name):
    path = OUT / (name + ".png")
    data = json.loads(
        run(
            META,
            "--device",
            adb("get-serialno"),
            "--json",
            "capture",
            "screenshot",
            "--method",
            "metacam",
            "-o",
            path.resolve(),
        )
    )
    if data["method_used"] != "metacam":
        raise RuntimeError(data)
    print(name, flush=True)


def interact(c, pid):
    shot("grid")
    aim(c, 0.25, 0.25)
    tap(c)
    tap(c, "Y")
    button(c, "Trigger", 1.0)
    aim(c, 0.42, 0.37)
    button(c, "Trigger", 0.0)
    shot("zoom")
    tap(c, "B")
    button(c, "Grip", 1.0)
    for x in (0.25, 0.75):
        aim(c, x, 0.25)
        tap(c)
    button(c, "Grip", 0.0)
    shot("selection")
    tap(c, "A")
    shot("tree")
    tap(c, "B")
    tap(c, "B")
    tap(c, "Y", -1)
    tap(c, "Y", 1)
    tap(c, "X", -1)
    tap(c, "X", -1)
    data = logs(pid)
    print(data[-1700:], flush=True)
    for s in [
        "index=0",
        "kind=Picture zoom=1.14",
        "selected=2",
        "tree=true",
        "page=1",
        "n=3",
        "n=4",
    ]:
        if s not in data:
            raise ValueError(s)


def docs(c, pid):
    aim(c, 0.125, 0.375)
    tap(c)
    time.sleep(0.7)
    print(logs(pid)[-650:], flush=True)
    for i, path in enumerate(sorted(Path("target/xr-previews").iterdir())):
        aim(c, (i % 4 + 0.5) / 4, (i // 4 + 0.5) / 4)
        tap(c)
        time.sleep(0.4)
        data = logs(pid)
        print(data[-480:], flush=True)
        if not any(
            "Preview path=" in line and path.name in line for line in data.splitlines()
        ):
            raise ValueError(path.name)
        shot(path.stem)
        tap(c, "B")


def suite():
    deploy()
    with operator() as c:
        pid = adb("shell", "pidof", PKG)
        try:
            if c("get_session_info")["state"]["name"] != "XR_SESSION_STATE_FOCUSED":
                raise RuntimeError("No focus")
            interact(c, pid)
            docs(c, pid)
        finally:
            logs(pid)


if __name__ == "__quest__":
    suite()
    (OUT / "result.json").write_text(
        json.dumps(
            {"input": "pass", "captures": sorted(p.name for p in OUT.glob("*.png"))},
            indent=2,
        )
    )
