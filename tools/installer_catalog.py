"""Embed reviewed CLI messages in the offline, POSIX-only installer artifacts.

Build and packaging validate the shared registry with i18n.py first. Only the
generator writes shell syntax. Text is always a single-quoted printf argument.
Values can be reordered, never evaluated or used as formats.
"""
import json
import os
from pathlib import Path
import re
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
SCRIPTS = ("ufw.sh", "install.sh", "docker-install.sh", "panel-container.sh")
BOOT = "bootstrap.sh.in"
MARK = re.compile(r"^# @messages ([a-z]+)$", re.MULTILINE)
SLOT = re.compile(r"\{([a-z][a-z0-9_]*)\}")
TAG = re.compile(r"[a-zA-Z0-9-]{1,32}")

# Argument positions are independent of placeholder order in every language.
ARGS = {
    "boot.choices": ("language", "choices"),
    "boot.tool": ("tool",),
    "install.public": ("address", "port"),
    "install.network": ("challenge", "address"),
    "install.panel": ("url",),
    "install.port": ("port",),
    "install.retry": ("address",),
    "install.local": ("port",),
    "install.http": ("ip", "port"),
    "install.http_prompt": ("address", "port"),
    "install.browser": ("port",),
    "ufw.removed": ("port", "ip"),
    "ufw.renamed": ("port",),
    "ufw.added": ("port", "ip"),
    "ufw.active": ("address", "challenge", "port"),
    "ufw.open_prompt": ("ports", "address"),
}


def read(path):
    return json.loads((ROOT / "i18n" / path).read_text(encoding="utf-8"))


def require(ok, message):
    if not ok:
        raise ValueError(message)


def quote(value):
    require(not any(c in value for c in "\n\r\0"), "Invalid shell literal")
    return "'" + value.replace("'", "'\"'\"'") + "'"


def literal(line, names):
    return "".join(
        '"${' + str(2 + names.index(text)) + '}"' if i % 2 else quote(text)
        for i, text in enumerate(SLOT.split(line))
    )


def statement(key, value):
    names = ARGS.get(key, ())
    require(isinstance(value, str) and value.strip(), f"cli.shell.{key} needs text")
    require(set(SLOT.findall(value)) == set(names), f"cli.shell.{key} expected arguments {names}")
    require(not re.search(r"[{}]", SLOT.sub("", value)), f"Invalid placeholder in cli.shell.{key}")
    lines = value.split("\n")
    # Keep one physical shell line even inside the quoted sudo here-document.
    # No translated line can terminate that document.
    if key.endswith("_prompt"):
        require(len(lines) == 1, f"cli.shell.{key} must fit on one line")
        return "printf '%s' " + literal(value, names)
    return "printf '%s\\n' " + " ".join(literal(line, names) for line in lines)


def active_locales():
    registry = read("registry.json")
    locales = {row["tag"]: row for row in registry["locales"]}
    require(registry["defaultLocale"] == "en", "Expected an English fallback")
    for tag in locales:
        require(TAG.fullmatch(tag), "Invalid registry tag")
    return locales


def bootstrap(locales):
    lines = ["arivo_select_language() {", '    case "$1" in']
    choices = []
    for tag, locale in locales.items():
        selected = locale
        for _ in locales:
            if "cli" in selected["surfaces"]:
                break
            if not selected.get("parent"):
                selected = None
                break
            selected = locales[selected["parent"]]
        else:
            raise ValueError("Installer locale cycle")
        if not selected:
            continue
        if tag == selected["tag"]:
            choices.append(f"{locale['nativeName']} ({tag})")
        alternatives = []
        for alias in (tag, *locale.get("aliases", [])):
            require(TAG.fullmatch(alias), "Invalid installer alias")
            alternatives.append("".join(
                "[-_]" if c == "-" else f"[{c.lower()}{c.upper()}]" if c.isalpha() else c
                for c in alias
            ))
        lines.append(f'        {"|".join(alternatives)}) ARIVO_LANGUAGE={selected["tag"]} ;;')
    lines.extend(["        *) ARIVO_LANGUAGE=en ;;", "    esac",
                  "    export ARIVO_LANGUAGE", "}", "arivo_choices=" + quote(" · ".join(choices))])
    return lines


def generate(name, locales, catalogs):
    source = (ROOT / "packaging" / name).read_text(encoding="utf-8")

    def block(match):
        domain = match[1]
        function = "arivo_" + domain + "_msg"
        prefix = domain + "."
        calls = set(re.findall(r"\barivo_" + domain + r"_(?:msg|fail) ([a-z][a-z_0-9]*)\b", source))
        keys = sorted(k[len(prefix):] for k in catalogs["en"] if k.startswith(prefix))
        require(keys and set(keys) == calls, f"{name} · {domain} calls differ: {calls ^ set(keys)}")
        lines = bootstrap(locales) if domain == "boot" else []
        lines += [function + "() {", '    case "${ARIVO_LANGUAGE:-en}:$1" in']
        for tag in [t for t in catalogs if t != "en"] + ["en"]:
            pattern = "*" if tag == "en" else tag
            for key in keys:
                output = statement(prefix + key, catalogs[tag][prefix + key])
                lines.append(f"        {pattern}:{key}) {output} ;;")
        lines += ["        *) return 2 ;;", "    esac", "}"]
        return "\n".join(lines)

    script, matches = MARK.subn(block, source)
    require(matches == (2 if name == BOOT else 1), f"{name} · missing catalog marker")
    size = len(script.encode())
    require(size < (620000 if name == BOOT else 120000), f"{name} exceeds the script size limit")
    return script


def main():
    locales = active_locales()
    catalogs = {}
    for tag, locale in locales.items():
        if "cli" in locale["surfaces"]:
            catalog = read(f"locales/{tag}/cli.json")
            catalogs[tag] = {k.removeprefix("cli.shell."): v for k, v in catalog.items() if k.startswith("cli.shell.")}
    require("en" in catalogs, "English CLI catalog required")
    mode, = sys.argv[1:]
    if mode == "bootstrap":
        sys.stdout.buffer.write(generate(BOOT, locales, catalogs).encode())
        return
    if mode == "ufw":
        sys.stdout.buffer.write(generate("ufw.sh", locales, catalogs).encode())
        return
    require(mode in ("build", "check"), "Usage: installer_catalog.py build|check|bootstrap|ufw")
    result = {name: generate(name, locales, catalogs) for name in SCRIPTS + (BOOT,)}
    # These two scripts run together as a single sh -c argument.
    require(len((result["ufw.sh"] + result["install.sh"]).encode()) < 128000,
            "The embedded installer exceeds the Linux argument size limit")
    for name, script in result.items():
        if mode == "check":
            subprocess.run(["sh", "-n"], input=script.encode(), check=True)
        elif name != BOOT:
            (Path(os.environ["OUT_DIR"]) / name).write_bytes(script.encode())


if __name__ == "__main__":
    try:
        main()
    except (ValueError, KeyError, OSError, subprocess.CalledProcessError) as error:
        sys.exit(f"installer · {error}")
