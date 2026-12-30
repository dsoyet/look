"""M26.2. Run via task research:hevc on the authorized USB phone only."""

import argparse
import hashlib
import json
import os
import re
import runpy
import shlex
import subprocess
import time
import uuid
import xml.etree.ElementTree as ET
from contextlib import contextmanager
from pathlib import Path

import hevc_play
from quest import xr_tool

import mobile

PHONE = "47301e5"
XML = "/vendor/etc/media_codecs_tuna_v0_without_dvenc.xml"
BASE_SHA = "2192253e796a06fb79fb85ff3e028a2474fcc941c9afd932bf8d0976c2fdf891"
REFERENCE = "/vendor/etc/media_codecs_sun_vendor.xml"
CODEC = "c2.qti.hevc.decoder"
REPORT = Path("dist/m26-2-hevc.json")


def check(test, message):
    if not test:
        raise RuntimeError(message)


def shell(command, timeout=12):
    return device.adb("shell", command, timeout=timeout)


def root(command, timeout=12):
    return shell("su -c " + shlex.quote(command), timeout)


def device_check():
    global device
    owner = os.environ.get("LOOK_HEVC_OWNER", "")
    witness = Path(os.environ["TEMP"]) / f"Android-{PHONE}-Test.owner"
    check(
        owner.isdecimal() and witness.read_text().strip() == f"{owner} Look",
        "Use task research:hevc under the phone's XR lock",
    )
    device = runpy.run_path(str(xr_tool("android_install.py")))["Device"](PHONE)
    check(device.physical == PHONE and device.model == "25053RT47C", "Wrong phone")
    for key, value in {
        "ro.soc.model": "SM8735",
        "ro.board.platform": "sun",
        "ro.media.xml_variant.codecs": "_tuna_v0",
        "vendor.media.target_variant": "_tuna_v0",
    }.items():
        check(root("getprop " + key) == value, "Unexpected " + key)
    check(
        root("id -u") == "0" and shell("getenforce") == "Enforcing",
        "Unexpected root environment",
    )


def metadata():
    return root(f"sha256sum {XML}; stat -c '%a:%u:%g %C' {XML}").splitlines()


def unmounted():
    return (
        root(
            "for p in 1 $$ $(pidof mediaserver64 media.hwcodec); do "
            f'grep -F " {XML} " /proc/$p/mountinfo || test $? = 1 || exit 1; done'
        )
        == ""
    )


def limits(path):
    # Keep the proprietary file on the phone. Only read the HEVC limit records.
    rows = root(
        f"""sed -n '/<MediaCodec name="{CODEC.replace(".", "[.]")}"/,/<\\/MediaCodec>/p' {path}"""
    )
    node = ET.fromstring(rows)
    check(node.get("name") == CODEC, "Ambiguous codec entry")
    return {
        x.get("name"): x.get("max", x.get("range", x.get("value")))
        for x in node.findall("Limit")
        if x.get("name") in ("size", "block-size", "block-count", "blocks-per-second")
        or x.get("name").startswith("performance-point-")
    }


def details():
    text = shell("dumpsys media.player")
    result = {}
    for name in (CODEC, CODEC + ".low_latency"):
        section = text.split('Decoder "' + name + '" supports', 1)[1].split("}", 1)[0]
        check(
            'owner: "codec2::default"' in section and "hw-accelerated: 1" in section,
            "Unexpected codec",
        )
        result[name] = dict(
            re.findall(
                r'string (size-range|block-size|block-count-range|blocks-per-second-range|performance-point-[\dx]+-range) = "([\dx-]+)"',
                section,
            )
        )
        check("block-count-range" in result[name], "No media service limits")
    return result


def idle():
    check(
        "state:started"
        not in shell("dumpsys audio | grep -i state:started || true").lower(),
        "Audio active",
    )
    check(
        "Actual mode = MODE_NORMAL" in shell("dumpsys audio | grep 'Actual mode'"),
        "Audio mode busy",
    )
    check(
        "[]" in shell("dumpsys media.camera | grep -A1 'Active Camera Clients:'"),
        "Camera busy",
    )
    clients = shell("dumpsys media.resource_manager | sed '/Events logs/q'")
    check(
        "ResourceManagerService" in clients and "video-codec" not in clients,
        "Video service unavailable or busy",
    )
    check(
        root("pidof mediaserver64; pidof media.hwcodec").count("\n") == 1,
        "Missing media service",
    )
    check(
        root("readlink /proc/self/ns/mnt") == root("readlink /proc/1/ns/mnt"),
        "Mount namespace mismatch",
    )


def upload_private(folder, name, data):
    subprocess.run(
        [
            "adb",
            "-s",
            PHONE,
            "shell",
            "-T",
            "su -c " + shlex.quote(f"umask 077; cat > {folder}/{name}"),
        ],
        input=data,
        timeout=10,
        check=True,
    )
    check(
        root(f"sha256sum {folder}/{name}").split()[0]
        == hashlib.sha256(data).hexdigest(),
        "Transfer mismatch",
    )


@contextmanager
def staging():
    check(unmounted() and metadata()[0].split()[0] == BASE_SHA, "Unexpected original")
    folder = "/data/local/look-m262-" + uuid.uuid4().hex
    root(f"umask 077; mkdir {folder}")

    def cmd(script, timeout=12):
        return root(f"cd {folder} || exit 1; " + script, timeout)

    try:
        upload_private(
            folder, "guard.sh", Path("mobile/hevc_guard.sh").read_text().encode()
        )
        # The firmware hash is pinned. Change four numeric limits and insert the
        # reference 8192 performance point in the regular HEVC decoder alone.
        cmd(f"""set -e
cp -p {XML} backup
test "$(sha256sum backup | cut -d' ' -f1)" = {BASE_SHA}
stat -c '%a:%u:%g %C' {XML} > metadata
sed '/<MediaCodec name="c2[.]qti[.]hevc[.]decoder"/,/<\\/MediaCodec>/ {{
s/max="7680x7680"/max="8192x8192"/
s/range="36-129600"/range="36-138240"/
s/max="3888000"/max="7776000"/
s/name="performance-point-7680x4320" value="30"/name="performance-point-7680x4320" value="60"/
/name="performance-point-7680x4320"/a\\            <Limit name="performance-point-8192x4320" value="48" />
}}' backup > candidate
chmod 644 candidate
chcon u:object_r:vendor_configs_file:s0 candidate
test "$(stat -c '%a:%u:%g %C' candidate)" = "$(cat metadata)"
""")
        ref = limits(REFERENCE)
        expected = limits(XML)
        for k in (
            "size",
            "block-count",
            "blocks-per-second",
            "performance-point-7680x4320",
            "performance-point-8192x4320",
        ):
            expected[k] = ref[k]
        check(limits(folder + "/candidate") == expected, "Unexpected overlay limits")
        yield cmd
    finally:
        # Don't discard recovery material if the device did not acknowledge rollback.
        if (
            unmounted()
            and cmd("if [ -f armed ] && [ ! -s done ]; then echo pending; fi") == ""
        ):
            cmd(
                "rm -f guard.sh backup candidate metadata dummy go armed ready visible pulse next stop done failed guard.log rehearsal.ok baseline.failed baseline.events overlay.events restored.events"
            )
            root(f"rmdir {folder}")


def wait_for(cmd, name, seconds):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        s = cmd(
            f"if [ -s failed ]; then cat failed; elif [ -f {name} ]; then echo ok; elif [ -s done ]; then cat done; fi"
        )
        if s == "ok":
            return
        if s:
            raise RuntimeError("Guard stopped: " + s)
        time.sleep(0.18)
    raise RuntimeError("Guard timeout: " + name)


PULSE = "cut -d. -f1 /proc/uptime > next && mv next pulse"


def launch(cmd, mode):
    idle()
    check(unmounted(), "Existing mount")
    cmd(f"""rm -f armed ready visible pulse stop done failed go
nohup setsid /system/bin/sh guard.sh {mode} </dev/null >guard.log 2>&1 &
""")
    wait_for(cmd, "armed", 5)
    check(
        cmd("kill -0 $(cat armed) && echo alive") == "alive",
        "Detached guard unavailable",
    )
    cmd(PULSE + " && touch go")


def rehearse(cmd):
    launch(cmd, "rehearsal")
    try:
        wait_for(cmd, "ready", 4)
        check(
            cmd("stat -c %d:%i candidate") == cmd("stat -c %d:%i dummy"),
            "Rehearsal mount invisible",
        )
        # No ADB session remains open. The phone must detect the lost heartbeat,
        # unmount the dummy, then demonstrate reload of the ORIGINAL config.
        time.sleep(6)
        wait_for(cmd, "done", 15)
        check(
            cmd(
                "cat done; test -f rehearsal.ok && test -s baseline.events && echo reloaded"
            )
            == "heartbeat\nreloaded",
            "Unproven recovery",
        )
    except BaseException:
        print("Guard diagnostics", cmd("tail -c 360 guard.log; ls -1"))
        raise


@contextmanager
def test_package():
    package = mobile.TEST

    def installed():
        return "package:" + package in shell("pm list packages " + package).splitlines()

    check(not installed(), "Existing test package preserved")
    apk = mobile.TEST_APK
    sha = hashlib.sha256(apk.read_bytes()).hexdigest()
    device.wake()
    try:
        device.install(apk, package, test=True)
        check(device.granted(package), "No storage access")
        yield sha
    finally:
        if installed():
            path = shell("pm path " + package).removeprefix("package:")
            check(
                shell("sha256sum " + shlex.quote(path)).split()[0] == sha,
                "Unknown test build",
            )
            device.adb("uninstall", package, timeout=60)
            check(not installed(), "Package cleanup failed")


@contextmanager
def probe_jar():
    remote = "/data/local/tmp/look-hevc-" + uuid.uuid4().hex + ".jar"

    def probe(args=""):
        return json.loads(
            shell(
                f"CLASSPATH={remote} app_process /system/bin HevcProbe " + args,
                timeout=60 if args else 5,
            )
        )

    try:
        device.adb("push", "target/hevc/probe.jar", remote)
        yield probe
    finally:
        shell(f"rm -f {remote} && test ! -e {remote}")


def select(inventory):
    samples = {}
    for v in inventory["videos"]:
        if v["mime"] != "video/hevc" or v["width"] not in (3840, 4096, 7680, 8192):
            continue
        key = (v["width"], v["height"], v["fps"], v["profile"], v["bit_depth"])
        if key not in samples or v["vr180"] and not samples[key]["vr180"]:
            samples[key] = v
    return list(samples.values())


def summarize(video, result):
    check(
        (result["width"], result["height"], result["profile"])
        == (video["width"], video["height"], video["profile"]),
        "Stale source selection",
    )
    return dict(
        result,
        input_bits=video["bit_depth"],
        depth_source=video["depth_source"],
        source_vr180=video["vr180"],
    )


def capabilities(probe):
    return {"media_service": details(), "query": probe()["decoders"]}


def health():
    # Ignore routine buffers, firmware build banners and codec capability errors.
    return root(
        r"""dmesg | grep -iE 'msm_vidc.*(fatal|watchdog|subsystem restart|hardware fault|system error|firmware crash|session timeout|smmu fault)' | tail -3"""
    )


def measure(player, video, controls=True):
    stamp = shell("date +%s.%3N")
    result = hevc_play.run(player, video, controls=controls)
    # Vendor HAL messages may include concurrent Grid cover attempts.
    logs = root(
        "logcat -d -T "
        + shlex.quote(stamp)
        + " --pid=$(pidof media.hwcodec) -v raw -s StandardCaps:E QC2Interface:W"
    )
    result["vendor_width_rejections_in_window"] = logs.count(
        "requested width is not supported"
    )
    return summarize(video, result)


def write(result):
    REPORT.write_text(json.dumps(result, indent=2) + "\n", encoding="utf8")


def experiment(cmd, probe, samples, base, report):
    import copy

    trace = report["experiment"] = {}
    rehearse(cmd)
    check(
        unmounted()
        and metadata() == report["original_metadata"]
        and capabilities(probe) == base,
        "Rehearsal failed to restore baseline",
    )
    trace["heartbeat_rehearsal"] = True
    trace["baseline_parser_confirmed"] = True
    cmd("touch baseline.failed")
    faults = health()
    last = 0

    def pulse():
        nonlocal last
        if time.monotonic() - last < 1:
            return
        check(health() == faults, "Driver fault")
        check(
            cmd("test ! -e done && test ! -e failed && " + PULSE + " && echo live", 3)
            == "live",
            "Guard lost",
        )
        last = time.monotonic()

    # Renew only from the foreground control flow. A hung worker loses its lease.
    player = copy.copy(device)

    def bounded(*args, timeout=15):
        pulse()
        return device.adb(*args, timeout=min(3, timeout))

    player.adb = bounded
    try:
        launch(cmd, "experiment")
        deadline = time.monotonic() + 14
        while cmd("test ! -e ready || echo ready") != "ready":
            check(time.monotonic() < deadline, "Media reload timed out")
            pulse()
            time.sleep(0.2)
        pulse()
        check(
            cmd("test -s overlay.events && echo parsed") == "parsed",
            "Missing parser event",
        )
        trace["overlay_parser_confirmed"] = True
        trace["xml"] = limits(XML)
        pulse()
        changed = trace["observed"] = capabilities(probe)
        pulse()
        values = changed["media_service"][CODEC]
        check(
            values["size-range"] == "96x96-8192x8192"
            and values["block-count-range"] == "36-138240"
            and values["blocks-per-second-range"] == "36-7776000"
            and values["performance-point-8192x4320-range"] == "48-48"
            and values["performance-point-7680x4320-range"] == "60-60",
            "Service did not load overlay",
        )
        low = CODEC + ".low_latency"
        check(
            changed["media_service"][low] == base["media_service"][low],
            "Unexpected low-latency change",
        )
        check(
            any(c["name"] == CODEC and c["width"][1] == 8192 for c in changed["query"]),
            "API width unchanged",
        )
        write(report)
        trace["samples"] = []
        for v in sorted(samples, key=lambda x: -x["width"]):
            pulse()
            check(health() == faults, "Driver fault")
            result = measure(player, v)
            pulse()
            check(health() == faults and not unmounted(), "Driver or guard changed")
            trace["samples"].append(result)
            write(report)
            print("Overlay", result, flush=True)
    finally:
        if cmd("test -f armed && echo armed || true") == "armed":
            cmd("touch stop")
            wait_for(cmd, "done", 22)
            trace["stop"] = cmd("cat done")
            trace["original_reloaded"] = (
                cmd("test -s restored.events && echo yes || true") == "yes"
            )
            write(report)
            check(
                trace["stop"] == "stop" and trace["original_reloaded"],
                "Inspect guard recovery",
            )


def run(probe, inventory, overlay):
    samples = select(inventory)
    meta = metadata()
    check(
        unmounted()
        and meta[0].split()[0] == BASE_SHA
        and meta[1] == "644:0:0 u:object_r:vendor_configs_file:s0",
        "Unexpected baseline",
    )
    report = {
        "phone": "25053RT47C",
        "soc": "SM8735",
        "board": "sun",
        "xml_variant": "_tuna_v0",
        "selected_xml": XML,
        "original_metadata": meta,
        "xml": {p: limits(p) for p in ["/vendor/etc/media_codecs.xml", XML, REFERENCE]},
        "unreadable": inventory["unreadable"],
        "baseline": capabilities(probe),
        "samples": [],
    }
    with test_package() as digest:
        report["test_sha256"] = digest
        faults = health()
        codec_pid = shell("pidof media.hwcodec")
        for v in samples:
            result = measure(device, v)
            check(
                health() == faults and shell("pidof media.hwcodec") == codec_pid,
                "Driver or codec service changed",
            )
            report["samples"].append(result)
            print("Original", result, flush=True)
            write(report)
        if overlay and any(
            s["width"] == 8192 and s["stage"] == "configure_rejected"
            for s in report["samples"]
        ):
            try:
                with staging() as cmd:
                    experiment(cmd, probe, samples, report["baseline"], report)
            finally:
                report["postflight"] = {
                    "unmounted": unmounted(),
                    "metadata_restored": metadata() == meta,
                    "capabilities_restored": capabilities(probe) == report["baseline"],
                }
                write(report)
                check(all(report["postflight"].values()), "Recovery check failed")
            # A failed/aborted experiment stops after recovery checks. Don't
            # launch another decoder if the service or driver is unhealthy.
            check(
                health() == faults and shell("pidof media.hwcodec") == codec_pid,
                "Driver or codec service changed",
            )
            control = max(
                (v for v in samples if v["width"] in (4096, 3840)),
                key=lambda v: v["width"],
                default=None,
            )
            if control:
                report["postflight"]["control"] = measure(device, control, False)
                check(
                    report["postflight"]["control"]["stage"] == "presented",
                    "4K control failed",
                )
    report["test_removed"] = True
    return report


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--overlay", action="store_true")
    args = parser.parse_args()
    device_check()
    with probe_jar() as probe:
        result = run(probe, probe("inventory"), args.overlay)
    result["probe_removed"] = True
    write(result)
