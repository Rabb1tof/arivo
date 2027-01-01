"""Exercise localization failures with synthetic, offline product inputs."""

import json
import sys
import tempfile
import unittest
from collections import Counter
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tools"))
import i18n_guard as guard


class Guard(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.root = Path(work.name).resolve()
        self.write("tools/i18n_invariants.json", {})
        self.write("build.rs", "fn main() {}")
        self.write("src/templates.rs", "")
        self.write("i18n/surfaces.json", {"panel": ["panel", "server"], "cli": ["cli"]})
        self.write("i18n/locales/en/panel.json", {"action.save": "Save", "recipe.app_demo.about": "About"})
        self.write("i18n/locales/ru/panel.json", {"recipe.app_demo.about": "Описание"})
        self.write("i18n/locales/en/server.json", {"server.denied": "Denied", "server.package.busy": "Busy"})
        self.write("i18n/locales/en/cli.json", {"cli.shell.boot.help": "Setup"})

    def write(self, file, value):
        path = self.root / file
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(value if isinstance(value, str) else json.dumps(value), encoding="utf-8")

    def errors(self):
        return list(guard.check(self.root, Counter()))

    def test_user_literals(self):
        for file, text, literal in [
            ("src/x.rs", 'fn f(){ bail!("Failure"); }', "Failure"),
            ("src/x.rs", 'fn f(){ ensure!(ok, "Denied"); }', "Denied"),
            ("src/x.rs", 'fn f(){ format!("Hello {name}"); }', "Hello"),
            ("src/x.rs", 'fn f(){ x.context("Ungültig"); }', "Ungültig"),
            ("src/x.rs", 'fn f(){ println!("Чтение {name}"); }', "Чтение"),
            ("src/x.rs", 'const TEXT: &str = r#"Request failed"#;', "Request failed"),
            ("web/x.js", 'toast("Save")', "Save"),
            ("web/x.js", 'toast(ready ? "Done" : phrase("action.save"))', "Done"),
            ("web/x.js", 'setText(field, "Hello " + name)', "Hello"),
            ("web/x.js", 'throw new Error("Unreachable")', "Unreachable"),
            ("web/x.js", 'button("retry", "Retry")', "Retry"),
            ("web/x.js", 'el.textContent = "Abbrechen"', "Abbrechen"),
            ("web/x.js", 'el.setAttribute("aria-label", "Edit")', "Edit"),
            ("web/x.js", 'const form = {placeholder: "Search"}', "Search"),
            ("web/x.js", 'const html = `<p>${name} retired</p>`', "retired"),
            ("web/x.js", 'html`<h1 class="${cls}">${html`<i>Ready</i>`}</h1>`', "Ready"),
            ("web/x.js", 'html`<input data-id="${item.id}" title="Open" />`', "Open"),
            ("web/x.js", 'const note = "Please wait"', "Please wait"),
            ("web/a.html", '<img alt="Backup" src="icon">', "Backup"),
            ("web/a.html", '<button>Weiter</button>', "Weiter"),
            ("web/a.css", 'b::before { content: attr(data-id) " New"; }', "New"),
            ("packaging/setup.py", 'print(f"Welcome {name}")', "Welcome"),
            ("packaging/setup.py", 'raise ValueError("Invalid address")', "Invalid address"),
            ("packaging/setup.sh.in", 'if test -f x; then echo "Done"; fi', "Done"),
            ("packaging/setup.sh", "printf '%s\\n' \\\n 'Try again' >&2", "Try again"),
        ]:
            with self.subTest(file=file, text=text):
                self.write(file, text)
                issue, = self.errors()
                self.assertIn(f"{file}:1 untracked", issue)
                self.assertIn(literal, issue)
                self.write(file, "")

    def test_keys_and_surface_boundaries(self):
        self.write("web/x.js", """
phrase(enabled ? 'action.save' : 'absent.label');
translated('cli.shell.boot.help');
formatMessage(view, 'missing.key');
const menu = ['action.missing'];
phrase('server.js');
const payload = {key: 'gone.code', args: {}};
""")
        self.write("src/x.rs", """
fn f() { Msg("unknown.id"); locale.format("bad.id", &args);
ensure!(ok, crate::language::Msg("missing.nested"));
let item = Text { key: "missing.id", args }; }
""")
        self.write("packaging/run.py", 'notice("absent")')
        self.write("packaging/run.sh", "arivo_boot_msg absent")
        expected = ["absent.label", "cli.shell.boot.help", "missing.key", "action.missing",
                    "server.js", "gone.code", "unknown.id", "bad.id", "missing.id", "missing.nested",
                    "server.package.absent", "cli.shell.boot.absent"]
        failures = self.errors()
        self.assertEqual(len(failures), len(expected))
        for key in expected:
            self.assertTrue(any(f"missing key '{key}'" in line for line in failures), key)

    def test_data_identifiers_and_tests_are_not_copy(self):
        self.write("src/x.rs", """
#[cfg(test)] mod tests { fn bad() { bail!("Test only"); Msg("missing.test"); } }
fn ok() { ensure!(ok, Msg("server.denied")); record("SELECT * FROM items"); }
""")
        self.write("src/tests.rs", 'fn f(){ println!("A fixture"); }')
        self.write("web/vendor/x.js", 'toast("Upstream text")')
        self.write("web/x.test.js", 'toast("Test text")')
        self.write("web/x.js", """
// toast("comment")
const id = "action-id";
const cls = ready ? "summary" : "metrics";
if (value === "Старые данные") toast(name);
html`<button class="save action">${phrase('action.save')}</button>`;
""")
        self.write("web/x.css", '/* content: "Comment" */ b {content: url("asset.png") "→"}')
        self.write("packaging/setup.sh", "arivo_boot_msg help\nprintf '%s' \"$name\"")
        self.write("packaging/setup.py", 'notice("busy")')
        self.assertEqual(self.errors(), [])

    def test_exceptions_are_exact_and_cannot_hide_missing_keys(self):
        self.write("tools/i18n_invariants.json", {"V1 wire value": [["src/x.rs", "candidate", "Пример"]]})
        source = 'const RAW: &str = "Пример";'
        self.write("src/x.rs", source)
        self.assertEqual(self.errors(), [])
        self.write("src/x.rs", "\n" + source + source)
        self.assertEqual(self.errors(), ["src/x.rs:2 untracked candidate literal 'Пример'"])
        self.write("src/x.rs", 'fn f() { Msg("Пример"); }')
        self.assertEqual(self.errors(), ["src/x.rs:1 missing key 'Пример'",
                                         "src/x.rs unused candidate exception 'Пример'"])

    def test_signed_metadata_requires_translation_and_review(self):
        self.write("templates/demo/compose.yaml", 'x-arivo:\n  about: "Описание"\n  name: "Arivo"')
        self.assertEqual(self.errors(), [])
        self.write("templates/demo/compose.yaml", 'x-arivo:\n  about: "New text"')
        self.assertIn("New text", self.errors()[0])
        self.write("i18n/locales/en/panel.json", {})
        self.assertIn("missing key 'recipe.app_demo.about'", self.errors()[0])


if __name__ == "__main__":
    unittest.main()
