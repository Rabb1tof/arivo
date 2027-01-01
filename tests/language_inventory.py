"""Exercise the language inventory with synthetic source, never application data."""

import collections
import io
import json
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tools"))
import i18n_inventory as audit


class Inventory(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.root = Path(work.name).resolve()

    def scan(self, file, text):
        path = self.root / file
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")
        return list(audit.report(file, self.root))

    def test_javascript_marks_display_text_and_language_dependent_logic(self):
        rows = self.scan(
            "web/title.js",
            """button('save', 'Save');
html`<div title="Details">${user}</div>`;
if (title.startsWith("Срок")) toast("Ошибка");
if (/обновление/.test(body)) show(data["Описание"]);
const scale = { ГБ: 1024, МБ: 1 }[unit];
""",
        )
        self.assertEqual(
            [r["reason"] for r in rows],
            [
                "literal",
                "display call",
                "template text",
                "markup",
                "localized match",
                "display call",
                "localized match",
                "localized field",
                "localized field",
                "localized field",
            ],
        )
        self.assertTrue(all(r["key"] for r in rows if r["disposition"] == audit.COPY))

    def test_rust_test_boundary_and_cli_documentation(self):
        rows = self.scan(
            "src/main.rs",
            """enum Commands {
    /// Display status
    Show,
}
#[cfg(test)]
mod tests { const NAME: &str = "Тест"; }
fn live() { bail!("Ошибка {name} · {port:02}"); }
""",
        )
        self.assertEqual([r["disposition"] for r in rows], [audit.COPY, audit.FIXTURE, audit.COPY])
        self.assertEqual(rows[0]["reason"], "CLI help")
        self.assertEqual(rows[-1]["placeholders"], ["{name}", "{port:02}"])
        self.assertEqual(rows[-1]["line"], 7)
        self.assertEqual(rows[-1]["surface"], "cli")

    def test_style_storage_and_package_decisions_need_review(self):
        for file, text, reason in [
            ("web/a.css", "button[aria-label='Сервер'] {", "selector reads text"),
            ("web/a.css", 'content: "Empty";', "generated text"),
            ("packaging/packages.py", 'if stage == "Загрузка": pass', "localized match"),
            ("src/x.rs", """fn a() { db("SELECT 'Данные'"); }""", "storage with embedded text"),
            ("templates/demo/compose.yaml", 'about: "App"', "signed metadata"),
            ("templates/demo/compose.yaml", 'image: "example/app:1"', "recipe"),
            ("packaging/install.sh", 'echo "Установка %s"', "runtime candidate"),
        ]:
            with self.subTest(file=file):
                (row,) = self.scan(file, text)
                self.assertEqual(row["reason"], reason)

    def test_no_capture_of_user_or_terminal_values_and_repeatable_output(self):
        paths = ["web/targets.js", "web/logs.js", "web/vendor/xterm/terminal.js"]
        for file in paths:
            self.scan(file, 'export const name = "fixture-value";')
        reports = []
        for items in (paths, reversed(paths)):
            out = io.StringIO()
            kinds = audit.inventory(self.root, items, out)
            self.assertEqual(
                kinds, collections.Counter({audit.DATA: 1, audit.EXTERNAL: 2, audit.IDENTIFIER: 2})
            )
            self.assertNotIn("fixture-value", out.getvalue())
            reports.append([json.loads(s) for s in out.getvalue().splitlines()])
        self.assertEqual(*reports)

    def test_invalid_source_is_an_explicit_failure(self):
        with self.assertRaisesRegex(ValueError, "parse"):
            self.scan("web/bad.js", "const value = 'unterminated")
        with self.assertRaisesRegex(ValueError, "regular project file"):
            list(audit.report("web/missing.js", self.root))


if __name__ == "__main__":
    unittest.main()
