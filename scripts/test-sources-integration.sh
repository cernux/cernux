#!/usr/bin/env bash
# Integration test of the Zabbix live source against real Zabbix servers (7.0 LTS: token in the
# Authorization header; 6.0 LTS: token in the request), in disposable containers that share one
# private network namespace with no outside network. The web interface serves HTTPS with a
# self-signed certificate, so the "confirm the certificate" path is tested too.
# Fictitious hosts only. Requirements: docker, the build image (docs/BUILDING.md).
# ZBX_HOST_NETWORK=1 (CI): the containers use the host's network and the test runs with the
# host's own node and cargo (ports 5432, 8080, 8443 and 10051 must be free).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
WORK="$ROOT/.cache/zbx-it"
OWNER="$(stat -c %u "$ROOT"):$(stat -c %g "$ROOT")"
# Official images, pinned by digest (tag for readability).
PG="postgres:16-alpine@sha256:f2f98726820d0342055351c6e9d36e705f5bfffb3dd53ff556325114b08afb6d"
declare -A SERVER=(
  [7.0]="zabbix/zabbix-server-pgsql:alpine-7.0-latest@sha256:c3a69de77c75bbcc39f9a4858c0a085c5876b5ba4a858187d531a84e686814ce"
  [6.0]="zabbix/zabbix-server-pgsql:alpine-6.0-latest@sha256:a9dbfed0badd944803d7de663ef03be554fa346b5d4a19a89b5463a2d7a82b9f"
)
declare -A WEB=(
  [7.0]="zabbix/zabbix-web-nginx-pgsql:alpine-7.0-latest@sha256:4f0fa1130e2aa8bb0080aa8cb63df4d8111431bb0927a91a5d18ed60f95addec"
  [6.0]="zabbix/zabbix-web-nginx-pgsql:alpine-6.0-latest@sha256:f0312ff9b458dfb80682f2e663b57e1ae1408365b59a317336de246a444567ee"
)
NET=cernux-zbx-it
cleanup() { docker rm -f "$NET-db" "$NET-server" "$NET-web" >/dev/null 2>&1 || true; }
trap cleanup EXIT
rm -rf "$WORK" && mkdir -p "$WORK/ssl"
# Self-signed certificate for the web interface (the test confirms its fingerprint).
openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj "/CN=localhost" -addext "subjectAltName=DNS:localhost,IP:127.0.0.1" \
  -keyout "$WORK/ssl/ssl.key" -out "$WORK/ssl/ssl.crt" 2>/dev/null
openssl dhparam -out "$WORK/ssl/dhparam.pem" 2048 2>/dev/null
chmod 644 "$WORK/ssl/"*
DB_ENV=(-e POSTGRES_USER=zabbix -e POSTGRES_PASSWORD=zabbix-it-pass -e POSTGRES_DB=zabbix)
if [ "${ZBX_HOST_NETWORK:-0}" = 1 ]; then
  FIRST=(--network host) REST=(--network host)
else
  FIRST=(--network none) REST=(--network "container:$NET-db")
fi
IT_ENV=(ZBX_IT_URL="https://127.0.0.1:8443" ZBX_IT_HTTP_URL="http://127.0.0.1:8080")
for ver in ${ZBX_VERSIONS:-7.0 6.0}; do
  echo "== Zabbix $ver"
  cleanup
  docker run -d --name "$NET-db" "${FIRST[@]}" "${DB_ENV[@]}" "$PG" >/dev/null
  docker run -d --name "$NET-server" "${REST[@]}" -e DB_SERVER_HOST=127.0.0.1 "${DB_ENV[@]}" "${SERVER[$ver]}" >/dev/null
  docker run -d --name "$NET-web" "${REST[@]}" -e DB_SERVER_HOST=127.0.0.1 -e ZBX_SERVER_HOST=127.0.0.1 -e PHP_TZ=UTC \
    "${DB_ENV[@]}" -v "$WORK/ssl:/etc/ssl/nginx:ro" "${WEB[$ver]}" >/dev/null
  if [ "${ZBX_HOST_NETWORK:-0}" = 1 ]; then
    TOKEN="$(node "$ROOT/tests/sources/zabbix-provision.mjs")"
    (cd "$ROOT/src-tauri" && env "${IT_ENV[@]}" ZBX_IT_TOKEN="$TOKEN" ZBX_IT_VERSION="$ver" cargo test --locked --lib -- --ignored --test-threads=1 zabbix_it)
  else
    TOKEN="$(docker run --rm "${REST[@]}" -v "$ROOT/tests/sources:/t:ro" -u "$OWNER" ssh-client-build:local node /t/zabbix-provision.mjs)"
    docker run --rm "${REST[@]}" -u "$OWNER" -v "$ROOT:/work" -v "$ROOT/.git:/work/.git:ro" -v "$ROOT/scripts:/work/scripts:ro" \
      -w /work/src-tauri -e HOME=/work/.cache/home -e CARGO_HOME=/work/.cache/cargo \
      -e "${IT_ENV[0]}" -e "${IT_ENV[1]}" -e ZBX_IT_TOKEN="$TOKEN" -e ZBX_IT_VERSION="$ver" \
      ssh-client-build:local cargo test --locked --lib -- --ignored --test-threads=1 zabbix_it
  fi
done
