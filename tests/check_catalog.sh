#!/usr/bin/env bash
# Run only on a disposable Actions worker with a read-only token.
set -euo pipefail
export PYTHONDONTWRITEBYTECODE=1
python3 tests/catalog_updates_test.py
bash tests/catalog_sign.sh
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
export ARIVO_TEMPLATE_TEST_OUTPUT="$work/fixtures"
cargo test --locked docker_compose_validates_each_rendered_template -- --ignored
report="$work/catalog.md"
if [[ "${1:-}" == --discover ]]; then
    python3 tests/catalog_updates.py --discover --report "$report" --changed "$work/ids"
    # Test the generated sources with the same renderer as a manual change.
    ARIVO_TEMPLATE_TEST_OUTPUT="$work/proposed" cargo test --locked docker_compose_validates_each_rendered_template -- --ignored
    export ARIVO_TEMPLATE_TEST_OUTPUT="$work/proposed"
    bash tests/catalog_sign.sh
    cargo test --locked templates::tests
else
    # Keep the target branch's baseline. Its first integration merge can
    # have all prior releases on the second parent. Never compare HEAD to itself.
    describe=(git describe --tags --abbrev=0 --match 'v[0-9]*' --match 'catalog-*')
    if ! base=$("${describe[@]}" HEAD^1 2>/dev/null); then
        base=$("${describe[@]}" HEAD^2)
    fi
    echo "Comparing recipes with $base"
    git diff --name-only --diff-filter=ACMRT "$base" HEAD -- 'templates/*/compose.yaml' > "$work/paths"
    if [[ ! -s "$work/paths" ]]; then
        echo 'Docker Compose validated all templates. No changes since the previous version.' >> "$GITHUB_STEP_SUMMARY"
        exit 0
    fi
    mapfile -t ids < <(cut -d/ -f2 < "$work/paths")
    python3 tests/catalog_updates.py --report "$report" --changed "$work/ids" -- "${ids[@]}"
fi
cat "$report" >> "$GITHUB_STEP_SUMMARY"
if [[ ! -s "$work/ids" ]]; then
    echo "changed=false" >> "$GITHUB_OUTPUT"
    exit 0
fi
read -ra recipes <<< "$(cat "$work/ids")"
[[ "$RUNNER_ENVIRONMENT" == github-hosted && "$(uname -m)" == x86_64 ]]
for recipe in "${recipes[@]}"; do
    # Builds from a source repository need a new executor pin and its own test image.
    if [[ "$recipe" == plainstats ]]; then
        echo "Test the updated Plainstats build in a separate executor release" >&2
        exit 1
    fi
    python3 -u tests/templates_docker.py "$ARIVO_TEMPLATE_TEST_OUTPUT" "$recipe" --vpn
    echo "- $recipe · x86_64 — Compose, startup, availability, restart and named volumes verified. ARM64 — manifest only where supported." >> "$report"
    tail -1 "$report" >> "$GITHUB_STEP_SUMMARY"
done
if [[ "${1:-}" == --discover ]]; then
    mkdir "$RUNNER_TEMP/proposal"
    git diff -- templates > "$RUNNER_TEMP/proposal/changes.patch"
    test -s "$RUNNER_TEMP/proposal/changes.patch"
    cp "$report" "$RUNNER_TEMP/proposal/report.md"
    echo "changed=true" >> "$GITHUB_OUTPUT"
fi
