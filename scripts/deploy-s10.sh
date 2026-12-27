#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
exec "$ROOT_DIR/scripts/deploy.sh" \
    --host "${S10_HOST:-root@192.168.2.24}" \
    --key "${S10_KEY:-$HOME/.ssh/id_ed25519_ant}" \
    --config "$ROOT_DIR/configs/s10-beyond1qlte.toml" \
    --remote-bin "/usr/local/bin/s10-dashboard" \
    --service "s10-dashboard.service" \
    "$@"
