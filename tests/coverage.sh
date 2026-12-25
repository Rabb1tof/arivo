#!/usr/bin/env bash
# Collect Rust line coverage for the unit, mTLS and black-box contract suites.
# Instrument only the local crate. No test hooks in the release build.
set -euo pipefail
out=${1:-target/coverage}
mkdir -p "$out"
out=$(realpath "$out")
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
base=$(rustc --print sysroot)
target=$(rustc -vV | sed -n 's/^host: //p')
llvm=${ARIVO_LLVM:-"$base/lib/rustlib/$target/bin"}
test -x "$llvm/llvm-cov" || { echo 'Install rustup component llvm-tools-preview' >&2; exit 1; }
cat > "$work/compile" <<'WRAPPER'
#!/bin/sh
exec "$@" -Cinstrument-coverage
WRAPPER
chmod +x "$work/compile"
export RUSTC_WORKSPACE_WRAPPER="$work/compile"
export LLVM_PROFILE_FILE="$work/%m-%p.profraw"
cargo test --locked --no-run --message-format=json > "$work/tests.json"
cargo build --locked --message-format=json > "$work/app.json"
get_binary() {
    python3 - "$1" <<'PY'
import json
import sys
entries = [json.loads(line) for line in open(sys.argv[1])]
files = [v["executable"] for v in entries if v.get("executable") and v["target"]["name"] == "arivo"]
if len(files) != 1:
    raise RuntimeError("expected exactly one Arivo executable")
print(files[0])
PY
}
tests=$(get_binary "$work/tests.json")
app=$(get_binary "$work/app.json")
root=$PWD
(
    cd "$work"
    "$tests"
    if [[ -n "${ARIVO_PROXY_CACHE:-}" ]];then
        ARIVO_TEST_CADDY="$ARIVO_PROXY_CACHE/caddy" ARIVO_TEST_TRAEFIK="$ARIVO_PROXY_CACHE/traefik" \
            "$tests" --ignored --test-threads=1 caddy_live traefik_live
    fi
    python3 "$root/tests/http_smoke.py" "$app"
    python3 "$root/tests/http_scenarios.py" "$app"
    python3 "$root/tests/agent_scenarios.py" "$app"
)
if [[ "${ARIVO_BROWSER_TESTS:-}" == yes ]]; then
    export ARIVO_UI_COVERAGE="$work/browser"
    node tests/browser.cjs "$app"
    node tests/controls.cjs
    node tests/ports.cjs
    node tests/proxy.cjs
    node tests/tooltips.cjs
fi
if [[ "${ARIVO_ACME_TESTS:-}" == yes ]]; then
    bash tests/acme.sh
fi
if [[ "${ARIVO_INSTALL_COVERAGE:-}" == yes ]]; then
    bash tests/coverage_services.sh "$app" "$work"
fi
if [[ -n "${ARIVO_UI_COVERAGE:-}" ]]; then
    node tests/ui_coverage.cjs "$ARIVO_UI_COVERAGE" --live-only > "$out/browser-live.md"
    node tests/ui_coverage.cjs "$ARIVO_UI_COVERAGE" | tee "$out/browser.md"
fi
find "$work" -name '*.profraw' -size +0 -print0 | xargs -0 "$llvm/llvm-profdata" merge -sparse -o "$work/coverage.profdata"
flags=("$tests" -object "$app" -instr-profile="$work/coverage.profdata" --ignore-filename-regex='(/rustc/|/registry/|/target/|build.rs|tests/cases/)')
"$llvm/llvm-cov" report "${flags[@]}" | tee "$out/summary.txt"
"$llvm/llvm-cov" export "${flags[@]}" --format=lcov > "$out/coverage.lcov"
python3 tests/coverage_summary.py "$out/coverage.lcov" | tee "$out/production.md"
arguments=(--functions)
if [[ "${ARIVO_INSTALL_COVERAGE:-}" == yes && "${ARIVO_BROWSER_TESTS:-}" == yes && "${ARIVO_ACME_TESTS:-}" == yes ]]; then
    arguments+=(--require-all)
fi
python3 tests/coverage_summary.py "$out/coverage.lcov" "${arguments[@]}" | tee "$out/functions.md"
"$llvm/llvm-cov" show "${flags[@]}" --format=html --output-dir="$out/report"
if [[ -n "${GITHUB_STEP_SUMMARY:-}" ]]; then
    {
        echo '### Rust production line coverage'
        echo 'Source lines reported by LLVM, excluding inline test modules, generated code and the test harness. The actual release binary is also tested in a separate clean installation job.'
        echo
        cat "$out/production.md"
        echo
        cat "$out/functions.md"
        if [[ -f "$out/browser.md" ]]; then
            echo
            cat "$out/browser.md"
            echo
            cat "$out/browser-live.md"
        fi
    } >> "$GITHUB_STEP_SUMMARY"
fi
