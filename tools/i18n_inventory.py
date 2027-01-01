"""Produce a local, line-addressable inventory of first-party language surfaces.

Only tracked source or a caller-provided list of source files is read. No live
data, build trees, credentials, translation services or terminal sessions.
"""

import argparse
import ast
import collections
import hashlib
import json
import re
import subprocess
import sys
from pathlib import Path

import tree_sitter_javascript
import tree_sitter_rust
from tree_sitter import Language, Parser

ROOT = Path(__file__).resolve().parents[1]
PARSERS = {
    ".rs": Parser(Language(tree_sitter_rust.language())),
    ".js": Parser(Language(tree_sitter_javascript.language())),
}
# Keep the distinctions visible even in a report that omits literal contents.
COPY = "product-copy"
IDENTIFIER = "protocol-or-identifier"
DATA = "user-data"
EXTERNAL = "third-party-output"
FIXTURE = "test-fixture"
EXCEPTION = "documented-exception"
WORD = re.compile(r"[^\W\d_]", re.UNICODE)
NON_ASCII_LETTER = re.compile(r"[^\W\d_a-zA-Z]", re.UNICODE)
PLACEHOLDER = re.compile(r"(?<!\{)\{([a-zA-Z_0-9]*(?::[^{}]*)?)\}(?!\})|%[sdif]|\$\w+")
BRANCH = re.compile(
    r"(?:\.(?:startsWith|includes|endsWith|match|indexOf|replaceAll|replace|split|starts_with|"
    r"ends_with|contains|strip_prefix|strip_suffix|eq|eq_ignore_ascii_case|find|split_once)"
    r"\(\s*&?\s*|[!=]==?\s*&?\s*)$"
)
FIELD = re.compile(r"(?:\[\s*|\.get\(\s*|\.insert\(\s*)$")
SQL = re.compile(r"^(?:INSERT|UPDATE|DELETE|SELECT|CREATE|ALTER)\s")
NATIVE = {
    "chart": ("chart", "tests/insights_scenarios.py"),
    "telegram": ("telegram", "tests/insights_scenarios.py"),
    "messages": ("delivery", "tests/insights_scenarios.py"),
    "notify": ("delivery", "tests/insights_scenarios.py"),
    "api": ("api-mcp", "tests/http_scenarios.py"),
    "peer": ("agent", "tests/agent_scenarios.py"),
    "fleet": ("agent", "tests/agent_scenarios.py"),
    "bridge": ("agent", "tests/agent_scenarios.py"),
    "external": ("api-mcp", "tests/control_scenarios.py"),
    "templates": ("catalog-ui", "tests/check_catalog.sh"),
    "recipes": ("catalog-ui", "tests/check_catalog.sh"),
    "store": ("history", "tests/http_scenarios.py"),
    "update": ("updates", "tests/cases/update.rs"),
    "rollout": ("updates", "tests/cases/update.rs"),
    "control": ("api-mcp", "tests/control_scenarios.py"),
    "control_queue": ("approvals", "tests/control_scenarios.py"),
    "main": ("cli", "tests/ci_install.sh"),
    "install": ("cli", "tests/ci_install.sh"),
    "local_policy": ("cli", "tests/cases/basic_permissions.rs"),
}


def scope(file):
    path = Path(file)
    top = path.parts[0]
    stem = path.stem
    if top == "web" and path.suffix != ".md":
        return "panel", "tests/controls.cjs"
    if top == "templates":
        return "catalog", "tests/check_catalog.sh"
    if file.startswith("CHANGELOG"):
        return "release-notes", "tests/cases/update.rs"
    if top == ".github" or file in {"AGENTS.md", "CONTRIBUTING.md", "SECURITY.md"}:
        return "contribution", "tests/test_ci_workflows.py"
    if path.suffix == ".md":
        return "docs", "tools/i18n_inventory.py"
    if file.startswith(("tests/ci_", "tests/catalog_updates.py", "tests/check_catalog.sh")):
        return "ci", "tests/test_ci_workflows.py"
    if top == "tests" or path.name == "tests.rs":
        return "tests", file
    if top == "packaging":
        return "installer", "tests/ci_install.sh"
    if top == "src":
        return NATIVE.get(stem, ("server", "cargo test --locked"))
    if top == "i18n":
        return "resources", "tools/i18n.py"
    return "build", "cargo build --locked"


def children(node):
    """Classify Rust test modules as a unit, including tests in otherwise live files."""
    pre = None
    for child in node.named_children:
        if child.type == "attribute_item":
            if re.fullmatch(rb"#\[\s*(?:cfg\(\s*test\s*\)|test|tokio::test)\s*\]", child.text):
                pre = FIXTURE
            else:
                yield child, pre
            continue
        if child.type in {"line_comment", "block_comment"}:
            if child.text.startswith(b"///"):
                yield child, pre
            continue
        yield child, pre
        pre = None


def syntax_rows(file, source):
    ext = Path(file).suffix
    tree = PARSERS[ext].parse(source)
    if tree.root_node.has_error:
        raise ValueError(f"{file} cannot be parsed for the language inventory")

    def walk(node, test=False):
        for child, flag in children(node):
            fixture = test or flag == FIXTURE
            kind = child.type
            if (
                kind == "line_comment"
                and file in {"src/main.rs", "src/local_policy.rs"}
                and node.type in {"field_declaration_list", "enum_variant_list"}
            ):
                yield (
                    child.start_point.row + 1,
                    child.start_point.column + 1,
                    child.text.decode()[3:].strip(),
                    "help",
                    fixture,
                )
                continue
            if kind == "property_identifier" and NON_ASCII_LETTER.search(child.text.decode()):
                yield (
                    child.start_point.row + 1,
                    child.start_point.column + 1,
                    child.text.decode(),
                    "field",
                    fixture,
                )
                continue
            if kind in {"string_literal", "raw_string_literal", "string", "regex_pattern"} or (
                kind == "string_fragment" and node.type == "template_string"
            ):
                value = child.text.decode("utf-8")
                if kind in {"string", "string_literal"}:
                    value = value[1:-1]
                elif kind == "raw_string_literal":
                    value = value[value.find('"') + 1 : value.rfind('"')]
                if not WORD.search(value):
                    continue
                context = ""
                if kind == "regex_pattern" or node.type in {"or_pattern", "match_pattern"}:
                    context = "match"
                elif (
                    node.type in {"index_expression", "subscript_expression"}
                    or node.type == "pair"
                    and child == node.child_by_field_name("key")
                ):
                    context = "field"
                prefix = source[max(0, child.start_byte - 100) : child.start_byte].decode(
                    "utf-8", "ignore"
                )
                suffix = source[child.end_byte : child.end_byte + 30].decode("utf-8", "ignore")
                if BRANCH.search(prefix) or re.match(r"\s*[!=]==?", suffix):
                    context = "match"
                if re.match(r"\s*:(?!:)", suffix) and node.type == "token_tree":
                    context = "field"
                if FIELD.search(prefix) and node.type in {
                    "index_expression",
                    "subscript_expression",
                    "arguments",
                }:
                    context = "field"
                if kind == "string_fragment":
                    context = "template"
                if not context and re.search(
                    r"(?:\b(?:toast|Error|empty|help|confirmAction|status|dialog|heading|card|alert)\("
                    r"|\b(?:button|primary|iconButton|field)\(\s*[^,]+,\s*|(?:bail!|anyhow!|context|println!)\()"
                    r"\s*$",
                    prefix,
                ):
                    context = "display"
                if SQL.match(value):
                    context = "storage"
                yield (
                    child.start_point.row + 1,
                    child.start_point.column + 1,
                    value,
                    context,
                    fixture,
                )
            else:
                yield from walk(child, fixture)

    yield from walk(tree.root_node)


def lines(file, source):
    ext = Path(file).suffix
    if ext in PARSERS:
        yield from syntax_rows(file, source)
        return
    if ext == ".py":
        module = ast.parse(source, filename=file)
        comparisons = {
            child
            for compare in ast.walk(module)
            if isinstance(compare, ast.Compare)
            for child in compare.comparators
        }
        for node in ast.walk(module):
            if (
                isinstance(node, ast.Constant)
                and isinstance(node.value, str)
                and WORD.search(node.value)
            ):
                yield (
                    node.lineno,
                    node.col_offset + 1,
                    node.value,
                    "match" if node in comparisons else "",
                    False,
                )
        return
    for n, line in enumerate(source.decode("utf-8").splitlines(), 1):
        if line.strip() and WORD.search(line):
            yield n, 1, line.strip(), "", False


# These paths identify dynamic inputs. The inventory records their origin,
# never a real value. Read their labels and surrounding messages separately.
STREAMS = {
    "web/logs.js": (EXTERNAL, "service and container logs"),
    "web/ssh-terminal.js": (EXTERNAL, "terminal byte stream"),
    "web/targets.js": (DATA, "server and project names"),
    "src/dependency_git.rs": (DATA, "Git refs and package identifiers"),
    "src/packages.rs": (EXTERNAL, "package manager output"),
    "src/store.rs": (DATA, "original audit evidence"),
    "src/notify.rs": (DATA, "queued payload and destination"),
    "src/recipes.rs": (DATA, "custom recipe content"),
    "src/ssh_protection.rs": (EXTERNAL, "SSH journal and firewall status"),
    "src/rollout.rs": (IDENTIFIER, "version, channel and signed digests"),
    "build.rs": (IDENTIFIER, "compressed web assets and generated protocol bindings"),
    "packaging/package.sh": (IDENTIFIER, "installer, manifest, archive and detached signatures"),
    "packaging/sign_catalog.py": (IDENTIFIER, "signed catalog fields and image digests"),
}


def classify(file, surface, value, context, fixture):
    path = Path(file)
    if fixture or surface == "tests":
        return FIXTURE, "synthetic input or expectation"
    if surface == "docs" or path.suffix == ".md":
        return COPY, "guide or release source"
    if surface == "catalog":
        if re.match(r"(?:category|about|notice):", value):
            return COPY, "signed metadata"
        return IDENTIFIER, "recipe"
    if surface == "resources":
        return COPY, "catalog input"
    if surface in {"contribution", "ci"}:
        if NON_ASCII_LETTER.search(value) or re.search(
            r"\b(?:print|echo|summary|name|title|description|label|placeholder|about|notes)\b",
            value,
        ):
            return COPY, "contributor text"
        return IDENTIFIER, "automation"
    if surface == "build":
        return IDENTIFIER, "schema, protocol or build input"
    if context == "help":
        return COPY, "CLI help"
    if context == "storage":
        return IDENTIFIER, "storage with embedded text" if NON_ASCII_LETTER.search(value) else "SQL"
    if path.suffix == ".css":
        if re.match(r"""content:\s*['"]""", value):
            return COPY, "generated text"
        return IDENTIFIER, "selector reads text" if NON_ASCII_LETTER.search(value) else "style"
    if path.suffix == ".html":
        if NON_ASCII_LETTER.search(value) or re.search(r"aria-label=|>[^<]*[A-Za-z]", value):
            return COPY, "static HTML"
        return IDENTIFIER, "markup"
    if context == "template":
        if NON_ASCII_LETTER.search(value) or re.search(
            r""">\s*[A-Za-z]|(?:title|aria-label|alt|placeholder)=["'][A-Za-z]|^[A-Z][a-z]+\b""",
            value,
        ):
            return COPY, "template text"
        return IDENTIFIER, "markup"
    if context == "display":
        return COPY, "display call"
    if NON_ASCII_LETTER.search(value):
        if context in {"match", "field"}:
            return IDENTIFIER, f"localized {context}"
        return COPY, "runtime candidate"
    if surface == "installer" and re.search(
        r"(?:^|[;{|]\s*)(?:echo|printf|fail|die|warn)\s", value
    ):
        return COPY, "script output"
    if context in {"match", "field"}:
        return IDENTIFIER, context
    if re.search(r"\b[A-Za-z]{2,}\s+[a-z]{3,}\b", value) and path.suffix in PARSERS:
        return COPY, "English phrase to review"
    return IDENTIFIER, "literal"


def report(file, root):
    surface, test = scope(file)
    path = root / file
    if not path.is_file() or path.is_symlink() or not path.resolve().is_relative_to(root):
        raise ValueError(f"{file} is not a regular project file")
    owner = file.rsplit(".", 1)[0].replace("/", ".").replace("-", "_").lstrip(".")
    base = {"surface": surface, "file": file, "owner": owner, "test": test}

    def row(line, column, value, kind, reason):
        tag = hashlib.sha256(value.encode("utf-8")).hexdigest()[:16]
        fields = [m.group() for m in PLACEHOLDER.finditer(value)] if kind == COPY else []
        return dict(
            **base,
            line=line,
            column=column,
            disposition=kind,
            reason=reason,
            key=f"source.{owner}.{tag}" if kind == COPY else None,
            placeholders=fields,
            fingerprint=tag,
        )

    if file in STREAMS:
        disposition, description = STREAMS[file]
        yield row(1, 1, description, disposition, description)
    if file.startswith("web/vendor/") and path.suffix != ".md":
        yield row(1, 1, file, EXTERNAL, "unmodified upstream terminal assets")
        return
    if path.suffix in {".png", ".webp", ".svg", ".pub", ".lock"} or path.name in {
        "LICENSE",
        "package-lock.json",
    }:
        yield row(1, 1, file, EXCEPTION, "image, license, public key or version lock")
        return
    seen = False
    for line, column, value, context, fixture in lines(file, path.read_bytes()):
        disposition, reason = classify(file, surface, value, context, fixture)
        yield row(line, column, value, disposition, reason)
        seen = True
    if not seen:
        yield row(1, 1, file, EXCEPTION, "no text literals")


def tracked(root):
    output = subprocess.check_output(["git", "ls-files", "-z"], cwd=root)
    return sorted(f.decode() for f in output.split(b"\0") if f)


def inventory(root, files, out):
    counts = collections.Counter()
    for file in sorted(files):
        for entry in report(file, root):
            counts[entry["disposition"]] += 1
            print(json.dumps(entry, ensure_ascii=False, separators=(",", ":")), file=out)
    return counts


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--files-from", type=Path, help="Tracked relative paths in a source-only copy"
    )
    args = parser.parse_args()
    files = (
        args.files_from.read_text("utf-8-sig").splitlines() if args.files_from else tracked(ROOT)
    )
    counts = inventory(ROOT, files, sys.stdout)
    print(f"{len(files)} files", dict(counts), file=sys.stderr)


if __name__ == "__main__":
    main()
