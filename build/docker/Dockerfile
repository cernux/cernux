# Reproducible build environment for Cernux (Linux native + Windows cross-compile).
# macOS bundles cannot be produced here: they require Apple's SDK on macOS (see docs/BUILDING.md).
# Base image pinned by digest; the tag is for readability (Dependabot proposes updates). The rust
# image is based on buildpack-deps, which already ships curl, wget, git, openssh-client, xz-utils
# and libssl-dev; the list below only names what the build itself needs.
FROM rust:1.100.1-bookworm@sha256:ee8a3230f0354f37138a93947f3e75893448215e160623e125340aa2da114b1d

ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update && apt-get install -y --no-install-recommends \
      libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev \
      libxdo-dev build-essential curl file pkg-config ca-certificates \
      xdg-utils patchelf \
      nsis lld llvm clang \
    && rm -rf /var/lib/apt/lists/*

# Node.js LTS from the official tarball. Its SHA-256 is pinned here (copied from the release's
# GPG-signed SHASUMS256.txt, checked against the Node.js release keys) rather than trusting a
# checksum file downloaded from the same server at build time. Update both ARGs together.
ARG NODE_VERSION=26.15.1
ARG NODE_SHA256=382e7f8a496c242fcfa2063d23d7904cb5b0629a6cb059e26548f047511e41ae
RUN set -eux; \
    cd /tmp; \
    curl -fsSLO "https://nodejs.org/dist/v${NODE_VERSION}/node-v${NODE_VERSION}-linux-x64.tar.xz"; \
    echo "${NODE_SHA256}  node-v${NODE_VERSION}-linux-x64.tar.xz" | sha256sum -c -; \
    tar -xJf "node-v${NODE_VERSION}-linux-x64.tar.xz" -C /usr/local --strip-components=1; \
    rm -f node-v*; node --version; npm --version

ARG CARGO_XWIN_VERSION=0.25.0
RUN rustup target add x86_64-pc-windows-msvc \
 && cargo install --locked --version "${CARGO_XWIN_VERSION}" cargo-xwin \
 && rm -rf /usr/local/cargo/registry

RUN chmod -R a+rwX /usr/local/cargo /usr/local/rustup
WORKDIR /work
