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
# --network host: this host has no bridge network. .git and scripts/ are read-only inside the
# containers (the generators write only icons, installer bitmaps, brand/ and .cache/).
RO_MOUNTS=(-v "$ROOT/scripts:/work/scripts:ro")
if [ -e "$ROOT/.git" ]; then RO_MOUNTS+=(-v "$ROOT/.git:/work/.git:ro"); fi

echo "== bundle icons (resvg)"
docker run --rm --network host -u "$OWNER" -v "$ROOT:/work" "${RO_MOUNTS[@]}" -w /work/src-tauri \
  -e HOME=/work/.cache/home -e CARGO_HOME=/work/.cache/cargo -e BRAND_OUT=/work/src-tauri/icons \
  ssh-client-build:local cargo test --locked --quiet --lib brand_assets::generate_bundle_icons -- --ignored

echo "== installer bitmaps and social preview (librsvg + Liberation Sans)"
mkdir -p "$ROOT/.cache/brand-preview"
# Same pinned Debian image as tests/e2e and tests/sshd.
docker run --rm --network host -v "$ROOT:/work" "${RO_MOUNTS[@]}" -e OWNER="$OWNER" \
  debian:bookworm-slim@sha256:e67eeead736ff7bbe258ef088bff683635c561b1fcfefad0806c1df4ab49ce0e bash -c '
  apt-get update -qq >/dev/null &&
  apt-get install -y -qq --no-install-recommends librsvg2-bin fonts-liberation2 imagemagick >/dev/null &&
  bash /work/scripts/brand-compose.sh'
ls -l "$ROOT/src-tauri/icons" "$ROOT/src-tauri/installer"
