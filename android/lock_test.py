"""One Operator input and one muted capture for cross-project lock acceptance."""

if __name__ == "__main__":
    from quest import launch

    launch()

from pathlib import Path

from media_test import session
from operator_test import OUT, adb, aim, shot, tap

if __name__ == "__quest__":
    audio = adb("shell", "cmd", "appops", "get", "com.oculus.metacam", "PLAY_AUDIO")
    if "PLAY_AUDIO: ignore" not in audio:
        raise RuntimeError("Muted MetaCam required")
    with session("lock", {"0.png": Path("android/sun.png")}) as (call, _, log):
        aim(call, 0.25, 0.25)
        tap(call)
        print("Operator trigger pressed and released", flush=True)
        shot("lock")
        if not (OUT / "lock.png").read_bytes().startswith(b"\x89PNG\r\n\x1a\n"):
            raise RuntimeError("Missing MetaCam PNG")
    if "Hit x=" not in log.read_text(encoding="utf8"):
        raise RuntimeError("Missing Operator hit in Look log")
