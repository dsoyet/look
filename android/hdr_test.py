# /// script
# dependencies = ["pillow"]
# ///
"""Check colour charts in Look Test via XR Operator and MetaCam."""

if __name__ == "__main__":
    from quest import launch

    launch()

import itertools
import json
import math
import re

from hdr_fixtures import BARS, CASES, NITS
from hdr_fixtures import OUT as CHARTS
from media_test import session
from operator_test import OUT, aim, shot, tap
from PIL import Image, ImageStat
from spatial_test import wait


def check(name, hdr):
    window = Image.open(OUT / f"{name}.png").convert("RGB")
    stereo = Image.open(OUT / f"{name}-vr.png").convert("RGB")
    bounds = window.convert("L").point(lambda p: 255 if p > 32 else 0).getbbox()
    assert bounds, f"{name}: no window"
    x0, y0, x1, y1 = bounds
    w, h = x1 - x0, y1 - y0
    assert w > window.width / 2 and abs(w / h - 2) < 0.06, (name, bounds)

    def sample(image, x, y):
        r = round(w / 200)
        x, y = round(x), round(y)
        return ImageStat.Stat(image.crop((x - r, y - r, x + r, y + r))).median

    def verify(image, columns):
        grey = []
        bars = []
        for i, x in columns:
            rgb = sample(image, x, y0 + 0.25 * h)
            assert max(rgb) - min(rgb) < 16, (name, i, rgb)
            grey.append(round(sum(rgb) / 3))
            # Allow camera compression, runtime colour management and projection.
            if hdr:
                y = NITS[i] * 1.1 / (100 + NITS[i])
                expected = (1.055 * y ** (1 / 2.4) - 0.055) * 255 if y else 0.0
            else:
                expected = i / 7 * 255
            assert abs(grey[-1] - expected) < 24, (name, i, grey[-1], expected)
            rgb = sample(image, x, y0 + 0.75 * h)
            bars.append(rgb)
            if 0 < i < 7:
                high = min(v for v, on in zip(rgb, BARS[i]) if on)
                low = max(v for v, on in zip(rgb, BARS[i]) if not on)
                assert high > low + 30, (name, i, rgb)
        assert all(a < b for a, b in itertools.pairwise(grey)), (name, grey)
        return {"grey": grey, "bars": bars}

    flat = verify(window, [(i, x0 + (4.5 + i) / 32 * w) for i in range(8)])
    # Use the flat window to estimate the projection centre and focal length.
    # The middle six bars fit within MetaCam's horizontal field of view.
    vr = verify(
        stereo,
        [
            (i, x0 + w / 2 + w / 1.2 * math.tan((i - 3.5) * math.pi / 16))
            for i in range(1, 7)
        ],
    )
    return {"window": flat, "vr180": vr}


def main():
    files = {f"{i}.mp4": CHARTS / f"{case[0]}.mp4" for i, case in enumerate(CASES)}
    with session("hdr", files, extras=("--ez", "static", "true")) as (c, _, log):
        wait(log, 0, r"Grid .*visible=4 ")
        for i, (name, *_) in enumerate(CASES):
            mark = log.stat().st_size
            aim(c, (i % 2 + 0.5) / 2, (i // 2 + 0.5) / 2)
            tap(c)
            wait(log, mark, rf"Video open .*/{i}\.mp4")
            wait(log, mark, "eye_order=-1,-1")
            # Hold the same decoded buffer through both MetaCam captures,
            # including when a wireless capture takes longer than the clip.
            tap(c)
            wait(log, mark, "paused=1 position_us=")
            shot(name)
            tap(c, "A")
            wait(log, mark, "eye_order=0,1")
            shot(name + "-vr")
            tap(c, "B")
            wait(log, mark, "Video terminal Stopped")
    data = log.read_text(encoding="utf8")
    caps = re.findall(r"XR (?:color |output=).*", data)
    assert len(caps) >= 3 and "native_hdr=false" in data, caps
    results = {"capabilities": caps}
    for (name, bits, span, *_), play in zip(
        CASES, data.split("Video open ")[1:], strict=True
    ):
        model, transfer = {
            "sdr709": (2, 3),
            "sdr601": (3, 3),
            "hdr10": (4, 6),
            "hlg": (4, 7),
        }[name]
        evidence = [
            "hardware=1 video/hevc",
            f"bits={bits}",
            f"model={model} range={int(span == 'tv')}",
            f"transfer={transfer} peak=1000",
            "AHB -> XR x2",
            "eye_order=-1,-1",
            "eye_order=0,1",
            "close imported=",
        ]
        if name == "hdr10":
            evidence.append("MaxCLL=1000 MaxFALL=400")
        for item in evidence:
            assert item in play, (name, item)
        results[name] = {"log_checks": evidence, "metacam": check(name, bits == 10)}
    (OUT / "hdr.json").write_text(json.dumps(results, indent=2) + "\n")
    print("SDR and GPU HDR-to-SDR checks passed", flush=True)


if __name__ == "__quest__":
    main()
