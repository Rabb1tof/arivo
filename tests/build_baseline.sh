#!/usr/bin/env bash
# Build the same source with an earlier semver for a real two-binary update.
# Only the disposable copy changes. Never put this binary in dist/.
set -euo pipefail
out=$(realpath -m "$1")
target=$(uname -m)-unknown-linux-musl
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
cp -r Cargo.lock Cargo.toml CHANGELOG*.md schema.sql build.rs packaging src proto migrations templates web i18n "$work/"
mkdir "$work/tools"
cp tools/i18n.py tools/installer_catalog.py "$work/tools/"
version=$(python3 - "$work" <<'PY'
from pathlib import Path
import sys
import tomllib

base = Path(sys.argv[1])
current = tomllib.loads((base / "Cargo.toml").read_text())["package"]["version"]
numeric = current.split("+")[0].split("-")[0]
previous = numeric + "-0.ci"
for file in ["Cargo.toml", "Cargo.lock"]:
    path = base / file
    source = path.read_text()
    marker = 'name = "arivo"\nversion = "' + current + '"'
    assert source.count(marker) == 1
    path.write_text(source.replace(marker, marker.replace(current, previous)))
print(previous)
PY
)
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
cargo build --manifest-path "$work/Cargo.toml" --locked --offline --release --target "$target"
cp "$CARGO_TARGET_DIR/$target/release/arivo" "$out"
test "$("$out" --version)" = "arivo $version"
