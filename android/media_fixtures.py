"""Create short Quest fixtures in dist/media. Reuse Gallery video streams where available."""

raise SystemExit("Quest fixtures retired. Use task fixtures:xr-media for a read-only inventory.")


import json
import os
import shutil
import subprocess
import sys
from pathlib import Path

BIN = Path(os.environ["FFMPEG_DIR"]) / "bin"
OUT = Path("dist/media")
OUT.mkdir(parents=True, exist_ok=True)
CACHE = Path(os.environ.get("GALLERY_TARGET", "../gallery/target"))
samples = {}


def sample(name, codec, width, height, hz, depth=8, source=None, seconds=7, audio=True):
    file = OUT / (name + ".mp4")
    reuse = source and (CACHE / source).exists()
    vr = "vr" in name
    if not file.exists():
        if reuse:
            video = ["-i", CACHE / source]
            encode = ["-c:v", "copy"]
        else:
            # A white stripe and a 1 kHz, 50 ms pulse start at every whole second.
            pattern = "testsrc2=size=640x360:rate=" + str(hz)
            if vr:
                pattern = (
                    f"movie=android/stereo.png,loop=-1:1,setpts=N/{hz}/TB,fps={hz}"
                )
            video = ["-f", "lavfi", "-i", pattern]
            pixel = "p010le" if depth == 10 else "yuv420p"
            effect = "eq=brightness='0.16*sin(2*t)':eval=frame" if vr else "hue=H=1.3*t"
            filters = (
                effect
                + ",drawbox=y=ih/3:w=iw:h=ih/5:c=white:t=fill:enable='lt(mod(t,1),0.05)',"
                f"scale={width}:{height}:out_color_matrix=bt709,format={pixel}"
            )
            encode = [
                "-vf",
                filters,
                "-color_primaries",
                "bt709",
                "-color_trc",
                "bt709",
                "-colorspace",
                "bt709",
                "-color_range",
                "tv",
                "-c:v",
                codec + "_nvenc",
                "-preset",
                "p2",
                "-b:v",
                f"{max(2, width // 180)}M",
                "-g",
                str(hz),
                "-bf",
                "0",
            ]
        sound = []
        if audio:
            sound = [
                "-f",
                "lavfi",
                "-i",
                r"aevalsrc=0.15*sin(2*PI*1000*t)*lt(mod(t\,1)\,0.05):s=48000",
                "-map",
                "0:v:0",
                "-map",
                "1:a:0",
                "-c:a",
                "aac",
                "-ac",
                "2",
            ]
        if codec == "hevc":
            encode += ["-tag:v", "hvc1"]
        subprocess.run(
            [
                BIN / "ffmpeg.exe",
                "-nostdin",
                "-y",
                "-loglevel",
                "error",
                *video,
                *sound,
                *encode,
                "-t",
                str(seconds),
                "-movflags",
                "+faststart",
                file,
            ],
            check=True,
        )
    streams = json.loads(
        subprocess.check_output(
            [
                BIN / "ffprobe.exe",
                "-v",
                "error",
                "-show_entries",
                "stream=codec_name,width,height,avg_frame_rate,pix_fmt,profile,level,duration,color_space,nb_frames",
                "-of",
                "json",
                file,
            ]
        )
    )["streams"]
    v = streams[0]
    print(file, v, flush=True)
    assert (v["codec_name"], v["width"], v["height"], v["pix_fmt"]) == (
        codec,
        width,
        height,
        "yuv420p10le" if depth == 10 else "yuv420p",
    )
    assert abs(int(v["nb_frames"]) / float(v["duration"]) - hz) < 0.1
    assert (len(streams) > 1) == audio
    samples[name] = {"streams": streams, "gallery_stream": source if reuse else None}


if sys.argv[1:] == ["--windows"]:
    sample("vr-marker", "h264", 1024, 512, 30, seconds=12)
    share = Path("dist/xr-windows")
    share.mkdir(exist_ok=True)
    shutil.copyfile("android/sun.png", share / "0.png")
    shutil.copyfile(OUT / "vr-marker.mp4", share / "1.mp4")
    sys.exit()

sample("marker", "h264", 960, 540, 30, seconds=72)
sample("vr-marker", "h264", 1024, 512, 30, seconds=12)
sample("silent", "h264", 640, 360, 30, seconds=5, audio=False)
sample("avc", "h264", 1920, 1080, 60, source="h264/test.mkv")
sample("main", "hevc", 3840, 2160, 60)
sample("main10", "hevc", 3840, 2160, 60, 10)
sample("eight30", "hevc", 7680, 4320, 30, 10, "android-fixtures/e.mp4", 6)
sample("eight60", "hevc", 7680, 4320, 60, 10, "eight/test.mkv")
sample("av1", "av1", 3840, 2160, 60, source="av1/test.mkv")
sample("av1-10", "av1", 3840, 2160, 60, 10)
for rate in (30, 60):
    sample(f"vr{rate}", "hevc", 7680, 3840, rate, 10)
(OUT / "samples.json").write_text(json.dumps(samples, indent=2) + "\n")
