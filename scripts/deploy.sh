#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
HOST=""
SSH_KEY="${NODEPANE_SSH_KEY:-$HOME/.ssh/id_ed25519_ant}"
CONFIG_FILE=""
REMOTE_BIN="/usr/local/bin/nodepane"
REMOTE_SVC="nodepane.service"
REMOTE_CFG="/etc/nodepane/config.toml"
DO_BUILD=1
BUILD_ARGS=()

while [[ $# -gt 0 ]]; do
    case "$1" in
        --host)       HOST="$2"; shift 2 ;;
        --key)        SSH_KEY="$2"; shift 2 ;;
        --config)     CONFIG_FILE="$2"; shift 2 ;;
        --remote-bin) REMOTE_BIN="$2"; shift 2 ;;
        --service)    REMOTE_SVC="$2"; shift 2 ;;
        --remote-cfg) REMOTE_CFG="$2"; shift 2 ;;
        --no-build)   DO_BUILD=0; shift ;;
        --release)    BUILD_ARGS+=("--release"); shift ;;
        -h|--help)
            echo "Usage: $0 --host user@ip [--key path] [--config file.toml] [--remote-bin path] [--service name] [--release] [--no-build]"
            exit 0
            ;;
        *) echo "Unknown flag: $1" >&2; exit 2 ;;
    esac
done

if [[ -z "$HOST" ]]; then
    echo "ERROR: --host user@ip is required" >&2
    exit 2
fi

LOCAL_BIN="$ROOT_DIR/dist/nodepane-aarch64-linux"
if [[ "$DO_BUILD" -eq 1 ]]; then
    "$ROOT_DIR/scripts/build.sh" ${BUILD_ARGS[@]+"${BUILD_ARGS[@]}"}
fi

if [[ -n "$CONFIG_FILE" ]]; then
    if [[ ! -f "$CONFIG_FILE" ]]; then
        echo "ERROR: config file not found: $CONFIG_FILE" >&2
        exit 2
    fi
    echo "==> Uploading config $CONFIG_FILE -> $HOST:$REMOTE_CFG..."
    ssh -i "$SSH_KEY" "$HOST" "mkdir -p '$(dirname "$REMOTE_CFG")'"
    scp -i "$SSH_KEY" "$CONFIG_FILE" "$HOST:$REMOTE_CFG"
fi

echo "==> Uploading $LOCAL_BIN -> $HOST:$REMOTE_BIN..."
scp -i "$SSH_KEY" "$LOCAL_BIN" "$HOST:/tmp/nodepane.new"

echo "==> Installing and restarting $REMOTE_SVC..."
ssh -i "$SSH_KEY" "$HOST" "
set -eu
install -m 755 /tmp/nodepane.new '$REMOTE_BIN'
rm -f /tmp/nodepane.new
if ldd '$REMOTE_BIN' | grep -q 'not found'; then
    echo 'ERROR: missing shared library:' >&2
    ldd '$REMOTE_BIN' | grep 'not found' >&2
    exit 1
fi
systemctl restart '$REMOTE_SVC'
sleep 2
systemctl is-active '$REMOTE_SVC'
journalctl -u '$REMOTE_SVC' -n 12 --no-pager
"
