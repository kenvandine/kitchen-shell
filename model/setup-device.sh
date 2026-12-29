#!/bin/sh
#
# Wire up kitchen-shell on the device: the interface connections a
# side-loaded (unasserted) snap can't get from store auto-connect, plus the
# site list. Idempotent - safe to run again after a refresh or to re-apply
# sites.
#
# Runs on the device as root, either:
#   * automatically on first boot, via the cloud-init config build.sh bakes
#     into the image (it waits for seeding to finish first), or
#   * by hand over SSH:  ./provision.sh <host> [sites.json]
#
# Usage: setup-device.sh [sites.json] [default-site-id]
#
# Copyright (C) 2026 Canonical Ltd.
# SPDX-License-Identifier: GPL-3.0-or-later

set -u

SITES=${1:-}
DEFAULT_SITE=${2:-}

log() {
    echo "[kitchen-setup] $*"
    logger -t kitchen-setup "$*" 2>/dev/null || true
}

connect() {
    if snap connect "$1" "$2" 2>/dev/null; then
        log "connected $1 -> $2"
    else
        # Already connected, or the slot side isn't installed - say which.
        snap connections "${1%%:*}" 2>/dev/null | grep -q "^[^ ]* *$1 *$2 " \
            && log "already connected: $1" \
            || log "WARNING: could not connect $1 -> $2"
    fi
}

log "waiting for snapd to finish seeding"
snap wait system seed.loaded

# Wayland: kitchen-shell and the on-screen keyboard are both clients of
# Ubuntu Frame. On Core the wayland interface never auto-connects without
# a store assertion, and kitchen-shell is side-loaded.
connect kitchen-shell:wayland      ubuntu-frame:wayland
connect ubuntu-frame-osk:wayland   ubuntu-frame:wayland

connect kitchen-shell:opengl         :opengl

# The microphone and speaker for voice control. Nothing listens until
# voice.enabled is set.
connect kitchen-shell:alsa           :alsa

if [ -n "$SITES" ] && [ -f "$SITES" ]; then
    log "applying sites from $SITES"
    # snap set parses a JSON value, so the whole array goes in one key.
    if snap set kitchen-shell sites="$(cat "$SITES")"; then
        [ -z "$DEFAULT_SITE" ] || snap set kitchen-shell default-site="$DEFAULT_SITE" \
            || log "WARNING: default-site $DEFAULT_SITE rejected"
    else
        log "WARNING: sites rejected - see the error above"
    fi
fi

# Frame's and the OSK's install hooks only turn their daemons on when
# `snapctl model` reports a Core device, which can fail while seeding a
# side-loaded image (it did on the first kitchen-pc boot: daemon=false,
# VT login instead of Frame). The image's gadget sets them as defaults
# too; this makes sure either way.
for s in ubuntu-frame ubuntu-frame-osk; do
    if [ "$(snap get "$s" daemon 2>/dev/null)" != true ]; then
        snap set "$s" daemon=true && log "enabled the $s daemon" \
            || log "WARNING: could not enable the $s daemon"
    fi
done

# Restart so the daemon picks up interfaces connected after it started.
snap restart kitchen-shell
log "done"
