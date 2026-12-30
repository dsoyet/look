"""M18. Use Look Test with an empty local root and the xr-windows SMB fixture."""

if __name__ == "__main__":
    from quest import launch

    launch()

import math
import re
import shutil
import tempfile
import time
from pathlib import Path

from media_test import MEDIA, save, session
from operator_test import button, shot, tap
from spatial_test import CLICK, chord, pose, rotate, wait, windows


def point(c, state, index, dx=0, dy=0):
    # Aim perpendicular to a flat panel in LOCAL, regardless of head drift.
    width = state["width"]
    assert not state["curve"]
    q = state["rotation"]
    p = rotate(
        q,
        (
            dx + (index % 2 - 0.5) * width * 0.5,
            dy + (0.5 - index // 2) * width * 0.375,
            0.65,
        ),
    )
    reply = c(
        "set_controller_pose",
        hand="right",
        pose_type="aim",
        base_space="local",
        position=[a + b for a, b in zip(p, state["center"])],
        orientation=q,
    )
    if not reply["success"]:
        raise RuntimeError(reply)
    time.sleep(0.16)


def run(c, log, results):
    def mark():
        return log.stat().st_size

    def grid(start, slot, selected):
        path = "/SMB/[^ ]+/SMB" if slot == 0 else ".*/files/local"
        return wait(
            log,
            start,
            rf"Grid path={path} n=2 page=0 visible=2 selected={selected} .*slot={slot}",
            timeout=12,
        )

    def states(start, action):
        data = wait(log, start, rf"Window {action} slot=1 .*immersive=\w+")
        return [windows(data, action, i)[-1] for i in range(2)]

    def geometry(s):
        return [s[k] for k in ("center", "rotation", "width", "curve")]

    grid(0, 0, 0)
    pose(c, -3, 0)
    start = mark()
    chord(c, "A")
    panels = states(start, "create")
    results["initial"] = panels
    wait(log, start, r"panels=2")
    wait(log, start, r"Grid path=.*/files n=2 page=0 visible=2 .*slot=1")
    point(c, panels[1], 0)
    start = mark()
    tap(c)
    grid(start, 1, 0)
    shot("two-sources")

    for i in (0, 1):
        other = 1 - i
        start = mark()
        point(c, panels[i], 0)
        chord(c, "Trigger")
        data = grid(start, i, 1)
        assert re.search(r"Hit .*index=0 path=.*/0\.png grip=true", data)
        start = mark()
        chord(c, "X", -1)
        smaller = states(start, "transform")
        assert smaller[i]["width"] < panels[i]["width"] - 0.02
        assert geometry(smaller[other]) == geometry(panels[other])
        point(c, smaller[i], 0)
        start = mark()
        button(c, "Grip", 1.0)
        button(c, CLICK, 1.0)
        point(c, smaller[i], 0, dy=0.09)
        button(c, CLICK, 0.0)
        button(c, "Grip", 0.0)
        moved = states(start, "transform")
        assert moved[i]["focus"] == i
        assert math.dist(moved[i]["center"], smaller[i]["center"]) > 0.05
        assert geometry(moved[other]) == geometry(smaller[other])
        panels = moved
    results["transformed"] = panels
    shot("selected")

    # Keep a local selection while the SMB window owns the only decoder.
    start = mark()
    point(c, panels[0], 0)
    grid(start, 0, 1)
    tap(c, "B")
    grid(start, 0, 0)
    point(c, panels[0], 1)
    start = mark()
    tap(c)
    wait(log, start, r"SMB media first_draw", timeout=12)
    tap(c)
    wait(log, start, r"paused=1 position_us=")
    shot("video-and-local")
    for immersive in (True, False):
        start = mark()
        tap(c, "A")
        state = states(start, "immersive")
        assert state[0]["immersive"] == immersive and not state[1]["immersive"]
        assert list(map(geometry, state)) == list(map(geometry, panels))
        wait(
            log,
            start,
            rf"CompositionLayerProjection=true .*panels={int(not immersive)} ",
        )
        wait(log, start, "eye_order=0,1" if immersive else "eye_order=-1,-1")
        shot("immersive" if immersive else "restored")
        results["enter" if immersive else "exit"] = state
    start = mark()
    point(c, panels[1], 1)
    grid(start, 1, 1)
    tap(c, "B")
    grid(start, 1, 0)
    tap(c)
    wait(log, start, "Video busy, keeping Grid")
    point(c, panels[0], 1)
    tap(c, "B")
    grid(start, 0, 0)
    wait(log, start, "SMB media close")
    point(c, panels[1], 1)
    start = mark()
    tap(c)
    wait(log, start, "AHB -> XR x2", timeout=10)
    pose(c, -3, 0)
    start = mark()
    chord(c, "B")
    for pattern in (
        "Grid release jobs=",
        "Panel released slot=1",
        "Window close slot=1",
        "close imported=",
        "CompositionLayerProjection=false .*panels=1 ",
    ):
        wait(log, start, pattern)
    shot("closed-local")
    data = log.read_text(encoding="utf8", errors="replace")
    results["resources"] = {
        "sessions": data.count("xr_runtime::runtime: Session created"),
        "adapters": data.count("xr_runtime::gpu: wgpu AdapterInfo"),
        "shared": data.count("shared_device=true shared_queue=true"),
        "player_opens": data.count("Video open "),
        "closed_slots": data.count("Window close slot="),
    }
    assert results["resources"] == {
        "sessions": 1,
        "adapters": 1,
        "shared": 2,
        "player_opens": 2,
        "closed_slots": 1,
    }
    assert "SMB signed dialect=" in data and "Panel allocated slot=1" in data
    assert "Panel 1 draw:" not in data


def main():
    result = {"status": "incomplete", "log": "m18.log"}
    try:
        with tempfile.TemporaryDirectory() as tmp:
            local = Path(tmp)
            shutil.copyfile("android/peaks.png", local / "0.png")
            shutil.copyfile(MEDIA / "vr-marker.mp4", local / "1.mp4")
            files = {"local": local, "moon.png": Path("android/moon.png")}
            with session("m18", files, extras=("--ez", "static", "true")) as (
                c,
                _,
                log,
            ):
                run(c, log, result)
        result["status"] = "pass"
    finally:
        save("m18", result)


if __name__ == "__quest__":
    main()
