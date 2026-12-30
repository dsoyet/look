"""Generate deterministic HEVC SBS charts with explicit YCbCr codes and tags."""

raise SystemExit("Quest fixtures retired. Use task fixtures:xr-media for a read-only inventory.")


import json
import math
import os
import re
import subprocess as sp
from array import array
from pathlib import Path

OUT = Path("dist/hdr")
NITS = [0, 1, 10, 50, 100, 203, 400, 1000]
BARS = [
    (0, 0, 0),
    (1, 0, 0),
    (0, 1, 0),
    (0, 0, 1),
    (0, 1, 1),
    (1, 0, 1),
    (1, 1, 0),
    (1, 1, 1),
]
# Name, bit depth, range, primaries, matrix, transfer, Kr, Kb.
CASES = [
    ("sdr709", 8, "tv", "bt709", "bt709", "bt709", 0.2126, 0.0722),
    ("sdr601", 8, "pc", "smpte170m", "smpte170m", "smpte170m", 0.299, 0.114),
    ("hdr10", 10, "tv", "bt2020", "bt2020nc", "smpte2084", 0.2627, 0.0593),
    ("hlg", 10, "pc", "bt2020", "bt2020nc", "arib-std-b67", 0.2627, 0.0593),
]


def encode(nits, pq):
    if pq:
        p = (nits / 10000) ** (2610 / 16384)
        return ((3424 / 4096 + 2413 / 128 * p) / (1 + 2392 / 128 * p)) ** (2523 / 32)
    s = (nits / 1000) ** (1 / 1.2)
    if s <= 1 / 12:
        return math.sqrt(3 * s)
    return 0.17883277 * math.log(12 * s - 0.28466892) + 0.55991073


def chart(bits, full, kr, kb, pq):
    maximum = (1 << bits) - 1
    scale = 1 << (bits - 8)

    def yuv(rgb):
        r, g, b = rgb
        y = r * kr + g * (1 - kr - kb) + b * kb
        c = maximum if full else 224 * scale
        return (
            round(maximum * y if full else (16 + 219 * y) * scale),
            round(128 * scale + c * (b - y) / (2 - 2 * kb)),
            round(128 * scale + c * (r - y) / (2 - 2 * kr)),
        )

    greys = [encode(n, pq) if bits == 10 else i / 7 for i, n in enumerate(NITS)]
    white = greys[5]
    rows = [
        [yuv([v] * 3) for v in greys],
        [yuv([v * white for v in rgb]) for rgb in BARS],
    ]
    # Each 512x512 eye has a white surround and a central 90° chart.
    data = bytearray()
    for plane, width in enumerate((32, 16, 16)):
        for row in rows:
            surround = [rows[0][-1]] * 4
            line = array("H" if bits == 10 else "B")
            for pixel in surround + row + surround:
                line.extend([pixel[plane]] * width)
            data.extend(line.tobytes() * 2 * 8 * width)
    return data, rows


def fixture(name, bits, span, primaries, matrix, transfer, kr, kb):
    ff = Path(os.environ["FFMPEG_DIR"]) / "bin"
    path = OUT / (name + ".mp4")
    data, codes = chart(bits, span == "pc", kr, kb, name == "hdr10")
    params = "pools=2:log-level=error:keyint=24:bframes=0"
    params += f":colorprim={primaries}:transfer={transfer}:colormatrix={matrix}"
    params += ":range=full" if span == "pc" else ":range=limited"
    if name == "hdr10":
        params += (
            ":hdr10=1:max-cll=1000,400:master-display=G(8500,39850)"
            "B(6550,2300)R(35400,14600)WP(15635,16450)L(10000000,50)"
        )
    sp.run(
        [
            ff / "ffmpeg.exe",
            "-y",
            "-v",
            "error",
            "-f",
            "rawvideo",
            "-pixel_format",
            "yuv420p10le" if bits == 10 else "yuv420p",
            "-video_size",
            "1024x512",
            "-framerate",
            "12",
            "-color_range",
            span,
            "-color_primaries",
            primaries,
            "-colorspace",
            matrix,
            "-color_trc",
            transfer,
            "-i",
            "-",
            "-vf",
            "loop=loop=239:size=1:start=0",
            "-color_primaries",
            primaries,
            "-colorspace",
            matrix,
            "-color_trc",
            transfer,
            "-color_range",
            span,
            "-c:v",
            "libx265",
            "-preset",
            "ultrafast",
            "-crf",
            "8",
            "-x265-params",
            params,
            "-tag:v",
            "hvc1",
            path,
        ],
        input=data,
        check=True,
    )
    probe = json.loads(
        sp.check_output(
            [
                ff / "ffprobe.exe",
                "-v",
                "error",
                "-read_intervals",
                "%+#1",
                "-show_frames",
                "-show_entries",
                (
                    "stream=codec_name,profile,pix_fmt,color_space,color_transfer,"
                    "color_primaries,color_range,nb_frames:frame=side_data_list"
                ),
                "-of",
                "json",
                path,
            ]
        )
    )
    stream = probe["streams"][0]
    assert stream["codec_name"] == "hevc" and int(stream["nb_frames"]) == 240
    assert stream["profile"] == ("Main 10" if bits == 10 else "Main")
    assert stream["color_space"] == matrix and stream["color_range"] == span
    assert (
        stream["color_primaries"] == primaries and stream["color_transfer"] == transfer
    )
    result = {"stream": stream, "grey_yuv": codes[0], "bar_yuv": codes[1]}
    # Check the encoded chart's black and highlight percentiles. Container
    # tags alone cannot detect an unintended range conversion during encoding.
    stats = sp.check_output(
        [
            ff / "ffmpeg.exe",
            "-v",
            "error",
            "-i",
            path,
            "-vf",
            "crop=256:120:128:0,signalstats,metadata=print:file=-",
            "-frames:v",
            "1",
            "-f",
            "null",
            "-",
        ],
        text=True,
    )
    measures = [
        int(re.search(rf"signalstats.Y{key}=(\d+)", stats)[1])
        for key in ("LOW", "HIGH")
    ]
    assert measures == [codes[0][0][0], codes[0][-1][0]], measures
    result["encoded_y_low_high"] = measures
    if name == "hdr10":
        metadata = probe["frames"][0]["side_data_list"]
        assert any(
            m.get("max_content") == 1000 and m["max_average"] == 400 for m in metadata
        )
        assert any(m.get("max_luminance") == "10000000/10000" for m in metadata)
        result["hdr10"] = metadata
    print(name, stream, flush=True)
    return result


if __name__ == "__main__":
    OUT.mkdir(exist_ok=True, parents=True)
    samples = {args[0]: fixture(*args) for args in CASES}
    (OUT / "charts.json").write_text(json.dumps(samples, indent=2) + "\n")
