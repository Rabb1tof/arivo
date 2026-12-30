"""Verify the data-only workflow and malformed catalog handling in an isolated copy."""

import hashlib
import json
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
        shutil.copytree(ROOT / "i18n", self.data)
        (self.root / "docs").mkdir()
        for path in [*ROOT.glob("CHANGELOG*.md"), *(ROOT / "docs").glob("README*.md")]:
            shutil.copyfile(path, self.root / path.relative_to(ROOT))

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
        self.publish("docs")
        self.command("build")
        self.assertEqual(before["i18n/registry.json"], self.files()["i18n/registry.json"])
        self.assertNotIn("locales/pl/", self.command("bundle"))
        self.command("add", "pl", "--surfaces", "docs,telegram")
        self.assertIn("draft", self.command("check", "pl"))
        self.assertIn("Instrukcja testowa", custom.read_text(encoding="utf-8"))
        self.assertFalse((self.polish / "panel.json").exists())
        self.assertIn("english", read(self.polish / "source.json")["telegram.menu"])
        for group in ("shared", "delivery", "telegram"):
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
        self.assertEqual(set(registry["pluralCategories"]["pl"]), {"one", "few", "many", "other"})
        self.command("add", "pl", "--surfaces", "panel")
        self.assertIn("panel 0/", self.command("check", "pl"))
        self.command("build")
        self.assertEqual(read(self.data / "registry.json"), registry)
        self.publish("panel")
        self.assertIn("missing", self.command("check", "pl", ok=False))
        values = self.simulate_translation(read(self.locales / "en" / "panel.json"))
        values["language.choice"] = "Język"
        write(self.polish / "panel.json", values)
        self.assertIn("unrecorded", self.command("build", ok=False))
        self.command("record", "pl", "--surfaces", "panel")
        self.command("build")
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
        allowed = ("i18n/locales/pl/", "docs/README.pl.md", "i18n/registry.json")
        for path in before.keys() | done.keys():
            if not path.startswith(allowed):
                self.assertEqual(before.get(path), done.get(path), path)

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
        for group in ("panel", "shared"):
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
