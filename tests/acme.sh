#!/usr/bin/env bash
# Real ACME protocol against a temporary local CA. No public certificate is requested.
set -euo pipefail
umask 077
dir=$(mktemp -d)
pid=
cleanup() {
  if [[ -n "$pid" ]]; then kill "$pid" 2>/dev/null || true; wait "$pid" || true; fi
  rm -rf -- "$dir"
}
trap cleanup EXIT
archive="$dir/pebble.tar.gz"
if [[ -n "${PEBBLE_ARCHIVE:-}" ]]; then
  cp "$PEBBLE_ARCHIVE" "$archive"
else
  curl -qfsSL --proto '=https' --proto-redir '=https' --retry 2 -o "$archive" \
    https://github.com/letsencrypt/pebble/releases/download/v2.10.3/pebble-linux-amd64.tar.gz
fi
echo "7e33cf3e426b67e9e647c44e8cc91683caa8ab331f7a99e5e27fcee291c4c7e2  $archive" | sha256sum -c -
tar -C "$dir" -xzf "$archive" --strip-components=3 pebble-linux-amd64/linux/amd64/pebble
openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj /CN=localhost \
  -addext 'subjectAltName=DNS:localhost,IP:127.0.0.1' -addext 'basicConstraints=critical,CA:FALSE' \
  -out "$dir/ca.pem" -keyout "$dir/key.pem" 2>/dev/null
cat > "$dir/config" <<JSON
{"pebble":{
 "listenAddress":"127.0.0.1:17401",
 "managementListenAddress":"127.0.0.1:17402",
 "certificate":"$dir/ca.pem","privateKey":"$dir/key.pem",
 "httpPort":17403,"tlsPort":17404,
 "profiles":{"default":{"description":"default","validityPeriod":7776000},
 "shortlived":{"description":"IP","validityPeriod":518400}}
}}
JSON
chmod +x "$dir/pebble"
PEBBLE_VA_NOSLEEP=1 PEBBLE_WFE_NONCEREJECT=0 PEBBLE_AUTHZREUSE=0 \
    "$dir/pebble" -config "$dir/config" > "$dir/pebble.log" 2>&1 &
pid=$!
for _ in {1..25}; do
    if curl -qfs --noproxy '*' --cacert "$dir/ca.pem" https://127.0.0.1:17401/dir >/dev/null; then break; fi
    if ! kill -0 "$pid" 2>/dev/null; then tail -18 "$dir/pebble.log"; exit 1; fi
    sleep .2
done
curl -qfsS --noproxy '*' --cacert "$dir/ca.pem" https://127.0.0.1:17401/dir >/dev/null
kill -0 "$pid"
export ARIVO_TEST_CA="$dir/ca.pem"
if [[ -n ${1:-} ]]; then
    "$1" --ignored --test-threads=1 cert::scenarios::pebble
else
    cargo test --locked cert::scenarios::pebble -- --ignored --test-threads=1
fi
