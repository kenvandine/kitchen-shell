#!/bin/sh
#
# Builds the kitchen counter Ubuntu Core 26 image: for the Raspberry Pi 5
# (--arch arm64, the default, model kitchen-pi5.json) or for testing in a
# VM (--arch amd64, model kitchen-pc.json: pc gadget and pc-kernel). Signs
# the model, then runs `ubuntu-image snap` with the locally built
# kitchen-shell snap side-loaded (unasserted, seeds as revision x1). The
# amd64 build also packages the disk as a ready-to-run quickemu VM.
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
  --arch ARCH          arm64 (Raspberry Pi 5, default) or amd64 (quickemu VM)
  --snap FILE          kitchen-shell .snap for ARCH (default: newest
                       ../kitchen-shell_*_ARCH.snap)

Signs with the snap key named by \$SIGN_KEY (default: my-key).
Output: out/pi.img.xz (arm64), or out/kitchen-pc-quickemu.tar.xz (amd64:
a kitchen-pc-quickemu/ folder with a README, the quickemu .conf and its
qcow2 disk; needs qemu-img from qemu-utils)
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
KEY_SOURCES=""
SITES=""
DEFAULT_SITE=""
WIFI=""
TIMEZONE="UTC"
HOSTNAME_="kitchen"
SNAP_FILE=""
ARCH="arm64"
DISK_SIZE=${DISK_SIZE:-16G}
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
            add_keys "$k"
            KEY_SOURCES="${KEY_SOURCES}* the keys of GitHub user \`$2\` (https://github.com/$2.keys)
"
            shift ;;
        --ssh-key)
            [ "$#" -ge 2 ] || usage
            add_keys "$(cat "$2")"
            KEY_SOURCES="${KEY_SOURCES}* \`$(awk '{print $1, $3}' "$2" | head -n1)\` (from $(basename "$2"))
"
            shift ;;
        --sites)        [ "$#" -ge 2 ] || usage; SITES=$(abspath "$2"); shift ;;
        --default-site) [ "$#" -ge 2 ] || usage; DEFAULT_SITE=$2; shift ;;
        --wifi)         [ "$#" -ge 2 ] || usage; WIFI=$(abspath "$2"); shift ;;
        --timezone)     [ "$#" -ge 2 ] || usage; TIMEZONE=$2; shift ;;
        --hostname)     [ "$#" -ge 2 ] || usage; HOSTNAME_=$2; shift ;;
        --snap)         [ "$#" -ge 2 ] || usage; SNAP_FILE=$(abspath "$2"); shift ;;
        --arch)         [ "$#" -ge 2 ] || usage; ARCH=$2; shift ;;
        -h|--help)      usage ;;
        *)              echo "unknown argument: $1" >&2; usage ;;
    esac
    shift
done

case "$ARCH" in
    arm64) MODEL=kitchen-pi5 ;;
    amd64) MODEL=kitchen-pc ;;
    *)     echo "unsupported --arch $ARCH (arm64 or amd64)" >&2; exit 1 ;;
esac

cd "$HERE"
[ -n "$SITES" ] || { [ ! -f sites.json ] || SITES=$HERE/sites.json; }
[ -n "$WIFI" ] || { [ ! -f wifi.env ] || WIFI=$HERE/wifi.env; }

if [ -z "$SNAP_FILE" ]; then
    SNAP_FILE=$(ls -t ../kitchen-shell_*_"$ARCH".snap 2>/dev/null | head -n1 || true)
fi
[ -n "$SNAP_FILE" ] && [ -f "$SNAP_FILE" ] || {
    echo "no kitchen-shell $ARCH snap found - build one (snapcraft pack on an $ARCH host," >&2
    echo "or download the kitchen-shell-$ARCH CI artifact) and pass --snap FILE" >&2
    exit 1
}
case "$SNAP_FILE" in
    *_"$ARCH".snap) ;;
    *) echo "warning: $SNAP_FILE doesn't look like an $ARCH snap" >&2 ;;
esac

TOOLS="snap ubuntu-image python3 xz"
[ "$ARCH" != amd64 ] || TOOLS="$TOOLS qemu-img"
for tool in $TOOLS; do
    case "$tool" in
        qemu-img) hint="sudo apt install qemu-utils" ;;
        *)        hint="sudo snap install ubuntu-image --classic" ;;
    esac
    command -v "$tool" >/dev/null || { echo "missing $tool ($hint)" >&2; exit 1; }
done

mkdir -p out
# A raw image left over from a build for the other architecture would
# otherwise get picked up below.
rm -f out/*.img

echo "Signing $MODEL.json with key '$SIGN_KEY'..."
snap sign -k "$SIGN_KEY" "$MODEL.json" > "out/$MODEL.model"

set -- ubuntu-image snap "out/$MODEL.model" --snap "$SNAP_FILE" -O out

if [ -z "$KEYS" ]; then
    echo "need at least one --github-user or --ssh-key: Ubuntu Core 26 has" >&2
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
if [ -n "$WIFI" ] && [ "$ARCH" = amd64 ]; then
    echo "note: ignoring Wi-Fi settings for the amd64 VM image (it uses the VM's wired network)" >&2
elif [ -n "$WIFI" ]; then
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

if [ "$ARCH" = amd64 ]; then
    # quickemu VM: <name>.conf next to a <name>/ directory holding the disk.
    # qcow2 rather than the raw image so it can be grown to DISK_SIZE
    # without the archive inflating: Ubuntu Core expands ubuntu-data to
    # fill the disk on first boot.
    vm=kitchen-pc
    pkg=out/$vm-quickemu
    rm -rf "$pkg"
    mkdir -p "$pkg/$vm"
    echo "Converting $img to $pkg/$vm/disk.qcow2 ($DISK_SIZE)..."
    qemu-img convert -O qcow2 "$img" "$pkg/$vm/disk.qcow2"
    qemu-img resize -q "$pkg/$vm/disk.qcow2" "$DISK_SIZE"
    rm -f "$img"
    # TPM off: with one, Ubuntu Core encrypts the data partitions, which
    # only slows a throwaway test VM down. Secure Boot off because the
    # image is grade: dangerous. SSH is forwarded from host port 22220.
    cat > "$pkg/$vm.conf" <<EOF
#!/usr/bin/quickemu --vm
guest_os="linux"
disk_img="$vm/disk.qcow2"
disk_size="$DISK_SIZE"
boot="efi"
secureboot="off"
tpm="off"
ram="4G"
cpu_cores="2"
ssh_port="22220"
EOF
    chmod +x "$pkg/$vm.conf"

    built=$(date -u '+%Y-%m-%d %H:%M UTC')
    snap_name=$(basename "$SNAP_FILE")
    if [ -n "$SITES" ]; then
        sites_note="Sites were configured from \`$(basename "$SITES")\` at build time."
    else
        sites_note="No sites were configured at build time, so the shell starts empty."
    fi
    cat > "$pkg/README.md" <<EOF
# Kitchen appliance test VM (amd64)

Ubuntu Core 26 image of the kitchen counter appliance (model \`$MODEL\`,
grade dangerous), packaged for [quickemu](https://github.com/quickemu-project/quickemu).
Built $built with \`$snap_name\`.

## Launch it

Needs quickemu (\`sudo apt install quickemu\`, or see its README).
From this folder:

\`\`\`sh
quickemu --vm $vm.conf
\`\`\`

A window opens with the VM's screen. The first boot takes a few minutes:
Ubuntu Core installs itself, reboots once, then cloud-init creates the
\`kitchen\` login and finishes setup. Ubuntu Frame then shows the kitchen
shell full screen. $sites_note

Useful variants:

* \`quickemu --vm $vm.conf --display spice\`: SPICE window instead of SDL
* \`quickemu --vm $vm.conf --display none\`: headless, SSH only
* \`quickemu --vm $vm.conf --kill\`: stop the VM

## SSH in

SSH is enabled, and quickemu forwards host port 22220 to the VM's port 22:

\`\`\`sh
ssh -p 22220 kitchen@localhost
\`\`\`

The \`kitchen\` user has passwordless sudo and no password, so only
these SSH keys can log in:

${KEY_SOURCES}
SSH starts answering once cloud-init has created the user. If it refuses
at first, give first boot another minute. If you rebuild the image, the
VM's host key changes: \`ssh-keygen -R '[localhost]:22220'\`.

## Once you're in

\`\`\`sh
snap list                                       # what's installed
snap services kitchen-shell ubuntu-frame        # both should be active
sudo journalctl -t kitchen-setup                # first-boot setup log
sudo snap set kitchen-shell sites.ha.name="Home Assistant" \\
    sites.ha.url=http://homeassistant.local:8123  # add a site (applies live)
sudo snap logs kitchen-shell -n 50              # shell log
\`\`\`

To replace the whole site list with a \`sites.json\` from your machine
(same format as \`model/sites.example.json\` in the kitchen-shell repo):

\`\`\`sh
ssh -p 22220 kitchen@localhost 'sudo snap set kitchen-shell sites="\$(cat)"' < sites.json
\`\`\`

## What's in this folder

* \`$vm.conf\`: quickemu config (UEFI, Secure Boot and TPM off, 4G RAM,
  2 CPUs, SSH on port 22220)
* \`$vm/disk.qcow2\`: the disk ($DISK_SIZE; Ubuntu Core grows its data
  partition to fill it on first boot). To start over from scratch, keep a
  copy of the original download and extract it again.
EOF

    echo "Packaging out/$vm-quickemu.tar.xz..."
    tar -C out -cJf "out/$vm-quickemu.tar.xz" "$vm-quickemu"
    echo
    echo "Done: out/$vm-quickemu.tar.xz"
    echo "Run it with:    tar -xJf $vm-quickemu.tar.xz && cd $vm-quickemu && quickemu --vm $vm.conf"
    echo "Log in with:    ssh -p 22220 kitchen@localhost   (once first boot finishes)"
    echo "See $vm-quickemu/README.md inside the archive for more."
    exit 0
fi

echo "Compressing $img..."
xz -T0 -f "$img"
echo
echo "Done: $img.xz"
echo "Flash it with:  xzcat $img.xz | sudo dd of=/dev/sdX bs=32M status=progress conv=fsync"
echo "To change sites later:  ./provision.sh kitchen@<device-ip> sites.json [default-site]"
