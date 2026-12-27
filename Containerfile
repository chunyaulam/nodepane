FROM rust:1-trixie

ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update && apt-get install -y --no-install-recommends \
    build-essential pkg-config mold \
    libdrm-dev libgbm-dev libinput-dev libudev-dev \
    libxkbcommon-dev libfontconfig1-dev \
    libegl-dev libgles-dev libseat-dev \
    && rm -rf /var/lib/apt/lists/*

# Keep cargo registry & build target on container-local ext4 (much faster than VirtioFS)
RUN mkdir -p /var/cache/nodepane/cargo /var/cache/nodepane/target && \
    printf '[target.aarch64-unknown-linux-gnu]\nrustflags = ["-C", "link-arg=-fuse-ld=mold"]\n' > /var/cache/nodepane/cargo/config.toml
ENV CARGO_HOME=/var/cache/nodepane/cargo
ENV CARGO_TARGET_DIR=/var/cache/nodepane/target

WORKDIR /workspace
CMD ["sleep", "infinity"]
