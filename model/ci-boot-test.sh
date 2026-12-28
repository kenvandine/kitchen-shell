#!/bin/sh
#
# Boot the amd64 kitchen-pc image under QEMU and check first boot end to
# end: SSH login as 'kitchen', snapd seeding, setup-device.sh's connections,
# the kitchen-shell daemon, and a screenshot of what Frame is showing.
#
#   ./ci-boot-test.sh out/kitchen-pc-quickemu/kitchen-pc/disk.qcow2 ~/.ssh/id_ed25519 [outdir]
#
# The key must be one the image was built with (--ssh-key / --github-user).
# The disk itself is left untouched: QEMU writes to an overlay in outdir.
# Uses KVM when /dev/kvm is usable, else (slowly) TCG. CI runs it after
# build.sh; it works the same on a desktop with qemu-system-x86 and ovmf.
#
# Copyright (C) 2026 Canonical Ltd.
# SPDX-License-Identifier: GPL-3.0-or-later

set -eu

[ "$#" -ge 2 ] || { echo "usage: $0 disk.qcow2 ssh-private-key [outdir]" >&2; exit 1; }
DISK=$(realpath "$1")
KEY=$2
OUT=${3:-boot-test}
PORT=${SSH_PORT:-2222}
BOOT_TIMEOUT=${BOOT_TIMEOUT:-1200}
OVMF_CODE=${OVMF_CODE:-/usr/share/OVMF/OVMF_CODE_4M.fd}
OVMF_VARS=${OVMF_VARS:-/usr/share/OVMF/OVMF_VARS_4M.fd}

mkdir -p "$OUT"
OUT=$(realpath "$OUT")

log() { echo "[boot-test] $*"; }
fail() {
    echo "::error::boot test: $*"
    log "last serial console output:"
    tail -n 60 "$OUT/serial.log" 2>/dev/null || true
    if screenshot fail && [ -n "${CI:-}" ]; then
        echo "----- BEGIN fail.png base64 -----"
        base64 -w 0 "$OUT/fail.png"; echo
        echo "----- END fail.png base64 -----"
    fi
    exit 1
}

vm() {
    ssh -i "$KEY" -p "$PORT" -o BatchMode=yes -o ConnectTimeout=5 \
        -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null \
        -o LogLevel=ERROR kitchen@127.0.0.1 "$@"
}

screenshot() {
    name=$1
    echo "screendump $OUT/$name.ppm" | socat - "UNIX-CONNECT:$OUT/monitor.sock" >/dev/null
    sleep 2
    [ -s "$OUT/$name.ppm" ] || return 1
    pnmtopng "$OUT/$name.ppm" > "$OUT/$name.png" 2>/dev/null
    rm -f "$OUT/$name.ppm"
    log "screenshot: $OUT/$name.png"
}

cleanup() {
    [ ! -f "$OUT/qemu.pid" ] || kill "$(cat "$OUT/qemu.pid")" 2>/dev/null || true
}
trap cleanup EXIT

qemu-img create -q -f qcow2 -b "$DISK" -F qcow2 "$OUT/overlay.qcow2"
cp "$OVMF_VARS" "$OUT/vars.fd"

accel=tcg
cpu=max
if [ -r /dev/kvm ] && [ -w /dev/kvm ]; then
    accel=kvm
    cpu=host
fi
log "booting with $accel"

# Same shape as quickemu's VM: UEFI, no Secure Boot, no TPM, virtio GPU.
qemu-system-x86_64 \
    -machine q35,accel=$accel -cpu $cpu -m 4096 -smp 2 \
    -drive if=pflash,format=raw,readonly=on,file="$OVMF_CODE" \
    -drive if=pflash,format=raw,file="$OUT/vars.fd" \
    -drive file="$OUT/overlay.qcow2",if=virtio,format=qcow2 \
    -device virtio-vga -display none \
    -netdev user,id=net0,hostfwd=tcp:127.0.0.1:"$PORT"-:22 \
    -device virtio-net-pci,netdev=net0 \
    -audiodev none,id=snd0 -device intel-hda -device hda-duplex,audiodev=snd0 \
    -serial file:"$OUT/serial.log" \
    -monitor unix:"$OUT/monitor.sock",server,nowait \
    -pidfile "$OUT/qemu.pid" -daemonize

# Install mode, a reboot into run mode, then cloud-init creates the user.
log "waiting up to ${BOOT_TIMEOUT}s for SSH"
start=$(date +%s)
until vm true 2>/dev/null; do
    kill -0 "$(cat "$OUT/qemu.pid")" 2>/dev/null || fail "QEMU exited"
    [ $(( $(date +%s) - start )) -lt "$BOOT_TIMEOUT" ] || fail "no SSH login after ${BOOT_TIMEOUT}s"
    sleep 10
done
log "SSH login as kitchen works after $(( $(date +%s) - start ))s"
echo "::notice::boot test: SSH login as kitchen works after $(( $(date +%s) - start ))s"

vm 'sudo snap wait system seed.loaded' || fail "seeding didn't finish"
log "seeded"

# setup-device.sh runs detached from cloud-init; it logs "done" at the end.
log "waiting for setup-device.sh"
setup_ok=1
n=0
until vm 'sudo journalctl -t kitchen-setup -o cat' 2>/dev/null | grep -qx 'done'; do
    n=$((n + 1))
    if [ "$n" -ge 60 ]; then
        setup_ok=0
        break
    fi
    sleep 10
done

# Give Frame and WebKit a moment to paint, then gather everything before
# judging, so a failure still comes with logs and a screenshot.
sleep 45
show() {
    echo "===== $1"
    vm "$2" 2>&1 | tee "$OUT/$3"
}
show "state" 'snap list; echo; snap connections kitchen-shell; echo;
    snap connections ubuntu-frame; echo; snap connections ubuntu-frame-osk;
    echo; snap services; echo; sudo snap get -d ubuntu-frame;
    echo; cloud-init status --long;
    echo; sudo snap get kitchen-shell sites 2>/dev/null | head -n 20' state.txt
show "setup-device.sh log" 'sudo journalctl -t kitchen-setup -o cat' setup.txt
show "snap warnings" 'snap warnings --all' snap-warnings.txt
show "ubuntu-frame log" 'sudo journalctl -b -n 80 -o cat -u snap.ubuntu-frame.daemon.service' ubuntu-frame.log
show "kitchen-shell log" 'sudo journalctl -b -n 80 -o cat -u snap.kitchen-shell.kitchen-shell.service' kitchen-shell.log
show "drm" 'ls -l /dev/dri; cat /sys/class/drm/*/status 2>/dev/null' drm.txt
screenshot screen || echo "::warning::couldn't take a screenshot"
# Also into the log, so it can be checked without downloading artifacts:
# base64 of the PNG between the markers.
if [ -n "${CI:-}" ] && [ -s "$OUT/screen.png" ]; then
    echo "----- BEGIN screen.png base64 -----"
    base64 -w 0 "$OUT/screen.png"; echo
    echo "----- END screen.png base64 -----"
fi

# Voice control, off until now, with a microphone that hears only silence:
# do the service, its models and its access to the sound card work confined?
log "turning voice control on"
vm 'sudo snap set kitchen-shell voice.enabled=true shopping-list.url=http://127.0.0.1:9' \
    || fail "couldn't turn voice control on"
n=0
until vm 'sudo journalctl -b -o cat -u snap.kitchen-shell.voice.service' 2>/dev/null \
        | grep -q 'listening on'; do
    n=$((n + 1))
    [ "$n" -lt 12 ] || break
    sleep 5
done
sleep 5
show "voice log" 'sudo journalctl -b -n 80 -o cat -u snap.kitchen-shell.voice.service' voice.log
show "voice tools" 'sudo kitchen-shell.voice-control devices;
    sudo kitchen-shell.voice-control say "Voice control works." && echo spoken;
    sudo kitchen-shell.voice-control do "add milk to the shopping list";
    sudo kitchen-shell.voice-control do "set a pasta timer for ten minutes"' voice-tools.txt
screenshot voice || true
if [ -n "${CI:-}" ] && [ -s "$OUT/voice.png" ]; then
    echo "----- BEGIN voice.png base64 -----"
    base64 -w 0 "$OUT/voice.png"; echo
    echo "----- END voice.png base64 -----"
fi

[ "$setup_ok" = 1 ] || fail "setup-device.sh didn't finish within 10 minutes"
# Not snapd's "WARNING: There is 1 new warning", which can follow any command.
grep -q 'applying sites' "$OUT/setup.txt" \
        && ! grep 'WARNING' "$OUT/setup.txt" | grep -qv "See 'snap warnings'" \
    || [ -n "${NO_SITES:-}" ] || fail "setup-device.sh didn't apply the sites (set NO_SITES=1 for an image built without --sites)"
# snapd turns cloud-init off once it has run on Core, so "disabled" is a
# normal status here; what matters is that it logged no errors.
! grep -q '^status: error' "$OUT/state.txt" && grep -q '^errors: \[\]' "$OUT/state.txt" \
    || fail "cloud-init reported errors (see state.txt)"
grep -Eq '^wayland +kitchen-shell:wayland +ubuntu-frame:wayland' "$OUT/state.txt" \
    || fail "kitchen-shell:wayland isn't connected to Frame"
grep -q '^kitchen-shell\.kitchen-shell .* active' "$OUT/state.txt" \
    || fail "the kitchen-shell daemon isn't running"
grep -q '^ubuntu-frame\.daemon .* active' "$OUT/state.txt" \
    || fail "ubuntu-frame isn't running"

grep -q 'ready for' "$OUT/voice.log" && grep -q 'listening on' "$OUT/voice.log" \
    || fail "the voice service isn't listening"
grep -qx 'spoken' "$OUT/voice-tools.txt" || fail "voice control can't speak"
grep -q "can't reach the shopping list" "$OUT/voice-tools.txt" \
    || fail "voice control didn't act on a command"
grep -q 'Pasta timer set for 10 minutes' "$OUT/voice-tools.txt" \
    || fail "voice control didn't set a timer"

echo "::notice::boot test: first boot OK (SSH, seeding, setup-device.sh, Frame + kitchen-shell + voice running)"
log "passed"
