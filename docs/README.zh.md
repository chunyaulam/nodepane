# nodepane

[English](../README.md) | 繁體中文

原生 Rust + Slint 系統儀表板與 AMOLED 床頭時鐘，專為無桌面／嵌入式 Linux 裝置（舊手機、SBC、迷你主機）設計。透過 `config.toml` 設定，支援 sysfs 硬件自動偵測、各功能 `ON` / `OFF` / `auto` 三態開關，以及於裝置上即時微調顯示安全邊距（Margins）。

---

## 截圖預覽

### 儀表板與 Lite 模式

<table>
  <tr>
    <th align="center">儀表板（直向）</th>
    <th align="center">Lite 模式 · htop TUI（直向）</th>
    <th align="center">時鐘 · Apple Watch 風格（直向）</th>
  </tr>
  <tr>
    <td align="center"><img src="screenshots/dashboard-portrait.png" alt="Dashboard Portrait" width="240" /></td>
    <td align="center"><img src="screenshots/lite-htop-portrait.png" alt="Lite Mode htop TUI Portrait" width="240" /></td>
    <td align="center"><img src="screenshots/clock-portrait-watch.png" alt="Portrait Stacked Clock" width="240" /></td>
  </tr>
</table>

<table>
  <tr>
    <th align="center">儀表板（橫向）</th>
    <th align="center">設定畫面（橫向）</th>
  </tr>
  <tr>
    <td align="center"><img src="screenshots/dashboard-landscape.png" alt="Dashboard Landscape" width="420" /></td>
    <td align="center"><img src="screenshots/settings-landscape.png" alt="Settings Landscape" width="420" /></td>
  </tr>
</table>

### 夜間時鐘（AMOLED StandBy 風格）

<p align="center">
  <img src="screenshots/clock-landscape-night.png" alt="Landscape Night Clock" width="620" />
</p>

---

## 編譯方式

`nodepane` 支援三種編譯流程，可按你的開發機環境選擇。三種方式共用同一組 `Cargo.toml` build profiles：
- **`dev-fast`**（日常開發預設）：`nodepane` 本體 `opt-level = 0`、依賴庫 `opt-level = 2`、關閉 LTO、啟用 incremental（配合 `mold` 重編約 `~7–11s`）。
- **`release`**（最終部署用）：`opt-level = 3`、`lto = "thin"`、`strip = true`。

### 方案 A：Apple `container`（macOS Apple Silicon — Mac 首選）

```bash
# 1. 建立並啟動常駐開發容器（nodepane-dev，6 CPU / 6G RAM，Debian 13 trixie arm64 + mold）
./scripts/dev-up.sh

# 2. 快速增量編譯 -> dist/nodepane-aarch64-linux
./scripts/build.sh

#    或編譯最終完整最佳化版本
./scripts/build.sh --release
```

### 方案 B：Docker / Podman 容器（macOS / Linux / CI）

直接重用同一個 [`Containerfile`](../Containerfile)（`rust:1-trixie`，Debian 13 glibc `2.41`），同時支援 `linux/arm64` 與 `linux/amd64`。

```bash
# 1. 建立映像檔（x86_64 目標請將 --platform 改為 linux/amd64）
docker build --platform linux/arm64 -t nodepane-dev:latest -f Containerfile .

# 2. 使用 persistent named cache volumes 編譯（避免重複下載／重編依賴）
mkdir -p dist
docker run --rm --platform linux/arm64 \
  -v "$(pwd):/workspace" \
  -v nodepane-cargo:/var/cache/nodepane/cargo \
  -v nodepane-target:/var/cache/nodepane/target \
  -w /workspace \
  nodepane-dev:latest \
  sh -c 'cargo build --profile dev-fast && cp /var/cache/nodepane/target/dev-fast/nodepane /workspace/dist/nodepane-aarch64-linux'

#    若要編譯最終 release 版，請將 `dev-fast` 改為 `--release` / `release`：
#    sh -c 'cargo build --release && cp /var/cache/nodepane/target/release/nodepane /workspace/dist/nodepane-aarch64-linux'

#    可選：進入互動式 shell
docker run --rm -it --platform linux/arm64 \
  -v "$(pwd):/workspace" \
  -v nodepane-cargo:/var/cache/nodepane/cargo \
  -v nodepane-target:/var/cache/nodepane/target \
  -w /workspace \
  nodepane-dev:latest bash
```

*（如使用 Podman，將 `docker` 換成 `podman`；若主機啟用 SELinux，請在 workspace mount 加上 `:Z`。）*

> **ABI 注意：** 若目標裝置使用較舊嘅 Debian / Ubuntu（例如 Debian 12 `bookworm`，glibc `2.36`），請將 `Containerfile` 中的 `FROM rust:1-trixie` 改成對應版本，以確保編譯後嘅 binary 可以正常連結。

### 方案 C：本機 Linux 環境直接編譯

直接於 Linux 主機（Debian 13 / Ubuntu 24.04+，`arm64` 或 `x86_64`）上編譯：

```bash
# 1. 安裝編譯依賴（mold 為可選，但強烈建議安裝以加速 link）
sudo apt-get update
sudo apt-get install -y --no-install-recommends \
  build-essential pkg-config mold curl ca-certificates \
  libdrm-dev libgbm-dev libinput-dev libudev-dev \
  libxkbcommon-dev libfontconfig1-dev \
  libegl-dev libgles-dev libseat-dev

# 2. 透過 rustup 安裝 Rust 工具鏈（如未安裝）
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
source "$HOME/.cargo/env"

# 3. 可選：於 ~/.cargo/config.toml 啟用 mold linker
mkdir -p ~/.cargo
printf '[target.%s]\nrustflags = ["-C", "link-arg=-fuse-ld=mold"]\n' "$(rustc -vV | awk '/host:/ {print $2}')" >> ~/.cargo/config.toml

# 4. 編譯
cargo build --profile dev-fast   # 輸出：target/dev-fast/nodepane
# 或最終 release 版：
cargo build --release            # 輸出：target/release/nodepane

# 5. 本機安裝與設定
sudo install -m 755 target/release/nodepane /usr/local/bin/nodepane
sudo mkdir -p /etc/nodepane
sudo cp configs/sbc-hdmi-1080p.toml /etc/nodepane/config.toml
```

---

## 部署至目標裝置

```bash
# 部署至 Samsung Galaxy S10（會自動上傳 configs/s10-beyond1qlte.toml -> /etc/nodepane/config.toml）
./scripts/deploy-s10.sh            # dev-fast（預設）
./scripts/deploy-s10.sh --release  # 完整 release 編譯
./scripts/deploy-s10.sh --no-build # 直接上傳現有 dist/nodepane-aarch64-linux

# 部署至其他 Linux arm64 裝置
./scripts/deploy.sh \
  --host root@<ip> \
  --key ~/.ssh/id_ed25519_ant \
  --config configs/sbc-hdmi-1080p.toml \
  [--remote-bin /usr/local/bin/nodepane] \
  [--service nodepane.service] \
  [--release | --no-build]
```

## 文件與設定範本

- [`SKILL.md`](../SKILL.md)：適配新手機／SBC 嘅完整步驟指南（探測硬件、寫 config、開關功能、即時邊距微調、systemd、排錯）。
- [`configs/s10-beyond1qlte.toml`](../configs/s10-beyond1qlte.toml)：Samsung Galaxy S10（`SM-G9730`）設定檔。
- [`configs/sbc-hdmi-1080p.toml`](../configs/sbc-hdmi-1080p.toml)：通用 SBC + 1080p HDMI 螢幕設定範本。
- [`Containerfile`](../Containerfile)：Apple `container` 與 Docker/Podman 共用嘅容器定義檔。

## 備註

- 在 Apple `container` 模式下，`CARGO_HOME` 與 `CARGO_TARGET_DIR` 位於容器內置 ext4（`/var/cache/nodepane/`），避免 VirtioFS 拖慢編譯，並預設啟用 `mold` linker。
- 可透過環境變數 `NODEPANE_CPUS` / `NODEPANE_MEMORY` 覆寫容器資源配置。
- 如需重建 Apple container 映像檔，可執行 `./scripts/dev-up.sh --rebuild`。
