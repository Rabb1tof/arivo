"""Offline installer and CLI checks. No system changes, downloads or elevated privileges."""
import argparse
import importlib.util
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location("installer", ROOT / "tools/installer_catalog.py")
installer = importlib.util.module_from_spec(spec)
spec.loader.exec_module(installer)


def run(argv, *, language=None, code=0, stdin=""):
    env = os.environ.copy()
    env.pop("ARIVO_LANGUAGE", None)
    if language:
        env["ARIVO_LANGUAGE"] = language
    result = subprocess.run(argv, text=True, capture_output=True, input=stdin, env=env, timeout=15)
    assert result.returncode == code, (result.returncode, code)
    return result


class Installer(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.locales = installer.active_locales()
        cls.catalogs = {
            tag: {
                k.removeprefix("cli.shell."): value
                for k, value in installer.read(f"locales/{tag}/cli.json").items()
                if k.startswith("cli.shell.")
            }
            for tag, row in cls.locales.items() if "cli" in row["surfaces"]
        }
        cls.script = installer.generate(installer.BOOT, cls.locales, cls.catalogs)

    def test_artifacts_parse_and_rebuild_identically(self):
        for name in installer.SCRIPTS + (installer.BOOT,):
            script = installer.generate(name, self.locales, self.catalogs)
            self.assertEqual(script, installer.generate(name, self.locales, self.catalogs))
            run(["sh", "-n"], stdin=script)
            self.assertNotIn("# @messages", script)
        run(["sh", "-n"], stdin=self.script.split("<<'ARIVO_INSTALL'\n")[1].split("\nARIVO_INSTALL\n")[0])

    def test_bootstrap_help_and_validation_before_privileges(self):
        for operation in ("install", "uninstall"):
            # Never run the real privileged branch, even on a failed assertion.
            script = self.script.split('    [ "$(uname -s)"')[0] + '\n    exit 97\n}\narivo_bootstrap "$@"\n'
            args = ["sh", "-ec", f"operation={operation}\n" + script, "bootstrap"]
            key = "boot.uninstall" if operation == "uninstall" else "boot.panel"
            for flags, env, tag in [
                ([], None, "en"),
                (["--language", "de_AT"], "ru", "de"),
                (["--language=RU-RU"], None, "ru"),
                ([], "de-CH", "de"),
                (["--language", "zz"], "de", "en"),
            ]:
                result = run([*args, "--help", *flags], language=env)
                self.assertIn(self.catalogs[tag][key], result.stdout)
                self.assertIn("ARIVO_LANGUAGE", result.stdout)
                for choice in ("English (en)", "Deutsch (de)", "Русский (ru)"):
                    self.assertIn(choice, result.stdout)
                for flag in (["--dry-run", "--keep-apps", "--yes"] if operation == "uninstall"
                             else ["--proxy caddy", "--proxy traefik", "--proxy none", "--profile all"]):
                    self.assertIn(flag, result.stdout)
                self.assertEqual(result.stderr, "")
            for flags in (["--language"], ["--language="], ["--language", "--yes"],
                          ["--language=ru", "--language", "en"]):
                result = run([*args, *flags], code=2)
                self.assertIn("--language", result.stderr)
            denied = run([*args, "--language", "de", "--bad-SECRET"], code=2)
            self.assertNotIn("SECRET", denied.stderr)
            self.assertIn(self.catalogs["de"]["boot.remove_args" if operation == "uninstall" else "boot.arg"], denied.stderr)

    def test_language_option_preserves_arguments_and_setup_code_is_not_a_template(self):
        script = self.script.split('    [ "$(uname -s)"')[0] + """
    printf '%s\\n' "$ARIVO_LANGUAGE" "$@"
}
arivo_bootstrap "$@"
"""
        argv = ["sh", "-ec", 'operation=install\n' + script, "installer"]
        flags = ["--profile", "observe", "--enable", "apps,ssh", "--port", "18731"]
        for before, after in [(["--language", "de"], []), ([], ["--language=de"])]:
            out = run([*argv, *before, "agent", *flags, *after])
            self.assertEqual(out.stdout.splitlines(), ["de", "--agent", *flags])
        script = installer.generate("install.sh", self.locales, self.catalogs)
        self.assertIn("printf 'ARIVO_SETUP_CODE   %s\\n' \"$code\"", script)
        self.assertEqual(script.count('"$code"'), 1)
        self.assertNotIn("ARIVO_LANGUAGE=", script)

    def test_no_interpretation_of_values_or_quoted_catalog_text(self):
        text = "' $name '%s' $(printf unexpected) \\\\ %b\nARIVO_INSTALL\n{port}: {address} {port}"
        value = installer.statement("install.public", text)
        self.assertNotIn("\n", value)
        address = "'\"$\\ %s $(printf unexpected) {port}"
        output = run(["sh", "-ec", value, "check", "public", address, "8731"]).stdout
        self.assertEqual(output, text.replace("{port}", "8731").replace("{address}", address) + "\n")
        with self.assertRaises(ValueError):
            installer.statement("install.public", "missing {port}")

    def test_fourth_language_only_needs_data(self):
        locales = self.locales | {
            "pl": {"tag": "pl", "nativeName": "Polski", "aliases": ["pl-PL"], "surfaces": ["cli"]},
            "fr": {"tag": "fr", "nativeName": "Français", "surfaces": ["docs"]},
        }
        catalogs = self.catalogs | {"pl": self.catalogs["en"] | {"boot.panel": "Panel testowy"}}
        script = installer.generate(installer.BOOT, locales, catalogs)
        preview = script.split('    [ "$(uname -s)"')[0] + '\n    exit 97\n}\narivo_bootstrap "$@"\n'
        out = run(["sh", "-ec", "operation=install\n" + preview, "check", "--help"], language="PL_pl")
        self.assertIn("Polski (pl)", out.stdout)
        self.assertIn("Panel testowy", out.stdout)
        self.assertNotIn("Français", out.stdout)


def binary_checks(binary):
    version = run([binary, "--version"]).stdout
    assert version.startswith("arivo ")
    for tag in ("en", "ru", "de"):
        source = installer.read(f"locales/{tag}/cli.json")
        server = installer.read(f"locales/{tag}/server.json")
        assert run([binary, "--language", tag, "--version"]).stdout == version
        for command in ["install", "uninstall", "recover-reinstall", "settings", "lan", "join", "agent", "setup-code", "update", "rollback", "removals", "serve"]:
            help_text = run([binary, command, "--help"], language=tag).stdout
            assert source["cli.command." + command.replace("-", "_")] in help_text
            assert "--language" in help_text and "ARIVO_LANGUAGE" in help_text
            assert "L-" not in help_text
            if command in {"install", "settings"}:
                assert (source["cli.option.profile"] in help_text) == (command == "install")
                assert (source["cli.option.profile_settings"] in help_text) == (command == "settings")
        bad = run([binary, "--language", tag, "install", "--port=secret-invalid"], code=2)
        assert source["cli.invalid_value"] in bad.stderr and "--port" in bad.stderr
        assert "secret-invalid" not in bad.stderr
        bad = run([binary, "install", "--native", "--docker", "--language", tag], code=2)
        assert source["cli.conflict"] in bad.stderr
        with tempfile.TemporaryDirectory() as home:
            denied = run([binary, "--home", home, "join", "--language", tag, "--yes"],
                         code=1, stdin="!private-invitation!\n")
            assert server["server.automation.invite_invalid"] in denied.stderr
            assert "private-invitation" not in denied.stderr
            assert not list(Path(home).iterdir())
    print("ok  CLI help, versions, argument errors and invalid invitation in EN/RU/DE")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path)
    options = parser.parse_args()
    suite = unittest.defaultTestLoader.loadTestsFromTestCase(Installer)
    if not unittest.TextTestRunner(verbosity=2).run(suite).wasSuccessful():
        raise SystemExit(1)
    if options.binary:
        binary_checks(options.binary.resolve())
