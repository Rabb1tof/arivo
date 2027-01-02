"""Exercise data-only language contributions in a disposable copy of Arivo."""

import hashlib
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tests"))

from ci_timing import record_duration
from fourth_language_panel import panel_checks
from telegram_language_fixture import prepare_polish_telegram

BASE = {"en", "ru", "de"}
QUEUE_TEST = "notify::telegram::scenarios::destination_locale_fixture_survives_retry_and_restart"
ALLOWED = {
    "docs/README.md",
    "docs/README.ru.md",
    "docs/README.pl.md",
    "i18n/registry.json",
    "CHANGELOG.pl.md",
}
# Only the phrases under test are Polish. Never ship this synthetic catalog.
PANEL = {
    "language.profile": "Profil",
    "language.choice": "Język",
    "language.private": "Zmiana dotyczy tylko Twojego konta. Każda integracja ma własny język.",
    "language.saved": "Zmieniono język interfejsu na {language}.",
    "language.temporary": "Wybór dotyczy tej karty. Zaloguj się tutaj, aby zapisać go na swoim koncie.",
    "language.browser": "Przeglądarka zapamiętała język. Zaloguj się tutaj, aby zapisać go na swoim koncie.",
    "auth.title": "Zaloguj się do Arivo",
    "auth.sign_in": "Zaloguj się",
    "auth.login_name": "Nazwa użytkownika",
    "auth.password": "Hasło",
    "release.whats_new": "Co nowego",
    "release.history": "Historia wersji · {count}",
    "release.english_fallback": (
        "Brak zweryfikowanego tłumaczenia tej wersji. Wyświetlamy opis w języku angielskim."
    ),
    "profile.days": {
        "one": "Przechowuj przez {count} dzień",
        "few": "Przechowuj przez {count} dni",
        "many": "Przechowuj przez {count} dni",
        "other": "Przechowuj przez {count} dnia",
    },
}
CHANGES = (
    (
        "Pierwsze wydanie panelu dla systemu Linux obsługuje monitorowanie, "
        "projekty, domeny, powiadomienia i połączenia z serwerami."
    ),
    "Instalator sprawdza podpisy wydań dla architektur x86_64 i ARM64.",
)


def read(path):
    return json.loads(path.read_text(encoding="utf-8"))


def write(path, data):
    path.write_text(
        json.dumps(data, ensure_ascii=False, indent=2) + "\n", encoding="utf-8", newline="\n"
    )


def snapshot(root):
    return {
        p.relative_to(root).as_posix(): hashlib.sha256(p.read_bytes()).digest()
        for p in root.rglob("*")
        if p.is_file()
    }


def copy_project(root):
    # Exclude VCS data, local configuration, dependency trees and build output.
    folders = {
        ".github",
        "docs",
        "i18n",
        "migrations",
        "packaging",
        "proto",
        "src",
        "templates",
        "tests",
        "tools",
        "web",
    }
    inputs = {
        "Cargo.lock",
        "Cargo.toml",
        "build.rs",
        "LICENSE",
        "schema.sql",
        "package.json",
        "package-lock.json",
        ".gitignore",
        ".gitattributes",
        ".prettierrc.json",
        ".prettierignore",
    }

    def ignore(folder, names):
        if Path(folder) == ROOT:
            return set(names) - folders - inputs - {name for name in names if name.endswith(".md")}
        return {"__pycache__", "node_modules", ".ruff_cache", ".pytest_cache"}

    shutil.copytree(ROOT, root, ignore=ignore, symlinks=True)
    assert not any(path.is_symlink() for path in root.rglob("*")), "Expected regular fixture files"


def tool(root, *args, error=()):
    result = subprocess.run(
        [sys.executable, "-I", "-B", "-X", "utf8", "tools/i18n.py", *args],
        cwd=root,
        text=True,
        encoding="utf-8",
        capture_output=True,
        timeout=120,
        check=False,
    )
    if error:
        assert result.returncode and "Traceback" not in result.stderr, (args, result.stderr)
        assert all(item in result.stderr for item in error), (args, error, result.stderr)
    elif result.returncode:
        raise AssertionError((args, result.stderr))
    return result.stdout


def publish(root, surface):
    path = root / "i18n/locales/pl/locale.json"
    manifest = read(path)
    assert manifest["surfaces"][surface] == "draft"
    tool(root, "record", "pl", "--surfaces", surface)
    manifest["surfaces"][surface] = "ready"
    write(path, manifest)
    return tool(root, "build")


def verify(root, before, *surfaces):
    data = read(root / "i18n/registry.json")
    tags = {item["tag"]: item["surfaces"] for item in data["locales"]}
    assert tags.keys() == (BASE | {"pl"} if surfaces else BASE)
    assert tags.get("pl", []) == sorted(surfaces)
    subprocess.run(
        ["node", ROOT / "tests/fourth_language.cjs", "selectors", root, *surfaces],
        cwd=root,
        check=True,
        timeout=30,
    )
    after = snapshot(root)
    changed = {p for p in before.keys() | after.keys() if before.get(p) != after.get(p)}
    files = {"locale", "source", "review"}
    for surface in ("telegram", "panel"):
        files.update(data["surfaces"][surface])
    extra = changed - ALLOWED - {f"i18n/locales/pl/{group}.json" for group in files}
    assert not extra and before.keys() <= after.keys(), f"Unexpected changes {sorted(extra)}"
    assert ("i18n/registry.json" in changed) == bool(surfaces)
    assert ("CHANGELOG.pl.md" in changed) == ("notes" in surfaces)
    print("ok  data-only changes", sorted(surfaces) or ["docs"], data["version"], flush=True)
    return data


def documentation(root, before):
    bundle = tool(root, "bundle", "--with-notes")
    tool(root, "add", "pl", "--name", "Polski", "--surfaces", "docs")
    index = root / "docs/README.pl.md"
    index.write_text(
        "# Arivo — dokumentacja\n\nWybierz temat. Brakujące tłumaczenia oznaczono jako English.\n",
        encoding="utf-8",
        newline="\n",
    )
    publish(root, "docs")
    assert set((root / "i18n/locales/pl").iterdir()) == {root / "i18n/locales/pl/locale.json"}
    for name in ("README.md", "README.ru.md"):
        assert "[Polski](README.pl.md)" in (root / "docs" / name).read_text(encoding="utf-8")
    page = index.read_text(encoding="utf-8")
    assert "**Polski**" in page and "[Arivo](../README.md) (English)" in page
    assert "](installation.md) (English)" in page
    assert bundle == tool(root, "bundle", "--with-notes")
    verify(root, before)


def telegram(root, before, env):
    prepare_polish_telegram(root)
    verify(root, before, "telegram")
    # Use the product's persistent queue, a loopback Telegram endpoint and a
    # retry after restart. The Rust fixture also checks the German viewer and English mail.
    result = subprocess.run(
        ["cargo", "test", "--locked", "--offline", "--bin", "arivo", "--", "--exact", QUEUE_TEST],
        cwd=root,
        env=env | {"ARIVO_TEST_TELEGRAM_LOCALE": "pl"},
        check=True,
        text=True,
        stdout=subprocess.PIPE,
        timeout=1800,
    )
    assert "1 passed; 0 failed" in result.stdout, "The Telegram scenario did not run"
    print("ok  Telegram retry, callbacks, plural forms and independent mail", flush=True)


def panel(root, before):
    telegram_registry = read(root / "i18n/registry.json")
    tool(root, "add", "pl", "--surfaces", "panel")
    assert "panel 0/" in tool(root, "check", "pl")
    tool(root, "build")
    assert read(root / "i18n/registry.json") == telegram_registry
    verify(root, before, "telegram")
    directory = root / "i18n/locales/pl"
    manifest = read(directory / "locale.json")
    ready = manifest | {"surfaces": manifest["surfaces"] | {"panel": "ready"}}
    catalog = directory / "panel.json"
    data = read(catalog)
    where = ("i18n/locales/pl/panel.json", "panel")
    for value, reason in [
        ({"one": "{count}", "many": "{count}", "other": "{count}"}, ("missing plural", "few")),
        (PANEL["profile.days"] | {"few": "Brak liczby"}, ("few", "missing arguments", "count")),
    ]:
        write(catalog, data | {"profile.days": value})
        problem = (*where, "profile.days", *reason)
        tool(root, "check", "pl", error=problem)
        write(directory / "locale.json", ready)
        tool(root, "build", error=problem)
        write(directory / "locale.json", manifest)
    assert read(root / "i18n/registry.json") == telegram_registry
    english = read(root / "i18n/locales/en/panel.json")
    for key, source in english.items():
        if isinstance(source, dict):
            source = {
                case: source.get(case, source["other"]) for case in ("one", "few", "many", "other")
            }
        data[key] = PANEL.get(key, source)
    write(catalog, data | {"language.choice": None})
    write(directory / "locale.json", ready)
    tool(root, "build", error=(*where, "missing 1", "language.choice"))
    write(directory / "locale.json", manifest)
    write(catalog, data)
    publish(root, "panel")
    verify(root, before, "telegram", "panel")


def release_notes(root, before):
    tool(root, "add", "pl", "--surfaces", "notes")
    with (root / "CHANGELOG.pl.md").open("a", encoding="utf-8", newline="\n") as out:
        out.write("\n## v0.1.0\n\n" + "".join(f"- {line}\n" for line in CHANGES))
    assert "notes 1/" in publish(root, "notes")
    baseline = snapshot(root)
    for _ in range(2):
        tool(root, "add", "pl", "--name", "Polski", "--surfaces", "docs,telegram,panel,notes")
        tool(root, "build")
        assert snapshot(root) == baseline, "Generation changed a reviewed input or output"
    tool(root, "check", "--generated")
    assert "CHANGELOG.pl.md" in tool(root, "bundle", "--with-notes")
    return verify(root, before, "telegram", "panel", "notes")


def main():
    if not __debug__:
        raise RuntimeError("Run without Python optimization so that assertions are enabled")
    started = time.monotonic()
    binary = Path(os.environ.get("ARIVO_TEST_BINARY", ROOT / "target/debug/arivo")).resolve(
        strict=True
    )
    with tempfile.TemporaryDirectory(prefix="arivo-fourth-language-") as work:
        tmp = Path(work).resolve()
        target = Path(os.environ.get("ARIVO_FOURTH_LANGUAGE_TARGET", tmp / "target")).resolve()
        if binary.is_relative_to(target):
            raise RuntimeError(
                "Keep the original EN/RU/DE binary outside the disposable Cargo target"
            )
        env = os.environ | {"CARGO_TARGET_DIR": str(target), "CARGO_NET_OFFLINE": "true"}
        root = tmp / "source"
        copy_project(root)
        before = snapshot(root)
        original = read(root / "i18n/registry.json")
        tool(root, "check", "--generated")
        documentation(root, before)
        telegram(root, before, env)
        panel(root, before)
        release = release_notes(root, before)
        reviewed = snapshot(root)
        subprocess.run(
            ["cargo", "build", "--locked", "--offline", "--bin", "arivo"],
            cwd=root,
            env=env,
            check=True,
            timeout=1800,
        )
        panel_checks(
            tmp,
            target / "debug/arivo",
            binary,
            release,
            original,
            CHANGES,
            PANEL["release.english_fallback"],
        )
        assert snapshot(root) == reviewed, "The build or panel changed the reviewed source"
    duration = time.monotonic() - started
    record_duration("fourth_language", duration)
    print(f"ok  fourth language in {duration:.1f}s", flush=True)


if __name__ == "__main__":
    main()
