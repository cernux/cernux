#!/usr/bin/env bash
# Build installers inside the reproducible build container.
#   scripts/build-in-docker.sh [all]     -> bump version once, Linux + Windows, release/ + SHA256SUMS.txt
#   scripts/build-in-docker.sh linux     -> deb, rpm, AppImage
#   scripts/build-in-docker.sh windows   -> NSIS installer (cross-compiled, x86_64-pc-windows-msvc)
# Every build bumps the patch version (scripts/bump-version.sh) unless NO_BUMP=1.
# macOS bundles require macOS (see docs/BUILDING.md).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
TARGET="${1:-all}"
if [ "$TARGET" = all ]; then
  VERSION="$([ "${NO_BUMP:-0}" = 1 ] && sed -n 's/^version = "\(.*\)"$/\1/p' "$ROOT/src-tauri/Cargo.toml" | head -1 || "$ROOT/scripts/bump-version.sh")"
  echo "Building version $VERSION"
  NO_BUMP=1 "$0" linux
  NO_BUMP=1 "$0" windows
  rm -rf "$ROOT/release" && mkdir -p "$ROOT/release"
  cp "$ROOT"/src-tauri/target/release/bundle/deb/*"_${VERSION}_"*.deb \
     "$ROOT"/src-tauri/target/release/bundle/rpm/*"-${VERSION}-"*.rpm \
     "$ROOT"/src-tauri/target/release/bundle/appimage/*"_${VERSION}_"*.AppImage \
     "$ROOT"/src-tauri/target/x86_64-pc-windows-msvc/release/bundle/nsis/*"_${VERSION}_"*.exe "$ROOT/release/"
  (cd "$ROOT/release" && sha256sum * > SHA256SUMS.txt && cat SHA256SUMS.txt)
  exit 0
fi
if [ "${NO_BUMP:-0}" != 1 ]; then
  echo "Building version $("$ROOT/scripts/bump-version.sh")"
fi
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
# Drop stale copies of this crate and packages of older versions (dependencies are kept).
[ -n "${NO_PRUNE:-}" ] || "$ROOT/scripts/prune-build-cache.sh" || true
