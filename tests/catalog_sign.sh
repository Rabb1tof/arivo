#!/usr/bin/env bash
# No network or release credentials are required.
set -euo pipefail
umask 077
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
openssl genpkey -algorithm ed25519 -out "$work/key"
openssl pkey -in "$work/key" -pubout -out "$work/public"
python3 packaging/sign_catalog.py --key "$work/key" --public "$work/public" \
    --label catalog-test --revision 43 --output "$work/catalog.json" --network-output "$work/network.json"
ARIVO_CATALOG_FIXTURE="$work" cargo test --locked packaged_catalog_is_accepted -- --ignored
if python3 packaging/sign_catalog.py --key "$work/key" --public packaging/release.pub \
    --label catalog-test --revision 44 --output "$work/bad.json" 2>/dev/null; then
    echo "Unexpected signing key accepted" >&2
    exit 1
fi
test ! -e "$work/bad.json"
