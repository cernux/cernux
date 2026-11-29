#!/usr/bin/env bash
# Regenerates the distribution assets of the official Cernux identity (DECISIONS D35) from the
# brand kit in brand/ (never edit the generated files by hand):
#   * src-tauri/icons/  bundle icons (PNG, ICO, ICNS) in the official palette; sizes up to ~90 px
#                       with the optical stroke weight of brand.rs, .icns inside Apple's margin;
#   * src-tauri/installer/  NSIS sidebar/header and WiX (MSI) banner/dialog bitmaps;
#   * brand/cernux-social-preview.png  GitHub social preview (1280x640).
# The installers and shortcuts always keep these official assets; only the running app recolours
# its icons with the theme. Runs in containers: the build image (Rust renderer, resvg) and a
# throwaway Debian container with librsvg and Liberation Sans (metric-compatible with the
# logo's Arial) for the images with text.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OWNER="$(stat -c %u "$ROOT"):$(stat -c %g "$ROOT")"
mkdir -p "$ROOT/.cache/home" "$ROOT/.cache/cargo" "$ROOT/src-tauri/installer"

echo "== bundle icons (resvg)"
docker run --rm --network host -u "$OWNER" -v "$ROOT:/work" -w /work/src-tauri \
  -e HOME=/work/.cache/home -e CARGO_HOME=/work/.cache/cargo -e BRAND_OUT=/work/src-tauri/icons \
  ssh-client-build:local cargo test --quiet --lib brand_assets::generate_bundle_icons -- --ignored

echo "== installer bitmaps and social preview (librsvg + Liberation Sans)"
mkdir -p "$ROOT/.cache/brand-preview"
docker run --rm --network host -v "$ROOT:/work" -e OWNER="$OWNER" debian:bookworm-slim bash -c '
  apt-get update -qq >/dev/null &&
  apt-get install -y -qq --no-install-recommends librsvg2-bin fonts-liberation2 imagemagick >/dev/null &&
  bash /work/scripts/brand-compose.sh'
ls -l "$ROOT/src-tauri/icons" "$ROOT/src-tauri/installer"
