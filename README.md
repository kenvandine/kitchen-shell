# Kitchen Shell

A touch-first Ubuntu Core appliance for the kitchen counter: a Raspberry Pi 5
(8GB) driving a 10" 1080p touchscreen, giving one-tap access to the homelab's
web UIs (the Home Assistant dashboard, the recipe book, groceries, cameras,
whatever else).

It follows the same shape as [gamepad-shell](https://github.com/kenvandine/gamepad-shell)
and [gamepad-model](https://github.com/kenvandine/gamepad-model), cut down to
what a kiosk needs:

```
 ┌────────────────────────────────────────────────────────────┐
 │  ubuntu-frame (Mir)      fullscreen Wayland compositor      │
 │  ubuntu-frame-osk        on-screen keyboard (for logins)    │
 │                                                            │
 │  kitchen-shell (Rust / GTK4 / libadwaita / WebKitGTK 6.0)   │
 │   ┌──────┬─────────────────────────────────────────────┐   │
 │   │ Home │            11:36 AM                          │   │
 │   │ 🏠   │     Saturday, November 28                    │   │
 │   │ 🍲   │   ┌────────┐ ┌────────┐ ┌────────┐            │   │
 │   │ 🛒   │   │  🏠    │ │  🍲    │ │  🛒    │  ...       │   │
 │   │ ...  │   │  HA    │ │Recipes │ │Grocery │            │   │
 │   │ Back │   └────────┘ └────────┘ └────────┘            │   │
 │   │Reload│                                               │   │
 │   └──────┴─────────────────────────────────────────────┘   │
 └────────────────────────────────────────────────────────────┘
```

Unlike gamepad-shell there is no custom compositor: Ubuntu Frame already is
the right Mir shell for a single fullscreen app, and it comes from the store
with its own interface connections. kitchen-shell is one ordinary Wayland
client.

## What it does

* **Home screen**: a large clock and date, and one big tile per site.
* **Rail**: always on the left edge, with Home, every site, Back and Reload,
  so nothing is ever more than one tap away. Tapping the site you're already
  on takes it back to its start page.
* **One live web view per site**, all loaded at boot and kept alive, so
  switching is instant and nobody loses their place. Cookies and site
  storage persist across reboots and refreshes, so you log in to Home
  Assistant once.
* **Unreachable sites** show a clear "Can't reach ..." page with a big Try
  again button, and retry on their own every 30 seconds (handy when a
  container restarts).
* **Idle return**: optionally go back to the default site, reset to its start
  URL, after N minutes untouched.
* **Kiosk-safe**: links that open new windows stay in the same view;
  notification, camera and location permission requests are denied;
  swipe-from-edge goes back.
* **Icons**: an emoji, a symbolic icon name, or an image path; if you don't
  set one, the site's favicon is used once it loads.
* **Voice control** (optional): say "Hey Demeter, add eggs and two cartons of
  milk to the shopping list", or "set a pasta timer for ten minutes". Speech
  is processed on the device. See [Voice control](#voice-control).
* **Live config**: `snap set` changes are validated and applied immediately,
  with no restart and no reload of sites that didn't change.

## Configuring sites

Everything is snap config. Nothing is hardcoded.

Per key, handy for one-off edits:

```sh
sudo snap set kitchen-shell \
  sites.ha.name="Home Assistant" \
  sites.ha.url=http://homeassistant.local:8123/lovelace/kitchen \
  sites.ha.icon=🏠 \
  sites.ha.order=1 \
  sites.recipes.name=Recipes \
  sites.recipes.url=http://mealie.lan:9000 \
  sites.recipes.icon=🍲 \
  sites.recipes.order=2

sudo snap unset kitchen-shell sites.recipes      # remove one
```

Or all at once from a JSON array, where array order is display order (see
[`model/sites.example.json`](model/sites.example.json)):

```sh
sudo snap set kitchen-shell sites="$(cat sites.json)"
```

| Site field | |
| --- | --- |
| `url` | **required**, `http://` or `https://` |
| `name` | label on the tile and rail (default: the id) |
| `icon` | emoji/text, a `*-symbolic` icon name, or an absolute image path. Default: favicon, then first letter |
| `zoom` | per-site page zoom, overrides the global `zoom` |
| `order` | sort key in the per-key form (ties sort by id) |

Site ids are snap config keys, so they're lowercase letters, digits and `-`.

| Option | Default | |
| --- | --- | --- |
| `default-site` | *(home screen)* | site id shown at boot and returned to when idle |
| `idle-timeout` | `0` (off) | minutes without a touch before returning to `default-site` or home |
| `ignore-tls-errors` | `false` | accept self-signed certificates (common in homelabs) |
| `zoom` | `1.0` | global page zoom, 0.25 to 5.0 |
| `theme` | `dark` | `dark`, `light` or `system` |
| `clock-format` | `24h` | `24h` or `12h` |
| `voice.*`, `shopping-list.url` | | see [Voice control](#voice-control) |
| `daemon` | `true` on Core | run the shell as a service. Defaults to `false` on classic |

A bad value is rejected by `snap set` with a message saying what's wrong,
and the running config stays as it was:

```
$ sudo snap set kitchen-shell sites.ha.url=homeassistant.local
error: cannot perform the following tasks:
- Run configure hook of "kitchen-shell" snap (run hook "configure":
  kitchen-shell: sites.ha.url must be an http:// or https:// URL with a host (got "homeassistant.local"))
```

## Voice control

Off by default, because it means a microphone that is always listening. It
needs a USB microphone (a far-field array such as a ReSpeaker copes best with
a noisy kitchen) and the address of the homelab shopping list app:

```sh
sudo snap set kitchen-shell \
  shopping-list.url=https://list.example.ts.net \
  voice.enabled=true
```

Say "Hey Demeter" (dih-MEE-ter, the Greek goddess of the harvest), or tap
**Speak** on the rail, and then for example the lines below. "Demeter" alone
works too, but is missed more often when it's noisy.

* "add eggs, bread and two cartons of milk to the shopping list"
* "we're out of coffee"
* "what's on the shopping list?", "do we need butter?"
* "check off the bread", "remove the eggs from the list"
* "clear the bought items", "empty the shopping list" (asks first)
* "set a timer for ten minutes", "set a pasta timer for an hour and a half"
* "how much time is left?", "add five minutes to the pasta timer"
* "cancel the pasta timer", or just "stop" when one is ringing

The wake word and the command can be one sentence. What was heard and the
reply appear at the bottom of the screen, and the reply is spoken. If a name
fits several items it asks which one you mean, and listens for the answer.

**Volume** on the rail sets how loud replies, chimes and alarms are, from 10 to
100%. There's no silence, so that a timer is never missed; for replies on
screen only, set `voice.spoken-replies=false`. If 100% isn't enough, turn up
the screen or speaker itself.

Timers are built in and need no server. Each has a countdown on the rail; tap
it to cancel. When one goes off it sounds an alarm, and a card with a Stop
button comes up over whatever is on screen. An alarm gives up after 5 minutes.
Timers keep running if the service restarts, but a reboot loses them.

| Option | Default | |
| --- | --- | --- |
| `shopping-list.url` | *(none)* | base URL of the app; its REST API is at `<url>/api/v1` |
| `voice.enabled` | `false` | run the voice service |
| `voice.wake-word` | `demeter` | any phrase of 6 letters or more; it is also heard with "hey" in front. Common English words are heard best: `hey kitchen` does very well, `calypso` hardly works |
| `voice.wake-sensitivity` | `medium` | `low`, `medium` or `high`: raise it if it doesn't hear you, lower it if it wakes by itself. Above `low`, the start of anything that's said is also checked with the slower, better speech-to-text model, on the device like the rest |
| `voice.input-device` | `auto` | ALSA device to record from |
| `voice.input-volume` | `auto` | the microphone's own volume, 0 to 100. `auto` raises it to 70 if it's lower, as many USB microphones start at 0 |
| `voice.output-device` | `auto` | ALSA device to speak through |
| `voice.spoken-replies` | `true` | `false` for replies on screen only |

`ignore-tls-errors` applies to the shopping list too.

`auto` takes the first microphone, and the first speaker that isn't HDMI. To
see and test what's there:

```sh
sudo kitchen-shell.voice-control devices
sudo kitchen-shell.voice-control say "Can you hear me?"
sudo kitchen-shell.voice-control do "add milk to the shopping list"  # typed, not spoken
sudo snap logs -f kitchen-shell.voice
```

**Privacy.** Audio never leaves the device and is never stored, and what was
said isn't logged. Only the resulting change goes to the shopping list app.

**How it works.** `kitchen-voice` is a separate service in the snap. It uses
[sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx) to run a small keyword
spotter all the time and, once woken, Silero voice activity detection,
NVIDIA's Parakeet speech-to-text and a Piper voice. Commands are matched against
patterns (`voice/src/skills/shopping/command.rs`), not a language model. The
models add about 200 MB to the snap. Audio goes straight to ALSA through the
`alsa` interface, since Ubuntu Core has no sound server; if you add one,
point the device options elsewhere or the two will compete for the hardware.

**Adding skills.** Implement the `Skill` trait (`voice/src/skills/mod.rs`) and
add it to `skills()` in `voice/src/main.rs`.

## Building the image

Two steps: the snap, then the Ubuntu Core image.

### 1. The kitchen-shell snap

CI builds it for arm64 and amd64 on every push (see the *CI* workflow's
artifacts: `kitchen-shell-arm64` for the Pi, `kitchen-shell-amd64` for the
VM). Locally, on a machine of the target architecture:

```sh
snapcraft pack
```

### 2. The Pi 5 image

[`model/kitchen-pi5.json`](model/kitchen-pi5.json) is an Ubuntu Core 26,
`grade: dangerous` model: the `pi` gadget and `pi-kernel` (26 tracks),
`ubuntu-frame` and `ubuntu-frame-osk` (their 24 tracks, which are core24
snaps, hence core24 and mesa-2404 in the model too), and kitchen-shell
side-loaded.

```sh
cd model
cp sites.example.json sites.json            # edit your URLs
printf 'WIFI_SSID=...\nWIFI_PASSWORD=...\nWIFI_COUNTRY=US\n' > wifi.env   # optional
./build.sh --github-user kenvandine \
           --default-site ha \
           --timezone America/New_York \
           --snap ../kitchen-shell_*_arm64.snap
xzcat out/pi.img.xz | sudo dd of=/dev/sdX bs=32M status=progress conv=fsync
```

Needs `ubuntu-image` (`sudo snap install ubuntu-image --classic`), `mtools`, `fdisk` and `squashfs-tools` and a snap
signing key named `my-key` (`snap create-key my-key`, registered to the
account in the model's `authority-id`), or set `SIGN_KEY`.
`sites.json`, `wifi.env` and `out/` are git-ignored.

**Bigger ubuntu-seed.** The store `pi` and `pc` gadgets give ubuntu-seed
1200M, which this seed overflows (kitchen-shell stages GTK, WebKit,
GStreamer and Mesa; Frame adds core24 and mesa-2404). build.sh downloads
the gadget from the model's channel, sets its seed to 3G with
[`model/resize-seed.py`](model/resize-seed.py) and side-loads it
(`--seed-size` to change, `0` to use the store gadget as is). The repacked
gadget also defaults Ubuntu Frame's and the OSK's `daemon` to true: their
install hooks leave it off when they can't confirm a Core device during
seeding, which left the first VM at a text login.

**core26 from its `cloud-init` track.** From Ubuntu Core 26 the default
core26 (`latest`) has no cloud-init; the models take core26 from the
`cloud-init/stable` channel, which bundles it, so the first-boot config below
runs.

**First boot is hands-off.** gamepad-model preseeds its image and injects a
connect service into the preseed tarball, but snap-preseed can't run an
arm64 snapd on an amd64 build host. So build.sh hands first-boot setup to
cloud-init: it copies the config into the image's ubuntu-seed partition
(`data/etc/cloud/cloud.cfg.d/90-kitchen.cfg`, with mtools, so no root
needed), which Ubuntu Core installs for dangerous models. On first boot it:

1. creates the `kitchen` login (passwordless sudo, SSH keys only),
2. sets the hostname and timezone, and joins Wi-Fi if `wifi.env` was given,
3. runs [`model/setup-device.sh`](model/setup-device.sh) once seeding
   finishes: it makes the `snap connect`s a side-loaded snap can't get from
   store auto-connect (wayland to Frame), applies `sites.json`, and restarts the shell.

### 3. An amd64 VM for testing (quickemu)

[`model/kitchen-pc.json`](model/kitchen-pc.json) is the same model for
amd64, with the `pc` gadget and `pc-kernel` (26 tracks) in place of the Pi
ones. `--arch amd64` builds it and packages the disk as a
[quickemu](https://github.com/quickemu-project/quickemu) VM:

```sh
cd model
./build.sh --arch amd64 \
           --github-user kenvandine \
           --sites sites.json --default-site ha \
           --snap ../kitchen-shell_*_amd64.snap   # the kitchen-shell-amd64 CI artifact
tar -xJf out/kitchen-pc-quickemu.tar.xz -C ~/VMs
cd ~/VMs/kitchen-pc-quickemu && quickemu --vm kitchen-pc.conf
ssh -p 22220 kitchen@localhost
```

The archive unpacks to a `kitchen-pc-quickemu/` folder with its own
README.md on launching the VM and logging in. Besides `ubuntu-image` it needs `qemu-img` (`sudo apt install qemu-utils`).
The qcow2 disk is grown to 16G (`DISK_SIZE=...` to change it), and Ubuntu
Core expands its data partition to fill it on first boot. The VM boots
with UEFI, Secure Boot and TPM off (so no disk encryption), and the same
cloud-init first boot as the Pi, minus Wi-Fi. quickemu's virtio GPU is
enough for Ubuntu Frame to show the shell in the VM window. SSH is on
host port 22220.

#### Built and boot-tested by CI

The CI workflow's `image` job does all of the above on GitHub: it builds
the amd64 image from that run's snap, uploads it as the
`kitchen-pc-quickemu` artifact, then boots it under QEMU/KVM with
[`model/ci-boot-test.sh`](model/ci-boot-test.sh) and checks the SSH login,
seeding, setup-device.sh's connections and that Frame and kitchen-shell are
running, with a screenshot in the `kitchen-pc-boot-test` artifact. The
image accepts the repo owner's GitHub SSH keys (or the `github-user` input
of a manual run), plus a throwaway CI key whose private half is discarded.

It needs the model signing key as repository secrets, and skips itself
until they exist:

```sh
gpg --homedir ~/.snap/gnupg --armor --export-secret-keys my-key \
  | gh secret set SNAP_SIGNING_KEY -R kenvandine/kitchen-shell
gh secret set SNAP_SIGNING_KEY_PASSPHRASE -R kenvandine/kitchen-shell   # if it has one
```

`ci-boot-test.sh` also runs locally against a build:
`./ci-boot-test.sh out/kitchen-pc-quickemu/kitchen-pc/disk.qcow2 ~/.ssh/id_ed25519`.

### Changing sites later

Over SSH, either with `snap set` as above or by pushing an edited
`sites.json`:

```sh
./model/provision.sh kitchen@<device-ip> model/sites.json ha
```

`provision.sh` runs the same `setup-device.sh`, so it also repairs any
missing connections.

## Display, keyboard and screen

These belong to Ubuntu Frame, not kitchen-shell:

* **Rotation, scale and resolution**: `snap set ubuntu-frame display="..."`
  (see `snap get ubuntu-frame display` for the current layout). Touch input
  follows the output's orientation.
* **On-screen keyboard**: ubuntu-frame-osk pops up when a text field is
  focused (for example the Home Assistant login). If it doesn't, check
  `snap connections ubuntu-frame-osk`.
* **Screen blanking**: Frame can blank the display after inactivity and wake
  it on touch, with `snap set ubuntu-frame config="idle-timeout=600"`.

## Developing

```sh
sudo apt install libgtk-4-dev libadwaita-1-dev libwebkitgtk-6.0-dev \
                 libasound2-dev libespeak-ng-dev
cargo test
KITCHEN_SHELL_WINDOWED=1 KITCHEN_SHELL_CONFIG=$PWD/config.json cargo run -p kitchen-shell
```

`config.json` is the normalized form the configure hook writes. To make one
from snap-style JSON:

```sh
echo '{"sites": {"ha": {"url": "http://homeassistant.local:8123"}}}' \
  | cargo run -q -p kitchen-config -- normalize > config.json
```

Edits to it are picked up live, like `snap set` on the device.

Layout:

* `config/`: `kitchen-config`, the option schema and validation (no GTK, so
  the configure hook can run it), with unit tests
* `shell/`: the GTK4 shell (`ui.rs`, `style.css`)
* `voice/`: the voice service. `./voice/fetch-models.sh models` and
  `KITCHEN_VOICE_MODELS=$PWD/models` let it run outside the snap;
  `voice/tests/speech.rs` tests it on synthesized speech
* `snap/`: snapcraft.yaml (core26; GTK4, libadwaita, WebKitGTK and Mesa
  staged from the 26.04 archive, as gamepad-shell does), `install` and
  `configure` hooks, and `wayland-launch`, which waits for Frame's socket
* `model/`: model assertion, image build, first-boot and SSH provisioning

## License

GPL-3.0-or-later
