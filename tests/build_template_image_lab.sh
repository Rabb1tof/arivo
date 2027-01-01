#!/usr/bin/env bash
# Build test-only binaries from two committed trees. Never publish these files.
set -euo pipefail
umask 077
here=$(git rev-parse --show-toplevel)
cd "$here"
out=$(realpath -m "${1:?Supply a new directory outside the repository}")
[[ "$out/" != "$here/"* && ! -e "$out" && ! -L "$out" ]]
mkdir "$out"
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
export CARGO_TARGET_DIR="$work/target"
build() {
    local commit=$1 name=$2
    mkdir "$work/$name"
    git archive "$commit" | tar -xf - -C "$work/$name"
    cp tests/fixtures/template-images.yaml "$work/$name/templates/it-tools/compose.yaml"
    if [[ $name == current ]]; then
        cp tests/fixtures/linked-images.yaml "$work/$name/templates/n8n/compose.yaml"
    fi
    cargo build --locked --release --manifest-path "$work/$name/Cargo.toml"
    install -m 700 "$CARGO_TARGET_DIR/release/arivo" "$out/$name"
    "$out/$name" --version
}
build v0.19.0-rc.1 previous
build HEAD current
cmp "$work/previous/templates/it-tools/compose.yaml" "$work/current/templates/it-tools/compose.yaml"
sha256sum "$out/previous" "$out/current"
