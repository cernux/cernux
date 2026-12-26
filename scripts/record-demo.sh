#!/usr/bin/env bash
# Records the Cernux demo (screenshots + video clips for the website and README) in disposable
# containers with fictitious hosts and a real KeePassXC demo database (tests/demo/). Uses the
# release binary built by `scripts/build-in-docker.sh linux` (or `npm run tauri build -- --no-bundle`).
# Output: .cache/demo-out/. Two containers share one private network namespace with no outside
# network (--network none): "servers" (sshd on fictitious addresses; NET_ADMIN only to add them
# to its own loopback interface) and the GUI/recorder (unprivileged user, own process list).
#   DEMO_MODE=setup|full scripts/record-demo.sh
#   DEMO_ONLY=ai-watch scripts/record-demo.sh   (records only that clip)
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
[ -x "$ROOT/src-tauri/target/release/cernux" ] || { echo "Build the app first (scripts/build-in-docker.sh linux)" >&2; exit 2; }
[ -x "$ROOT/.cache/cargo/bin/tauri-driver" ] || { echo "Missing .cache/cargo/bin/tauri-driver (see scripts/test-e2e.sh)" >&2; exit 2; }
OWNER_UID="$(stat -c %u "$ROOT")"
docker build -q --network host --build-arg TESTER_UID="$OWNER_UID" -t cernux-demo "$ROOT/tests/demo" >/dev/null
OUT="$ROOT/.cache/demo-out"
mkdir -p "$OUT"
if [ "$(id -u)" = 0 ]; then chown "$OWNER_UID" "$OUT"; fi
. "$ROOT/scripts/container-mounts.sh"
NET=cernux-demo-servers
docker rm -f "$NET" >/dev/null 2>&1 || true
docker run -d --rm --name "$NET" --hostname demo-servers --network none --cap-add NET_ADMIN -v "$ROOT:/work:ro" "${RO_MOUNTS[@]}" cernux-demo bash /work/tests/demo/servers.sh >/dev/null
trap 'docker rm -f "$NET" >/dev/null 2>&1 || true' EXIT
for _ in $(seq 50); do docker exec "$NET" test -f /run/demo-ready 2>/dev/null && break; sleep 0.2; done
docker run --rm --network "container:$NET" --shm-size 512m --user tester -e HOME=/home/tester -w /home/tester \
  -v "$ROOT:/work:ro" "${RO_MOUNTS[@]}" -v "$OUT:/out" -e DEMO_OUT=/out -e DEMO_MODE="${DEMO_MODE:-full}" -e DEMO_ZOOM="${DEMO_ZOOM:-}" -e DEMO_ONLY="${DEMO_ONLY:-}" \
  cernux-demo bash /work/tests/demo/gui.sh
# The video (captions, cross-fades, web encodes) from the recorded clips.
if [ "${DEMO_MODE:-full}" = full ]; then
  docker run --rm --network none -v "$ROOT:/work:ro" "${RO_MOUNTS[@]}" -v "$OUT:/out" -e DEMO_ONLY="${DEMO_ONLY:-}" --user tester cernux-demo bash /work/tests/demo/make-video.sh
fi
