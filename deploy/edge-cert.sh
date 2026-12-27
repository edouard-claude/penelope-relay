#!/bin/sh
set -eu
umask 077
cd /opt/penelope-relay
src=${RELAY_CERT_DIR:?indiquer le répertoire des certificats TLS}
if ! cmp -s "$src/fullchain.pem" tls/fullchain.pem; then
  for f in privkey.pem fullchain.pem; do
    install -m 600 "$src/$f" "tls/$f.new"
    mv "tls/$f.new" "tls/$f"
  done
fi
chown 101:101 tls tls/*.pem
if docker compose -f live.yaml ps --status running --services | grep -qx edge; then
  docker compose -f live.yaml exec -T edge nginx -t
  docker compose -f live.yaml exec -T edge nginx -s reload
fi
