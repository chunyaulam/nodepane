#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
IMAGE_NAME="nodepane-dev:latest"
CONTAINER_NAME="nodepane-dev"
CPUS="${NODEPANE_CPUS:-6}"
MEMORY="${NODEPANE_MEMORY:-6G}"

REBUILD=0
if [[ "${1:-}" == "--rebuild" ]]; then
    REBUILD=1
fi

if [[ "$REBUILD" -eq 1 ]] || ! container image ls | awk '{print $1":"$2}' | grep -qx "$IMAGE_NAME"; then
    echo "==> Building image $IMAGE_NAME (linux/arm64, cpus=$CPUS, mem=$MEMORY)..."
    container build --arch arm64 -c "$CPUS" -m "$MEMORY" -t "$IMAGE_NAME" -f "$ROOT_DIR/Containerfile" "$ROOT_DIR"
fi

if [[ "$REBUILD" -eq 1 ]]; then
    container stop "$CONTAINER_NAME" >/dev/null 2>&1 || true
    container rm "$CONTAINER_NAME" >/dev/null 2>&1 || true
fi

if container ls -a | awk '{print $1}' | grep -qx "$CONTAINER_NAME"; then
    STATE="$(container ls -a | awk -v n="$CONTAINER_NAME" '$1==n {print $4}')"
    if [[ "$STATE" != "running" ]]; then
        echo "==> Starting existing container $CONTAINER_NAME..."
        container start "$CONTAINER_NAME"
    else
        echo "==> Container $CONTAINER_NAME is already running."
    fi
else
    echo "==> Creating and starting container $CONTAINER_NAME..."
    container run -d \
        --init \
        --name "$CONTAINER_NAME" \
        -c "$CPUS" \
        -m "$MEMORY" \
        -v "$ROOT_DIR:/workspace" \
        -w /workspace \
        "$IMAGE_NAME" \
        sleep infinity
fi

echo "==> Ready:"
container exec "$CONTAINER_NAME" sh -c 'rustc --version && cargo --version && ldd --version | head -n 1'
