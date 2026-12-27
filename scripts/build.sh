#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
CONTAINER_NAME="nodepane-dev"
BIN_NAME="nodepane"
OUT_BIN="$ROOT_DIR/dist/nodepane-aarch64-linux"

PROFILE="dev-fast"
if [[ "${1:-}" == "--release" ]]; then
    PROFILE="release"
fi

if ! container ls | awk '{print $1}' | grep -qx "$CONTAINER_NAME"; then
    "$ROOT_DIR/scripts/dev-up.sh"
fi

mkdir -p "$ROOT_DIR/dist"

echo "==> Building $BIN_NAME (profile=$PROFILE) inside $CONTAINER_NAME..."
if [[ "$PROFILE" == "release" ]]; then
    container exec -w /workspace "$CONTAINER_NAME" sh -c "cargo build --release && cp /var/cache/nodepane/target/release/$BIN_NAME /workspace/dist/nodepane-aarch64-linux"
else
    container exec -w /workspace "$CONTAINER_NAME" sh -c "cargo build --profile $PROFILE && cp /var/cache/nodepane/target/$PROFILE/$BIN_NAME /workspace/dist/nodepane-aarch64-linux"
fi
ls -lh "$OUT_BIN"
