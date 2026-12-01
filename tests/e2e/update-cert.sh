#!/usr/bin/env sh
# Test certificates for the simulated Releases page of the GUI update step (tests/e2e/run.mjs):
# a throwaway CA and a certificate for 127.0.0.1 signed by it. The app under test trusts only
# this CA (SSL_CERT_FILE=<dir>/ca.pem), and only for the test run.
#   tests/e2e/update-cert.sh <dir>
set -eu
d="$1"
mkdir -p "$d"
cd "$d"
openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj "/CN=Cernux e2e CA" -keyout ca.key -out ca.pem 2>/dev/null
openssl req -newkey rsa:2048 -nodes -subj "/CN=127.0.0.1" -addext "subjectAltName=IP:127.0.0.1" \
  -addext "extendedKeyUsage=serverAuth" -addext "basicConstraints=CA:FALSE" -keyout key.pem -out cert.csr 2>/dev/null
openssl x509 -req -in cert.csr -CA ca.pem -CAkey ca.key -CAcreateserial -days 2 -copy_extensions copy -out cert.pem 2>/dev/null
rm -f ca.key cert.csr ca.srl
