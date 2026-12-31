"""Run the shared Rust comparator locally without logging directory names."""

import os
import shlex
import subprocess
from pathlib import Path


def ordered(device, path, *, legacy=False):
    if not path.startswith("/sdcard") or ".." in path.split("/"):
        raise ValueError("Invalid media directory")
    base = shlex.quote(path.rstrip("/") + "/")
    scan = f"find {base} -mindepth 1 -maxdepth 1"
    raw = device.adb(
        "shell",
        scan + r" -type f -print0 && printf '!\0' && " + scan + " -type d -print0",
    )
    rows = []
    tag = "f"
    for row in raw.split("\0"):
        if row == "!":
            tag = "d"
        elif row:
            rows.append(tag + row.rsplit("/", 1)[-1])
    raw = "".join(row + "\0" for row in rows)
    if legacy:
        return sorted((row[1:], None) for row in rows)
    tool = Path(os.environ.get("LOOK_ORDER_EXE", "target/bench/look.exe"))
    if not tool.exists():
        raise RuntimeError(
            "Run task bench-build to obtain the Look directory comparator"
        )
    result = subprocess.run(
        [str(tool), "--grid-order"],
        input=raw.encode(),
        capture_output=True,
        timeout=20,
        check=True,
    )
    pairs = [tuple(map(int, row.split())) for row in result.stdout.splitlines()]
    if sorted(i for i, _ in pairs) != list(range(len(rows))):
        raise RuntimeError("Invalid directory metadata")
    return [(rows[i][1:], g) for i, g in pairs]


def entries(device, path, *, legacy=False):
    return [name for name, _ in ordered(device, path, legacy=legacy)]
