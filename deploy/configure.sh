#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
domain=${1:?fournir domaine et IPv4 publique}
ip=${2:?fournir IPv4 publique}
case "$domain" in *[!a-zA-Z0-9.-]*|.*|-*) exit 1;; esac
case "$ip" in *[!0-9.]*) exit 1;; esac
umask 077
set -C
key=$(openssl rand -hex 32)
printf 'RELAY_DOMAIN=%s\nPUBLIC_IPV4=%s\nPENELOPE_ADMIN=%s\n' "$domain" "$ip" "$key" > .env
