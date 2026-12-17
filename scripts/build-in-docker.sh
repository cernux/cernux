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
# npm ci --ignore-scripts: no dependency needs an install script on Linux (only fsevents, macOS,
# has one). `-- -- --locked`: npm consumes the first `--`, tauri passes what follows the second
# one to cargo build, which then refuses to change Cargo.lock.
case "$TARGET" in
  # The AppImage: its programs by checksum (scripts/appimage.sh); older ones go, one is checked.
  linux)   IMAGE=ssh-client-build:local
           CMD='npm ci --ignore-scripts && LDAI_RUNTIME_FILE="$(scripts/appimage.sh tools)" && export LDAI_RUNTIME_FILE && rm -f src-tauri/target/release/bundle/appimage/*.AppImage && npm run tauri build -- -- --locked && scripts/appimage.sh check src-tauri/target/release/bundle/appimage/*.AppImage' ;;
  windows) IMAGE=ssh-client-build-win:local; CMD="npm ci --ignore-scripts && npm run tauri build -- --runner cargo-xwin --target x86_64-pc-windows-msvc -- --locked" ;;
  *) echo "usage: $0 linux|windows" >&2; exit 2 ;;
esac
# --network host: this host has no bridge network (npm and cargo download into .cache/).
# The repository is mounted read-write for the build outputs, with what a malicious build.rs or
# npm script must not change or read protected on top (container-mounts.sh).
# The project's cargo bin directory comes LAST in PATH: a binary dropped there by a build cannot
# shadow cargo, rustc, node or cargo-xwin.
. "$ROOT/scripts/container-mounts.sh"
docker run --rm --network host -u "$OWNER" -v "$ROOT:/work" "${RO_MOUNTS[@]}" -w /work \
  -e HOME=/work/.cache/home -e CARGO_HOME=/work/.cache/cargo -e npm_config_cache=/work/.cache/npm \
  -e XWIN_CACHE_DIR=/work/.cache/xwin -e APPIMAGE_EXTRACT_AND_RUN=1 \
  -e PATH=/usr/local/cargo/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin:/work/.cache/cargo/bin \
  "$IMAGE" bash -c "$CMD"
# Drop stale copies of this crate and packages of older versions (dependencies are kept).
[ -n "${NO_PRUNE:-}" ] || "$ROOT/scripts/prune-build-cache.sh" || true
