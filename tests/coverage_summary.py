"""Report only the measured lines in production Rust modules from LLVM LCOV."""
import re
import sys
from pathlib import Path


def source_mapping(path):
    # Only use src/*.rs. Each file keeps any inline test module at its end.
    file = Path(path)
    if file.suffix != '.rs' or file.parent.name != 'src':
        return None
    local = Path("src") / file.name
    if not local.is_file():
        return None
    limit = 1 << 31
    for index, line in enumerate(local.read_text().splitlines(), 1):
        if line.startswith("#[cfg(test)]"):
            limit = index
            break
    return (file.name, limit)


def production(file):
    modules = {}
    current = None
    for line in file:
        if line.startswith("SF:"):
            current = source_mapping(line[3:].strip())
        elif line.startswith("DA:") and current:
            num, hits = map(int, line[3:].split(",")[:2])
            name, limit = current
            if num < limit:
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
        name, limit = source_mapping(path)
        lines = path.read_text().splitlines()
        for i, line in enumerate(lines, 1):
            if i >= limit:
                break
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
          "test modules are excluded. Execution does not establish branch or scenario coverage.")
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
