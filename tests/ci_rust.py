"""Run one libtest binary in two isolated processes. Only retention owns the second."""
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path
import subprocess
import sys
import time

from ci_timing import record_duration


RETENTION = "backups::store::retention_tests::"
GROUPS = {"rust-main": ["--skip", RETENTION], "rust-retention": [RETENTION]}


def cargo_binary(messages):
    binaries = [m["executable"] for m in map(json.loads, messages)
                if m.get("executable") and m.get("profile", {}).get("test")]
    if len(binaries) != 1:
        raise ValueError(f"Expected one Rust test target, got {len(binaries)}. Check the CI test split.")
    return binaries[0]


def discover(binary, args):
    listing = subprocess.check_output([binary, "--list", *args], text=True)
    return Counter(line.removesuffix(": test") for line in listing.splitlines() if line.endswith(": test"))


def run_group(binary, name, args):
    start = time.monotonic()
    result = subprocess.run([binary, "--test-threads=1", *args], stdout=subprocess.PIPE,
                            stderr=subprocess.STDOUT, text=True, errors="replace")
    seconds = time.monotonic() - start
    record_duration(name, seconds)
    return name, seconds, result


def run(binary):
    all_tests = discover(binary, [])
    groups = [discover(binary, args) for args in GROUPS.values()]
    if not all(groups) or sum(groups, Counter()) != all_tests:
        raise RuntimeError("Rust test groups must be nonempty and partition the full test list")
    print(f"Rust test inventory including ignored: {sum(all_tests.values())}", flush=True)
    # Separate processes keep forked children from inheriting another test's
    # descriptors. The retention cases use private roots and real Restic.
    with ThreadPoolExecutor(max_workers=2) as pool:
        pending = [pool.submit(run_group, binary, name, args) for name, args in GROUPS.items()]
        failed = False
        for future in pending:
            name, seconds, result = future.result()
            print(f"::group::{name} ({seconds:.1f}s)")
            print(result.stdout)
            print("::endgroup::")
            failed |= result.returncode != 0
    return int(failed)


if __name__ == "__main__":
    if len(sys.argv) != 2:
        raise SystemExit("usage: ci_rust.py <test executable> | --cargo-json")
    target = cargo_binary(sys.stdin) if sys.argv[1] == "--cargo-json" else str(Path(sys.argv[1]).resolve())
    sys.exit(run(target))
