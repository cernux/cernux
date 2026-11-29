#!/usr/bin/env bash
# Regenerates public/licenses/THIRD-PARTY.txt (license notices of the Rust crates and npm
# packages shipped in the release; logic in gen-third-party-notices.mjs). Re-run after any
# dependency change and commit the result; never edit the generated file by hand.
# Runs in the build image with the project's cargo cache, offline (crate sources come from
# .cache/cargo, filled by any build; only crates missing there are fetched, at their locked
# versions). node_modules must be installed (any build does it).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OWNER="$(stat -c %u "$ROOT"):$(stat -c %g "$ROOT")"
[ -f "$ROOT/node_modules/react/package.json" ] || { echo "Install node_modules first (scripts/build-in-docker.sh linux, or npm ci in the build image)" >&2; exit 2; }
mkdir -p "$ROOT/.cache/home" "$ROOT/.cache/cargo" "$ROOT/public/licenses"
# --network host: this host has no bridge network (only used if crates must be fetched).
# .git and scripts/ are read-only inside, as in build-in-docker.sh.
RO_MOUNTS=(-v "$ROOT/scripts:/work/scripts:ro")
if [ -e "$ROOT/.git" ]; then RO_MOUNTS+=(-v "$ROOT/.git:/work/.git:ro"); fi
docker run --rm --network host -u "$OWNER" -v "$ROOT:/work" "${RO_MOUNTS[@]}" -w /work \
  -e HOME=/work/.cache/home -e CARGO_HOME=/work/.cache/cargo \
  ssh-client-build:local node scripts/gen-third-party-notices.mjs
