"""Inspect the public repositories used in Arivo. Never run a container here.

Discovery changes exact image lines and the matching x-arivo version only.
The separate Compose runner starts the changed fixtures without write access.
"""
import argparse
import functools
import hashlib
import json
from pathlib import Path
import re
import subprocess
import sys

import yaml


# Review new upstreams here. There are no user-supplied registry credentials.
SOURCES = frozenset("""
    adminer corentinth/it-tools filebrowser/filebrowser gitea/gitea gogost/gost
    ghcr.io/mhsanaei/3x-ui ghcr.io/yokitoki/awg-easy ghcr.io/wg-easy/wg-easy
    ghcr.io/immich-app/immich-server ghcr.io/immich-app/immich-machine-learning
    ghcr.io/immich-app/postgres ghcr.io/open-webui/open-webui ghcr.io/telemt/telemt
    ghcr.io/umami-software/umami louislam/uptime-kuma mariadb n8nio/n8n n8nio/runners
    nextcloud postgres quay.io/outline/shadowbox redis valkey/valkey
    vaultwarden/server wordpress ghcr.io/juanfont/headscale adguard/adguardhome coredns/coredns
""".split())
LINKED = {"n8n": ("app", "runner"), "immich": ("app", "immich-machine-learning")}
PRIVILEGED = {"amneziawg", "wg-easy", "headscale", "adguard-home"}
IMAGE = re.compile(r"([a-z0-9./_-]+):([a-zA-Z0-9_.-]{1,128})(?:@(sha256:[a-f0-9]{64}))?")
STABLE = re.compile(r"(v?)(0|[1-9]\d*)\.(0|[1-9]\d*)(?:\.(0|[1-9]\d*))?(-(?:alpine|apache|standalone|php[\d.]+-apache))?")


def pieces(image):
    parsed = IMAGE.fullmatch(image)
    if not parsed or parsed[1] not in SOURCES:
        raise ValueError(f"Image source requires separate review: {image[:90]}")
    return parsed.groups()


def version(tag):
    m = STABLE.fullmatch(tag)
    if not m:
        return None
    return ((m[1], m[4] is not None, m[5]), (int(m[2]), int(m[3]), int(m[4] or 0)))


def options(current, tags):
    parsed = version(current)
    if not parsed:
        return current, None
    family, number = parsed
    allowed, majors = [(number, current)], []
    for tag in tags:
        if not isinstance(tag, str) or len(tag) > 128:
            continue
        v = version(tag)
        if v and v[0] == family and v[1] > number:
            (allowed if v[1][0] == number[0] else majors).append((v[1], tag))
    return max(allowed)[1], max(majors)[1] if majors else None


def inspect(command, *args, timeout=100):
    try:
        return subprocess.check_output(["skopeo", command, *args], timeout=timeout, stderr=subprocess.PIPE)
    except subprocess.SubprocessError as exc:
        print(f"skopeo {command} failed for {args[-1]} ({type(exc).__name__})", file=sys.stderr)
        raise


def repository(repo):
    if repo.startswith(("ghcr.io/", "quay.io/")):
        return "docker://" + repo
    return "docker://docker.io/" + (repo if "/" in repo else "library/" + repo)


@functools.lru_cache(maxsize=96)
def tags(repo):
    if repo.startswith("ghcr.io/immich-app/immich-"):
        # Tens of thousands of build tags. Bound all pages and one retry together.
        raw = inspect("list-tags", "--retry-times", "1", repository(repo), timeout=600)
    else:
        raw = inspect("list-tags", repository(repo))
    return frozenset(json.loads(raw)["Tags"])


def shared_options(current, repos):
    shared = frozenset(tags(repos[0]))
    for repo in repos[1:]:
        # An intersection cannot add a newer version. We still inspect every
        # selected image, including a moved tag at the current version.
        if options(current, shared) == (current, None):
            return current, None
        shared = shared.intersection(tags(repo))
    return options(current, shared)


@functools.lru_cache(maxsize=256)
def manifest(repo, tag):
    ref = repository(repo) + (("@" if tag.startswith("sha256:") else ":") + tag)
    # Skopeo retries transient transport failures within the same 100-second deadline.
    raw = inspect("inspect", "--raw", "--retry-times", "2", ref)
    digest = "sha256:" + hashlib.sha256(raw).hexdigest()
    index = json.loads(raw)
    if "manifests" in index:
        platforms = [item.get("platform", {}) for item in index["manifests"]]
    else:
        single = json.loads(inspect("inspect", "--no-tags", "--retry-times", "2", ref))
        platforms = [{"os": single.get("Os"), "architecture": single.get("Architecture")}]
    arches = {p["architecture"] for p in platforms if p.get("os") == "linux" and "architecture" in p}
    return digest, arches


def review(path, update=False):
    if path.is_symlink() or path.parent.is_symlink() or not re.fullmatch("[a-z0-9-]+", path.parent.name):
        raise ValueError("Unexpected recipe path")
    original = path.read_text(encoding="utf-8")
    model = yaml.safe_load(original)
    name = path.parent.name
    required = {"amd64"} if model["x-arivo"].get("amd64") else {"amd64", "arm64"}
    images = {s: pieces(v["image"]) for s, v in model["services"].items() if "image" in v}
    if not images and name != "plainstats":
        raise ValueError("Missing versioned image")
    linked = LINKED.get(name, ())
    if linked and len({images[k][1] for k in linked}) != 1:
        raise ValueError(f"{name}: linked tags have diverged")
    changes, report = {}, []
    for service, (repo, old, pinned) in images.items():
        if name in PRIVILEGED and not pinned:
            raise ValueError(f"{name}: the network image requires a digest")
        release, major = old, None
        if update and version(old):
            repos = tuple(images[k][0] for k in linked) if service in linked else (repo,)
            release, major = shared_options(old, repos)
        # A moved tag is a candidate only after a manifest check and a reviewed PR.
        digest, arches = manifest(repo, release if update or not pinned else pinned)
        if not required.issubset(arches) or (not update and pinned and digest != pinned):
            raise ValueError(f"{name}/{service}: incompatible architectures or digest")
        old_ref = model["services"][service]["image"]
        new_ref = f"{repo}:{release}" + ("@" + digest if pinned or release != old else "")
        if update and old_ref != new_ref:
            changes[old_ref] = new_ref
        report.append(f"- {name}/{service} — {old_ref} → {new_ref} · {digest} · "
                      f"manifest {', '.join(sorted(required))}"
                      + (f" · {major} requires a separate review" if major else ""))
    if changes:
        content = original
        main = model["services"]["app"].get("image")
        if main in changes and version(images["app"][1]):
            tag = STABLE.fullmatch(pieces(changes[main])[1])
            number = ".".join(n for n in (tag[2], tag[3], tag[4]) if n)
            content, count = re.subn(r'^  version: "[^"]+"$', f'  version: "{number}"', content, flags=re.M)
            if count != 1:
                raise ValueError("Check x-arivo.version")
        for before, after in changes.items():
            content, count = re.subn(r"^    image: " + re.escape(before) + "$",
                                     "    image: " + after, content, flags=re.M)
            if count < 1:
                raise ValueError("Update this image manually")
        path.write_text(content, encoding="utf-8")
    return changes, report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--discover", action="store_true")
    parser.add_argument("--report", type=Path, required=True)
    parser.add_argument("--changed", type=Path, required=True)
    parser.add_argument("names", nargs="*")
    args = parser.parse_args()
    root = Path("templates")
    names = args.names or sorted(f.parent.name for f in root.glob("*/compose.yaml"))
    messages, changed, failures = [], [], []
    for name in names:
        if not re.fullmatch(r"[a-z0-9-]{1,40}", name):
            raise ValueError("Invalid template id")
        try:
            edits, entries = review(root / name / "compose.yaml", args.discover)
        except (ValueError, KeyError, OSError, subprocess.SubprocessError, yaml.YAMLError) as exc:
            failures.append(name)
            print(f"{name}: check source, tag, digest and platforms ({type(exc).__name__})", file=sys.stderr)
            continue
        if edits or not args.discover:
            changed.append(name)
        messages.extend(entries)
    args.report.write_text("\n".join(messages) + "\n", encoding="utf-8")
    args.changed.write_text(" ".join(changed), encoding="utf-8")
    if failures:
        raise SystemExit("Incomplete registry report: " + ", ".join(failures))


if __name__ == "__main__":
    main()
