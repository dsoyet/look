#!/system/bin/sh
# Launched by android/hevc.py in a root-only temporary directory. This
# detached process owns both the mount and rollback. Never write to vendor.
set -eu
umask 077
xml=/vendor/etc/media_codecs_tuna_v0_without_dvenc.xml
target=$xml
[ "$(id -u)" = 0 ] && [ "$(getprop ro.serialno)" = 47301e5 ] || exit 1
[ "$(readlink /proc/self/ns/mnt)" = "$(readlink /proc/1/ns/mnt)" ] || exit 1
case "$1" in
    rehearsal) target=$PWD/dummy; echo original > "$target" ;;
    experiment) [ -f rehearsal.ok ] && [ -f baseline.failed ] || exit 1 ;;
    *) exit 1 ;;
esac
mounted() { grep -q " $target " /proc/self/mountinfo; }
same_file() { [ "$(stat -c %d:%i "$1")" = "$(stat -c %d:%i "$2")" ]; }
original() { [ "$(sha256sum "$xml" | cut -d' ' -f1)" = "$original_sha" ]; }
uptime_s() { cut -d. -f1 /proc/uptime; }
lease() {
    [ "$mode" != experiment ] || [ "$restoring" = yes ] ||
        { [ ! -f stop ] && [ -f pulse ] && [ "$(($(uptime_s) - $(cat pulse)))" -lt 5 ]; }
}
restart_media() {
    old=$(pidof mediaserver64) || old=absent
    timeout -k 1 3 setprop ctl.restart media || return 1
    for i in $(seq 1 40); do
        lease || return 1
        current=$(pidof mediaserver64) || current=
        if [ -n "$current" ] && [ "$current" != "$old" ] && [ "$(getprop init.svc.media)" = running ]; then
            return 0
        fi
        sleep 0.2
    done
    return 1
}
# The new media.player process must parse this exact variant. Service
# registration can lag the init running state, so wait for both.
observe_reload() {
    restart_media || return 1
    for i in $(seq 1 25); do
        lease || return 1
        if [ "$(timeout -k 1 2 dumpsys --pid media.player 2>/dev/null)" = "$current" ]; then
            timeout -k 1 4 dumpsys media.player >/dev/null || return 1
            timeout -k 1 3 logcat -d --pid="$current" -s MediaCodecsXmlParser:D |
                grep -F "parsing $xml..." > "$1.events"
            test -s "$1.events" && return 0
        fi
        sleep 0.2
    done
    return 1
}
restore() {
    restoring=yes
    trap - EXIT
    trap '' INT TERM HUP
    set +e
    if mounted; then
        same_file "$target" candidate || { echo foreign-mount > failed; exit 1; }
        umount "$target" || umount -l "$target"
    fi
    if mounted || ! original; then echo verify-original > failed; exit 1; fi
    if [ "$mode" = experiment ] && [ "$attempted" = yes ]; then
        observe_reload restored || { echo reload-original > failed; exit 1; }
    fi
    if [ "$mode" = rehearsal ] && [ "$reason" = heartbeat ] && [ -f visible ]; then
        [ "$(cat "$target")" = original ] || exit 1
        observe_reload baseline || { echo baseline-reload > failed; exit 1; }
        touch rehearsal.ok
    fi
    echo "$reason" > done
}
mode=$1
restoring=no
original_sha=$(sha256sum backup | cut -d' ' -f1)
original && ! mounted || exit 1
attempted=no
reason=exception
vendor_pid=$(pidof media.hwcodec)
trap restore EXIT
trap 'exit 1' INT TERM HUP
echo $$ > armed
for i in $(seq 1 40); do
    [ -f go ] && break
    sleep 0.2
done
[ -f go ] && [ ! -f stop ] || exit 1
start=$(uptime_s)
mount -o bind "$PWD/candidate" "$target"
same_file "$target" candidate
same_file "/proc/$(pidof mediaserver64)/root$target" candidate
touch visible
if [ "$mode" = experiment ]; then
    attempted=yes
    observe_reload overlay
fi
pid=$(pidof mediaserver64)
touch ready
while :; do
    now=$(uptime_s)
    if [ -f stop ]; then reason=stop; break; fi
    if [ "$now" -ge "$((start + 90))" ]; then reason=deadline; break; fi
    if [ "$(pidof mediaserver64)" != "$pid" ] || [ "$(pidof media.hwcodec)" != "$vendor_pid" ]; then
        reason=service-changed
        break
    fi
    if [ ! -f pulse ] || [ "$((now - $(cat pulse)))" -ge 5 ]; then
        reason=heartbeat
        break
    fi
    sleep 0.25
done
