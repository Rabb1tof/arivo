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


def package(root, key, public, label, revision):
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
            yaml = file.read_text(encoding="utf-8")
            metadata = yaml.split("\nservices:", 1)[0]
            arch = ["x86_64"] if re.search(r"^  amd64: true\s*$", metadata, re.M) else ["x86_64","aarch64"]
            entry = dict(format="arivo.recipe.v1", id=tag, minimum="0.7.0-rc.1", platforms=arch, yaml=yaml)
            entries.append(sign(entry, key, public, tmp))
        if not 1 <= len(entries) <= 128:
            raise ValueError("No compatible catalog")
        index = dict(format="arivo.catalog.v1", revision=revision, label=label,
                     minimum="0.7.0-rc.1", entries=entries)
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
    args = parser.parse_args()
    args.output.write_bytes(package(Path("templates"), args.key, args.public, args.label, args.revision))


if __name__ == "__main__":
    main()
