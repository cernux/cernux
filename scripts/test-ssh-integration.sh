#!/usr/bin/env bash
# Runs the SSH integration tests against a disposable local OpenSSH container.
# Requirements: docker, and the build image (see docs/BUILDING.md).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
IT="$ROOT/.cache/it"
rm -rf "$IT" && mkdir -p "$IT/keys"
ssh-keygen -q -t ed25519 -N "key-pass-123" -C "sshclient-it" -f "$IT/id_it"
ssh-keygen -q -t rsa -b 2048 -m PKCS8 -N "key-pass-123" -C "sshclient-it-pkcs8" -f "$IT/id_it_pkcs8"
cat "$IT/id_it.pub" "$IT/id_it_pkcs8.pub" > "$IT/keys/alice.pub"
OWNER="$(stat -c %u "$ROOT"):$(stat -c %g "$ROOT")"
[ "$(id -u)" = 0 ] && chown -R "$OWNER" "$IT"
docker build -q --network host -t sshclient-it-sshd "$ROOT/tests/sshd" >/dev/null
docker rm -f sshclient-it-sshd >/dev/null 2>&1 || true
docker run -d --rm --name sshclient-it-sshd --network host -v "$IT/keys:/keys:ro" sshclient-it-sshd >/dev/null
trap 'docker rm -f sshclient-it-sshd >/dev/null 2>&1 || true' EXIT
sleep 1
if command -v cargo >/dev/null 2>&1; then
  export SSHC_IT_ADDR=127.0.0.1:2222 SSHC_IT_KEY="$IT/id_it" SSHC_IT_KEY2="$IT/id_it_pkcs8"
  cd "$ROOT/src-tauri" && cargo test --lib ssh_it -- --ignored --test-threads=1
else
  # Use the reproducible build container (build/docker/Dockerfile).
  docker run --rm --network host -u "$OWNER" -v "$ROOT:/work" -w /work/src-tauri \
    -e HOME=/work/.cache/home -e CARGO_HOME=/work/.cache/cargo \
    -e SSHC_IT_ADDR=127.0.0.1:2222 -e SSHC_IT_KEY=/work/.cache/it/id_it -e SSHC_IT_KEY2=/work/.cache/it/id_it_pkcs8 \
    ssh-client-build:local cargo test --lib ssh_it -- --ignored --test-threads=1
fi
