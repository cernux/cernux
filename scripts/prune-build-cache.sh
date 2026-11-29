#!/usr/bin/env bash
# Frees disk space used by old builds of THIS project without touching dependencies (no full
# rebuild afterwards, unlike `cargo clean`):
#  * target/*/build/cernux/<hash>: keeps the folders of the most recent build (within 3 h
#    of the newest one) per profile; older ones are only stale copies of this crate.
#  * everything built under the former crate name "ssh-client" (before the rename to Cernux).
#  * target/*/bundle: keeps only the packages of the current version.
# Usage: scripts/prune-build-cache.sh [--dry-run]
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
T="$ROOT/src-tauri/target"
DRY=0; [ "${1:-}" = "--dry-run" ] && DRY=1
VERSION="$(sed -n 's/^ *"version": *"\([^"]*\)".*/\1/p' "$ROOT/package.json" | head -1)"
before=$(du -sb "$T" 2>/dev/null | cut -f1 || echo 0)
rm_path() { if [ $DRY = 1 ]; then echo "would remove: $1"; else rm -rf -- "$1"; fi; }

# Former crate name: build folders, binaries and library artefacts.
for p in "$T"/build/ssh-client "$T"/*/build/ssh-client "$T"/*/*/build/ssh-client "$T"/debug/ssh-client "$T"/release/ssh-client "$T"/*/release/ssh-client.exe "$T"/*/release/ssh-client; do
  [ -e "$p" ] && rm_path "$p"
done
while IFS= read -r f; do rm_path "$f"; done < <(find "$T" -path '*/deps/*' \( -name '*ssh_client*' -o -name 'ssh-client*' \) 2>/dev/null)
while IFS= read -r f; do rm_path "$f"; done < <(find "$T" -maxdepth 4 -path '*/.fingerprint/ssh-client-*' -prune 2>/dev/null)

for dir in "$T"/debug/build/cernux "$T"/release/build/cernux "$T"/*/release/build/cernux "$T"/*/debug/build/cernux; do
  [ -d "$dir" ] || continue
  newest=$(find "$dir" -mindepth 1 -maxdepth 1 -type d -printf '%T@\n' | sort -n | tail -1)
  [ -n "$newest" ] || continue
  limit=$(awk -v n="$newest" 'BEGIN{printf "%d", n - 3*3600}')
  while IFS= read -r line; do
    ts=${line%% *}; path=${line#* }
    if [ "${ts%.*}" -lt "$limit" ]; then rm_path "$path"; fi
  done < <(find "$dir" -mindepth 1 -maxdepth 1 -type d -printf '%T@ %p\n')
done

for b in "$T"/release/bundle "$T"/*/release/bundle; do
  [ -d "$b" ] || continue
  while IFS= read -r f; do
    case "$f" in *"$VERSION"*) ;; *) rm_path "$f" ;; esac
  done < <(find "$b" -mindepth 2 -maxdepth 2 \( -name '*.deb' -o -name '*.rpm' -o -name '*.AppImage' -o -name '*.exe' -o -name '*.msi' -o -name '*.dmg' -o -name 'Cernux_*' -o -name 'Cernux-*' -o -name 'SSH Client_*' -o -name 'SSH Client-*' \))
done

after=$(du -sb "$T" 2>/dev/null | cut -f1 || echo 0)
[ $DRY = 1 ] || echo "Freed $(( (before - after) / 1024 / 1024 )) MiB (target now $(( after / 1024 / 1024 )) MiB)."
