"""Reject unregistered message references and unreviewed first-party product text.

Run alongside i18n.py check, which validates the complete per-locale catalogs.
Keep exceptions human-readable and local to the source file. Each occurrence
requires review, including a second copy of an existing literal.
"""

import ast
import json
import re
import shlex
import sys
from collections import Counter
from html.parser import HTMLParser
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import i18n
import i18n_inventory as inventory

ROOT = inventory.ROOT
ATTRS = {
    "alt", "title", "placeholder", "label", "aria-label", "aria-description",
    "aria-placeholder", "aria-roledescription", "aria-valuetext",
    "data-rail", "data-connection", "data-help", "data-empty",
}
NAMES = {
    "Arivo", "Caddy", "Discord", "Docker", "Docker Buildx", "Docker Compose", "Docker Engine",
    "Docker Hub", "Git", "GitHub", "GitLab", "GitHub Container Registry", "Gitea", "Forgejo",
    "Headscale", "Node.js", "OpenSSH", "Outline", "Outline Manager", "Python", "Telegram",
    "Traefik", "CPU", "DNS", "HTTP", "HTTPS", "ID", "RAM", "SSH", "TLS", "UUID", "vCPU",
}
# Dotted file names, services, addresses and protocol fields can share a
# namespace with messages. Never exempt these inside a translation call.
TOKENS = {
    "account.json", "account.rs", "account.uid", "backup.example.org", "care.rs",
    "discord.com", "discord.js", "discord.py", "docker.io", "docker.service",
    "gateway.tar", "jobs.rs", "migration.rs", "packages.lock.json", "probe.token",
    "server.js", "server.py", "ssh.service", "ssh.socket", "sshd.service", "sshd.socket", "state.json",
    "telegram.rs", "ufw.sha256",
}
WEB_OUTPUT = {
    "toast", "alert", "prompt", "confirm", "confirmAction", "dialog", "heading", "empty",
    "help", "status", "card", "Error", "MessageError", "TypeError", "DOMException",
    "createTextNode", "setCustomValidity", "fillText",
}
RUST_OUTPUT = re.compile(
    r"\b(?:bail!|anyhow!|e?print(?:ln)?!|print_line|context|Text::(?:literal|original))\s*\(\s*$"
)
LABEL = re.compile(
    r"""(?<!\w)(['"]?)\b(?:textContent|innerHTML|innerText|ariaLabel|title|placeholder|alt|label|help|heading|"""
    r"""description|message|caption|tooltip|summary|hint|subject|warning|about)\1\s*[:=]\s*$"""
)
ATTRIBUTE = re.compile(r"""['"]([\w-]+)['"],\s*$""")
REFERENCE = re.compile(r"""\b(?:messageKey|Text\s*\{\s*key)['"]?\s*:\s*$|\bMsg\s*\(\s*$""")
MARKUP = re.compile(r"</[a-zA-Z][\w-]*\s*>|<[a-zA-Z][\w-]*\s+[^>]*=")
SHELL = re.compile(
    r"(?:^|[;|&{(]|\bthen|\bdo|\belse)\s*(?:arivo_(\w+)_(?:msg|fail)|"
    r"echo|printf|die|warn|fail|read -p)\s+"
)
PROSE = re.compile(r"[^\W\d_]{2,}\s+[^\W\d_]{2,}")
SLOT = re.compile(r"""\\[rnt]|\{[\w.:?]*\}|%[-.\d]*[sdiuf]|\$(?:\w+|\{[^}]*\})""")


class Markup(HTMLParser):
    def __init__(self, base):
        super().__init__()
        self.base = base
        self.rows = []

    def handle_data(self, data):
        self.rows.append((self.base + self.getpos()[0] - 1, "display", data))

    def handle_starttag(self, tag, attrs):
        for name, value in attrs:
            if name in ATTRS or (
                name == "value" and dict(attrs).get("type") in {"button", "submit", "reset"}
            ):
                self.handle_data(value or "")
            if name == "data-i18n":
                self.rows.append((self.base + self.getpos()[0] - 1, "panel key", value or ""))


def markup(text, line):
    parser = Markup(line)
    parser.feed(text)
    parser.close()
    return parser.rows


def call_site(node):
    """Include both branches of a conditional label, excluding the condition."""
    while node.parent.type in {"ternary_expression", "parenthesized_expression", "binary_expression"}:
        if node == node.parent.child_by_field_name("condition"):
            return None, None
        if node.parent.type == "binary_expression" and node.parent.child_by_field_name("operator").type != "+":
            return None, None
        node = node.parent
    args = node.parent
    if args.type == "arguments":
        function = (args.parent.child_by_field_name("function")
                    or args.parent.child_by_field_name("constructor"))
        if function:
            parts = [n for n in args.named_children if "comment" not in n.type]
            name = function.text.decode().rsplit(".", 1)[-1].rsplit("::", 1)[-1]
            return name, parts.index(node)
    if args.type == "token_tree" and args.parent.type == "macro_invocation":
        name = args.parent.child_by_field_name("macro").text.decode().split("::")[-1]
        if node.prev_sibling.type == ",":
            return name + "!", 1
    return None, None


def syntax(file, source):
    js = not file.endswith(".rs")
    tree = inventory.PARSERS[".js" if js else ".rs"].parse(source)
    if tree.root_node.has_error:
        raise ValueError(f"{file} cannot be parsed")

    def walk(parent):
        for node, flag in inventory.children(parent):
            if flag == inventory.FIXTURE:
                continue
            kind = node.type
            if kind == "template_string":
                # Keep the surrounding HTML intact. Check expressions recursively.
                pieces = []
                for item in node.named_children:
                    if item.type == "template_substitution":
                        yield from walk(item)
                        pieces.append(" " + "\n" * item.text.count(b"\n"))
                    else:
                        pieces.append(item.text.decode())
                text = "".join(pieces)
            elif kind in {"string", "string_literal", "raw_string_literal"}:
                text = node.text.decode()
                if kind == "raw_string_literal":
                    text = text[text.index('"') + 1:text.rindex('"')]
                else:
                    text = text[1:-1]
            elif (kind == "line_comment" and node.text.startswith(b"///")
                  and file in {"src/main.rs", "src/local_policy.rs"}
                  and parent.type in {"field_declaration_list", "enum_variant_list"}):
                yield node.start_point.row + 1, "display", node.text.decode()[3:]
                continue
            else:
                yield from walk(node)
                continue
            line = node.start_point.row + 1
            pre = source[max(0, node.start_byte - 160):node.start_byte].decode("utf-8", "ignore")
            call, pos = call_site(node)
            attr = ATTRIBUTE.search(pre)
            if call in {"phrase", "translated"} and pos == 0:
                yield line, "panel key", text
            elif (REFERENCE.search(pre) or (call in {"Msg", "tr", "format"} and pos == 0)
                  or (call == "formatMessage" and pos == 1)
                  or (re.search(r"""\bkey['"]?\s*:\s*$""", pre) and i18n.KEY.fullmatch(text))):
                yield line, "key", text
            elif MARKUP.search(text) or (kind == "template_string" and pre.endswith("html")):
                yield from markup(text.replace(r'\"', '"'), line)
            elif pre.endswith("!(") and text.startswith(("cargo:", "cargo::")):
                continue
            elif (
                RUST_OUTPUT.search(pre) or call == "ensure!"
                or parent.type != "ternary_expression" and LABEL.search(pre)
                or call in {"setAttribute", "setLabel"} and attr and attr[1] in ATTRS
                or js and pos == 0 and call in WEB_OUTPUT
                or js and pos == 1 and call in {
                    "button", "primary", "iconButton", "field", "select", "toggle", "setText"
                }
            ):
                yield line, "display", text
            elif (parent.type not in {"match_pattern", "or_pattern", "index_expression", "subscript_expression"}
                  and not inventory.BRANCH.search(pre)):
                yield line, "candidate", text

    yield from walk(tree.root_node)


def script(file, source):
    if file.endswith(".py"):
        for call in ast.walk(ast.parse(source, filename=file)):
            if not isinstance(call, ast.Call) or not call.args:
                continue
            name = getattr(call.func, "id", None) or getattr(call.func, "attr", None)
            if name == "notice" and isinstance(call.args[0], ast.Constant):
                yield call.lineno, "key", "server.package." + call.args[0].value
            elif name in {"print", "input", "exit", "Refused", "ValueError", "RuntimeError", "SystemExit"}:
                for arg in call.args:
                    for part in arg.values if isinstance(arg, ast.JoinedStr) else [arg]:
                        if isinstance(part, ast.Constant) and isinstance(part.value, str):
                            yield part.lineno, "display", part.value
        return
    for row in re.finditer(r"(?:\\\r?\n|[^\n])+", source):
        body = re.sub(r"\\\r?\n", " ", row[0])
        if body.lstrip().startswith("#"):
            continue
        for match in SHELL.finditer(body):
            line = 1 + source.count("\n", 0, row.start())
            group = match[1]
            args = shlex.shlex(body[match.end():], posix=True, punctuation_chars=True)
            args.whitespace_split = True
            for arg in args:
                if group:
                    if not arg.startswith("$"):
                        yield line, "key", f"cli.shell.{group}.{arg}"
                    break
                if arg[:1] in {";", "|", "&", ">", "<", ")", "}"}:
                    break
                if arg.startswith("$") and " " not in arg:
                    continue
                if arg not in {"-e", "-n", "-r"}:
                    yield line, "display", arg


def scan(file, source):
    if file.endswith((".rs", ".js", ".cjs", ".mjs")):
        yield from syntax(file, source)
        return
    text = source.decode("utf-8")
    if file.endswith(".html"):
        yield from markup(text, 1)
    elif file.endswith(".css"):
        for match in re.finditer(r"""/\*.*?\*/|\bcontent\s*:\s*([^;}]+)""", text, re.S):
            if match[1]:
                for literal in re.finditer(r"""url\([^)]*\)|(['"])(.*?)\1""", match[1], re.S):
                    if literal[2]:
                        yield text.count("\n", 0, match.start()) + 1, "display", literal[2]
    elif file.endswith((".sh", ".sh.in", ".py")):
        yield from script(file, text)


def prose(kind, value):
    cleaned = SLOT.sub(" ", value).strip()
    if not inventory.WORD.search(cleaned) or cleaned.strip(" ·:") in NAMES:
        return False
    if kind == "display":
        return True
    if re.match(r"\s*(?:SELECT|INSERT|DELETE|UPDATE|PRAGMA|WITH|AND|CREATE|ALTER)\s", value):
        return False
    if value.startswith(("#", ".", ":", "/", "http:", "https:", "--", "{{", "[{{", '{"',
                         "[Unit]", "Description=", "{HEADER}[Unit]")):
        return False
    if value.isascii() and ("\n" in value or r"\n" in value) and re.search(r"[={}\\$@]", value):
        return False
    return bool(inventory.NON_ASCII_LETTER.search(value) or PROSE.search(cleaned)
                or re.fullmatch(r"[A-Z][a-z]+[\s!.:?]*", cleaned) and SLOT.search(value))


def sources(root):
    for name in ("web", "src", "packaging", "templates"):
        for path in sorted((root / name).rglob("*")):
            file = path.relative_to(root).as_posix()
            if ("tests" in path.relative_to(root).parts or path.name == "tests.rs" or ".test." in path.name
                    or file.startswith("web/vendor/")):
                continue
            if file in {"packaging/package.sh", "packaging/sign_catalog.py"}:
                continue  # Release engineering messages follow the contribution language.
            if file.endswith((".html", ".js", ".mjs", ".cjs", ".rs", ".css", ".sh", ".sh.in", ".py", "/compose.yaml")):
                yield file
    yield "build.rs"


def read(path):
    return json.loads(path.read_bytes(), object_pairs_hook=i18n.unique)


def recipe(file, source, ids, original):
    # Built-ins keep the original signed Russian metadata. Check its exact
    # translation binding without reading the executable recipe as copy.
    name = Path(file).parent.name
    for line, row in enumerate(source.decode().splitlines(), 1):
        found = re.match(r"\s+(about|notice|category):\s*(.*)", row)
        if not found:
            continue
        field, value = found.groups()
        key = ids.get(name, "") if field == "category" else f"recipe.app_{name.replace('-', '_')}.{field}"
        yield line, "panel key", key
        # A reviewed revision can improve the wording while keeping the
        # original recipe bytes intact. Pin that exact source separately.
        if value != json.dumps(original.get(key), ensure_ascii=False):
            yield line, "recipe", f"{field}: {value}"


def findings(root, stats):
    groups = read(root / "i18n/surfaces.json")
    keys = {key: group for group in sorted(set().union(*groups.values()))
            for key in read(root / f"i18n/locales/en/{group}.json")}
    namespaces = {key.split(".")[0] for key in keys}
    ids = dict(re.findall(
        r'"([\w-]+)"\s*=>\s*"(recipe\.group_\w+)"',
        (root / "src/templates.rs").read_text("utf-8"),
    ))
    original = read(root / "i18n/locales/ru/panel.json")
    for file in sources(root):
        path = root / file
        if not path.is_file() or path.is_symlink() or not path.resolve().is_relative_to(root):
            raise ValueError(f"{file} must be a regular project file")
        source = path.read_bytes()
        rows = recipe(file, source, ids, original) if file.endswith("/compose.yaml") else scan(file, source)
        stats["files"] += 1
        for line, kind, value in rows:
            if (kind == "candidate" and i18n.KEY.fullmatch(value)
                    and value.split(".")[0] in namespaces and value not in TOKENS):
                kind = "key"
            if kind in {"key", "panel key"}:
                stats["references"] += 1
                if value not in keys or kind == "panel key" and keys[value] not in groups["panel"]:
                    yield file, line, "missing key", value
            elif kind == "recipe":
                yield file, line, kind, value
            elif prose(kind, value):
                yield file, line, kind, value.strip()


def check(root, stats):
    allowed = Counter()
    for reason, entries in read(root / "tools/i18n_invariants.json").items():
        for file, kind, *values in entries:
            if not reason.strip() or kind not in {"display", "candidate", "recipe"} or not values:
                raise ValueError(f"{file} needs a reason, literal category and exact text")
            allowed.update((file, kind, value) for value in values)
    stats["exceptions"] = allowed.total()
    for file, line, kind, value in findings(root, stats):
        item = file, kind, value
        if allowed[item]:
            allowed[item] -= 1
        else:
            issue = "missing key" if kind == "missing key" else f"untracked {kind} literal"
            yield f"{file}:{line} {issue} {value[:100]!r}"
    for file, kind, value in sorted(allowed.elements()):
        yield f"{file} unused {kind} exception {value[:100]!r}"


if __name__ == "__main__":
    counts = Counter()
    errors = list(check(ROOT, counts))
    if errors:
        print(*errors[:50], sep="\n", file=sys.stderr)
        sys.exit(f"{len(errors)} localization issues")
    print("Localization guard", dict(counts))
