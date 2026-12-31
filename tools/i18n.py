"""Validate, scaffold and package the offline Arivo message catalogs."""

import argparse
import hashlib
import json
import re
import runpy
import subprocess
import sys
import unicodedata
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
I18N = ROOT / "i18n"
LOCALES = I18N / "locales"
BASE = "en"
NAME = re.compile(r"[a-z][a-z0-9_]{0,47}")
KEY = re.compile(r"[a-z][a-z0-9_]*(?:\.[a-z][a-z0-9_]*)+")
TAG = re.compile(r"[a-z]{2,3}(?:-[A-Z][a-z]{3})?(?:-(?:[A-Z]{2}|[0-9]{3}))?")
PLACE = re.compile(r"\{([a-z][a-z0-9_]*)\}")
TYPES = {"text", "number", "integer", "message"}
DOCUMENTS = {"docs", "notes"}
PLURALS = {"zero", "one", "two", "few", "many", "other"}


class Invalid(ValueError):
    """A contributor can fix this error in the named input."""


def require(condition, reason):
    if not condition:
        raise Invalid(reason)


def filename(path):
    return path.relative_to(ROOT).as_posix()


def unique(entries):
    data = {}
    for key, value in entries:
        require(key not in data, f"duplicate key {key}")
        data[key] = value
    return data


def read(path):
    require(path.is_file() and not path.is_symlink(), f"{filename(path)} must be a regular file")
    require(path.stat().st_size <= 8 * 1024 * 1024, f"{filename(path)} exceeds 8 MiB")
    try:
        data = json.loads(path.read_text(encoding="utf-8"), object_pairs_hook=unique)
    except ValueError as exc:
        raise Invalid(f"{filename(path)} · {exc}") from exc
    require(isinstance(data, dict), f"{filename(path)} must be a JSON object")
    return data


def encode(data, *, pretty=False):
    return json.dumps(
        data,
        ensure_ascii=False,
        allow_nan=False,
        sort_keys=True,
        indent=2 if pretty else None,
        separators=None if pretty else (",", ":"),
    )


def checksum(data):
    return hashlib.sha256(encode(data).encode()).hexdigest()


def write(path, data):
    text = encode(data, pretty=True) + "\n"
    require(not path.is_symlink(), f"{filename(path)} cannot be a symbolic link")
    if not path.exists() or path.read_text(encoding="utf-8") != text:
        path.write_text(text, encoding="utf-8", newline="\n")


def valid_tag(tag):
    require(isinstance(tag, str) and TAG.fullmatch(tag), f"Invalid canonical language tag {tag!r}")
    # Windows treats these names as devices even with an extension.
    require(tag.lower() not in {"con", "aux", "prn", "nul"}, f"Reserved tag {tag}")


def safe_text(value, where):
    require(isinstance(value, str) and value.strip(), f"{where} needs non-blank text")
    require(len(value) <= 8192, f"{where} exceeds 8192 characters")
    require(not re.search(r"<\s*[/!]?[A-Za-z][^>]*>", value), f"{where} must contain plain text")
    require(
        not any(
            c not in "\n\t"
            and (
                unicodedata.category(c) in {"Cc", "Cs"}
                or unicodedata.bidirectional(c)
                in {"LRE", "RLE", "LRO", "RLO", "PDF", "LRI", "RLI", "FSI", "PDI"}
            )
            for c in value
        ),
        f"{where} contains unsafe control characters",
    )


def definitions():
    require(
        not I18N.is_symlink() and I18N.resolve().is_relative_to(ROOT),
        "Expected a local i18n directory",
    )
    policy = read(I18N / "policy.json")
    require(
        type(policy.get("schema")) is int
        and policy.get("schema") == 1
        and policy.get("defaultLocale") == BASE,
        "Expected schema 1 with English fallback",
    )
    surfaces = read(I18N / "surfaces.json")
    for surface, groups in surfaces.items():
        require(NAME.fullmatch(surface) and isinstance(groups, list), f"Invalid surface {surface}")
        require(
            all(
                isinstance(g, str) and NAME.fullmatch(g) and g not in {"locale", "review", "source"}
                for g in groups
            ),
            f"{surface} has an invalid group",
        )
        require(
            len(groups) == len(set(groups)) and (not groups) == (surface in DOCUMENTS),
            f"{surface} has invalid dependencies",
        )
    required = policy.get("required")
    require(isinstance(required, dict) and BASE in required, "Missing English policy")
    order = policy.get("order")
    require(
        isinstance(order, list)
        and len(order) == len(required)
        and order[0] == BASE
        and set(order) == required.keys(),
        "Expected a display order for required languages",
    )
    for tag, available in required.items():
        valid_tag(tag)
        require(
            isinstance(available, list)
            and all(isinstance(s, str) and s in surfaces for s in available),
            f"Unknown required surface for {tag}",
        )
    require(
        set(surfaces) - DOCUMENTS <= set(required[BASE]), "English must cover every runtime surface"
    )
    return policy, surfaces


def ownership(path, surfaces):
    tag = path.parent.name
    valid_tag(tag)
    doc = read(path)
    require(doc.get("tag") == tag, f"{filename(path)} tag must equal its directory")
    require(
        doc.keys() <= {"tag", "nativeName", "direction", "aliases", "parent", "surfaces"},
        f"{filename(path)} contains unknown settings",
    )
    safe_text(doc.get("nativeName"), filename(path))
    require(
        len(doc["nativeName"]) <= 64 and not set(doc["nativeName"]) & set("\n\t{}[]*`<>/\\"),
        f"{filename(path)} invalid native name",
    )
    require(doc.get("direction") in ("ltr", "rtl"), f"{filename(path)} expected ltr or rtl")
    aliases = doc.get("aliases", [])
    require(isinstance(aliases, list), f"{filename(path)} aliases must be an array")
    for alias in aliases:
        valid_tag(alias)
    if "parent" in doc:
        valid_tag(doc["parent"])
        require(tag != BASE, "English cannot have a parent")
    states = doc.get("surfaces")
    require(
        isinstance(states, dict) and states and states.keys() <= surfaces.keys(),
        f"{filename(path)} needs known surfaces",
    )
    for surface, status in states.items():
        require(status in ("ready", "draft"), f"{filename(path)} · {surface} needs ready or draft")
    return doc


def manifests(surfaces):
    entries = {}
    identities = {}
    require(not LOCALES.is_symlink(), "Language directories must be local")
    for directory in sorted(LOCALES.iterdir()):
        require(
            directory.is_dir() and not directory.is_symlink(),
            f"Unexpected entry {filename(directory)}",
        )
        doc = ownership(directory / "locale.json", surfaces)
        tag = doc["tag"]
        entries[tag] = doc
        for name in [tag, *doc.get("aliases", [])]:
            normalized = name.lower()
            require(normalized not in identities, f"Duplicate tag or alias {name}")
            identities[normalized] = tag
        allowed = {"locale.json", "review.json", "source.json"}
        allowed.update(f"{g}.json" for s in doc["surfaces"] for g in surfaces[s])
        for file in directory.iterdir():
            require(
                file.name in allowed and not file.is_symlink() and file.is_file(),
                f"Unexpected translation file {filename(file)}",
            )
    for tag, doc in entries.items():
        seen = {tag}
        parent = doc.get("parent")
        while parent:
            require(parent not in seen, f"Parent cycle for {tag} at {parent}")
            require(parent in entries, f"Unknown parent {parent} for {tag}")
            seen.add(parent)
            for s, state in doc["surfaces"].items():
                if state == "ready":
                    require(
                        entries[parent]["surfaces"].get(s) == "ready",
                        f"{tag} needs {parent} ready on {s}",
                    )
            parent = entries[parent].get("parent")
    return entries


def categories(tags):
    # Use the same CLDR provider as the browser and cross-check ICU4X in Rust.
    script = """
const tags=JSON.parse(process.argv[1]);
const result={};
for(const tag of tags){
 if (Intl.getCanonicalLocales(tag)[0]!==tag || !Intl.PluralRules.supportedLocalesOf([tag]).length)
   throw Error('Unsupported or noncanonical locale '+tag);
 result[tag]=new Intl.PluralRules(tag).resolvedOptions().pluralCategories.sort();
}
process.stdout.write(JSON.stringify(result))
"""
    run = subprocess.run(
        ["node", "-e", script, encode(tags)],
        capture_output=True,
        text=True,
        timeout=15,
        check=False,
    )
    require(run.returncode == 0, f"Node.js could not load Intl plural rules · {run.stderr[:400]}")
    return json.loads(run.stdout)


def contracts():
    spec = read(I18N / "contracts.json")
    for key, value in spec.items():
        require(
            KEY.fullmatch(key)
            and isinstance(value, dict)
            and value.keys() <= {"args", "plural", "context"},
            f"Invalid contract {key}",
        )
        args = value.get("args", {})
        require(
            isinstance(args, dict)
            and all(
                NAME.fullmatch(k) and isinstance(v, str) and v in TYPES for k, v in args.items()
            ),
            f"{key} needs named text, number, integer or message arguments",
        )
        require(
            "message" not in args.values() or key.startswith("server."),
            f"{key} must belong to the server catalog to include a message",
        )
        if "plural" in value:
            require(
                isinstance(value["plural"], str)
                and args.get(value["plural"]) in {"number", "integer"},
                f"{key} needs a numeric plural argument",
            )
        if "context" in value:
            safe_text(value["context"], key)
    return spec


def check_text(value, spec, variants, where):
    expected = set(spec.get("args", {}))
    if "plural" in spec:
        require(isinstance(value, dict), f"{where} requires plural variants {', '.join(variants)}")
        missing = set(variants) - value.keys()
        extra = value.keys() - set(variants)
        require(
            not missing and not extra,
            f"{where} missing plural variants {sorted(missing)}, unexpected {sorted(extra)}",
        )
        lines = value.items()
    else:
        require(isinstance(value, str), f"{where} expected a string")
        lines = [("text", value)]
    for variant, line in lines:
        context = f"{where} · {variant}"
        safe_text(line, context)
        actual = set(PLACE.findall(line))
        require(
            actual == expected,
            f"{context} missing arguments {sorted(expected - actual)}, unexpected {sorted(actual - expected)}",
        )
        require(
            not re.search(r"[{}]", PLACE.sub("", line)), f"{context} contains invalid interpolation"
        )


def groups_for(names, surfaces):
    return {
        group: sorted(s for s in names if group in surfaces[s])
        for group in sorted({g for s in names for g in surfaces[s]})
    }


def stamp(source, values, spec):
    return {
        "source": checksum([(k, v, spec.get(k)) for k, v in sorted(source.items())]),
        "translation": checksum(values),
    }


# A signed file binds one language to exact version headings. Existing clients
# read the first 24 versions and up to 24 one-line changes of 360 characters.
# New clients retain every version. Neither reader may truncate an entry.
RELEASE = re.compile(
    r"## v(?:0|[1-9]\d*)(?:\.(?:0|[1-9]\d*)){2}(?:-[a-zA-Z0-9-]+(?:\.[a-zA-Z0-9-]+)*)?(?:\+[a-zA-Z0-9-]+(?:\.[a-zA-Z0-9-]+)*)?",
    re.ASCII,
)


def release_literals(policy):
    items = policy.get("notesLiterals")
    require(
        isinstance(items, list)
        and items
        and all(isinstance(item, str) and item.strip() for item in items)
        and len(items) == len(set(items)),
        "Expected unique, nonempty notesLiterals in i18n/policy.json",
    )
    # Prefer the longest matching command, including all its options.
    commands = "|".join(map(re.escape, sorted(items, key=len, reverse=True)))
    return re.compile(commands + r"|[0-9]+(?:\.[0-9]+)*(?:-rc\.[0-9]+)?")


def release_history(tag):
    name = "CHANGELOG.md" if tag == BASE else f"CHANGELOG.{tag}.md"
    path = ROOT / name
    require(path.is_file() and not path.is_symlink(), f"{name} must be a regular file")
    require(path.stat().st_size <= 128 * 1024, f"{name} exceeds the 128 KiB download limit")
    text = path.read_text(encoding="utf-8")
    marker = f"<!-- arivo-notes-v1 {tag} -->"
    lines = text.splitlines()
    require(
        len(lines) >= 5
        and lines[0].startswith("# ")
        and lines[2] == marker
        and text.count("<!-- arivo-notes-") == 1,
        f"{name} needs exactly one language marker {marker}",
    )
    releases = {}
    changes = None
    for line_no, line in enumerate(lines[3:], 4):
        where = f"{name} line {line_no}"
        if not line:
            continue
        if re.fullmatch(r'<a id="[\w-]+"></a>', line):
            # Legacy section links in the canonical English document.
            continue
        if RELEASE.fullmatch(line):
            version = line[4:]
            require(version not in releases, f"{where} duplicate release {version}")
            changes = []
            releases[version] = changes
        elif line.startswith("- "):
            require(changes is not None, f"{where} change outside a release")
            entry = line[2:]
            safe_text(entry, where)
            require(
                entry.strip() == entry and 0 < len(entry) <= 360,
                f"{where} needs 1 to 360 characters without surrounding whitespace",
            )
            require(len(changes) < 24, f"{where} exceeds 24 changes in {version}")
            require(entry not in changes, f"{where} duplicate change in {version}")
            changes.append(entry)
        elif line.startswith("### ") and changes is not None and line[4:].strip():
            continue
        else:
            require(
                changes is None and line_no == 5 and "English" in line,
                f"{where} unrecognized release heading or change",
            )
    require(releases and all(releases.values()), f"{name} has missing or empty releases")
    return releases, checksum(text)


def compare_history(tag, source, other, literals, *, complete):
    # Optional languages may skip versions, never reorder or invent one.
    expected = [version for version in source if complete or version in other]
    require(list(other) == expected, f"{tag} · release versions or order do not match English")
    for version, translated in other.items():
        entries = source[version]
        require(
            len(entries) == len(translated),
            f"{tag} · v{version} change count does not match English",
        )
        for index, (original, value) in enumerate(zip(entries, translated), 1):
            require(
                sorted(literals.findall(original)) == sorted(literals.findall(value)),
                f"{tag} · v{version} change {index} must preserve commands, identifiers and numbers",
            )


def validate(selected=None, *, record=None, offline=False, build=False, generated=False):
    policy, surfaces = definitions()
    entries = manifests(surfaces)
    for tag, names in policy["required"].items():
        for surface in names:
            require(
                entries.get(tag, {}).get("surfaces", {}).get(surface) == "ready",
                f"{tag} · {surface} is required by policy",
            )
    if selected:
        valid_tag(selected)
        require(selected in entries, f"Unknown locale {selected}")
    spec = contracts()
    runtime = {name: groups for name, groups in surfaces.items() if groups}
    published_surfaces = runtime.keys() | {"notes"}
    tags = sorted(
        t
        for t, d in entries.items()
        if any(s in published_surfaces and v == "ready" for s, v in d["surfaces"].items())
    )
    if offline:
        plural = read(I18N / "registry.json").get("pluralCategories", {})
        require(isinstance(plural, dict), "Malformed registry plural categories")
    else:
        all_tags = [t for t, d in entries.items() if d["surfaces"].keys() & published_surfaces]
        plural = categories(all_tags)
    english = {}
    seen = set()
    for group in groups_for(runtime, surfaces):
        path = LOCALES / BASE / (group + ".json")
        catalog = read(path)
        require(catalog, f"{filename(path)} is empty")
        for key in catalog:
            require(
                KEY.fullmatch(key) and len(key) <= 128,
                f"{filename(path)} · invalid message ID {key}",
            )
            require(key not in seen, f"{filename(path)} · duplicate message ID {key}")
            seen.add(key)
        english[group] = catalog
    require(not spec.keys() - seen, f"Unused contracts {sorted(spec.keys() - seen)[:8]}")
    source_notes, source_revision = release_history(BASE)
    literals = release_literals(policy)
    sources = {}
    ready = []
    for tag in dict.fromkeys([*policy["order"], *entries]):
        doc = entries[tag]
        states = doc["surfaces"]
        directory = LOCALES / tag
        approved = {s for s, v in states.items() if v == "ready" and s in runtime}
        requested = approved if offline else set(states)
        if record and selected == tag:
            require(record <= states.keys(), f"Scaffold all requested surfaces for {tag} first")
        review_path = directory / "review.json"
        previous = read(review_path) if review_path.exists() else {}
        report = []
        awaiting_review = []
        for group, owners in groups_for(requested, surfaces).items():
            active = bool(approved.intersection(owners))
            reviewing = bool(record and tag == selected and record.intersection(owners))
            path = directory / (group + ".json")
            source = english[group]
            values = read(path)
            where = f"{filename(path)} · {', '.join(owners)}"
            variants = plural.get(tag)
            require(
                isinstance(variants, list) and "other" in variants and set(variants) <= PLURALS,
                f"{where} needs validated plural categories",
            )
            require(
                not values.keys() - source.keys(),
                f"{where} unknown keys {sorted(values.keys() - source.keys())[:8]}",
            )
            missing = []
            for key in source:
                value = values.get(key)
                if value is None:
                    missing.append(key)
                else:
                    check_text(value, spec.get(key, {}), variants, where + " · " + key)
            if active or reviewing:
                require(
                    not missing,
                    f"{where} missing {len(missing)} translations including {', '.join(missing[:8])}",
                )
            mark = stamp(source, values, spec)
            stale = tag != BASE and previous.get(group) != mark
            if reviewing:
                previous[group] = mark
                stale = False
            if active:
                if stale and not (record and selected != tag):
                    awaiting_review.append(
                        f"{where} has stale English source or unrecorded translations. Review and record {group}"
                    )
                sources[f"{tag}/{group}"] = mark
            report.append(
                f"{group} {len(source) - len(missing)}/{len(source)}"
                + (" draft" if not active else "")
                + (" stale" if stale else "")
            )
        reviewing_notes = bool(record and tag == selected and "notes" in record)
        if states.get("notes") == "ready" or reviewing_notes:
            history, revision = release_history(tag)
            complete = "notes" in policy["required"].get(tag, [])
            compare_history(tag, source_notes, history, literals, complete=complete)
            # Adding a new release must not invalidate a reviewed translation
            # of an earlier version. Edits to any covered source still do.
            basis = (
                source_revision
                if complete
                else checksum([(version, source_notes[version]) for version in history])
            )
            mark = {"source": basis, "translation": revision}
            if reviewing_notes:
                previous["notes"] = mark
            if states.get("notes") == "ready":
                if (
                    tag != BASE
                    and previous.get("notes") != mark
                    and not (record and selected != tag)
                ):
                    awaiting_review.append(
                        f"{tag} · stale release history. Review and record notes"
                    )
                approved.add("notes")
                sources[f"{tag}/notes"] = mark
            coverage = str(len(history)) if complete else f"{len(history)}/{len(source_notes)}"
            report.append(f"notes {coverage} versions, {sum(map(len, history.values()))} changes")
        # Report invalid entries before a missing review receipt in another group.
        require(not awaiting_review, "\n".join(awaiting_review))
        if record and selected == tag and record != {"docs"}:
            write(review_path, previous)
        if selected in (None, tag) and not offline:
            print(tag, " · ".join(report) or "documentation only")
        if approved:
            item = {k: v for k, v in doc.items() if k != "surfaces"}
            item["surfaces"] = sorted(approved)
            # Only expose an index for an existing panel locale. Documentation
            # alone never adds a runtime language, page list or URL.
            if "panel" in approved and states.get("docs") == "ready":
                item["hasGuide"] = True
            ready.append(item)
    if not offline and (not record or "docs" in record):
        # The isolated interpreter does not put tools/ on sys.path. Runtime and
        # release packaging need only the catalogs and their signed notes.
        sync_docs = runpy.run_path(str(ROOT / "tools/i18n_docs.py"))["sync"]
        sync_docs(
            ROOT,
            policy,
            entries,
            record=selected if record else None,
            build=build,
            generated=generated,
        )
    result = {
        "schema": policy["schema"],
        "defaultLocale": BASE,
        "surfaces": {**runtime, "notes": []},
        "locales": ready,
        "pluralCategories": {tag: plural[tag] for tag in tags},
    }
    result["version"] = checksum([result, sources, spec])[:24]
    return result


def scaffold(tag, name, requested, direction):
    valid_tag(tag)
    require(tag != BASE, "English is the source locale")
    _, surfaces = definitions()
    require(
        requested and requested <= surfaces.keys(), f"Choose surfaces from {', '.join(surfaces)}"
    )
    entries = manifests(surfaces)
    directory = LOCALES / tag
    path = directory / "locale.json"
    if tag in entries:
        doc = entries[tag]
        require(not name or doc["nativeName"] == name, f"Preserving the existing name for {tag}")
        require(
            not direction or doc["direction"] == direction,
            f"Preserving the existing direction for {tag}",
        )
    else:
        require(
            all(
                tag.lower() != alias.lower()
                for item in entries.values()
                for alias in item.get("aliases", [])
            ),
            f"{tag} is an existing alias",
        )
        safe_text(name, "--name")
        require(len(name) <= 64 and not set(name) & set("\n\t{}[]*`<>/\\"), "Invalid native name")
        doc = {"tag": tag, "nativeName": name, "direction": direction or "ltr", "surfaces": {}}
    directory.mkdir(exist_ok=True)
    for surface in sorted(requested):
        doc["surfaces"].setdefault(surface, "draft")
    if not path.exists() or read(path) != doc:
        write(path, doc)
    source = {}
    spec = contracts()
    for group, owners in groups_for(doc["surfaces"], surfaces).items():
        part = directory / (group + ".json")
        values = read(part) if part.exists() else {}
        for key, english in read(LOCALES / BASE / (group + ".json")).items():
            values.setdefault(key, None)
            source[key] = {"english": english, "surfaces": owners, **spec.get(key, {})}
        if not part.exists() or read(part) != values:
            write(part, values)
    if source:
        write(directory / "source.json", source)
    if "docs" in requested:
        index = ROOT / "docs" / f"README.{tag}.md"
        require(
            not index.is_symlink() and index.resolve().is_relative_to(ROOT),
            "Invalid documentation path",
        )
        if not index.exists():
            index.parent.mkdir(exist_ok=True)
            index.write_text(
                "# Arivo\n\n<!-- arivo-docs-draft: Replace this comment with the translated "
                "index. See add-language.md and the English source in README.md. -->\n",
                encoding="utf-8",
                newline="\n",
            )
    if "notes" in requested:
        notes = ROOT / f"CHANGELOG.{tag}.md"
        require(not notes.is_symlink(), "Invalid release notes path")
        if not notes.exists():
            notes.write_text(
                f"# Arivo\n\n<!-- arivo-notes-v1 {tag} -->\n\n[English](CHANGELOG.md) · **{doc['nativeName']}**\n",
                encoding="utf-8",
            )
    print(f"{tag} · existing translations and readiness preserved")


def history_files(registry, *, version=None):
    files = {
        ("CHANGELOG.md" if item["tag"] == BASE else "CHANGELOG." + item["tag"] + ".md"): item[
            "nativeName"
        ]
        for item in registry["locales"]
        if "notes" in item["surfaces"]
        and (version is None or version in release_history(item["tag"])[0])
    }
    require("CHANGELOG.md" in files, "English release notes are required")
    return files


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="action", required=True)
    add = sub.add_parser("add", help="Scaffold missing inputs without overwriting translations")
    add.add_argument("tag")
    add.add_argument("--name")
    add.add_argument("--direction", choices=["ltr", "rtl"])
    add.add_argument("--surfaces", required=True)
    check = sub.add_parser("check", help="Validate every contract and show coverage")
    check.add_argument("tag", nargs="?")
    check.add_argument("--generated", action="store_true")
    review = sub.add_parser("record", help="Record source and translation revisions after review")
    review.add_argument("tag")
    review.add_argument("--surfaces", required=True)
    sub.add_parser("build", help="Validate and write the offline locale registry")
    bundle = sub.add_parser(
        "bundle", help="List verified runtime inputs for the offline Rust build"
    )
    bundle.add_argument(
        "--with-notes",
        action="store_true",
        help="Include approved Markdown inputs for the installed release history",
    )
    notes = sub.add_parser(
        "notes", help="List validated release files or render links for the release job"
    )
    notes.add_argument("--links", nargs=2, metavar=("REPOSITORY", "TAG"))
    args = parser.parse_args()
    action = args.action
    if action == "add":
        scaffold(args.tag, args.name, set(args.surfaces.split(",")), args.direction)
        return
    if action == "record":
        require(args.tag != BASE, "Only translations need source revision records")
        validate(args.tag, record=set(args.surfaces.split(",")))
        return
    registry = validate(
        getattr(args, "tag", None),
        offline=action in {"bundle", "notes"},
        build=action == "build",
        generated=getattr(args, "generated", False),
    )
    path = I18N / "registry.json"
    if action == "build":
        write(path, registry)
    if action in {"bundle", "notes"} or getattr(args, "generated", False):
        require(read(path) == registry, "Catalog inputs changed. Run python3 tools/i18n.py build")
    if action == "notes":
        if args.links:
            repo, tag = args.links
            require(
                re.fullmatch(r"[a-zA-Z0-9._-]+/[a-zA-Z0-9._-]+", repo)
                and RELEASE.fullmatch("## " + tag),
                "Invalid release link",
            )
            current = next(iter(release_history(BASE)[0]))
            require(tag == "v" + current, "Release headings must start with the published tag")
            print(
                " · ".join(
                    f"[{name}](https://github.com/{repo}/blob/{tag}/{file})"
                    for file, name in history_files(registry, version=current).items()
                )
            )
        else:
            print(*history_files(registry), sep="\n")
    elif action == "bundle":
        print(registry["version"])
        print("registry.json")
        print("contracts.json")
        if args.with_notes:
            print(*history_files(registry), sep="\n")
        for locale in registry["locales"]:
            for group in groups_for(locale["surfaces"], registry["surfaces"]):
                print("locales/" + locale["tag"] + "/" + group + ".json")
    else:
        print(f"Registry {registry['version']}")


if __name__ == "__main__":
    try:
        main()
    except (Invalid, OSError, ValueError, TypeError, subprocess.TimeoutExpired) as exc:
        sys.exit(f"i18n · {exc}")
