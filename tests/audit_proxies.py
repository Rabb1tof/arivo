"""Inventory verified release binaries, without starting either proxy."""
from datetime import date, datetime, timezone
import hashlib
from http.client import HTTPException
import json
import os
from pathlib import Path
import platform
import re
import subprocess
import sys
import tomllib
from urllib.request import Request, urlopen


ROOT = Path(__file__).resolve().parents[1]
ARCHES = {"x86_64": "amd64", "aarch64": "arm64"}
SOURCES = {"caddy": "caddyserver/caddy", "traefik": "traefik/traefik"}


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
            advisory = msg["finding"]["osv"]
            if not isinstance(advisory, str) or not re.fullmatch(r"[a-zA-Z0-9.-]{1,80}", advisory):
                raise RuntimeError("Invalid Go module advisory identifier")
            ids.add(advisory)
    if not config or config.get("scan_mode") != "binary" or config.get("scan_level") != "module":
        raise RuntimeError("Missing govulncheck binary module report")
    return sorted(ids)


def check_package(cache, name, inventory, arch):
    root = ROOT / "src"
    if name == "caddy":
        pin, source, module = "CADDY_VERSION", "routes.rs", "github.com/caddyserver/caddy/v2"
    else:
        pin, source, module = "VERSION", "traefik_system.rs", "github.com/traefik/traefik/v3"
    versions = (root / ("routes.rs" if name == "caddy" else "traefik.rs")).read_text(encoding="utf-8")
    version = re.search(rf'const {pin}: &str = "([0-9]+\.[0-9]+\.[0-9]+)"', versions)
    if not version or f"\t{module}\tv{version[1]}\t" not in inventory:
        raise RuntimeError(f"{name} binary does not match the pinned version")
    if f"\tbuild\tGOARCH={ARCHES[arch]}" not in inventory.splitlines():
        raise RuntimeError(f"{name} binary does not match the runner architecture")
    pins = {}
    manifest = (root / source).read_text(encoding="utf-8")
    for machine, target in ARCHES.items():
        matches = re.findall(
            rf'"{machine}"\s*=>\s*(?:Ok\()?\(\s*"{target}",\s*"([0-9a-f]{{64}})"', manifest)
        if len(matches) != 1:
            raise RuntimeError(f"Missing or ambiguous {name} archive pin for {machine}")
        pins[machine] = matches[0]
    with (cache / f"{name}.tar.gz").open("rb") as archive:
        checksum = hashlib.file_digest(archive, "sha256").hexdigest()
    if checksum != pins[arch]:
        raise RuntimeError(f"{name} archive is not pinned for {arch} in the installer")
    return version[1], pins


def prerelease(version, ref):
    # A stable tag must never inherit an exception from a candidate tree.
    return "-" in version.partition("+")[0] and (
        not ref.startswith("refs/tags/v") or ref == f"refs/tags/v{version}")


def evaluate(name, version, arch, digest, ids, candidate, policy, today):
    accepted = policy["candidate"]
    same_build = (name == accepted["proxy"] and version == accepted["version"]
                  and digest == accepted["archives"].get(arch))
    unknown = sorted(set(ids) - set(accepted["advisories"])) if same_build else sorted(ids)
    if not ids:
        state, reason = "clear", "Совпадений нет"
    elif not candidate:
        state, reason = "blocked", "Стабильный выпуск требует отдельного решения"
    elif unknown:
        state, reason = "blocked", "Нужна проверка новых совпадений или другой сборки"
    elif today >= date.fromisoformat(policy["review_before"]):
        state, reason = "blocked", "Истёк срок решения для предрелиза"
    else:
        state, reason = "reviewed", "Известные совпадения учтены только для предрелиза"
    return dict(proxy=name, version=version, arch=arch, sha256=digest, advisories=ids,
                new=unknown, state=state, reason=reason)


def latest(name):
    # Only public release metadata, no credentials or candidate downloads.
    url = f"https://api.github.com/repos/{SOURCES[name]}/releases/latest"
    request = Request(url, headers={"Accept": "application/vnd.github+json",
                                    "User-Agent": "arivo-release-review"})
    try:
        with urlopen(request, timeout=12) as result:
            if result.geturl() == url:
                return json.loads(result.read(2 * 1024 * 1024))
    except (OSError, ValueError, HTTPException):
        pass
    return None


def upstream(name, version, pins, metadata):
    result = {"state": "manual"}
    if not isinstance(metadata, dict) or metadata.get("prerelease") or metadata.get("draft"):
        return result
    tag = metadata.get("tag_name")
    if not isinstance(tag, str) or not re.fullmatch(r"v[0-9]{1,6}\.[0-9]{1,6}\.[0-9]{1,6}", tag):
        return result
    result.update(tag=tag, hashes={})
    assets = metadata.get("assets")
    if not isinstance(assets, list):
        return result
    prefix = "caddy_" + tag[1:] if name == "caddy" else "traefik_" + tag
    for arch, suffix in ARCHES.items():
        filename = f"{prefix}_linux_{suffix}.tar.gz"
        rows = [r for r in assets if isinstance(r, dict) and r.get("name") == filename
                and r.get("state") == "uploaded"]
        if len(rows) != 1:
            continue
        checksum = rows[0].get("digest")
        if isinstance(checksum, str) and re.fullmatch(r"sha256:[a-f0-9]{64}", checksum):
            result["hashes"][arch] = checksum[7:]
    if tag[1:] == version and any(pins[k] != v for k, v in result["hashes"].items()):
        result["state"] = "mismatch"
    elif len(result["hashes"]) == len(ARCHES):
        if tag[1:] == version:
            result["state"] = "current"
        elif tuple(map(int, tag[1:].split("."))) > tuple(map(int, version.split("."))):
            result["state"] = "newer"
    return result


def publish_report(report, rows, policy, today):
    data = {"checked": today.isoformat(), "owner": policy["owner"], "basis": policy["basis"],
            "review_before": policy["review_before"], "packages": rows}
    lines = ["### Зависимости прокси · " + rows[0]["arch"],
             f"Проверено {today} UTC. {policy['owner']} повторно проверяет решение до {policy['review_before']} UTC.",
             "Совпадение по модулю само по себе не доказывает достижимость уязвимого кода. "
             "Одинаковые номера для разных архитектур не суммируются."]
    lookup = {
        "current": "Более новой стабильной версии нет. SHA-256 обоих архивов совпадают с установщиком.",
        "newer": "Опубликована новая версия с SHA-256 обоих архивов. Проверьте пакеты перед сменой версии.",
        "manual": "Не удалось подтвердить обновления и SHA-256 обоих архивов. Проверьте вручную.",
        "mismatch": "SHA-256 опубликованного архива отличается от закреплённого. Выпуск заблокирован.",
    }
    blocked = False
    for item in rows:
        release = item["upstream"]
        name = item["proxy"]
        alerts = item["advisories"]
        source = f"https://github.com/{SOURCES[name]}/releases/latest"
        failed = item["state"] == "blocked" or release["state"] == "mismatch"
        blocked |= failed
        lines += [f"**{name} {item['version']} · {item['arch']} · {len(alerts)}**. {item['reason']}.",
                  f"[Публикации разработчика]({source}) {release.get('tag', '')} · {lookup[release['state']]}"]
        if alerts:
            lines.append("Номера · " + ", ".join(alerts))
        if item["new"]:
            lines.append("Требуют решения · " + ", ".join(item["new"]))
        if failed or alerts or release["state"] != "current":
            kind = "error" if failed else "warning"
            print(f"::{kind} title={name} · {item['arch']}::{item['reason']}. {lookup[release['state']]}")
    data["allowed"] = not blocked
    (report / "proxy-review.json").write_text(json.dumps(data, ensure_ascii=False, indent=2) + "\n",
                                              encoding="utf-8")
    text = "\n\n".join(lines) + "\n"
    (report / "proxy-review.md").write_text(text, encoding="utf-8")
    if os.environ.get("GITHUB_STEP_SUMMARY"):
        with Path(os.environ["GITHUB_STEP_SUMMARY"]).open("a", encoding="utf-8") as summary:
            summary.write(text)
    if blocked:
        raise RuntimeError("Proxy release review required. See proxy-review.md")


def audit(cache, report):
    report.mkdir(parents=True, exist_ok=True)
    policy = json.loads(Path(__file__).with_name("proxy_review.json").read_text(encoding="utf-8"))
    today = datetime.now(timezone.utc).date()
    version = tomllib.loads((ROOT / "Cargo.toml").read_text())["package"]["version"]
    candidate = prerelease(version, os.environ.get("GITHUB_REF", ""))
    arch = platform.machine()
    if arch not in ARCHES or os.environ.get("ARCH", arch) != arch:
        raise RuntimeError("Unexpected proxy audit architecture")
    rows = []
    for name in SOURCES:
        binary = cache / name
        inventory = subprocess.check_output(["go", "version", "-m", binary], text=True)
        pinned, hashes = check_package(cache, name, inventory, arch)
        (report / f"{name}-modules.txt").write_text(inventory, encoding="utf-8")
        cmd = ["govulncheck", "-mode=binary", "-scan=module", "-format=json"]
        if os.environ.get("ARIVO_GO_DB"):
            cmd += ["-db", os.environ["ARIVO_GO_DB"]]
        raw = subprocess.check_output([*cmd, binary])
        (report / f"{name}.json").write_bytes(raw)
        ids = findings(raw.decode("utf-8"))
        print(inventory.splitlines()[0])
        print(f"{name}: {len(ids)} unique Go module advisories")
        item = evaluate(name, pinned, arch, hashes[arch], ids, candidate, policy, today)
        release = latest(name) if os.environ.get("ARIVO_CHECK_PROXY_RELEASES") == "yes" else None
        item["upstream"] = upstream(name, pinned, hashes, release)
        rows.append(item)
    publish_report(report, rows, policy, today)


if __name__ == "__main__":
    audit(Path(sys.argv[1]), Path(sys.argv[2]))
