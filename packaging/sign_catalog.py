"""Sign the index and each independent recipe with the existing release key."""
import argparse
import base64
import json
from pathlib import Path
import re
import subprocess
import tempfile


def encode(data):
    return json.dumps(data, ensure_ascii=False, sort_keys=True, separators=(",", ":"))


def sign(data, key, public, tmp):
    payload = encode(data)
    msg = tmp / "payload"
    signature = tmp / "sig"
    msg.write_bytes(payload.encode())
    subprocess.run(["openssl", "pkeyutl", "-sign", "-rawin", "-inkey", key,
                    "-in", msg, "-out", signature], check=True)
    subprocess.run(["openssl", "pkeyutl", "-verify", "-rawin", "-pubin", "-inkey", public,
                    "-in", msg, "-sigfile", signature], check=True, stdout=subprocess.DEVNULL)
    return dict(payload=payload, signature=base64.b64encode(signature.read_bytes()).decode())


NETWORK_RECIPES = {"headscale", "adguard-home"}
NETWORK_MINIMUM = "0.16.0-rc.1"


def package(root, key, public, label, revision, network=False):
    if not re.fullmatch(r"[a-zA-Z0-9._-]{1,63}", label) or revision < 1:
        raise ValueError("Invalid catalog release")
    entries = []
    with tempfile.TemporaryDirectory() as work:
        tmp = Path(work)
        for file in sorted(root.glob("*/compose.yaml")):
            if file.is_symlink() or file.parent.is_symlink():
                raise ValueError("Template symlinks are not supported")
            tag = file.parent.name
            if not re.fullmatch(r"[a-z0-9-]{1,40}", tag):
                raise ValueError("Invalid recipe id")
            if not network and tag in NETWORK_RECIPES:
                continue
            yaml = file.read_text(encoding="utf-8")
            metadata = yaml.split("\nservices:", 1)[0]
            arch = ["x86_64"] if re.search(r"^  amd64: true\s*$", metadata, re.M) else ["x86_64","aarch64"]
            minimum = NETWORK_MINIMUM if tag in NETWORK_RECIPES else "0.7.0-rc.1"
            entry = dict(format="arivo.recipe.v1", id=tag, minimum=minimum, platforms=arch, yaml=yaml)
            entries.append(sign(entry, key, public, tmp))
        if not 1 <= len(entries) <= 128:
            raise ValueError("No compatible catalog")
        # A panel upgraded after accepting the legacy file must still see the
        # complete edition of the same release. Keep monotonic revision checks.
        index = dict(format="arivo.catalog.v1", revision=revision + int(network), label=label,
                     minimum=NETWORK_MINIMUM if network else "0.7.0-rc.1", entries=entries)
        result = sign(index, key, public, tmp)
        if len(result["payload"].encode()) > 480*1024:
            raise ValueError("Catalog exceeds the supported size")
        return encode(result).encode()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--key", required=True, type=Path)
    parser.add_argument("--public", type=Path, default=Path("packaging/release.pub"))
    parser.add_argument("--label", required=True)
    parser.add_argument("--revision", required=True, type=int)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--network-output", type=Path)
    args = parser.parse_args()
    legacy = package(Path("templates"), args.key, args.public, args.label, args.revision)
    if args.network_output:
        if args.network_output.resolve() == args.output.resolve():
            raise ValueError("Both editions need separate paths")
        args.network_output.write_bytes(package(Path("templates"), args.key, args.public,
                                                args.label, args.revision, network=True))
    args.output.write_bytes(legacy)


if __name__ == "__main__":
    main()
