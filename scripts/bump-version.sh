#!/usr/bin/env bash
# Bump the application version everywhere it is declared, consistently.
#   scripts/bump-version.sh            -> patch (0.1.0 -> 0.1.1)
#   scripts/bump-version.sh minor|major|X.Y.Z
# Also turns the "## Unreleased" CHANGELOG section into "## X.Y.Z — YYYY-MM-DD".
# Prints the new version. Does not commit.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
# Versions are only ever plain X.Y.Z (digits and dots): they are interpolated into sed scripts.
is_version() { [[ $1 =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; }
CUR="$(sed -n 's/^version = "\([0-9]*\.[0-9]*\.[0-9]*\)"$/\1/p' src-tauri/Cargo.toml | head -1)"
is_version "$CUR" || { echo "cannot read current version" >&2; exit 1; }
IFS=. read -r MA MI PA <<<"$CUR"
case "${1:-patch}" in
  patch) NEW="$MA.$MI.$((10#$PA + 1))" ;;
  minor) NEW="$MA.$((10#$MI + 1)).0" ;;
  major) NEW="$((10#$MA + 1)).0.0" ;;
  *) NEW="$1" ;;
esac
is_version "$NEW" || { echo "usage: $0 [patch|minor|major|X.Y.Z]" >&2; exit 2; }
# Cargo.toml: first `version =` line ([package]).
sed -i "0,/^version = \"$CUR\"\$/s//version = \"$NEW\"/" src-tauri/Cargo.toml
# Cargo.lock: the entry of this package.
awk -v new="$NEW" '{ if (prev == "name = \"cernux\"" && $0 ~ /^version = /) { print "version = \"" new "\""; } else print; prev = $0 }' \
  src-tauri/Cargo.lock > src-tauri/Cargo.lock.tmp && mv src-tauri/Cargo.lock.tmp src-tauri/Cargo.lock
# tauri.conf.json and package.json: top-level "version".
sed -i "0,/\"version\": \"$CUR\"/s//\"version\": \"$NEW\"/" src-tauri/tauri.conf.json package.json
# package-lock.json: the two root entries (top level and packages[""]).
sed -i "0,/\"version\": \"$CUR\"/s//\"version\": \"$NEW\"/" package-lock.json
sed -i "0,/\"version\": \"$CUR\"/s//\"version\": \"$NEW\"/" package-lock.json
if grep -q '^## Unreleased' CHANGELOG.md; then
  sed -i "0,/^## Unreleased\$/s//## Unreleased\n\n## $NEW — $(date -u +%Y-%m-%d)/" CHANGELOG.md
fi
# sed -i / mv create new files: give them back to the project owner (e.g. when run as root).
OWNER="$(stat -c %u "$ROOT"):$(stat -c %g "$ROOT")"
chown "$OWNER" src-tauri/Cargo.toml src-tauri/Cargo.lock src-tauri/tauri.conf.json package.json package-lock.json CHANGELOG.md 2>/dev/null || true
for f in src-tauri/Cargo.toml src-tauri/tauri.conf.json package.json; do
  grep -q "\"$NEW\"" "$f" || { echo "version not updated in $f" >&2; exit 1; }
done
echo "$NEW"
