# /// script
# requires-python = ">=3.11"
# dependencies = ["cryptography>=44"]
# ///
"""Provision one read-only SMB source via an authorized USB connection."""

import os
import sys

if __name__ == "__main__" and "--mobile" not in sys.argv:
    from quest import launch

    launch()

import argparse
import base64
import getpass
import subprocess as sp
import time

from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import padding


def configure(server, share, path, domain, user, password, test=False, mobile=None):
    package = "com.dsoyet.look" + (".mobile" if mobile else ".test" if test else "")
    adb = ["adb", "-s", mobile or os.environ["ANDROID_SERIAL"]]
    base = f"/sdcard/Android/data/{package}/cache/look-smb"

    def launch(*args):
        sp.check_call([*adb, "shell", "am", "force-stop", package])
        sp.check_call(
            [
                *adb,
                "shell",
                "am",
                "start",
                "-W",
                "-n",
                package + "/android.app.NativeActivity",
                *args,
            ]
        )

    if server is None:
        launch("--ez", "smbForget", "true")
        return
    fields = [server, share, path, domain, user, password]
    data = b"\0".join(x.encode() for x in fields)
    names = [server]
    if share:
        names.append(share)
    if path:
        names.extend(path.split("/"))
    if (
        not all([server, user, password])
        or (path and not share)
        or any(
            part in ("", ".", "..") or ":" in part or "/" in part or "\\" in part
            for part in names
        )
        or any("\0" in x for x in fields)
        or len(data) > 318
    ):
        raise ValueError("Invalid SMB configuration or more than 318 UTF-8 bytes")
    sp.check_call([*adb, "shell", "rm", "-f", base + ".der"])
    launch("--ez", "smbKey", "true")
    for _ in range(60):
        key = sp.check_output([*adb, "exec-out", "cat", base + ".der"])
        if len(key) > 400:
            break
        time.sleep(0.25)
    public = serialization.load_der_public_key(key)
    sealed = public.encrypt(
        data,
        padding.OAEP(
            mgf=padding.MGF1(hashes.SHA1()), algorithm=hashes.SHA256(), label=None
        ),
    )
    sp.run(
        [*adb, "shell", "-T", f"base64 -d > {base}.bin"],
        input=base64.b64encode(sealed),
        check=True,
    )
    if int(sp.check_output([*adb, "shell", f"wc -c < {base}.bin"])) != len(sealed):
        raise OSError("Incomplete configuration transfer")
    launch()


if __name__ in ("__quest__", "__main__"):
    parser = argparse.ArgumentParser()
    target = parser.add_mutually_exclusive_group()
    target.add_argument("--test", action="store_true")
    target.add_argument("--mobile")
    parser.add_argument("--forget", action="store_true")
    args = parser.parse_args()
    if args.forget:
        configure(None, None, None, None, None, None, args.test, args.mobile)
    else:
        server = input("Server: ")
        share = input("Share (blank for all disk shares): ")
        configure(
            server,
            share,
            input("Start folder (optional): ") if share else "",
            input("Domain (optional): "),
            input("User: "),
            getpass.getpass("Password: "),
            args.test,
            args.mobile,
        )
