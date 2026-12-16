#!/usr/bin/env bash
# Regenerates the test PKI used by the integration tests.
#
# The generated files are committed so test runs are deterministic; only run
# this if the certificates need to change (they are valid for ~50 years).
#
#   ca.pem / ca.key          test root CA (RSA 2048)
#   server.pem / server.key  RSA 2048 leaf for localhost, 127.0.0.1, ::1
#   server-ec.pem / server-ec.key  ECDSA P-256 leaf, same names
#   other-ca.pem             an unrelated CA (key discarded), for "wrong CA" tests
#   dhparam.pem              DH params for httpbin's nginx (avoids generating at startup)
#
# Only for tests. The private keys are public, never trust ca.pem anywhere else.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")"

DAYS=18262 # 50 years

cat > ca.cnf << 'CNF'
[req]
distinguished_name = dn
prompt = no
x509_extensions = v3_ca
[dn]
O = tunfetch tests
CN = tunfetch test CA
[v3_ca]
basicConstraints = critical, CA:TRUE
keyUsage = critical, keyCertSign, cRLSign
subjectKeyIdentifier = hash
CNF

cat > server.cnf << 'CNF'
[req]
distinguished_name = dn
prompt = no
[dn]
O = tunfetch tests
CN = localhost
[v3_server]
basicConstraints = critical, CA:FALSE
keyUsage = critical, digitalSignature, keyEncipherment
extendedKeyUsage = serverAuth
subjectKeyIdentifier = hash
authorityKeyIdentifier = keyid
subjectAltName = DNS:localhost, IP:127.0.0.1, IP:::1
CNF

openssl req -x509 -new -newkey rsa:2048 -nodes -sha256 -days "$DAYS" \
  -config ca.cnf -keyout ca.key -out ca.pem

leaf() { # leaf <name> <newkey-spec>
  openssl req -new -newkey "$2" -nodes -config server.cnf \
    -keyout "$1.key" -out "$1.csr"
  openssl x509 -req -in "$1.csr" -CA ca.pem -CAkey ca.key -CAcreateserial \
    -sha256 -days "$DAYS" -extfile server.cnf -extensions v3_server -out "$1.pem"
  rm -f "$1.csr"
}

leaf server rsa:2048
openssl ecparam -name prime256v1 -out p256.param
leaf server-ec ec:p256.param
rm -f p256.param ca.srl server.cnf

# unrelated CA: same subject, different key; must NOT validate server.pem
openssl req -x509 -new -newkey rsa:2048 -nodes -sha256 -days "$DAYS" \
  -config ca.cnf -keyout /dev/null -out other-ca.pem

openssl dhparam -dsaparam -out dhparam.pem 2048 2> /dev/null
rm -f ca.cnf
chmod 644 ./*.pem ./*.key
