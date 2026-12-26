"""Inventory verified release binaries, without starting either proxy."""
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys


def findings(stream):
    # govulncheck emits a sequence of JSON objects, not a JSON array.
    decoder = json.JSONDecoder()
    ids = set()
    config = None
    pos = 0
    while pos < len(stream):
        if stream[pos].isspace():
            pos += 1
            continue
        msg, pos = decoder.raw_decode(stream, pos)
        if "config" in msg:
            config = msg["config"]
        if "finding" in msg:
            ids.add(msg["finding"]["osv"])
    if not config or config.get("scan_mode") != "binary" or config.get("scan_level") != "module":
        raise RuntimeError("Missing govulncheck binary module report")
    return sorted(ids)


def check_package(cache, name, inventory):
    root = Path(__file__).resolve().parents[1] / "src"
    if name == "caddy":
        pin, source, module = "CADDY_VERSION", "routes.rs", "github.com/caddyserver/caddy/v2"
    else:
        pin, source, module = "VERSION", "traefik_system.rs", "github.com/traefik/traefik/v3"
    versions = (root / ("routes.rs" if name == "caddy" else "traefik.rs")).read_text(encoding="utf-8")
    version = re.search(rf'const {pin}: &str = "([^"]+)"', versions)
    if not version or f"\t{module}\tv{version[1]}\t" not in inventory:
        raise RuntimeError(f"{name} binary does not match the pinned version")
    with (cache / f"{name}.tar.gz").open("rb") as archive:
        checksum = hashlib.file_digest(archive, "sha256").hexdigest()
    if checksum not in (root / source).read_text(encoding="utf-8"):
        raise RuntimeError(f"{name} archive is not pinned in the installer")


def audit(cache, report):
    report.mkdir(parents=True, exist_ok=True)
    for name in ("caddy", "traefik"):
        binary = cache / name
        inventory = subprocess.check_output(["go", "version", "-m", binary], text=True)
        check_package(cache, name, inventory)
        (report / f"{name}-modules.txt").write_text(inventory, encoding="utf-8")
        cmd = ["govulncheck", "-mode=binary", "-scan=module", "-format=json"]
        if os.environ.get("ARIVO_GO_DB"):
            cmd += ["-db", os.environ["ARIVO_GO_DB"]]
        raw = subprocess.check_output([*cmd, binary])
        (report / f"{name}.json").write_bytes(raw)
        ids = findings(raw.decode("utf-8"))
        print(inventory.splitlines()[0])
        print(f"{name}: {len(ids)} unique Go module advisories")
        if ids:
            # Module matches need triage. They do not prove reachability.
            print(f"::warning title={name} dependency review::{', '.join(ids)}")


if __name__ == "__main__":
    audit(Path(sys.argv[1]), Path(sys.argv[2]))
