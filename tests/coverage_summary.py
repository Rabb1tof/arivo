"""Report only the measured lines in production Rust modules from LLVM LCOV."""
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


if __name__ == "__main__":
    with open(sys.argv[1]) as file:
        production(file)
