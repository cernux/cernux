# Reproducible build environment for SSH Client (Linux native + Windows cross-compile).
# macOS bundles cannot be produced here: they require Apple's SDK on macOS (see docs/BUILDING.md).
FROM rust:1-bookworm

ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update && apt-get install -y --no-install-recommends \
      libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev \
      libxdo-dev libssl-dev build-essential curl wget file pkg-config ca-certificates \
      xdg-utils patchelf \
      nsis lld llvm clang \
      openssh-client \
    && rm -rf /var/lib/apt/lists/*

# Node.js LTS from the official tarball (checksum verified).
ARG NODE_VERSION=24.22.3
RUN set -eux; \
    cd /tmp; \
    curl -fsSLO "https://nodejs.org/dist/v${NODE_VERSION}/node-v${NODE_VERSION}-linux-x64.tar.xz"; \
    curl -fsSLO "https://nodejs.org/dist/v${NODE_VERSION}/SHASUMS256.txt"; \
    grep " node-v${NODE_VERSION}-linux-x64.tar.xz\$" SHASUMS256.txt | sha256sum -c -; \
    tar -xJf "node-v${NODE_VERSION}-linux-x64.tar.xz" -C /usr/local --strip-components=1; \
    rm -f node-v* SHASUMS256.txt; node --version; npm --version

RUN rustup target add x86_64-pc-windows-msvc \
 && cargo install --locked cargo-xwin \
 && rm -rf /usr/local/cargo/registry

RUN chmod -R a+rwX /usr/local/cargo /usr/local/rustup
WORKDIR /work
