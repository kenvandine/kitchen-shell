#!/bin/sh
#
# Re-run device setup over SSH - for an image built without cloud-init,
# or to push an edited sites.json later.
#
#   ./provision.sh kitchen@kitchen.local [sites.json] [default-site-id]
#
# Copyright (C) 2026 Canonical Ltd.
# SPDX-License-Identifier: GPL-3.0-or-later

set -eu

[ "$#" -ge 1 ] || { echo "usage: $0 user@host [sites.json] [default-site-id]" >&2; exit 1; }
HOST=$1
SITES=${2:-}
DEFAULT_SITE=${3:-}
HERE=$(dirname "$0")

if [ -n "$SITES" ]; then
    # Validate locally first, so a typo doesn't get as far as the device.
    python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); assert isinstance(d, list), "sites.json must be a JSON array"' "$SITES"
fi

scp -q "$HERE/setup-device.sh" ${SITES:+"$SITES"} "$HOST:/tmp/"
ssh -t "$HOST" "sudo sh /tmp/setup-device.sh ${SITES:+/tmp/$(basename "$SITES")} $DEFAULT_SITE"
