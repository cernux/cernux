#!/usr/bin/env bash
# Cernux's KeePassXC connector against a real KeePassXC (Debian 12's 2.7.4) with two open databases
# that have the same server, in a disposable container without network.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OWNER_UID="$(stat -c %u "$ROOT")"
. "$ROOT/scripts/container-mounts.sh"
# The test program (unit tests), as built in the project's build image.
BIN="$(docker run --rm --network host -u "$(stat -c %u:%g "$ROOT")" -v "$ROOT:/work" "${RO_MOUNTS[@]}" -w /work/src-tauri \
  -e HOME=/work/.cache/home -e CARGO_HOME=/work/.cache/cargo ssh-client-build:local \
  cargo test --locked --lib --no-run 2>&1 | sed -n 's/.*(\(target[^)]*\)).*/\1/p' | tail -1)"
[ -n "$BIN" ] || { echo "The tests did not compile." >&2; exit 1; }
docker build -q --network host --build-arg TESTER_UID="$OWNER_UID" -t cernux-keepassxc-test "$ROOT/tests/keepassxc" >/dev/null
docker run --rm --network none --shm-size 256m --user tester -e HOME=/home/tester -v "$ROOT:/work:ro" "${RO_MOUNTS[@]}" \
  -e TEST_BIN="/work/src-tauri/$BIN" cernux-keepassxc-test dbus-run-session xvfb-run -a bash /work/tests/keepassxc/run.sh
