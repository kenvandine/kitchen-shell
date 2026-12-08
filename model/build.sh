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
# cloud-init config instead. ubuntu-image's --cloud-init is refused for
# UC20+ models, so the config is copied (with mtools, no root needed) into
# ubuntu-seed's data/etc/cloud/cloud.cfg.d/, which Ubuntu Core installs
# into the running system for grade: dangerous models. setup-device.sh does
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
  --seed-size SIZE     ubuntu-seed partition size (default 3G; the store
                       gadget's 1200M is too small); 0 keeps the gadget as is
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
SEED_SIZE=3G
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
        --seed-size)    [ "$#" -ge 2 ] || usage; SEED_SIZE=$2; shift ;;
        -h|--help)      usage ;;
        *)              echo "unknown argument: $1" >&2; usage ;;
    esac
    shift
done

case "$ARCH" in
    arm64) MODEL=kitchen-pi5; GADGET=pi ;;
    amd64) MODEL=kitchen-pc;  GADGET=pc ;;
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

TOOLS="snap ubuntu-image python3 xz sfdisk mcopy"
[ "$SEED_SIZE" = 0 ] || TOOLS="$TOOLS unsquashfs"
[ "$ARCH" != amd64 ] || TOOLS="$TOOLS qemu-img"
for tool in $TOOLS; do
    case "$tool" in
        qemu-img) hint="sudo apt install qemu-utils" ;;
        sfdisk)   hint="sudo apt install fdisk" ;;
        unsquashfs) hint="sudo apt install squashfs-tools" ;;
        mcopy)    hint="sudo apt install mtools" ;;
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

# The store gadgets' ubuntu-seed (1200M) is too small for this seed:
# kitchen-shell stages GTK, WebKit, GStreamer and Mesa, and Frame brings
# core24 and mesa-2404 alongside core26. So repack the gadget with a
# bigger ubuntu-seed (resize-seed.py) and side-load it, which grade:
# dangerous allows.
if [ "$SEED_SIZE" != 0 ]; then
    channel=$(python3 -c '
import json, sys
m = json.load(open(sys.argv[1]))
print(next(s["default-channel"] for s in m["snaps"] if s["type"] == "gadget"))' "$MODEL.json")
    echo "Repacking the $GADGET gadget ($channel) with a $SEED_SIZE ubuntu-seed..."
    rm -rf out/gadget
    mkdir -p out/gadget
    (cd out/gadget && snap download --channel="$channel" --basename=store "$GADGET" >/dev/null)
    unsquashfs -q -n -d out/gadget/root out/gadget/store.snap
    python3 resize-seed.py out/gadget/root/meta/gadget.yaml "$SEED_SIZE"
    snap pack out/gadget/root out/gadget >/dev/null
    gadget_snap=$(ls out/gadget/"$GADGET"_*.snap | head -n1)
    set -- "$@" --snap "$gadget_snap"
fi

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
    "$TIMEZONE" "$HOSTNAME_" > out/90-kitchen.cfg <<'PY'
import json, os, sys

sites, default_site, tz, hostname = sys.argv[1:5]
setup = open("setup-device.sh").read()
keys = [k for k in os.environ["KEYS"].splitlines() if k.strip()]

files = [{"path": "/var/lib/cloud/kitchen-setup/setup-device.sh",
          "permissions": "0755", "content": setup}]
args = ["/var/lib/cloud/kitchen-setup/setup-device.sh"]
if sites:
    files.append({"path": "/var/lib/cloud/kitchen-setup/sites.json",
                  "permissions": "0644", "content": open(sites).read()})
    args += ["/var/lib/cloud/kitchen-setup/sites.json", default_site]

# Ubuntu Core's /etc and /var/lib are read-only apart from listed writable
# paths, so the files go under /var/lib/cloud (writable), and the timezone
# is set with timedatectl rather than cloud-init's timezone module, which
# writes /etc/timezone and fails.
runcmd = [["timedatectl", "set-timezone", tz]]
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
# The config travels as NoCloud user-data embedded in a cloud.cfg.d file.
# Plain system config isn't enough: with no datasource found, cloud-init's
# ds-identify disables cloud-init altogether (notfound=disabled), and None
# doesn't count. ds-identify accepts NoCloud when the config names it and
# carries user-data and meta-data. A fresh instance-id per build makes a
# reflashed device run first boot again.
import time
seed = {
    "datasource_list": ["NoCloud", "None"],
    "datasource": {"NoCloud": {
        "meta-data": {"instance-id": "kitchen-%d" % time.time(),
                      "local-hostname": hostname},
        # ensure_ascii=False: an emoji site icon would otherwise become a
        # JSON surrogate pair (\\ud83c\\udfe0), which cloud-init's YAML
        # loader keeps as two lone surrogates and write_files can't encode.
        "user-data": "#cloud-config\n" + json.dumps(cfg, indent=2, ensure_ascii=False) + "\n",
    }},
}
print("# Kitchen appliance first boot, from model/build.sh")
print(json.dumps(seed, indent=2, ensure_ascii=False))
PY
echo "Running: $*"
"$@"

img=$(ls out/*.img | head -n1)

# Drop the cloud-init config into ubuntu-seed: the vfat partition holding
# systems/ (partition 1 on the Pi, 2 on pc after the BIOS boot one).
export MTOOLS_SKIP_CHECK=1
seed=""
for start in $(sfdisk -J "$img" | python3 -c '
import json, sys
for p in json.load(sys.stdin)["partitiontable"]["partitions"]:
    print(p["start"])'); do
    if mdir -i "$img@@$((start * 512))" ::/systems >/dev/null 2>&1; then
        seed="$img@@$((start * 512))"
        break
    fi
done
[ -n "$seed" ] || { echo "couldn't find ubuntu-seed in $img" >&2; exit 1; }
for d in data data/etc data/etc/cloud data/etc/cloud/cloud.cfg.d; do
    mmd -i "$seed" "::/$d" 2>/dev/null || true
done
mcopy -o -i "$seed" out/90-kitchen.cfg ::/data/etc/cloud/cloud.cfg.d/90-kitchen.cfg
echo "Added cloud-init config to ubuntu-seed: data/etc/cloud/cloud.cfg.d/90-kitchen.cfg"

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
