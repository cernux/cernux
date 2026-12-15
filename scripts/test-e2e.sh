#!/usr/bin/env bash
# GUI end-to-end tests (Linux) through tauri-driver + WebKitWebDriver, against the disposable
# test SSH server. Uses the release binary from `scripts/build-in-docker.sh linux`.
# Requirements: docker, the build image (docs/BUILDING.md), tauri-driver in .cache/cargo/bin
# (installed once with: cargo install tauri-driver --locked --version 2.1.0, inside the build container).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
APP="$ROOT/src-tauri/target/release/cernux"
DRIVER="$ROOT/.cache/cargo/bin/tauri-driver"
[ -x "$APP" ] || { echo "Build first: scripts/build-in-docker.sh linux" >&2; exit 2; }
[ -x "$DRIVER" ] || { echo "Missing $DRIVER (cargo install tauri-driver --locked --version 2.1.0 in the build container)" >&2; exit 2; }
OWNER_UID="$(stat -c %u "$ROOT")"
mkdir -p "$ROOT/.cache/it/keys"
docker build -q --network host -t sshclient-it-sshd "$ROOT/tests/sshd" >/dev/null
# The container's "tester" user gets the repository owner's uid: it can write the screenshots to
# .cache/e2e-out without that directory being world-writable.
docker build -q --network host --build-arg TESTER_UID="$OWNER_UID" -t sshclient-e2e "$ROOT/tests/e2e" >/dev/null
docker rm -f sshclient-it-sshd >/dev/null 2>&1 || true
docker run -d --rm --name sshclient-it-sshd --network host -v "$ROOT/.cache/it/keys:/keys:ro" sshclient-it-sshd >/dev/null
trap 'docker rm -f sshclient-it-sshd >/dev/null 2>&1 || true' EXIT
sleep 1
mkdir -p "$ROOT/.cache/e2e-out"
if [ "$(id -u)" = 0 ]; then chown "$OWNER_UID" "$ROOT/.cache/e2e-out"; fi
chmod 755 "$ROOT/.cache/e2e-out"
. "$ROOT/scripts/container-mounts.sh"
docker run --rm --network host -v "$ROOT:/work:ro" "${RO_MOUNTS[@]}" -v "$ROOT/.cache/e2e-out:/out" -e E2E_TRACE="${E2E_TRACE:-}" -e E2E_SHOTS="${E2E_SHOTS:-}" -e E2E_PERF="${E2E_PERF:-}" -e E2E_ONLY="${E2E_ONLY:-}" -e E2E_REPLICATE="${E2E_REPLICATE:-}" -e E2E_OUT=/out -e E2E_APP=/work/src-tauri/target/release/cernux sshclient-e2e \
  su tester -c 'cd /tmp && (Xvfb :99 -screen 0 1280x800x24 >/dev/null 2>&1 &) && sleep 1 && export DISPLAY=:99 WEBKIT_DISABLE_DMABUF_RENDERER=1 && eval "$(dbus-launch --sh-syntax)" && /work/tests/e2e/update-cert.sh /tmp/e2e-update && export SSL_CERT_FILE=/tmp/e2e-update/ca.pem CERNUX_UPDATE_URL=https://127.0.0.1:18443/latest.json E2E_UPDATE_DIR=/tmp/e2e-update && (/work/.cache/cargo/bin/tauri-driver --port 4444 >/tmp/driver.log 2>&1 &) && sleep 2 && E2E_TRACE="$E2E_TRACE" E2E_SHOTS="$E2E_SHOTS" E2E_PERF="$E2E_PERF" E2E_ONLY="$E2E_ONLY" E2E_REPLICATE="$E2E_REPLICATE" E2E_OUT=/out E2E_APP='"'"'/work/src-tauri/target/release/cernux'"'"' node /work/tests/e2e/run.mjs || { tail -20 /tmp/driver.log; exit 1; }'
