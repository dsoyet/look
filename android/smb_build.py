# /// script
# requires-python = ">=3.11"
# dependencies = ["cmake==3.31.6", "ninja==1.11.1.4"]
# ///
"""Build the separate LGPL SMB2/3 shared library with the configured NDK."""

import os
import subprocess as sp
from pathlib import Path

revision = "0c773fceb7371c59c3cbbf84183ce0aa15f02e37"
source = Path("target/libsmb2")
build = Path("target/smb-android")
if not source.exists():
    sp.check_call(["git", "init", "-q", source])
git = ["git", "-C", source]
if (
    sp.run(git + ["rev-parse", "--verify", "HEAD"], check=False, capture_output=True)
    .stdout.strip()
    .decode()
    != revision
):
    sp.check_call(
        git + ["fetch", "--depth=1", "https://github.com/sahlberg/libsmb2", revision]
    )
    sp.check_call(git + ["checkout", "--detach", revision])
sp.check_call(git + ["diff", "--exit-code", "HEAD", "--quiet"])
ndk = Path(os.environ["ANDROID_NDK_HOME"])
sp.check_call(
    [
        "cmake",
        "-S",
        source,
        "-B",
        build,
        "-G",
        "Ninja",
        "-DCMAKE_BUILD_TYPE=Release",
        "-DANDROID_ABI=arm64-v8a",
        "-DANDROID_PLATFORM=android-30",
        "-DBUILD_SHARED_LIBS=ON",
        "-DENABLE_LIBKRB5=OFF",
        "-DENABLE_GSSAPI=OFF",
        "-DENABLE_UTILS=OFF",
        f"-DCMAKE_TOOLCHAIN_FILE={ndk.as_posix()}/build/cmake/android.toolchain.cmake",
    ]
)
sp.check_call(["cmake", "--build", build, "--target", "smb2"])
