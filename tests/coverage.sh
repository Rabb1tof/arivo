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
# xargs splits long argument lists. Reusing the same output file for
# subsequent batches silently discarded counters from the earlier services.
merge_profiles() {
    local dir=$1
    find "$dir" -type f -name '*.profraw' -size +0 -print > "$dir/profiles.txt"
    test -s "$dir/profiles.txt"
    echo "LLVM input profiles: $(wc -l < "$dir/profiles.txt"), list bytes: $(wc -c < "$dir/profiles.txt")"
    "$llvm/llvm-profdata" merge --failure-mode=any -sparse --input-files="$dir/profiles.txt" -o "$dir/coverage.profdata"
}

# Local use keeps the one-command workflow. CI transfers only the original ELFs,
# their manifest, compact per-suite profiles and the V8 counters from this run.
phase=${2:-local}
suite=${3:-}
bin="$out/bin"
if [[ $phase == local ]]; then bin="$work/bin"; fi
app="$bin/arivo"
tests="$bin/arivo-tests"
export LLVM_PROFILE_FILE="$work/%m-%p.profraw"
parts=(core browser apps server lifecycle data ssh proxy-none proxy-caddy proxy-traefik)

build() {
    mkdir -p "$bin"
    # An independent one-counter program guards the entire list, including
    # both ends of a second argument batch. None of these files enter Arivo's report.
    (
        probe=$(mktemp -d)
        trap 'rm -rf -- "$probe"' EXIT
        printf 'fn main() {}\n' > "$probe/probe.rs"
        rustc --edition 2024 -Cinstrument-coverage "$probe/probe.rs" -o "$probe/check"
        LLVM_PROFILE_FILE="$probe/sample.raw" "$probe/check"
        python3 - "$probe" <<'PY'
import os
from pathlib import Path
import sys
root = Path(sys.argv[1])
for i in range(2000):
    os.link(root / "sample.raw", root / (f"service-{i:04d}-" + "0" * 64 + ".profraw"))
PY
        merge_profiles "$probe"
        test "$(wc -c < "$probe/profiles.txt")" -gt 131072
        "$llvm/llvm-profdata" show --counts "$probe/coverage.profdata" | grep -Fx 'Maximum function count: 2000'
        echo 'ok  llvm_large_manifest_retains_every_counter'
    )
    cat > "$work/compile" <<'WRAPPER'
#!/bin/sh
# CI builds and runs the instrumented binaries on the same Ubuntu 24.04
# image. Pack relative relocations there. Local and release builds stay portable.
if [ "${ARIVO_PACK_COVERAGE:-}" = yes ]; then
    exec "$@" -Cinstrument-coverage -Clink-arg=-Wl,-z,pack-relative-relocs
fi
exec "$@" -Cinstrument-coverage
WRAPPER
    chmod +x "$work/compile"
    export RUSTC_WORKSPACE_WRAPPER="$work/compile"
    local -a settings=()
    if [[ $phase == build ]]; then
        export ARIVO_PACK_COVERAGE=yes
        # Reduce the footprint of uninstrumented third-party code only.
        # Arivo keeps its debug profile, all counters and the installer cap.
        local dependency
        local -a compact=(
            clap_builder jiff rustls tokio serde-saphyr serde_json h2 hyper hyper-util data-encoding
            webauthn-rs-core serde_cbor_2 tonic granit-parser crypto-bigint blake2
            libsqlite3-sys hashbrown rustls-webpki axum nom http instant-acme der sha2 ring lettre rusqlite
            time reqwest curve25519-dalek annotate-snippets der-parser yasna argon2
            miniz_oxide toml_parser webauthn-rs-proto tokio-rustls x509-parser rcgen
            anyhow memchr url bytes jiff-core
        )
        for dependency in "${compact[@]}"; do
            settings+=(--config "profile.dev.package.$dependency.opt-level=\"s\"")
        done
    fi
    cargo test --locked "${settings[@]}" --no-run --message-format=json > "$work/tests.json"
    cargo build --locked "${settings[@]}" --message-format=json > "$work/app.json"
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
    cp "$(get_binary "$work/tests.json")" "$tests"
    cp "$(get_binary "$work/app.json")" "$app"
    if [[ $phase == build ]]; then
        # Reject an oversized or damaged installation copy once before fan-out.
        bash tests/coverage_copy.sh "$app" "$work/smoke-app"
        test "$("$work/smoke-app" --version)" = "$("$app" --version)"
        git rev-parse HEAD > "$bin/revision"
        (cd "$bin" && sha256sum arivo arivo-tests revision > SHA256SUMS)
    fi
}

verify_build() {
    (cd "$bin" && sha256sum arivo arivo-tests revision | cmp - SHA256SUMS)
    if [[ $(cat "$bin/revision") != "$(git rev-parse HEAD)" ]]; then
        echo 'Coverage binaries belong to another revision' >&2
        exit 1
    fi
    chmod +x "$app" "$tests"
}

core() {
    root=$PWD
    (
        cd "$work"
        if [[ $phase == run ]]; then
            python3 -B "$root/tests/ci_rust.py" "$tests"
        else
            "$tests"
        fi
        if [[ -n "${ARIVO_PROXY_CACHE:-}" ]]; then
            ARIVO_TEST_CADDY="$ARIVO_PROXY_CACHE/caddy" ARIVO_TEST_TRAEFIK="$ARIVO_PROXY_CACHE/traefik" \
                "$tests" --ignored --test-threads=1 caddy_live traefik_live
        fi
        python3 "$root/tests/http_smoke.py" "$app"
        python3 "$root/tests/http_scenarios.py" "$app"
        python3 "$root/tests/control_scenarios.py" "$app"
        python3 "$root/tests/maintenance_scenarios.py" "$app"
        python3 "$root/tests/insights_scenarios.py" "$app"
        python3 "$root/tests/agent_scenarios.py" "$app"
    )
}

full=no
case "$phase" in
    build)
        build
        exit 0
        ;;
    run)
        verify_build
        part="$out/parts/arivo-profile-$suite"
        case "$suite" in
            core)
                : "${ARIVO_PROXY_CACHE:?missing verified proxy executables}"
                core
                bash tests/acme.sh "$tests"
                ;;
            browser)
                ARIVO_UI_COVERAGE="$part/browser" node tests/ui_runner.cjs "$app"
                ;;
            apps|server|lifecycle|data|ssh|proxy-none|proxy-caddy|proxy-traefik)
                ARIVO_UI_COVERAGE="$part/browser" bash tests/coverage_services.sh "$app" "$work" "$suite"
                ;;
            *) echo "Unexpected coverage suite: $suite" >&2; exit 2 ;;
        esac
        merge_profiles "$work"
        mkdir -p "$part"
        cp "$work/coverage.profdata" "$bin/SHA256SUMS" "$part/"
        exit 0
        ;;
    report)
        verify_build
        full=yes
        profiles=()
        export ARIVO_UI_COVERAGE="$work/browser"
        mkdir -p "$ARIVO_UI_COVERAGE"
        for suite in "${parts[@]}"; do
            part="$out/parts/arivo-profile-$suite"
            test -s "$part/coverage.profdata" || { echo "Missing coverage: $suite" >&2; exit 1; }
            cmp "$bin/SHA256SUMS" "$part/SHA256SUMS"
            profiles+=("$part/coverage.profdata")
            if [[ -d "$part/browser" ]]; then
                for file in "$part"/browser/*.json; do
                    target_file="$ARIVO_UI_COVERAGE/${file##*/}"
                    test ! -e "$target_file" || { echo "Duplicate UI counters: $file" >&2; exit 1; }
                    cp "$file" "$target_file"
                done
            fi
        done
        "$llvm/llvm-profdata" merge --failure-mode=any -sparse "${profiles[@]}" -o "$work/coverage.profdata"
        out="$out/result"
        mkdir -p "$out"
        ;;
    local)
        build
        core
        if [[ ${ARIVO_BROWSER_TESTS:-} == yes ]]; then
            export ARIVO_UI_COVERAGE="$work/browser"
            node tests/ui_runner.cjs "$app"
        fi
        if [[ ${ARIVO_ACME_TESTS:-} == yes ]]; then
            bash tests/acme.sh "$tests"
        fi
        if [[ ${ARIVO_INSTALL_COVERAGE:-} == yes ]]; then
            bash tests/coverage_services.sh "$app" "$work" all
            if [[ ${ARIVO_BROWSER_TESTS:-} == yes && ${ARIVO_ACME_TESTS:-} == yes ]]; then full=yes; fi
        fi
        merge_profiles "$work"
        ;;
    *) echo "Unknown coverage phase: $phase" >&2; exit 2 ;;
esac
if [[ -n ${ARIVO_UI_COVERAGE:-} ]]; then
    ui=("$ARIVO_UI_COVERAGE")
    if [[ $full == yes ]]; then ui+=(--require-all); fi
    node tests/ui_coverage.cjs "${ui[@]}" --live-only > "$out/browser-live.md"
    node tests/ui_coverage.cjs "${ui[@]}" | tee "$out/browser.md"
fi
python3 tests/test_coverage_summary.py
flags=("$tests" -object "$app" -instr-profile="$work/coverage.profdata" --ignore-filename-regex='(/rustc/|/registry/|/target/|build.rs|tests/cases/)')
"$llvm/llvm-cov" report "${flags[@]}" | tee "$out/summary.txt"
"$llvm/llvm-cov" export "${flags[@]}" --format=lcov > "$out/coverage.lcov"
python3 tests/coverage_summary.py "$out/coverage.lcov" | tee "$out/production.md"
arguments=(--functions)
if [[ $full == yes ]]; then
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
