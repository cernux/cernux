#!/usr/bin/env bash
# Build installers inside the reproducible build container.
#   scripts/build-in-docker.sh linux     -> deb, rpm, AppImage
#   scripts/build-in-docker.sh windows   -> NSIS installer (cross-compiled, x86_64-pc-windows-msvc)
# macOS bundles require macOS (see docs/BUILDING.md).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
TARGET="${1:-linux}"
OWNER="$(stat -c %u "$ROOT"):$(stat -c %g "$ROOT")"
mkdir -p "$ROOT/.cache/home" "$ROOT/.cache/cargo"
case "$TARGET" in
  linux)   IMAGE=ssh-client-build:local; CMD="npm ci && npm run tauri build" ;;
  windows) IMAGE=ssh-client-build-win:local; CMD="npm ci && npm run tauri build -- --runner cargo-xwin --target x86_64-pc-windows-msvc" ;;
  *) echo "usage: $0 linux|windows" >&2; exit 2 ;;
esac
docker run --rm --network host -u "$OWNER" -v "$ROOT:/work" -w /work \
  -e HOME=/work/.cache/home -e CARGO_HOME=/work/.cache/cargo -e npm_config_cache=/work/.cache/npm \
  -e XWIN_CACHE_DIR=/work/.cache/xwin -e APPIMAGE_EXTRACT_AND_RUN=1 \
  -e PATH=/work/.cache/cargo/bin:/usr/local/cargo/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin \
  "$IMAGE" bash -c "$CMD"
