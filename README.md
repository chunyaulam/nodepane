# nodepane

English | [繁體中文](docs/README.zh.md)

Native Rust + Slint system dashboard & AMOLED bedside clock for headless/embedded Linux devices (phones, SBCs, mini-PCs). Configured via `config.toml` with automatic sysfs discovery, per-feature `ON`/`OFF`/`auto` toggles, and live on-device display margin tuning.

---

## Screenshots

### Dashboard & Lite Mode

<table>
  <tr>
    <th align="center">Dashboard (Portrait)</th>
    <th align="center">Lite Mode · htop TUI (Portrait)</th>
    <th align="center">Clock · Apple Watch Style (Portrait)</th>
  </tr>
  <tr>
    <td align="center"><img src="docs/screenshots/dashboard-portrait.png" alt="Dashboard Portrait" width="240" /></td>
    <td align="center"><img src="docs/screenshots/lite-htop-portrait.png" alt="Lite Mode htop TUI Portrait" width="240" /></td>
    <td align="center"><img src="docs/screenshots/clock-portrait-watch.png" alt="Portrait Stacked Clock" width="240" /></td>
  </tr>
</table>

<table>
  <tr>
    <th align="center">Dashboard (Landscape)</th>
    <th align="center">Settings (Landscape)</th>
  </tr>
  <tr>
    <td align="center"><img src="docs/screenshots/dashboard-landscape.png" alt="Dashboard Landscape" width="420" /></td>
    <td align="center"><img src="docs/screenshots/settings-landscape.png" alt="Settings Landscape" width="420" /></td>
  </tr>
</table>

### Night Clock (AMOLED StandBy Style)

<p align="center">
  <img src="docs/screenshots/clock-landscape-night.png" alt="Landscape Night Clock" width="620" />
</p>

---

## Build Options

`nodepane` supports three build workflows — pick whichever fits your machine. All three use the same `Cargo.toml` profiles:
- **`dev-fast`** (default for iteration): `opt-level = 0` for `nodepane`, `opt-level = 2` for deps, `lto = false`, incremental (`~7–11s` rebuilds with `mold`).
- **`release`** (final deployment): `opt-level = 3`, `lto = "thin"`, `strip = true`.

### Option A: Apple `container` (macOS Apple Silicon — recommended on Mac)

```bash
# 1. Build/start the persistent dev container (nodepane-dev, 6 CPU / 6G RAM, Debian 13 trixie arm64 + mold)
./scripts/dev-up.sh

# 2. Fast iteration build -> dist/nodepane-aarch64-linux
./scripts/build.sh

#    Or final optimized build
./scripts/build.sh --release
```

### Option B: Docker / Podman Container (macOS / Linux / CI)

Reuses the same [`Containerfile`](Containerfile) (`rust:1-trixie`, Debian 13 glibc `2.41`). Works for both `linux/arm64` and `linux/amd64`.

```bash
# 1. Build the image (change --platform to linux/amd64 for x86_64 targets)
docker build --platform linux/arm64 -t nodepane-dev:latest -f Containerfile .

# 2. Build with persistent named cache volumes (avoids re-downloading/recompiling deps)
mkdir -p dist
docker run --rm --platform linux/arm64 \
  -v "$(pwd):/workspace" \
  -v nodepane-cargo:/var/cache/nodepane/cargo \
  -v nodepane-target:/var/cache/nodepane/target \
  -w /workspace \
  nodepane-dev:latest \
  sh -c 'cargo build --profile dev-fast && cp /var/cache/nodepane/target/dev-fast/nodepane /workspace/dist/nodepane-aarch64-linux'

#    For final release build, replace `dev-fast` with `--release` / `release`:
#    sh -c 'cargo build --release && cp /var/cache/nodepane/target/release/nodepane /workspace/dist/nodepane-aarch64-linux'

#    Optional interactive shell:
docker run --rm -it --platform linux/arm64 \
  -v "$(pwd):/workspace" \
  -v nodepane-cargo:/var/cache/nodepane/cargo \
  -v nodepane-target:/var/cache/nodepane/target \
  -w /workspace \
  nodepane-dev:latest bash
```

*(For Podman, replace `docker` with `podman` and add `:Z` to the workspace bind mount on SELinux hosts.)*

> **ABI note:** If the target device runs an older Debian/Ubuntu release (e.g. Debian 12 `bookworm`, glibc `2.36`), change `FROM rust:1-trixie` to match the target's glibc version so the compiled binary links cleanly.

### Option C: Native / Local Linux Environment Build

Directly on a Linux host (Debian 13 / Ubuntu 24.04+, `arm64` or `x86_64`):

```bash
# 1. Install build dependencies (mold is optional but strongly recommended)
sudo apt-get update
sudo apt-get install -y --no-install-recommends \
  build-essential pkg-config mold curl ca-certificates \
  libdrm-dev libgbm-dev libinput-dev libudev-dev \
  libxkbcommon-dev libfontconfig1-dev \
  libegl-dev libgles-dev libseat-dev

# 2. Install Rust toolchain via rustup (if not already installed)
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
source "$HOME/.cargo/env"

# 3. Optional: enable mold linker for fast incremental builds (add to ~/.cargo/config.toml)
mkdir -p ~/.cargo
printf '[target.%s]\nrustflags = ["-C", "link-arg=-fuse-ld=mold"]\n' "$(rustc -vV | awk '/host:/ {print $2}')" >> ~/.cargo/config.toml

# 4. Build
cargo build --profile dev-fast   # output: target/dev-fast/nodepane
# or final release:
cargo build --release            # output: target/release/nodepane

# 5. Install locally
sudo install -m 755 target/release/nodepane /usr/local/bin/nodepane
sudo mkdir -p /etc/nodepane
sudo cp configs/sbc-hdmi-1080p.toml /etc/nodepane/config.toml
```

---

## Deploying to Target Devices

```bash
# Deploy to Samsung Galaxy S10 (pushes configs/s10-beyond1qlte.toml -> /etc/nodepane/config.toml)
./scripts/deploy-s10.sh            # dev-fast (default)
./scripts/deploy-s10.sh --release  # full release build
./scripts/deploy-s10.sh --no-build # upload existing dist/nodepane-aarch64-linux

# Deploy to any other Linux arm64 device
./scripts/deploy.sh \
  --host root@<ip> \
  --key ~/.ssh/id_ed25519_ant \
  --config configs/sbc-hdmi-1080p.toml \
  [--remote-bin /usr/local/bin/nodepane] \
  [--service nodepane.service] \
  [--release | --no-build]
```

## Documentation & Configs
- [`SKILL.md`](SKILL.md): Step-by-step guide for adapting NodePane to a new phone or SBC.
- [`configs/s10-beyond1qlte.toml`](configs/s10-beyond1qlte.toml): Samsung Galaxy S10 (`SM-G9730`) profile.
- [`configs/sbc-hdmi-1080p.toml`](configs/sbc-hdmi-1080p.toml): Generic SBC + 1080p HDMI monitor template.
- [`Containerfile`](Containerfile): Shared container definition for Apple `container` and Docker/Podman.

## Notes
- Supports external DisplayPort resolution switching (`Off / 720p / 1080p / 1440p / 4K`, default `1080p`, DSI-first DPMS) and an optional screensaver weather widget (`[weather]` in `config.toml`).
- In Apple `container`, `CARGO_HOME` and `CARGO_TARGET_DIR` live inside `/var/cache/nodepane/` on the container's local ext4 disk for fast incremental builds (not on VirtioFS), configured with the `mold` linker.
- Override container resources with `NODEPANE_CPUS` / `NODEPANE_MEMORY`.
- Rebuild the Apple container image with `./scripts/dev-up.sh --rebuild`.
