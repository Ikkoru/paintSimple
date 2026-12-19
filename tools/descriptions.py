"""Every text the status bar shows, as a table to reword, and the
rewording written back into the source.

    py -3 tools/descriptions.py list [out.md]    # default: descriptions.md
    py -3 tools/descriptions.py apply [in.md]

`list` writes a Markdown table: where each text lives (file:line), the
item it describes, the current text, whether jspaint has the same text
(jspaint copies MS Paint's strings, so those are Microsoft's wording),
and an empty New column. `apply` reads the table back and, for each row
whose New cell is filled, replaces the quoted text on that line; it
refuses a row whose line no longer holds the text exactly once, and
writes the file after each replacement. Run `cargo fmt --all` after it,
since a longer text can push a line past rustfmt's width.

The table's rows are the texts' line numbers, so `apply` goes with the
`list` run that wrote the file: re-run `list` after editing the source.
"""

import os
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
JSPAINT = os.path.join(os.path.dirname(ROOT), "jspaint")
STR = r'"((?:[^"\\]|\\.)*)"'


def read(rel):
    with open(os.path.join(ROOT, rel), encoding="utf-8", newline="") as f:
        return f.read()


def line_of(text, pos):
    return text.count("\n", 0, pos) + 1


def rows():
    out = []

    def add(rel, text, m, group, item):
        # The text as shown: a Rust string's escaped quotes unescaped,
        # which `apply` escapes again to find it.
        out.append((rel, line_of(text, m.start(group)), item, m.group(group).replace('\\"', '"')))

    rel = "crates/app/src/commands.rs"
    t = read(rel)
    menus = [(m.start(), m.group(1)) for m in re.finditer(r"const (\w+): &\[Item\]", t)]

    def menu_at(pos):
        name = ""
        for start, n in menus:
            if start < pos:
                name = n
        return {"ZOOM": "View > Zoom", "THEMES": "Extras > Themes"}.get(name, name.title())

    for m in re.finditer(r"cmd\(\s*" + STR + r",\s*" + STR + r",\s*[^,]+?,\s*" + STR, t, re.S):
        label = m.group(1).replace("&", "").replace('\\"', '"')
        add(rel, t, m, 3, f"{menu_at(m.start())} > {label}")
    for m in re.finditer(r"Item::Submenu \{ label: " + STR + r", items: \w+, description: " + STR, t):
        add(rel, t, m, 2, f"{menu_at(m.start())} > {m.group(1).replace('&', '')} (submenu)")
    for m in re.finditer(r"pub const RECENT_DESCRIPTION: &str = " + STR, t):
        add(rel, t, m, 1, "File > a recent file")

    rel = "crates/app/src/chrome.rs"
    t = read(rel)
    names = {"FIT_DESCRIPTION": "Tool box > Zoom To Window button",
             "NORMAL_SIZE_DESCRIPTION": "Tool box > Normal Size button"}
    for m in re.finditer(r"pub const (\w+_DESCRIPTION): &str = " + STR, t):
        add(rel, t, m, 2, names.get(m.group(1), m.group(1)))

    rel = "crates/core/src/editor/mod.rs"
    t = read(rel)
    body = re.search(r"pub fn description\(self\) -> &'static str \{(.*?)\n    \}", t, re.S)
    # rustfmt puts a long text in a block on a line of its own.
    for m in re.finditer(r"ToolId::(\w+) => (?:\{\s*)?" + STR, body.group(1)):
        pos = body.start(1) + m.start(2)
        out.append((rel, line_of(t, pos), "Tool box > " + re.sub(r"(?<!^)(?=[A-Z])", " ", m.group(1)),
                    m.group(2)))

    rel = "crates/app/src/ui.rs"
    t = read(rel)
    for m in re.finditer(r'format!\("(Opacity of [^"]*)"', t):
        add(rel, t, m, 1, "Color box > an opacity slider ({button} is left or right, {} the percent)")

    rel = "crates/app/src/files.rs"
    t = read(rel)
    for m in re.finditer(r"set_busy\(Some\((?:format!\()?" + STR, t):
        add(rel, t, m, 1, "While a file is read or written ({} is its name)")
    return sorted(out, key=lambda r: (r[0], r[1]))


def jspaint_strings():
    found = set()
    for rel in ("src/menus.js", "src/tools.js", "src/app.js"):
        path = os.path.join(JSPAINT, rel)
        if os.path.exists(path):
            with open(path, encoding="utf-8") as f:
                found.update(re.findall(r'"((?:[^"\\]|\\.)*)"', f.read()))
    return found


def cell(s):
    return s.replace("|", "\\|")


def uncell(s):
    return s.strip().replace("\\|", "|")


def write_list(path):
    js = jspaint_strings()
    lines = [
        "# Status-bar texts",
        "",
        "Fill the New column for each text to change; leave it empty to keep the text. "
        "`py -3 tools/descriptions.py apply` writes the filled ones into the source. "
        "\"jspaint\" marks a text jspaint has word for word; for the commands and tools "
        "MS Paint 98 has, that is Microsoft's wording. "
        "Keep the `{}` and `{button}` placeholders: the program fills them in.",
        "",
        "| Where | Item | Current | Words | Same in | New |",
        "| --- | --- | --- | --- | --- | --- |",
    ]
    for rel, line, item, text in rows():
        same = "jspaint" if text in js else ""
        lines.append(f"| {rel}:{line} | {cell(item)} | {cell(text)} | {len(text.split())} | {same} |  |")
    with open(path, "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(lines) + "\n")
    print(f"wrote {path}: {len(lines) - 6} texts")


def apply(path):
    with open(path, encoding="utf-8") as f:
        table = [l for l in f.read().splitlines() if l.startswith("| ") and ":" in l.split("|")[1]]
    changed = 0
    for row in table:
        cells = re.split(r"(?<!\\)\|", row)[1:-1]
        where, _item, current, _words, _same, new = (uncell(c) for c in cells)
        if not new or new == current:
            continue
        rel, line = where.rsplit(":", 1)
        full = os.path.join(ROOT, rel)
        with open(full, encoding="utf-8", newline="") as f:
            src = f.read().split("\n")
        i = int(line) - 1
        old_q, new_q = ('"' + t.replace('"', '\\"') + '"' for t in (current, new))
        if i >= len(src) or src[i].count(old_q) != 1:
            # Edits since `list` move lines: the text found once elsewhere
            # in the file is the same row.
            hits = [j for j, l in enumerate(src) if old_q in l]
            if len(hits) != 1 or src[hits[0]].count(old_q) != 1:
                sys.exit(f"{where}: {old_q} is not in the file exactly once; re-run `list`")
            i = hits[0]
        src[i] = src[i].replace(old_q, new_q)
        with open(full, "w", encoding="utf-8", newline="") as f:
            f.write("\n".join(src))
        changed += 1
        print(f"{where}: {current!r} -> {new!r}")
    print(f"{changed} texts changed")


if __name__ == "__main__":
    mode = sys.argv[1] if len(sys.argv) > 1 else "list"
    target = sys.argv[2] if len(sys.argv) > 2 else os.path.join(ROOT, "descriptions.md")
    if mode == "list":
        write_list(target)
    elif mode == "apply":
        apply(target)
    else:
        sys.exit(__doc__)
