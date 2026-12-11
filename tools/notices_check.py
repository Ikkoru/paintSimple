"""Checks THIRD-PARTY-NOTICES.md's table of crates against the crates
`cargo tree` says are linked into paintSimple.exe: every linked crate
must be named in the table's first column, and every crate named there
must still be linked. Proc-macro crates and what only they depend on run
at build time and are left out of both.

    py -3 tools/notices_check.py [--notices PATH]

Exits 1 and names the crates when the two disagree. Run it after any
change to a Cargo.toml or Cargo.lock.
"""
import argparse
import os
import re
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def linked_crates():
    out = subprocess.run(["cargo", "tree", "-p", "paintsimple", "-e", "normal", "--prefix", "depth", "--format", "{p}"],
                         cwd=ROOT, capture_output=True, text=True, encoding="utf-8", check=True).stdout
    linked, inside_macro = set(), None
    for line in out.splitlines():
        m = re.match(r"(\d+)(\S+) v\S+(.*)", line)
        if not m:
            continue
        depth, name, rest = int(m.group(1)), m.group(2), m.group(3)
        # Lines deeper than a proc-macro crate are its own dependencies.
        if inside_macro is not None and depth > inside_macro:
            continue
        inside_macro = depth if "(proc-macro)" in rest else None
        if inside_macro is None:
            linked.add(name)
    return linked - {"paintsimple", "paint-core"}


def listed_crates(path):
    with open(path, encoding="utf-8") as f:
        text = f.read()
    table = text[text.index("## Crates linked"):]
    return {name for row in table.splitlines() if row.startswith("| `")
            for name in re.findall(r"`([^`]+)`", row.split("|")[1])}


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--notices", default=os.path.join(ROOT, "THIRD-PARTY-NOTICES.md"))
    a = ap.parse_args()
    linked, listed = linked_crates(), listed_crates(a.notices)
    unlisted, stale = sorted(linked - listed), sorted(listed - linked)
    if unlisted:
        print("linked but not in the table:", ", ".join(unlisted))
    if stale:
        print("in the table but not linked:", ", ".join(stale))
    if unlisted or stale:
        sys.exit(1)
    print(f"notices: the table names all {len(linked)} linked crates")


if __name__ == "__main__":
    main()
