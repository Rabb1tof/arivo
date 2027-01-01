"""Verify the data-only workflow and malformed catalog handling in an isolated copy."""

import contextlib
import hashlib
import io
import json
import runpy
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(file):
    return json.loads(file.read_text(encoding="utf-8"))


def write(file, value):
    file.write_text(json.dumps(value, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")


class LanguageData(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.root = Path(work.name)
        self.data = self.root / "i18n"
        self.locales = self.data / "locales"
        self.polish = self.locales / "pl"
        self.tool = self.root / "tools" / "i18n.py"
        self.tool.parent.mkdir()
        shutil.copyfile(ROOT / "tools/i18n.py", self.tool)
        shutil.copyfile(ROOT / "tools/i18n_docs.py", self.tool.with_name("i18n_docs.py"))
        shutil.copytree(ROOT / "i18n", self.data)
        (self.root / "docs").mkdir()
        for path in ROOT.glob("CHANGELOG*.md"):
            shutil.copyfile(path, self.root / path.relative_to(ROOT))
        for folder in (self.root, self.root / "docs"):
            (folder / "README.md").write_text("# Arivo\n\nTest guide\n", encoding="utf-8")
            (folder / "README.ru.md").write_text("# Arivo\n\nТест\n", encoding="utf-8")
        # Small paired pages keep the locale scenarios independent of full project guides.
        sync = runpy.run_path(str(self.tool.with_name("i18n_docs.py")))["sync"]
        policy = read(self.data / "policy.json")
        entries = {tag: read(self.locales / tag / "locale.json") for tag in policy["order"]}
        with contextlib.redirect_stdout(io.StringIO()):
            sync(self.root.resolve(), policy, entries, record="ru", build=True)

    def command(self, *args, ok=True):
        result = subprocess.run(
            [sys.executable, "-I", "-B", "-X", "utf8", str(self.tool), *args],
            cwd=self.root,
            capture_output=True,
            encoding="utf-8",
            timeout=30,
            check=False,
        )
        self.assertEqual(
            result.returncode == 0, ok, (args, result.stdout[-480:], result.stderr[-640:])
        )
        self.assertNotIn("Traceback", result.stderr)
        return result.stdout if ok else result.stderr

    def files(self):
        return {
            p.relative_to(self.root).as_posix(): hashlib.sha256(p.read_bytes()).digest()
            for p in self.root.rglob("*")
            if p.is_file()
        }

    def publish(self, *surfaces):
        path = self.polish / "locale.json"
        doc = read(path)
        doc["surfaces"].update({surface: "ready" for surface in surfaces})
        write(path, doc)

    def simulate_translation(self, data):
        # Synthetic translations verify structure only. Never publish this fixture.
        for key, value in data.items():
            if isinstance(value, dict):
                data[key] = {
                    variant: value.get(variant, value["other"])
                    for variant in ["one", "few", "many", "other"]
                }
        return data

    def test_docs_then_telegram_then_panel_without_runtime_edits(self):
        self.command("check", "--generated")
        before = self.files()
        self.command("add", "pl", "--name", "Polski", "--surfaces", "docs")
        custom = self.root / "docs" / "README.pl.md"
        custom.write_text("# Arivo\n\nInstrukcja testowa\n", encoding="utf-8")
        self.command("record", "pl", "--surfaces", "docs")
        self.assertEqual(list(self.polish.iterdir()), [self.polish / "locale.json"])
        self.publish("docs")
        self.command("build")
        self.assertIn("[Polski](README.pl.md)", (self.root / "docs/README.md").read_text(encoding="utf-8"))
        self.assertIn("**Polski**", custom.read_text(encoding="utf-8"))
        self.assertIn("[Arivo](../README.md) (English)", custom.read_text(encoding="utf-8"))
        self.assertEqual(before["i18n/registry.json"], self.files()["i18n/registry.json"])
        self.assertNotIn("locales/pl/", self.command("bundle"))
        self.command("add", "pl", "--surfaces", "docs,telegram")
        self.assertIn("draft", self.command("check", "pl"))
        self.assertIn("Instrukcja testowa", custom.read_text(encoding="utf-8"))
        self.assertFalse((self.polish / "panel.json").exists())
        self.assertIn("english", read(self.polish / "source.json")["telegram.menu"])
        for group in read(self.data / "surfaces.json")["telegram"]:
            data = self.simulate_translation(read(self.locales / "en" / f"{group}.json"))
            if group == "telegram":
                data["telegram.menu"] = "Menu główne"
            write(self.polish / f"{group}.json", data)
        self.command("record", "pl", "--surfaces", "telegram")
        self.publish("telegram")
        self.command("build")
        registry = read(self.data / "registry.json")
        locale = next(v for v in registry["locales"] if v["tag"] == "pl")
        self.assertEqual(locale["surfaces"], ["telegram"])
        self.assertNotIn("hasGuide", locale)
        self.assertEqual(set(registry["pluralCategories"]["pl"]), {"one", "few", "many", "other"})
        self.command("add", "pl", "--surfaces", "panel")
        self.assertIn("panel 0/", self.command("check", "pl"))
        self.command("build")
        self.assertEqual(read(self.data / "registry.json"), registry)
        self.publish("panel")
        self.assertIn("missing", self.command("check", "pl", ok=False))
        for name in registry["surfaces"]["panel"]:
            if name not in ("panel", "shared"):
                group = self.simulate_translation(read(self.locales / "en" / f"{name}.json"))
                write(self.polish / f"{name}.json", group)
        values = self.simulate_translation(read(self.locales / "en" / "panel.json"))
        values["language.choice"] = "Język"
        write(self.polish / "panel.json", values)
        self.assertIn("unrecorded", self.command("build", ok=False))
        self.command("record", "pl", "--surfaces", "panel")
        self.command("build")
        locale = next(v for v in read(self.data / "registry.json")["locales"] if v["tag"] == "pl")
        self.assertIs(locale["hasGuide"], True)
        done = self.files()
        self.command("add", "pl", "--surfaces", "panel,telegram,docs")
        self.command("build")
        changed = self.files()
        self.assertEqual(
            {name for name in done.keys() | changed.keys() if done.get(name) != changed.get(name)},
            set(),
        )
        self.assertIn("locales/pl/panel.json", self.command("bundle"))
        self.assertNotIn("locales/pl/mail.json", self.command("bundle"))
        self.assertEqual(read(self.polish / "telegram.json")["telegram.menu"], "Menu główne")
        allowed = (
            "i18n/locales/pl/",
            "docs/README.md",
            "docs/README.ru.md",
            "docs/README.pl.md",
            "i18n/registry.json",
        )
        for path in before.keys() | done.keys():
            if not path.startswith(allowed):
                self.assertEqual(before.get(path), done.get(path), path)

    def test_release_history_rejects_mismatches_before_packaging(self):
        path = self.root / "CHANGELOG.de.md"
        text = path.read_text(encoding="utf-8")
        first, second = [line for line in text.splitlines() if line.startswith("## v")][:2]
        entry = next(line for line in text.splitlines() if line.startswith("- "))
        cases = [
            (text.replace("arivo-notes-v1 de", "arivo-notes-v1 en", 1), "language marker"),
            (text.replace(first, second, 1), "duplicate release"),
            (text.replace(first, "## v2.9.9-alpha.16", 1), "versions or order"),
            (text[: text.index(first)] + text[text.index(second) :], "versions or order"),
            (text.replace(entry, "", 1), "change count"),
            (text.replace(entry, entry + "\n" + entry, 1), "duplicate change"),
            (text.replace(entry, "- " + "Ä" * 361, 1), "360 characters"),
            (
                text.replace(entry, entry + "\ncontinued on a separate line", 1),
                "unrecognized release",
            ),
            (text.replace(entry, "\n".join(f"- Änderung {n}" for n in range(25)), 1), "24 changes"),
            (
                text.replace("sudo arivo settings --show", "sudo arivo settings", 1),
                "preserve commands",
            ),
            (text + "Ä" * (65 * 1024), "128 KiB"),
            (text.replace(entry, "- Geprüft. " + entry[2:], 1), "stale release history"),
        ]
        for body, reason in cases:
            with self.subTest(reason=reason):
                path.write_text(body, encoding="utf-8", newline="\n")
                self.assertIn(reason, self.command("bundle", ok=False))
        path.write_text(text, encoding="utf-8", newline="\n")
        self.command("check", "de", "--generated")

    def test_notes_can_be_added_without_announcing_a_panel_translation(self):
        self.command("add", "pl", "--name", "Polski", "--surfaces", "notes")
        notes = self.root / "CHANGELOG.pl.md"
        self.assertIn("arivo-notes-v1 pl", notes.read_text(encoding="utf-8"))
        self.assertNotIn("CHANGELOG.pl.md", self.command("notes"))
        self.command("check", "--generated")
        source = (self.root / "CHANGELOG.md").read_text(encoding="utf-8")
        # A structure-only fixture. Keep it confined to this temporary checkout.
        notes.write_text(
            source.replace("arivo-notes-v1 en", "arivo-notes-v1 pl"), encoding="utf-8", newline="\n"
        )
        self.command("record", "pl", "--surfaces", "notes")
        self.publish("notes")
        self.command("build")
        locale = next(v for v in read(self.data / "registry.json")["locales"] if v["tag"] == "pl")
        self.assertEqual(locale["surfaces"], ["notes"])
        self.assertIn("few", read(self.data / "registry.json")["pluralCategories"].get("pl", []))
        self.assertIn("CHANGELOG.pl.md", self.command("notes"))
        self.assertIn("CHANGELOG.pl.md", self.command("bundle", "--with-notes"))
        tag = next(line[3:] for line in source.splitlines() if line.startswith("## v"))
        self.assertIn(
            f"[Polski](https://github.com/example/arivo/blob/{tag}/CHANGELOG.pl.md)",
            self.command("notes", "--links", "example/arivo", tag),
        )
        self.assertNotIn("locales/pl/", self.command("bundle"))
        before = self.files()
        self.command("add", "pl", "--name", "Polski", "--surfaces", "notes")
        self.command("build")
        self.assertEqual(self.files(), before)

    def test_optional_notes_cover_only_reviewed_versions_in_source_order(self):
        self.command("add", "pl", "--name", "Polski", "--surfaces", "notes")
        notes = self.root / "CHANGELOG.pl.md"
        header = notes.read_text(encoding="utf-8")
        source = self.root / "CHANGELOG.md"
        # Short synthetic histories keep this fixture independent of the latest tag.
        current = "## v2.0.0-rc.3\n- Check sudo arivo settings --show.\n"
        previous = "## v1.2.3\n- Upgrade from 1.2.0-rc.1.\n- Keep 2 backups.\n"
        older = "## v1.2.0\n- Require host-cleanup.\n"
        for tag, path in [
            ("en", source),
            ("ru", self.root / "CHANGELOG.ru.md"),
            ("de", self.root / "CHANGELOG.de.md"),
        ]:
            body = f"# Arivo\n\n<!-- arivo-notes-v1 {tag} -->\n\nEnglish\n\n"
            path.write_text(body + current + previous + older, encoding="utf-8", newline="\n")

        def review_required():
            for language in ("ru", "de"):
                self.command("record", language, "--surfaces", "notes")

        review_required()
        text = source.read_text(encoding="utf-8")
        # Exercise the same parser and comparison on malformed versions without
        # rescanning every unrelated message catalog in a process per example.
        tool = runpy.run_path(str(self.tool))
        canonical = tool["release_history"]("en")[0]
        literals = tool["release_literals"](read(self.data / "policy.json"))
        for rows, reason in [
            ("", "missing or empty"),
            (older + previous, "versions or order"),
            (previous + previous, "duplicate release"),
            (previous + "## v9.0.0\n- Test\n", "versions or order"),
            (previous.replace("- Keep 2 backups.\n", ""), "change count"),
            (previous + "- Test\n", "change count"),
            (current.replace(" --show", ""), "preserve commands"),
            (previous.replace("1.2.0-rc.1", "1.2.0-rc.2"), "preserve commands"),
            (previous.replace("2 backups", "3 backups"), "preserve commands"),
            (previous.replace("Keep", "\u202eKeep"), "unsafe control"),
            (older.replace("host-cleanup", "dpkg-recovery"), "preserve commands"),
        ]:
            with self.subTest(reason=reason):
                notes.write_text(header + rows, encoding="utf-8", newline="\n")
                with self.assertRaisesRegex(tool["Invalid"], reason):
                    other = tool["release_history"]("pl")[0]
                    tool["compare_history"]("pl", canonical, other, literals, complete=False)
        notes.write_text(header + current.replace(" --show", ""), encoding="utf-8", newline="\n")
        error = self.command("record", "pl", "--surfaces", "notes", ok=False)
        self.assertIn("preserve commands", error)
        self.assertFalse((self.polish / "review.json").exists())
        polish = "## v1.2.3\n- Aktualizacja z 1.2.0-rc.1.\n- Zachowaj 2 kopie zapasowe.\n"
        notes.write_text(header + polish, encoding="utf-8", newline="\n")
        self.command("record", "pl", "--surfaces", "notes")
        self.publish("notes")
        self.assertIn("notes 1/3 versions", self.command("build"))
        self.command("check", "--generated")
        self.assertIn("CHANGELOG.pl.md", self.command("bundle", "--with-notes"))
        self.assertIn("CHANGELOG.pl.md", self.command("notes"))
        links = ["notes", "--links", "example/arivo", "v2.0.0-rc.3"]
        self.assertNotIn("CHANGELOG.pl.md", self.command(*links))

        # Only a covered version or its translation should need renewed review.
        receipt = read(self.polish / "review.json")["notes"]
        source.write_text(text.replace("Check", "Run"), encoding="utf-8", newline="\n")
        review_required()
        self.command("build")
        self.assertEqual(read(self.polish / "review.json")["notes"], receipt)
        source.write_text(text.replace("Keep", "Save"), encoding="utf-8", newline="\n")
        review_required()
        self.assertIn("pl · stale release history", self.command("build", ok=False))
        source.write_text(text, encoding="utf-8", newline="\n")
        review_required()
        notes.write_text(header + current + older, encoding="utf-8", newline="\n")
        self.assertIn("pl · stale release history", self.command("build", ok=False))
        self.command("record", "pl", "--surfaces", "notes")
        self.assertIn("notes 2/3 versions", self.command("build"))
        self.assertIn("CHANGELOG.pl.md", self.command(*links))
        before = self.files()
        self.command("add", "pl", "--surfaces", "notes")
        self.command("build")
        self.assertEqual(self.files(), before)

    def test_placeholder_plural_and_stale_translation_errors(self):
        shared = self.locales / "ru" / "shared.json"
        data = read(shared)
        key = "updates.available.count"
        for change, expected in [
            (None, "missing plural variants"),
            ("Сколько", "missing arguments"),
            ("{total}", "unexpected"),
            ("{count} {count!r}", "invalid interpolation"),
            ("<b>{count}</b>", "plain text"),
            ("  ", "non-blank"),
        ]:
            with self.subTest(change=change):
                wrong = read(shared)
                wrong[key] = dict(data[key])
                if change is None:
                    del wrong[key]["few"]
                else:
                    wrong[key]["few"] = change
                write(shared, wrong)
                error = self.command("check", "ru", ok=False)
                for fragment in ("ru/shared.json", "panel", key, "few", expected):
                    self.assertIn(fragment, error)
        write(shared, data)
        source = self.locales / "en" / "shared.json"
        updated = read(source)
        updated["action.retry"] = "Retry this step"
        write(source, updated)
        self.assertIn("stale", self.command("check", ok=False))
        self.assertIn("stale", self.command("bundle", ok=False))

    def test_duplicate_keys_bad_types_alias_cycles_and_unsafe_paths(self):
        shared = self.locales / "en" / "shared.json"
        original = shared.read_bytes()
        shared.write_text('{"action.save":"Save","action.save":"Discard"}')
        self.assertIn("duplicate key action.save", self.command("check", ok=False))
        shared.write_bytes(original)
        spec = self.data / "contracts.json"
        contracts = read(spec)
        contracts["updates.available.count"]["args"]["count"] = "message"
        write(spec, contracts)
        self.assertIn("must belong to the server catalog", self.command("check", ok=False))
        contracts["updates.available.count"]["args"]["count"] = "text"
        write(spec, contracts)
        self.assertIn("numeric plural argument", self.command("check", ok=False))
        shutil.copyfile(ROOT / "i18n/contracts.json", spec)
        self.assertIn(
            "Invalid canonical",
            self.command("add", "../pl", "--name", "Polski", "--surfaces", "panel", ok=False),
        )
        self.assertIn(
            "alias",
            self.command("add", "en-GB", "--name", "English", "--surfaces", "panel", ok=False),
        )
        path = self.locales / "de" / "locale.json"
        doc = read(path)
        for settings, reason in [
            ({"tag": "DE"}, "tag"),
            ({"aliases": ["en-US"]}, "alias"),
            ({"parent": "de"}, "cycle"),
            ({"parent": "es"}, "Unknown parent"),
            ({"catalog": "../../file"}, "unknown settings"),
            ({"nativeName": "<b>Name</b>"}, "plain text"),
            ({"direction": "unknown"}, "rtl"),
        ]:
            with self.subTest(settings=settings):
                write(path, doc | settings)
                self.assertIn(reason, self.command("build", ok=False))

    def test_unavailable_surface_cannot_be_enabled_by_an_incomplete_manifest(self):
        self.command("add", "pl", "--name", "Polski", "--surfaces", "panel")
        for group in read(self.data / "surfaces.json")["panel"]:
            path = self.polish / (group + ".json")
            data = self.simulate_translation(read(self.locales / "en" / path.name))
            write(path, data)
        path = self.polish / "shared.json"
        data = read(path)
        data["updates.available.count"]["few"] = "Dostępne aktualizacje"
        write(path, data)
        error = self.command("check", "pl", ok=False)
        for part in ("shared.json", "updates.available.count", "panel", "few", "count"):
            self.assertIn(part, error)
        data["updates.available.count"]["few"] = "{count} dostępne aktualizacje"
        del data["updates.available.count"]["many"]
        write(path, data)
        error = self.command("check", "pl", ok=False)
        for part in ("shared.json", "updates.available.count", "panel", "many"):
            self.assertIn(part, error)
        self.assertNotIn("locales/pl/", self.command("bundle"))
        self.publish("panel")
        self.assertIn("many", self.command("build", ok=False))


if __name__ == "__main__":
    unittest.main()
