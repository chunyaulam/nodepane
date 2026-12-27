# NodePane Device Porting Guide (SKILL)

Step-by-step instructions to adapt **NodePane** to any new Linux device — smartphones (mainline Linux), SBCs (Raspberry Pi, Orange Pi, Radxa), or mini-PCs with an external HDMI/DP monitor — **without modifying source code**.

---

## Step 1: Probe Hardware on the Target Device

SSH into the target device and run the following discovery script to collect every parameter needed for `config.toml`:

```sh
echo "=== Arch & OS ==="
uname -m; grep PRETTY_NAME /etc/os-release; ldd --version | head -n 1

echo "=== DRM cards ==="
ls -l /dev/dri/card* 2>/dev/null || echo "(none)"

echo "=== Backlight ==="
for b in /sys/class/backlight/*; do
    [ -e "$b" ] && echo "$b: cur=$(cat "$b/brightness") max=$(cat "$b/max_brightness")"
done

echo "=== Power supplies ==="
for p in /sys/class/power_supply/*; do
    [ -e "$p" ] && echo "$p: type=$(cat "$p/type" 2>/dev/null) status=$(cat "$p/status" 2>/dev/null) online=$(cat "$p/online" 2>/dev/null)"
done

echo "=== CPU frequency policies ==="
for c in /sys/devices/system/cpu/cpufreq/policy*; do
    [ -e "$c" ] && echo "$(basename "$c"): cpus=$(cat "$c/related_cpus" 2>/dev/null) max=$(cat "$c/cpuinfo_max_freq" 2>/dev/null)"
done

echo "=== Thermal zones ==="
for z in /sys/class/thermal/thermal_zone*; do
    [ -e "$z" ] && echo "$(basename "$z"): type=$(cat "$z/type" 2>/dev/null) temp=$(cat "$z/temp" 2>/dev/null)"
done

echo "=== Network interfaces ==="
for n in /sys/class/net/*; do
    name=$(basename "$n")
    [ "$name" = "lo" ] && continue
    kind="wired"
    [ -d "$n/wireless" ] && kind="wifi"
    echo "$name ($kind): state=$(cat "$n/operstate" 2>/dev/null)"
done

echo "=== Docker & tools ==="
ls -l /var/run/docker.sock 2>/dev/null || echo "no docker.sock"
which wpa_cli iw systemctl 2>/dev/null || true
```

### Runtime library check
Ensure the target device has the runtime libraries (no `-dev` packages needed):
- Debian/Ubuntu: `libdrm2 libgbm1 libinput10 libudev1 libxkbcommon0 libfontconfig1 libegl1 libgles2 fonts-noto-core fonts-lato`
- For Wi-Fi UI: `wpasupplicant iw` (with `ctrl_interface=DIR=/run/wpa_supplicant` and `update_config=1` in `/etc/wpa_supplicant/wpa_supplicant-<iface>.conf`).

---

## Step 2: Create a Device Profile (`configs/<device>.toml`)

Start from the closest template:
- Phone / tablet with battery & camera notch: copy `configs/s10-beyond1qlte.toml`
- SBC / mini-PC on HDMI monitor: copy `configs/sbc-hdmi-1080p.toml`

### Feature toggles (`[features]`)
Every toggle accepts `"auto"` (default, detects from sysfs), `"on"` (`true`), or `"off"` (`false`):

| Key | Effect when `"off"` |
| :--- | :--- |
| `battery` | Hides battery icon, voltage/wattage readout, and screensaver power line. |
| `backlight` | Disables sysfs brightness writes/dimming and hides the Brightness slider. |
| `wifi` | Hides Wi-Fi configuration button in Settings and skips `iw`/`wpa_cli` calls. |
| `docker` | Hides Docker card and skips `/var/run/docker.sock` polling. |
| `thermal` | Skips `/sys/class/thermal` scanning. |
| `power_actions` | Hides Reboot / Shutdown buttons in Settings. |

### Display & Safe Area (`[display]` & `[display.safe_area]`)
- `scale_factor`: Logical DPI scale (`3.0` for ~1440p phone, `2.0` for 1080p phone, `1.0` or `1.5` for HDMI desktop monitor).
- `landscape_rotation`: `90` (clockwise, default) or `270` (counter-clockwise).
- `drm_card`: `"auto"` or explicit path like `"/dev/dri/card0"` / `"/dev/dri/card1"`.
- `backlight`: `"auto"`, `"none"`, or sysfs directory name (automatically scales `0–100%` using `max_brightness`).
- `safe_area`: Default physical-edge margins in `dp` (`top`, `bottom`, `left`, `right`). When rotated 90° to Landscape, physical `top` automatically maps to screen `left`.

### Live On-Device Margin Tuning
Users do **not** have to edit `config.toml` by trial-and-error to dodge camera punch-holes, rounded corners, or HDMI overscan:
1. Open **Settings → DISPLAY → Margins**.
2. Tap **`−4` / `+4`** on **TOP / BOTTOM / LEFT / RIGHT** — the UI shifts live behind the light-scrim modal.
3. Adjusted margins persist to `<state_dir>/margins` (overriding `config.toml` defaults).
4. Tap **Reset** to restore the defaults defined in `config.toml`.

---

## Step 3: Build & Deploy

Match the build container/host **architecture** (`arm64` / `amd64`) and **glibc version** to the target device (check `uname -m` and `ldd --version | head -n 1` from Step 1). The included `Containerfile` uses `rust:1-trixie` (Debian 13, glibc `2.41`). For older targets such as Debian 12 `bookworm` (glibc `2.36`), change `FROM rust:1-trixie` accordingly.

### Option A: Apple `container` (macOS Apple Silicon)

```bash
# Ensure the arm64 dev container is running (6 CPU / 6G RAM, mold linker)
./scripts/dev-up.sh

# Fast iteration build (dev-fast: opt-level=0 for nodepane, 2 for deps) & deploy
./scripts/deploy.sh \
  --host root@<target-ip> \
  --key ~/.ssh/id_ed25519_ant \
  --config configs/<device>.toml

# Final optimized build
./scripts/deploy.sh \
  --host root@<target-ip> \
  --config configs/<device>.toml \
  --release
```

### Option B: Docker / Podman Container (macOS / Linux / CI)

```bash
# 1. Build the reusable dev image (use linux/amd64 for x86_64 targets)
docker build --platform linux/arm64 -t nodepane-dev:latest -f Containerfile .

# 2. Build binary using persistent cache volumes
mkdir -p dist
docker run --rm --platform linux/arm64 \
  -v "$(pwd):/workspace" \
  -v nodepane-cargo:/var/cache/nodepane/cargo \
  -v nodepane-target:/var/cache/nodepane/target \
  -w /workspace \
  nodepane-dev:latest \
  sh -c 'cargo build --release && cp /var/cache/nodepane/target/release/nodepane /workspace/dist/nodepane-aarch64-linux'

# 3. Upload binary & config without triggering Apple container build
./scripts/deploy.sh \
  --host root@<target-ip> \
  --key ~/.ssh/id_ed25519_ant \
  --config configs/<device>.toml \
  --no-build
```

*(For Podman, replace `docker` with `podman`. For fast iteration, substitute `dev-fast` for `release` / `--release`.)*

### Option C: Native / Local Linux Environment Build

Directly on the target device (if it has sufficient RAM/storage) or on a matching Linux workstation:

```bash
# 1. Install build dependencies (Debian/Ubuntu)
sudo apt-get update
sudo apt-get install -y --no-install-recommends \
  build-essential pkg-config mold curl ca-certificates \
  libdrm-dev libgbm-dev libinput-dev libudev-dev \
  libxkbcommon-dev libfontconfig1-dev \
  libegl-dev libgles-dev libseat-dev

# 2. Install Rust via rustup (if not present)
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
source "$HOME/.cargo/env"

# 3. Optional: enable mold linker in ~/.cargo/config.toml
mkdir -p ~/.cargo
printf '[target.%s]\nrustflags = ["-C", "link-arg=-fuse-ld=mold"]\n' "$(rustc -vV | awk '/host:/ {print $2}')" >> ~/.cargo/config.toml

# 4. Build (use --profile dev-fast for quick UI iteration)
cargo build --release

# 5. Install binary and device config
sudo install -m 755 target/release/nodepane /usr/local/bin/nodepane
sudo mkdir -p /etc/nodepane
sudo cp configs/<device>.toml /etc/nodepane/config.toml
```

*(Optional: after building on an embedded device, you can remove `*-dev` packages and `~/.cargo`/`~/.rustup` to reclaim disk space while keeping runtime libraries.)*

---

## Step 4: Set Up systemd Service on Target Device

Create `/etc/systemd/system/nodepane.service`:

```ini
[Unit]
Description=NodePane Native Rust + Slint System Dashboard
After=systemd-user-sessions.service network.target
Conflicts=getty@tty1.service

[Service]
Type=simple
ExecStart=/usr/local/bin/nodepane --config /etc/nodepane/config.toml
Restart=always
RestartSec=0.25
Environment=SLINT_FULLSCREEN=1
Environment=MALLOC_ARENA_MAX=2
Environment=MALLOC_MMAP_THRESHOLD_=131072
StandardInput=null
StandardOutput=journal
StandardError=journal

[Install]
WantedBy=multi-user.target
```

Enable and start:
```sh
systemctl daemon-reload
systemctl enable --now nodepane.service
journalctl -u nodepane.service -n 20 --no-pager
```

---

## Step 5: Verify Startup Log & Hardware Checklist

On startup, `nodepane` prints its resolved configuration to `journalctl`:
```text
config: source=/etc/nodepane/config.toml device=... scale=... rot=... drm=...
features: battery=...(..) backlight=...(..) wifi=...(..) docker=...(..) thermal=...(..) power=...(..)
hw: bl=...(max=...) bat=... chg=... cpu=[...] pin=[...] net=... wifi=... sec=...
```

Check:
- [ ] All desired features resolved to `true` and absent hardware resolved to `false`.
- [ ] `ldd /usr/local/bin/nodepane` has zero `not found` entries.
- [ ] Touch coordinates align in both Portrait and Landscape (`landscape_rotation = 90` or `270`).
- [ ] Margins clear any camera punch-hole, display glitch band, or TV/HDMI overscan (tune live via Settings → Margins if needed).
- [ ] Verify GPU mode vs Lite mode (Lite mode uses ~15 MiB RSS when Mesa/OpenGL isn't needed).
- [ ] If the device has a hardware power key daemon, send `SIGUSR1` to sleep (`DPMS Off`) and `SIGUSR2` to wake (`DPMS On`).

---

## Troubleshooting

| Symptom | Fix |
| :--- | :--- |
| `0°` on all temperatures | Check `/sys/class/thermal/thermal_zone*/type` and add matching substrings to `[thermal]` prefixes. |
| Brightness slider does nothing or jumps to max | Check `backlight` name in `/sys/class/backlight/*`; if the panel has no backlight (HDMI), set `features.backlight = "off"`. |
| Touch inverted/rotated in Landscape Lite mode | Check `landscape_rotation` (`90` vs `270`) and verify the vendored `i-slint-backend-linuxkms` patch is active. |
| `DPMS` fails on multi-card systems | Set explicit `display.drm_card = "/dev/dri/card1"`. |
| Wi-Fi scan fails | Verify `ctrl_interface=DIR=/run/wpa_supplicant` in `wpa_supplicant-<iface>.conf` and check `network.wifi_iface`. |
