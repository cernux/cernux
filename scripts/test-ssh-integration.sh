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
cp "$IT/id_it.pub" "$IT/keys/carol.pub"
cp "$IT/id_it.pub" "$IT/keys/dave.pub"
cp "$IT/id_it.pub" "$IT/keys/henry.pub"
# Key whose passphrase "Pass çã€ 1" was encoded in CP850/858 (as a Windows console may do).
ssh-keygen -q -t ed25519 -N $'Pass \x87\xc6\xd5 1' -C "sshclient-it-cp850" -f "$IT/id_it_cp850"
cat "$IT/id_it_cp850.pub" >> "$IT/keys/alice.pub"
# Same shape as a real user key: OpenSSH ed25519, cipher 3des-cbc, bcrypt 100 rounds, $ @ , in passphrase.
ssh-keygen -q -t ed25519 -Z 3des-cbc -a 100 -N 'k$y@pass,123' -C "sshclient-it-3des" -f "$IT/id_it_3des"
cat "$IT/id_it_3des.pub" >> "$IT/keys/alice.pub"
mkdir -p "$IT/home/.ssh" && cp "$IT/id_it" "$IT/home/.ssh/id_ed25519"
# Legacy OpenSSL "traditional" encrypted PEM keys.
openssl genrsa -aes256 -traditional -passout pass:key-pass-123 -out "$IT/rsa_pem_aes256" 2048 2>/dev/null
openssl genrsa -des3 -traditional -passout pass:key-pass-123 -out "$IT/rsa_pem_des3" 2048 2>/dev/null
openssl genrsa -aes128 -traditional -passout pass:key-pass-123 -out "$IT/rsa_pem_aes128" 2048 2>/dev/null
openssl ecparam -name prime256v1 -genkey -noout | openssl ec -aes256 -passout pass:key-pass-123 -out "$IT/ec_pem_aes256" 2>/dev/null
chmod 600 "$IT"/*_pem_*
# Encrypted PKCS#8 ed25519 with legacy PBKDF2-HMAC-SHA1 (AES-256 and 3DES).
openssl genpkey -algorithm ed25519 -out "$IT/ed_plain.pem" 2>/dev/null
openssl pkcs8 -topk8 -v2 aes-256-cbc -v2prf hmacWithSHA1 -in "$IT/ed_plain.pem" -passout pass:key-pass-123 -out "$IT/ed_pkcs8_sha1_aes"
openssl pkcs8 -topk8 -v2 des3 -v2prf hmacWithSHA1 -in "$IT/ed_plain.pem" -passout pass:key-pass-123 -out "$IT/ed_pkcs8_sha1_des3"
# Its OpenSSH public key, built from OpenSSL's raw 32-byte key (string "ssh-ed25519" + string key):
# ssh-keygen before OpenSSH 9 (8.9 on the Ubuntu 22.04 CI runners) cannot read ed25519 PKCS#8.
ED_PUB="$( { printf '\000\000\000\013ssh-ed25519\000\000\000\040'; openssl pkey -in "$IT/ed_plain.pem" -pubout -outform DER | tail -c 32; } | base64 -w0)"
printf 'ssh-ed25519 %s sshclient-it-ed-pkcs8\n' "$ED_PUB" >> "$IT/keys/alice.pub"
rm -f "$IT/ed_plain.pem"
chmod 600 "$IT"/ed_pkcs8_*
for k in rsa_pem_aes256 rsa_pem_des3 ec_pem_aes256; do ssh-keygen -y -P key-pass-123 -f "$IT/$k" >> "$IT/keys/alice.pub"; done
OWNER="$(stat -c %u "$ROOT"):$(stat -c %g "$ROOT")"
[ "$(id -u)" = 0 ] && chown -R "$OWNER" "$IT"
docker build -q --network host -t sshclient-it-sshd "$ROOT/tests/sshd" >/dev/null
docker rm -f sshclient-it-sshd >/dev/null 2>&1 || true
docker run -d --rm --name sshclient-it-sshd --network host -v "$IT/keys:/keys:ro" sshclient-it-sshd >/dev/null
trap 'docker rm -f sshclient-it-sshd >/dev/null 2>&1 || true' EXIT
sleep 1
if command -v cargo >/dev/null 2>&1; then
  export SSHC_IT_ADDR=127.0.0.1:2222 SSHC_IT_KEY="$IT/id_it" SSHC_IT_KEY2="$IT/id_it_pkcs8" SSHC_PEM_DIR="$IT" SSHC_IT_HOME="$IT/home" SSHC_IT_KEY_CP850="$IT/id_it_cp850" SSHC_IT_KEY_3DES="$IT/id_it_3des"
  cd "$ROOT/src-tauri" && cargo test --locked --lib -- --ignored --test-threads=1 ssh_it openssl_generated_keys
else
  # Use the reproducible build container (build/docker/Dockerfile). --network host: this host has
  # no bridge network (and the test server listens on the host's 127.0.0.1:2222). .git and
  # scripts/ are read-only inside, like in build-in-docker.sh.
  RO_MOUNTS=(-v "$ROOT/scripts:/work/scripts:ro")
  if [ -e "$ROOT/.git" ]; then RO_MOUNTS+=(-v "$ROOT/.git:/work/.git:ro"); fi
  docker run --rm --network host -u "$OWNER" -v "$ROOT:/work" "${RO_MOUNTS[@]}" -w /work/src-tauri \
    -e HOME=/work/.cache/home -e CARGO_HOME=/work/.cache/cargo \
    -e SSHC_IT_ADDR=127.0.0.1:2222 -e SSHC_IT_KEY=/work/.cache/it/id_it -e SSHC_IT_KEY2=/work/.cache/it/id_it_pkcs8 -e SSHC_PEM_DIR=/work/.cache/it -e SSHC_IT_HOME=/work/.cache/it/home -e SSHC_IT_KEY_CP850=/work/.cache/it/id_it_cp850 -e SSHC_IT_KEY_3DES=/work/.cache/it/id_it_3des \
    ssh-client-build:local cargo test --locked --lib -- --ignored --test-threads=1 ssh_it openssl_generated_keys
fi
