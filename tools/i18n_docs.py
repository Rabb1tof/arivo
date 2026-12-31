"""Check and build same-revision Markdown navigation for the i18n entry point.

The supported source dialect uses ATX headings, fenced examples, inline links
and images, and HTML anchors. Only the bounded language block is generated.
"""

import hashlib
import html
import posixpath
import re
import unicodedata
from collections import Counter
from pathlib import Path
from urllib.parse import unquote, urlsplit

INDEX = "docs/README.md"
BEGIN = "<!-- arivo-languages -->"
END = "<!-- /arivo-languages -->"
NAVIGATION = re.compile(rf"\n\n^{BEGIN}\n(.*?)^{END}(?=\n|$)", re.MULTILINE | re.DOTALL)
SUFFIX = re.compile(r"\.([a-z]{2,3}(?:-[a-z0-9]+)*)\.md$", re.IGNORECASE)
HEADING = re.compile(r"^(#{1,6})\s+(.+)|^<h1(?: [^>]*)?>(.+)</h1>$", re.MULTILINE)
ID = re.compile(r'<a\s+(?:name|id)=["\']([^"\']+)["\']')
LINK = re.compile(r'(!?)\[([^]\n]*)\]\(([^)\n]+)\)|\b(?:href|src)=["\']([^"\']+)["\']')
CODE = re.compile(r"`([^`\n]+)`")
COMMAND = re.compile(
    r"^(?:sudo|arivo|curl|wget|git|docker|systemctl|journalctl|ssh|openssl|"
    r"python3?|bash|sh|cargo|npm|npx|node|restic|gh|ARIVO_\w+=\S+)\s|^--[\w-]+"
)


def require(valid, message):
    if not valid:
        raise ValueError(message)


def find_pages(root, tags):
    # AGENTS.md is the English instruction entry point. Release histories have
    # their own signed contract. The PR template and vendored files are not guides.
    pages = {}
    paths = [
        p
        for p in root.glob("*.md")
        if p.name != "AGENTS.md" and not p.match("CHANGELOG*.md")
    ]
    for folder in ("docs", "tests", "packaging"):
        directory = root / folder
        require(not directory.is_symlink(), f"{folder} must be a local directory")
        paths.extend(directory.rglob("*.md"))
    for path in sorted(paths):
        name = path.relative_to(root).as_posix()
        require(
            path.is_file()
            and not path.is_symlink()
            and path.resolve() == path
            and path.stat().st_size <= 8 * 1024 * 1024,
            f"{name} must be a regular local Markdown file under 8 MiB",
        )
        suffix = SUFFIX.search(name)
        tag = suffix[1] if suffix else "en"
        require(
            tag in tags and not (suffix and tag == "en"), f"{name} has no docs locale"
        )
        key = SUFFIX.sub(".md", name)
        pages.setdefault(key, {})[tag] = name
    for key in ("README.md", INDEX):
        require(key in pages, f"Missing {key}")
    for key, versions in pages.items():
        require(
            "en" in versions,
            f"Orphan translation {next(iter(versions.values()))} needs {key}",
        )
    return pages


def title_text(text):
    text = LINK.sub(lambda m: m[2] or "", text)
    return html.unescape(re.sub(r"<[^>]*>|\*\*|`", "", text))


def slug(text):
    # Keep letters, combining marks, digits, underscores and hyphens, including
    # repeated separators when removing punctuation (the GitHub heading form).
    return "".join(
        "-" if c == " " else c
        for c in title_text(text).lower()
        if c in " -_" or unicodedata.category(c)[0] in "LMN"
    )


def parse(name, text):
    lines, examples = [], []
    fence, kind, example = None, "", []
    for line in text.splitlines():
        marker = re.fullmatch(r" *(`{3,}|~{3,})(.*)", line)
        if fence:
            if marker and marker[1] == fence and not marker[2].strip():
                fence = None
                if kind in {"sh", "bash", "shell", "console"}:
                    example = [
                        s
                        for s in example
                        if s.strip() and not s.lstrip().startswith("#")
                    ]
                if kind != "markdown":
                    examples.append((kind, tuple(example)))
            else:
                example.append(line)
        elif marker:
            fence, kind, example = marker[1], marker[2].strip(), []
        else:
            lines.append(line)
    require(fence is None, f"{name} has an unterminated code fence")
    visible = "\n".join(lines)
    headings = list(HEADING.finditer(visible))
    levels = [len(m[1] or "#") for m in headings]
    require(
        levels[:1] == [1] and levels.count(1) == 1,
        f"{name} needs a single title heading",
    )
    anchors = set()
    for heading in headings:
        base = slug(heading[2] or heading[3])
        require(base, f"{name} has an empty heading")
        candidate = base
        n = 0
        while candidate in anchors:
            n += 1
            candidate = f"{base}-{n}"
        anchors.add(candidate)
    for value in ID.findall(CODE.sub("", visible)):
        require(value not in anchors, f"{name} duplicate anchor #{value}")
        anchors.add(value)
    title = title_text(headings[0][2] or headings[0][3])
    commands = Counter(code for code in CODE.findall(visible) if COMMAND.search(code))
    return title, anchors, levels, (examples, commands), CODE.sub("", visible)


def load(root, name):
    text = (root / name).read_text(encoding="utf-8")
    stripped, count = NAVIGATION.subn("", text)
    require(
        count <= 1 and BEGIN not in stripped and END not in stripped,
        f"{name} has a malformed navigation block",
    )
    heading = HEADING.search(stripped)
    require(heading is not None, f"{name} needs a title heading")
    body = stripped[heading.end() :].strip()
    require(
        body and "<!-- arivo-docs-draft" not in stripped, f"{name} is still a draft"
    )
    return text, stripped, heading.end()


def check_links(root, name, visible, tag, editions, parsed, active):
    targets = Counter()
    require(not re.search(r"\]\(\s*\)", visible), f"{name} has an empty link")
    for image in re.findall(r"<img\s+[^>]*>", visible):
        require(
            re.search(r"""\balt=["'][^"']*["']""", image),
            f"{name} image needs alt text",
        )
    for match in LINK.finditer(visible):
        image, label, link, attribute = match.groups()
        require(not image or label.strip(), f"{name} image needs alt text")
        url = html.unescape(link or attribute)
        parts = urlsplit(url)
        if parts.scheme or parts.netloc:
            require(
                parts.scheme in {"http", "https"}
                and parts.hostname
                and not re.search(r"\s", url),
                f"{name} invalid external link {url}",
            )
            targets[url] += 1
            continue
        path = unquote(parts.path)
        dest = (
            posixpath.normpath(posixpath.join(posixpath.dirname(name), path))
            if path
            else name
        )
        require(
            not dest.startswith(("/", "../"))
            and dest != ".."
            and "\\" not in dest
            and ":" not in dest
            and (root / dest).resolve().is_relative_to(root),
            f"{name} link outside the repository {url}",
        )
        require((root / dest).exists(), f"{name} missing target {url}")
        key = dest
        if dest == f"CHANGELOG.{tag}.md":
            key = "CHANGELOG.md"
        elif (
            dest == "CHANGELOG.md"
            and tag != "en"
            and (root / f"CHANGELOG.{tag}.md").exists()
        ):
            raise ValueError(f"{name} wrong language for {url}, use {tag}")
        if dest == "AGENTS.md" and tag != "en":
            require(
                "English" in (label or ""),
                f"{name} mark the English fallback for {url}",
            )
        if dest in editions:
            key, other = editions[dest]
            expected = tag if (key, tag) in active else "en"
            require(
                other == expected, f"{name} wrong language for {url}, use {expected}"
            )
            if other != tag:
                require(
                    "English" in (label or ""),
                    f"{name} mark the English fallback for {url}",
                )
        if parts.fragment and dest.endswith(".md"):
            if dest not in parsed:
                parsed[dest] = parse(dest, (root / dest).read_text(encoding="utf-8"))
            require(
                unquote(parts.fragment) in parsed[dest][1],
                f"{name} missing anchor {url}",
            )
        targets[key] += 1
    return targets


def navigation(key, tag, pages, active, tags, entries, parsed, stamp, partial):
    name = pages[key][tag]

    def link(label, dest):
        return f"[{label}]({posixpath.relpath(dest, posixpath.dirname(name) or '.')})"

    options = []
    for other in tags:
        if other == tag:
            options.append(f"**{entries[other]['nativeName']}**")
        elif (key, other) in active:
            options.append(link(entries[other]["nativeName"], pages[key][other]))
    lines = [BEGIN, " · ".join(options)]
    if stamp:
        lines.append(stamp)
    if key == INDEX and partial:
        lines.extend(
            [
                "",
                "<details>",
                "<summary>English · " + entries[tag]["nativeName"] + "</summary>",
                "",
            ]
        )
        for topic, versions in sorted(pages.items()):
            if topic == INDEX:
                continue
            local = (topic, tag) in active
            target = versions[tag] if local else topic
            label = parsed[target][0].replace("[", "\\[").replace("]", "\\]")
            lines.append("- " + link(label, target) + ("" if local else " (English)"))
        lines.extend(["", "</details>"])
    return "\n".join([*lines, END])


def sync(root: Path, policy, entries, *, record=None, build=False, generated=False):
    """Validate all ready pages. Recording acknowledges only the selected locale."""
    tags = {
        tag: entries[tag]["surfaces"]["docs"]
        for tag in dict.fromkeys([*policy["order"], *entries])
        if "docs" in entries[tag]["surfaces"]
    }
    complete = {
        tag for tag, surfaces in policy["required"].items() if "docs" in surfaces
    }
    require("en" in complete, "Policy must include English documentation")
    pages = find_pages(root, tags)
    editions = {
        name: (key, tag)
        for key, versions in pages.items()
        for tag, name in versions.items()
    }
    active = set()
    docs = {}
    parsed = {}
    for tag, state in tags.items():
        if state != "ready" and tag != record:
            continue
        for key, versions in pages.items():
            if tag not in versions:
                require(
                    tag not in complete and key != INDEX,
                    f"Missing {key[:-3]}.{tag}.md for {tag} docs",
                )
                continue
            name = versions[tag]
            docs[name] = load(root, name)
            parsed[name] = parse(name, docs[name][1])
            active.add((key, tag))
    links = {
        name: check_links(
            root, name, parsed[name][-1], editions[name][1], editions, parsed, active
        )
        for name in docs
    }
    for guide in ("AGENTS.md", ".github/PULL_REQUEST_TEMPLATE.md"):
        path = root / guide
        if path.is_file():
            require(path.resolve() == path, f"{guide} must be a local file")
            check_links(
                root,
                guide,
                path.read_text(encoding="utf-8"),
                "en",
                editions,
                parsed,
                active,
            )
    for key, tag in sorted(active):
        if tag == "en" or (key == INDEX and tag not in complete):
            continue
        name = pages[key][tag]
        require(
            parsed[name][2] == parsed[key][2],
            f"{name} heading levels differ from {key}",
        )
        require(
            parsed[name][3] == parsed[key][3],
            f"{name} command examples differ from {key}",
        )
        require(links[name] == links[key], f"{name} links or assets differ from {key}")
    revisions = {
        name: hashlib.sha256(body.encode()).hexdigest()
        for name, (_, body, _) in docs.items()
    }
    writes = {}
    for name, (original, body, offset) in docs.items():
        key, tag = editions[name]
        stamp = ""
        if tag != "en":
            stamp = f"<!-- source-sha256: {revisions[key]} translation-sha256: {revisions[name]} -->"
            if record is None:
                current = NAVIGATION.search(original)
                require(
                    current and stamp in current[1],
                    f"{name} stale or unrecorded translation of {key}. Review and record {tag} docs",
                )
        block = navigation(
            key, tag, pages, active, tags, entries, parsed, stamp, tag not in complete
        )
        expected = body[:offset] + "\n\n" + block + body[offset:]
        if expected != original:
            require(
                not generated,
                f"{name} navigation is stale. Run python3 tools/i18n.py build",
            )
            if build or tag == record:
                writes[name] = expected
    for name, text in writes.items():
        (root / name).write_text(text, encoding="utf-8", newline="\n")
    for tag, state in tags.items():
        count = sum(tag in versions for versions in pages.values())
        print(
            f"{tag} docs {count}/{len(pages)}" + (" draft" if state != "ready" else "")
        )
