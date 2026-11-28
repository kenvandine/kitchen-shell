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

# The gnome extension's content snaps (GTK4, libadwaita, WebKitGTK, Mesa,
# themes). Content plugs only auto-connect to a provider from the same
# publisher, which an unasserted snap never matches.
connect kitchen-shell:gnome-46-2404  gnome-46-2404:gnome-46-2404
connect kitchen-shell:gpu-2404       mesa-2404:gpu-2404
connect kitchen-shell:gtk-3-themes   gtk-common-themes:gtk-3-themes
connect kitchen-shell:icon-themes    gtk-common-themes:icon-themes
connect kitchen-shell:sound-themes   gtk-common-themes:sound-themes
connect kitchen-shell:opengl         :opengl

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

# Restart so the daemon picks up interfaces connected after it started
# (content snaps are mounted at connect time; the running process can't
# see them without a restart).
snap restart kitchen-shell
log "done"
