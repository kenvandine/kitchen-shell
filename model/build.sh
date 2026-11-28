#!/bin/sh
#
# Builds the kitchen counter Ubuntu Core 26 image for Raspberry Pi 5:
# signs kitchen-pi5.json, then runs `ubuntu-image snap` with the locally
# built kitchen-shell snap side-loaded (unasserted, seeds as revision x1).
#
# Unlike gamepad-model, the image is not preseeded - snap-preseed can't
# run an arm64 snapd from an amd64 build host - so first-boot setup
# (login user, Wi-Fi, timezone, the `snap connect`s a side-loaded snap
# can't get from store auto-connect, and the site list) is delivered as
# cloud-init config instead. ubuntu-image puts it on ubuntu-seed, which
# Ubuntu Core honours for grade: dangerous models. setup-device.sh does
# the snapd part and is the same script provision.sh runs over SSH.
#
# Copyright (C) 2026 Canonical Ltd.
# SPDX-License-Identifier: GPL-3.0-or-later

set -eu

usage() {
    cat >&2 <<EOF
usage: $0 [options]

  --github-user NAME   authorize https://github.com/NAME.keys for the
                       'kitchen' login (repeatable)
  --ssh-key FILE       authorize a public key file (repeatable)
  --sites FILE         JSON array of sites to configure (see
                       sites.example.json); default ./sites.json if present
  --default-site ID    site to open at boot / return to when idle
  --wifi FILE          env file with WIFI_SSID, WIFI_PASSWORD and
                       optionally WIFI_COUNTRY (default ./wifi.env if present)
  --timezone TZ        e.g. America/New_York (default: UTC)
  --hostname NAME      default: kitchen
  --snap FILE          kitchen-shell arm64 .snap (default: newest
                       ../kitchen-shell_*_arm64.snap)

Signs with the snap key named by \$SIGN_KEY (default: my-key).
Output: out/pi.img.xz
EOF
    exit 1
}

HERE=$(cd "$(dirname "$0")" && pwd)

abspath() {
    case "$1" in
        /*) echo "$1" ;;
        *)  echo "$PWD/$1" ;;
    esac
}

KEYS=""
SITES=""
DEFAULT_SITE=""
WIFI=""
TIMEZONE="UTC"
HOSTNAME_="kitchen"
SNAP_FILE=""
SIGN_KEY=${SIGN_KEY:-my-key}

add_keys() {
    KEYS="${KEYS}${KEYS:+
}$1"
}

while [ "$#" -gt 0 ]; do
    case "$1" in
        --github-user)
            [ "$#" -ge 2 ] || usage
            echo "Fetching SSH keys for GitHub user '$2'..."
            k=$(curl -fsSL "https://github.com/$2.keys") || { echo "failed to fetch keys for $2" >&2; exit 1; }
            [ -n "$k" ] || { echo "GitHub user $2 has no SSH keys" >&2; exit 1; }
            add_keys "$k"; shift ;;
        --ssh-key)      [ "$#" -ge 2 ] || usage; add_keys "$(cat "$2")"; shift ;;
        --sites)        [ "$#" -ge 2 ] || usage; SITES=$(abspath "$2"); shift ;;
        --default-site) [ "$#" -ge 2 ] || usage; DEFAULT_SITE=$2; shift ;;
        --wifi)         [ "$#" -ge 2 ] || usage; WIFI=$(abspath "$2"); shift ;;
        --timezone)     [ "$#" -ge 2 ] || usage; TIMEZONE=$2; shift ;;
        --hostname)     [ "$#" -ge 2 ] || usage; HOSTNAME_=$2; shift ;;
        --snap)         [ "$#" -ge 2 ] || usage; SNAP_FILE=$(abspath "$2"); shift ;;
        -h|--help)      usage ;;
        *)              echo "unknown argument: $1" >&2; usage ;;
    esac
    shift
done

cd "$HERE"
[ -n "$SITES" ] || { [ ! -f sites.json ] || SITES=$HERE/sites.json; }
[ -n "$WIFI" ] || { [ ! -f wifi.env ] || WIFI=$HERE/wifi.env; }

if [ -z "$SNAP_FILE" ]; then
    SNAP_FILE=$(ls -t ../kitchen-shell_*_arm64.snap 2>/dev/null | head -n1 || true)
fi
[ -n "$SNAP_FILE" ] && [ -f "$SNAP_FILE" ] || {
    echo "no kitchen-shell arm64 snap found - build one (snapcraft pack on an arm64 host," >&2
    echo "or download the CI artifact) and pass --snap FILE" >&2
    exit 1
}

for tool in snap ubuntu-image python3 xz; do
    command -v "$tool" >/dev/null || { echo "missing $tool (sudo snap install ubuntu-image --classic)" >&2; exit 1; }
done

mkdir -p out

echo "Signing model with key '$SIGN_KEY'..."
snap sign -k "$SIGN_KEY" kitchen-pi5.json > out/kitchen-pi5.model

set -- ubuntu-image snap out/kitchen-pi5.model --snap "$SNAP_FILE" -O out

if [ -z "$KEYS" ]; then
    echo "need at least one --github-user or --ssh-key: Ubuntu Core 26 on the Pi has" >&2
    echo "no console setup, so cloud-init's 'kitchen' user is the only way in" >&2
    exit 1
fi
if [ -n "$SITES" ]; then
    python3 - "$SITES" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
assert isinstance(d, list), "sites file must be a JSON array (see sites.example.json)"
PY
fi
WIFI_SSID="" WIFI_PASSWORD="" WIFI_COUNTRY=""
if [ -n "$WIFI" ]; then
    # shellcheck disable=SC1090
    . "$WIFI"
fi

# Written as JSON, which is valid YAML, so no quoting surprises in
# passwords or URLs. The file holds the Wi-Fi password: it's .gitignored
# and only lives in out/ and on the image.
KEYS="$KEYS" WIFI_SSID="$WIFI_SSID" WIFI_PASSWORD="$WIFI_PASSWORD" \
WIFI_COUNTRY="${WIFI_COUNTRY:-}" python3 - "$SITES" "$DEFAULT_SITE" \
    "$TIMEZONE" "$HOSTNAME_" > out/user-data.yaml <<'PY'
import json, os, sys

sites, default_site, tz, hostname = sys.argv[1:5]
setup = open("setup-device.sh").read()
keys = [k for k in os.environ["KEYS"].splitlines() if k.strip()]

files = [{"path": "/var/lib/kitchen-setup/setup-device.sh",
          "permissions": "0755", "content": setup}]
args = ["/var/lib/kitchen-setup/setup-device.sh"]
if sites:
    files.append({"path": "/var/lib/kitchen-setup/sites.json",
                  "permissions": "0644", "content": open(sites).read()})
    args += ["/var/lib/kitchen-setup/sites.json", default_site]

runcmd = []
ssid = os.environ["WIFI_SSID"]
if ssid:
    wifi = {"dhcp4": True, "optional": True,
            "access-points": {ssid: {"password": os.environ["WIFI_PASSWORD"]}}}
    if os.environ["WIFI_COUNTRY"]:
        wifi["regulatory-domain"] = os.environ["WIFI_COUNTRY"]
    files.append({"path": "/etc/netplan/90-kitchen-wifi.yaml", "permissions": "0600",
                  "content": json.dumps({"network": {"version": 2,
                                                     "wifis": {"wlan0": wifi}}})})
    runcmd.append(["netplan", "apply"])

# Detached: setup-device.sh waits for seeding to finish, which shouldn't
# hold up cloud-init's own completion.
runcmd.append(["systemd-run", "--unit=kitchen-setup", "/bin/sh"] + args)

cfg = {
    "hostname": hostname,
    "timezone": tz,
    "users": [{
        "name": "kitchen",
        "gecos": "Kitchen",
        "groups": ["sudo"],
        "sudo": "ALL=(ALL) NOPASSWD:ALL",
        "shell": "/bin/bash",
        "lock_passwd": True,
        "ssh_authorized_keys": keys,
    }],
    "write_files": files,
    "runcmd": runcmd,
}
print("#cloud-config")
print(json.dumps(cfg, indent=2))
PY
set -- "$@" --cloud-init out/user-data.yaml

echo "Running: $*"
"$@"

img=$(ls out/*.img | head -n1)
echo "Compressing $img..."
xz -T0 -f "$img"
echo
echo "Done: $img.xz"
echo "Flash it with:  xzcat $img.xz | sudo dd of=/dev/sdX bs=32M status=progress conv=fsync"
echo "To change sites later:  ./provision.sh kitchen@<device-ip> sites.json [default-site]"
