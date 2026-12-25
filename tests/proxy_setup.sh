#!/usr/bin/env bash
# Download only the two pinned Linux archives for the disposable CI guests.
set -euo pipefail
cache=${ARIVO_PROXY_CACHE:?set ARIVO_PROXY_CACHE}
[[ $(uname -s) == Linux && $(id -u) != 0 && ! -L "$cache" ]]
case $(uname -m) in
 x86_64)
  arch=amd64
  caddy=5b8cb7faf8726a2028ad96a66e54e6e81e8f361bc6175e5d22bbd997cc5177fb
  traefik=363fd1d499dd6a17b9acab8650a254f9d3581f115c0d46c8f6ad21fc98743cd1;;
 aarch64)
  arch=arm64
  caddy=5e377cff994fc9362a6fcf695c53f226cfca3a3ef85bd3a3687cf252d6310165
  traefik=eba6d6d2ba625e757aa1c4eb0556aff69427939defa769199e45792d4b6dea23;;
 *) exit 2;;
esac
mkdir -p "$cache"
cd "$cache"
for name in caddy traefik; do
    case "$name" in
      caddy) url="https://github.com/caddyserver/caddy/releases/download/v2.11.9/caddy_2.11.9_linux_${arch}.tar.gz";;
      traefik) url="https://github.com/traefik/traefik/releases/download/v3.8.3/traefik_v3.8.3_linux_${arch}.tar.gz";;
    esac
    if [[ ! -f $name.tar.gz ]]; then
        curl -qfsSL --proto '=https' --proto-redir '=https' --max-time 180 --retry 4 --retry-all-errors --max-filesize 70000000 -o "$name.tar.gz" "$url"
    fi
    printf '%s  %s.tar.gz\n' "${!name}" "$name" | sha256sum --strict -c -
    tar --no-same-owner -xzf "$name.tar.gz" -- "$name"
    chmod 0755 "$name"
done
