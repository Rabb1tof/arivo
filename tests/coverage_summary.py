"""Report only the measured lines in production Rust modules from LLVM LCOV."""
from bisect import bisect_right
from functools import lru_cache
import re
import sys
from pathlib import Path


# Keep line numbers and Rust delimiters intact while ignoring braces and
# attributes in comments, raw strings, quoted strings and character literals.
_LITERAL = re.compile(
    r'//[^\n]*|/\*|\b(?:br|cr|r)(?P<hash>#{0,255})"|'
    r'"(?:\\.|[^"\\])*"|'
    r"'(?:\\(?:x[0-9A-Fa-f]{2}|u\{[0-9A-Fa-f_]+\}|.)|[^'\\\n])'", re.S
)
_COMMENT = re.compile(r'/\*|\*/')
_TEST = re.compile(r'#\s*\[\s*cfg\s*\(\s*test\s*\)\s*\]')
_DELIMITER = re.compile(r'[()[\]{},;]')
_PAIR = {'(': ')', '[': ']', '{': '}'}


def rust_code(text):
    pieces = []
    pos = 0
    while match := _LITERAL.search(text, pos):
        pieces.append(text[pos:match.start()])
        end = match.end()
        if match.group('hash') is not None:
            terminator = '"' + match.group('hash')
            close = text.find(terminator, end)
            if close < 0:
                raise ValueError("Unclosed raw string in Rust source")
            end = close + len(terminator)
        elif match.group() == "/*":
            depth = 1
            for marker in _COMMENT.finditer(text, end):
                depth += 1 if marker.group() == "/*" else -1
                if not depth:
                    end = marker.end()
                    break
            else:
                raise ValueError("Unclosed Rust comment")
        pieces.append(re.sub(r"[^\n]", " ", text[match.start():end]))
        pos = end
    return "".join(pieces) + text[pos:]


def item_end(code, start):
    """Stop at the end of one cfg-gated item, statement or struct field."""
    head = re.compile(r'(?:\s*#\s*\[[^\]]*\])*\s*(?:pub(?:\([^)]*\))?\s+)?').match(code, start)
    prefix = code[head.end():head.end()+256]
    statement = re.match(r'(?:let|use|static|type|const(?!\s+fn))\b', prefix)
    field = re.match(r'\w+\s*:(?!:)', prefix)
    stack = []
    for token in _DELIMITER.finditer(code, start):
        char = token.group()
        if char in _PAIR:
            stack.append(_PAIR[char])
        elif char in ')]}':
            if not stack or stack.pop() != char:
                raise ValueError("Unbalanced cfg(test) element in Rust source")
            if char == '}' and not stack and not statement:
                if not re.match(r'\s*else\b', code[token.end():token.end()+128]):
                    return token.end()
        elif not stack and (char == ';' or (field and char == ',')):
            return token.end()
    raise ValueError("Cannot delimit cfg(test) element in Rust source")


@lru_cache(maxsize=256)
def production_source(text):
    code = rust_code(text)
    starts = [0] + [nl.end() for nl in re.finditer("\n", code)]
    excluded = set()
    end = 0
    for attribute in _TEST.finditer(code):
        if attribute.start() < end:
            continue
        end = item_end(code, attribute.end())
        first = bisect_right(starts, attribute.start())
        last = bisect_right(starts, end - 1)
        excluded.update(range(first, last + 1))
    return code.splitlines(), frozenset(excluded)


def source_mapping(path):
    file = Path(path)
    if file.suffix != '.rs' or file.parent.name != 'src':
        return None
    local = Path("src") / file.name
    if not local.is_file():
        return None
    lines, excluded = production_source(local.read_text(encoding="utf-8"))
    return file.name, lines, excluded


def production(file):
    modules = {}
    current = None
    for line in file:
        if line.startswith("SF:"):
            current = source_mapping(line[3:].strip())
        elif line.startswith("DA:") and current:
            num, hits = map(int, line[3:].split(",")[:2])
            name, _, excluded = current
            if num not in excluded:
                counts = modules.setdefault(name, {})
                counts[num] = counts.get(num, 0) + hits
        elif line.startswith("end_of_record"):
            current = None
    expected = {p.name for p in Path("src").glob("*.rs")}
    if not modules or expected - modules.keys():
        raise ValueError(f"Missing measured Rust modules: {expected - modules.keys()}")
    print("| Rust module | Executed lines | Measured lines | Coverage |")
    print("| --- | ---: | ---: | ---: |")
    total = hit = 0
    for name in sorted(modules):
        lines = modules[name]
        reached = sum(v > 0 for v in lines.values())
        n = len(lines)
        total += n
        hit += reached
        print(f"| {name} | {reached} | {n} | {reached/n:.1%} |")
    print(f"| **Total** | **{hit}** | **{total}** | **{hit/total:.2%}** |")


def functions(file, require_all=False):
    """Match LLVM function entry counters to declared Rust functions by line.

    Fold generic instantiations and separate test/app symbols into one source
    declaration. A hit is execution evidence, not proof of every branch.
    """
    definition = re.compile(r"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?(?:unsafe\s+)?fn\s+(\w+)")
    items = {}
    signatures = {}
    for path in sorted(Path("src").glob("*.rs")):
        name, lines, excluded = source_mapping(path)
        for i, line in enumerate(lines, 1):
            if i in excluded:
                continue
            match = definition.match(line)
            if match:
                items[name, i] = {"name": match.group(1), "seen": False, "hit": False}
                # async_trait may place the entry counter at the opening brace.
                for row in range(i, len(lines)+1):
                    signatures[name, row] = items[name, i]
                    if "{" in lines[row-1] or ";" in lines[row-1]:
                        break
    source = None
    symbols = {}
    for line in file:
        if line.startswith("SF:"):
            source = source_mapping(line[3:].strip())
            symbols = {}
        elif source and line.startswith("FN:"):
            row, key = line[3:].strip().split(",", 1)
            item = signatures.get((source[0], int(row)))
            if item is not None:
                item["seen"] = True
                symbols[key] = item
        elif source and line.startswith("FNDA:"):
            count, key = line[5:].strip().split(",", 1)
            if key in symbols and int(count):
                symbols[key]["hit"] = True
        elif line.startswith("end_of_record"):
            source = None

    measured = sum(v["seen"] for v in items.values())
    reached = sum(v["hit"] for v in items.values())
    if not measured:
        raise ValueError("No matching Rust function counters in LCOV")
    print("### Named Rust functions")
    print()
    print(f"Executed **{reached}/{len(items)}** declarations. LLVM emitted matching counters "
          f"for {measured}. Methods count once per declaration. Closures, generated code and "
          "test-only code are excluded. Execution does not establish branch or scenario coverage.")
    print()
    pending = [(name, i, v) for (name, i), v in items.items() if not v["hit"]]
    if pending:
        print("| Location | Function | Reason |")
        print("| --- | --- | --- |")
        for name, i, data in pending:
            reason = "no hits" if data["seen"] else "no matching counter"
            print(f"| {name}:{i} | `{data['name']}` | {reason} |")
        if require_all:
            raise SystemExit("Some Rust functions have no matching entry hits. Add a scenario or verify the source mapping.")


if __name__ == "__main__":
    with open(sys.argv[1]) as file:
        if "--functions" in sys.argv:
            functions(file, "--require-all" in sys.argv)
        else:
            production(file)
