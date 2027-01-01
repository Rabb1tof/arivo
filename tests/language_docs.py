"""Check translation, navigation and revision boundaries in an isolated documentation tree."""

import contextlib
import io
import re
import runpy
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
docs = runpy.run_path(str(ROOT / "tools/i18n_docs.py"))
sync = docs["sync"]


class Documentation(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.root = Path(work.name)
        self.policy = {
            "order": ["en", "ru"],
            "required": {"en": ["docs"], "ru": ["docs"]},
        }
        self.entries = {
            "en": {"nativeName": "English", "surfaces": {"docs": "ready"}},
            "ru": {"nativeName": "Русский", "surfaces": {"docs": "ready"}},
            "de": {"nativeName": "Deutsch", "surfaces": {"panel": "ready"}},
        }
        self.write(
            "README.md", '# Arivo\n\n<a href="docs/start.md#sign-in">Sign in</a>'
        )
        self.write(
            "README.ru.md", '# Arivo\n\n<a href="docs/start.ru.md#вход">Вход</a>'
        )
        self.write("docs/README.md", "# Guides\n\n[Start](start.md)")
        self.write("docs/README.ru.md", "# Руководства\n\n[Начать](start.ru.md)")
        self.write("docs/icon.svg", "<svg></svg>")
        example = "\n\n```sh\n# install\nsudo arivo install --local\n```\n"
        self.write(
            "docs/start.md",
            "# Get started\n\n![Icon](icon.svg)\n\n## Sign in\n\nUse `sudo arivo setup-code`."
            + example,
        )
        self.write(
            "docs/start.ru.md",
            "# Начало\n\n![Значок](icon.svg)\n\n## Вход\n\nВведите `sudo arivo setup-code`."
            + example.replace("# install", "# установка"),
        )
        self.run_sync(record="ru")
        self.run_sync(build=True)

    def write(self, name, text):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text.rstrip() + "\n", encoding="utf-8")

    def read(self, name):
        return (self.root / name).read_text(encoding="utf-8")

    def run_sync(self, **kwargs):
        with contextlib.redirect_stdout(io.StringIO()):
            sync(self.root, self.policy, self.entries, **kwargs)

    def test_partial_translation_has_same_version_links_and_explicit_fallback(self):
        self.entries["pl"] = {"nativeName": "Polski", "surfaces": {"docs": "draft"}}
        index = "docs/README.pl.md"
        self.write(index, "# Pomoc\n\nWybierz temat.")
        self.run_sync(build=True)
        self.assertNotIn("Polski", self.read("docs/README.md"))
        self.run_sync(record="pl")
        self.entries["pl"]["surfaces"]["docs"] = "ready"
        self.run_sync(build=True)
        self.assertIn("[Polski](README.pl.md)", self.read("docs/README.md"))
        self.assertNotIn("Polski", self.read("docs/start.md"))
        self.assertIn("[Arivo](../README.md) (English)", self.read(index))
        self.assertIn("[Get started](start.md) (English)", self.read(index))
        self.assertNotIn("Deutsch", self.read(index))
        self.assertIn("Wybierz temat.", self.read(index))
        self.write(
            "docs/start.pl.md",
            "# Początek\n\n## Logowanie\n\nWpisz `sudo arivo setup-code`.\n\n"
            "```sh\nsudo arivo install --local\n```\n\n![Ikona](icon.svg)",
        )
        with self.assertRaisesRegex(ValueError, "start.pl.md"):
            self.run_sync(build=True)
        self.run_sync(record="pl")
        self.run_sync(build=True)
        self.assertIn("[Początek](start.pl.md)", self.read(index))
        self.assertNotIn("](start.md) (English)", self.read(index))
        self.assertIn("[Polski](start.pl.md)", self.read("docs/start.ru.md"))
        self.assertNotIn("Polski", self.read("README.md"))
        self.run_sync(generated=True)
        before = {p: p.read_bytes() for p in self.root.rglob("*.md")}
        self.run_sync(record="pl")
        self.run_sync(build=True)
        self.assertEqual(before, {p: p.read_bytes() for p in before})

    def test_reject_stale_source_and_translation_before_build(self):
        for name, old, new in [
            ("docs/start.md", "Use ", "Run "),
            ("docs/start.ru.md", "Введите", "Выполните"),
        ]:
            with self.subTest(name=name):
                self.write(name, self.read(name).replace(old, new))
                with self.assertRaisesRegex(ValueError, "start.ru.md.*stale"):
                    self.run_sync(build=True)
                self.run_sync(record="ru")
                self.run_sync(build=True)
                self.run_sync(generated=True)

    def test_generated_links_are_checked_separately_from_content(self):
        name = "README.ru.md"
        self.write(
            name, self.read(name).replace("[English](README.md)", "[English](other.md)")
        )
        with self.assertRaisesRegex(ValueError, "README.ru.md.*navigation"):
            self.run_sync(generated=True)
        self.run_sync(build=True)
        self.run_sync(generated=True)
        self.assertIn("[English](README.md)", self.read(name))

    def test_broken_content_cannot_be_approved_by_recording(self):
        for name, old, new, error in [
            ("README.ru.md", "#вход", "#выход", "anchor"),
            ("README.ru.md", "start.ru.md#вход", "start.md#sign-in", "language"),
            ("README.md", "start.md", "missing.md", "missing"),
            ("README.md", "start.md#sign-in", "../../outside", "outside"),
            ("docs/start.ru.md", "icon.svg", "gone.svg", "missing"),
            ("docs/start.ru.md", "![Значок]", "![]", "alt"),
            ("docs/start.ru.md", "## Вход", "### Вход", "heading"),
            ("docs/start.ru.md", " --local", " --docker", "command"),
            ("docs/start.ru.md", "setup-code", "setup-code --recover", "command"),
            ("docs/start.ru.md", "```sh", "```", "command"),
            ("docs/start.ru.md", "```sh", "sh", "fence"),
        ]:
            with self.subTest(name=name, old=old):
                source = self.read(name)
                self.write(name, source.replace(old, new))
                with self.assertRaisesRegex(ValueError, error):
                    self.run_sync(record="ru")
                self.write(name, source)

    def test_missing_and_orphan_pages(self):
        self.write("docs/start.fr.md", "# Inconnu\n\nEn attente.")
        with self.assertRaisesRegex(ValueError, "start.fr.md"):
            self.run_sync()
        (self.root / "docs/start.fr.md").unlink()
        self.write("docs/new.ru.md", "# Новый раздел\n\nКоманда")
        with self.assertRaisesRegex(ValueError, "new.ru.md"):
            self.run_sync()
        (self.root / "docs/new.ru.md").unlink()
        self.write("docs/more.md", "# More\n\nDetails")
        with self.assertRaisesRegex(ValueError, "more.ru.md"):
            self.run_sync()
        (self.root / "docs/more.md").unlink()
        self.entries["pl"] = {"nativeName": "Polski", "surfaces": {"docs": "ready"}}
        with self.assertRaisesRegex(ValueError, "README.pl.md"):
            self.run_sync()
        self.write("docs/README.pl.md", "# Arivo\n\n<!-- arivo-docs-draft -->")
        with self.assertRaisesRegex(ValueError, "README.pl.md"):
            self.run_sync(record="pl")

    def test_labeled_english_link_on_partial_index(self):
        self.entries["pl"] = {"nativeName": "Polski", "surfaces": {"docs": "draft"}}
        self.write("docs/README.pl.md", "# Pomoc\n\n[Instalacja](start.md)")
        with self.assertRaisesRegex(ValueError, "English fallback"):
            self.run_sync(record="pl")
        self.write("docs/README.pl.md", "# Pomoc\n\n[Instalacja (English)](start.md)")
        self.run_sync(record="pl")
        self.entries["pl"]["surfaces"]["docs"] = "ready"
        self.run_sync(build=True)
        self.run_sync(generated=True)
        self.assertIn(
            "[Instalacja (English)](start.md)", self.read("docs/README.pl.md")
        )

    def test_broken_language_block_or_missing_asset_cannot_be_overwritten(self):
        self.write(
            "README.md", self.read("README.md").replace("/arivo-languages", "end-block")
        )
        with self.assertRaisesRegex(ValueError, "navigation"):
            self.run_sync(build=True)
        self.assertIn("end-block", self.read("README.md"))
        self.write(
            "README.md", self.read("README.md").replace("end-block", "/arivo-languages")
        )
        (self.root / "docs/icon.svg").unlink()
        with self.assertRaisesRegex(ValueError, "icon.svg"):
            self.run_sync()

    def test_source_links_can_use_old_anchor_and_percent_encoding(self):
        start = self.read("docs/start.md")
        self.write(
            "docs/start.md",
            start.replace("## Sign in", '<a id="вход"></a>\n\n## Sign in'),
        )
        self.write(
            "README.md",
            self.read("README.md").replace("#sign-in", "#%D0%B2%D1%85%D0%BE%D0%B4"),
        )
        self.run_sync(record="ru")
        self.run_sync(build=True)
        self.run_sync(generated=True)


class SharedLinks(unittest.TestCase):
    def test_existing_bookmarks_still_resolve_at_the_english_paths(self):
        for page, anchors in {
            "README.md": {"установка", "первый-вход"},
            "docs/installation.md": {"первый-вход", "вход-по-ip"},
            "docs/operations.md": {"удаление", "обновление-и-восстановление"},
            "docs/ssh.md": {"терминал", "выдать-ключ"},
            "tests/README.md": {"параллельные-проверки"},
        }.items():
            with self.subTest(page=page):
                _, text, _ = docs["load"](ROOT, page)
                self.assertFalse(anchors - docs["parse"](page, text)[1])

    def test_release_commands_use_the_same_tag_and_arguments(self):
        base = "https://github.com/Rabb1tof/arivo/releases/"
        stable = base + "latest/download"
        changelog = (ROOT / "CHANGELOG.md").read_text(encoding="utf-8")
        tag = next(
            line[3:] for line in changelog.splitlines() if line.startswith("## v")
        )
        target = base + "download/" + tag
        for page in ("README.md", "README.ru.md"):
            with self.subTest(page=page):
                text = (ROOT / page).read_text(encoding="utf-8").replace(stable, target)
                commands = re.findall(r"^curl -fsSL (.*)$", text, re.MULTILINE)
                for command in (
                    "/install.sh | sh",
                    "/install.sh | sh -s -- --docker",
                    "/install.sh | sh -s -- agent",
                    "/uninstall.sh | sh -s -- --dry-run",
                ):
                    self.assertIn(target + command, commands)


if __name__ == "__main__":
    unittest.main()
