"""One Redmi probe inside the caller's XR lock. Keep raw logcat in memory."""

import copy
import re
import time

import mobile


class PlaybackError(RuntimeError):
    """Only fixed diagnostic strings may leave this module."""


_CLICK = r"Thumbnail click index=(\d+) sample=(\d+) pts_us=(-?\d+)"
_SURFACE = r"wgpu Vulkan AHB -> Surface frame=(\d+) PTS=(-?\d+)"
_SIZE = r"Mobile size=\[(\d+), (\d+)\]"
_CLOSE = r"close imported=(\d+) rendered=(\d+) decoded=(\d+)"


def _session(log, video, occurrence):
    clicks = list(re.finditer(_CLICK, log))
    if len(clicks) < occurrence:
        return None
    click = clicks[occurrence - 1]
    if int(click[1]) != video["index"]:
        raise PlaybackError("Wrong tile selected")
    # A cancelled thumbnail may log its configuration result after the tap.
    # The player logs this marker only after claiming the shared decoder.
    _, opened, player = log[click.end() :].partition("open mono_ns=")
    if not opened:
        return None
    codec = re.search(
        r"(?m)^MediaCodec=([a-zA-Z0-9._-]+) hardware=(\d) (video/\w+) "
        r"(\d+)x(\d+) duration_us=-?\d+ profile=(-?\d+) level=(-?\d+) fps=([\d.]+)",
        player,
    )
    if not codec:
        return None
    if codec[2] != "1" or (codec[3], int(codec[4]), int(codec[5])) != (
        video["mime"],
        video["width"],
        video["height"],
    ):
        raise PlaybackError("Unexpected decoder or video track")
    result = {
        "decoder": codec[1],
        "hardware": True,
        "width": int(codec[4]),
        "height": int(codec[5]),
        "profile": int(codec[6]),
        "level": int(codec[7]),
        "fps": float(codec[8]),
        "clicked_sample": int(click[2]),
        "codec2_config_failed": "failed to configure c2 params" in player.lower(),
        "codec_errors": re.findall(
            r"Codec reported (?:trivial )?err (0x[\da-fA-F]+(?:/[A-Z_]+)?)", player
        ),
        "configuring_error": "while in state 3/CONFIGURING" in player,
    }
    rejection = re.search(r"AMediaCodec_configure failed: (-?\d+)", player)
    if rejection:
        closed = re.search(_CLOSE, player)
        if not closed or "Video open failed" not in player:
            return None
        if any(map(int, closed.groups())) or re.search(_SURFACE, player):
            raise PlaybackError("Ambiguous decoder rejection")
        return dict(
            result,
            stage="configure_rejected",
            status=int(rejection[1]),
            closed=True,
            imported=0,
            rendered=0,
            decoded=0,
        )
    if "Video open failed" in player or "AMediaCodec_start failed" in player:
        raise PlaybackError("Hardware playback initialization failed")
    frames = re.findall(_SURFACE, player)
    if not frames or int(frames[-1][0]) < 60:
        return None
    ahb = re.search(
        r"(?m)^buffer format=(0x[\da-fA-F]+) bits=(\d+) width=(\d+) height=(\d+)",
        player,
    )
    if not ahb or frames[0][0] != "1" or "AImage=1 " not in player:
        raise PlaybackError("Missing hardware buffer or first Surface submission")
    delta = int(frames[0][1]) - int(click[3])
    if delta != 0 or int(frames[-1][1]) <= int(frames[0][1]):
        raise PlaybackError("Unexpected start PTS or stalled video")
    return dict(
        result,
        stage="presented",
        ahb={
            "format": ahb[1],
            "bits": int(ahb[2]),
            "width": int(ahb[3]),
            "height": int(ahb[4]),
        },
        surface_frames_at_least=int(frames[-1][0]),
        click_delta_us=delta,
        vr180="eye_order=0,-1" in player,
    )


def run(device, video, *, controls=True):
    if device.serial != "47301e5" or device.physical != "47301e5":
        raise PlaybackError("Unexpected device")
    pkg = mobile.TEST
    deadline = time.monotonic() + 25

    def bounded(*args, timeout=15):
        budget = deadline - time.monotonic() - 2
        if budget <= 0:
            raise PlaybackError("Playback deadline exceeded")
        return device.adb(*args, timeout=min(timeout, budget))

    # Device.start has its own longer launch timeout. Limit its ADB calls
    # locally without changing the caller's installation or recovery methods.
    worker = copy.copy(device)
    worker.adb = bounded

    def wait(check):
        while True:
            log = bounded(
                "logcat",
                "-d",
                "-v",
                "raw",
                "--pid=" + pid,
                "LookMobile:I",
                "GalleryXR:I",
                "CCodec:I",
                "CCodecConfig:I",
                "MediaCodec:I",
                "AndroidRuntime:E",
                "libc:F",
                "*:S",
            )
            if re.search(
                r"panicked at|Fatal signal|FATAL EXCEPTION|Video terminal Failed|Video draw:|"
                r"No video at requested index|DEAD_OBJECT|service died",
                log,
                re.IGNORECASE,
            ):
                raise PlaybackError("Application, codec or renderer failed")
            if bounded("shell", "pidof", pkg) != pid:
                raise PlaybackError("Test process changed")
            value = check(log)
            if value:
                return log, value
            time.sleep(0.12)

    def send(log, x=None, y=0.5):
        if pkg + "/" not in bounded("shell", "dumpsys window | grep mCurrentFocus"):
            raise PlaybackError("Lost test foreground")
        if x is None:
            bounded("shell", "input", "keyevent", "BACK")
            return
        if not 0 < x < 1 or not 0 < y < 1:
            raise PlaybackError("Target outside viewport")
        width, height = map(int, re.findall(_SIZE, log)[-1])
        bounded("shell", "input", "tap", str(int(width * x)), str(int(height * y)))

    try:
        if video["folder"] not in ("Copy", "Favorites") or video["index"] < 0:
            raise PlaybackError("Invalid test selection")
        import grid_order

        names = grid_order.entries(worker, "/sdcard/Download/" + video["folder"])
        video = dict(video, index=names.index(sorted(names)[video["index"]]))
        bounded("shell", "am", "force-stop", pkg)
        pid = worker.start(
            pkg, "--es", "folder", video["folder"], "--ei", "index", str(video["index"])
        )
        log, result = wait(lambda text: _session(text, video, 1))
        if result["stage"] != "presented" or not controls:
            return result
        send(log, 0.5)
        log, paused = wait(
            lambda text: re.search(r"paused=1 position_us=(\d+)", text[len(log) :])
        )
        send(log, 0.5)
        log, resumed = wait(
            lambda text: re.search(r"paused=0 position_us=(\d+)", text[len(log) :])
        )
        if paused[1] != resumed[1]:
            raise PlaybackError("Position changed while paused")
        send(log, 0.86)
        log, _ = wait(
            lambda text: (
                "M21 draw gen=" in text[len(log) :]
                and "M21 settle gen=" in text[len(log) :]
            )
        )
        send(log)
        index = video["index"]
        show = rf"Thumbnail show index={index} sample=([1-9]\d*) pts_us=(\d+)"
        grid = rf"Grid path=/sdcard/Download/{video['folder']} n=(\d+) page=([\d.]+)"
        start = len(log)
        log, _ = wait(
            lambda text: re.search(show, text[start:]) and re.search(grid, text[start:])
        )
        n, page = re.findall(grid, log[start:])[-1]
        n = int(n)
        send(log, (index % n + 0.5) / n, (index // n + 0.5) / n - float(page))
        log, dynamic = wait(lambda text: _session(text, video, 2))
        clicked = re.findall(_CLICK, log)[1]
        if (
            dynamic["stage"] != "presented"
            or clicked[1:] != re.findall(show, log[start:])[-1]
        ):
            raise PlaybackError("Dynamic thumbnail playback mismatch")
        return dict(
            result,
            paused=True,
            resumed=True,
            seek=True,
            dynamic_sample=dynamic["clicked_sample"],
            dynamic_click_delta_us=dynamic["click_delta_us"],
        )
    except PlaybackError:
        raise
    except (RuntimeError, OSError, ValueError, LookupError, TypeError):
        raise PlaybackError("Playback check interrupted") from None
    finally:
        try:
            device.adb("shell", "am", "force-stop", pkg, timeout=2)
        except (RuntimeError, OSError):
            raise PlaybackError("Test process cleanup failed") from None
