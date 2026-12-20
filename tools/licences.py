"""Writes THIRD-PARTY-LICENSES.txt: the licence text of everything cargo
links into paintSimple.exe, the Rust standard library included. The About
box shows it, so every copy of the executable carries the texts.

    py -3 tools/licences.py           write the file
    py -3 tools/licences.py --check   fail when it is out of date

Run it after any change to a Cargo.toml or Cargo.lock, and after a Rust
update. The texts come from each crate's source in the cargo registry and
from the toolchain's own documentation (`rustup component add rust-docs`).

A crate under a choice of licences is taken under MIT where that is one
of them. Crates whose licences differ only in the copyright notice share
one copy of the text, under the notices of all of them.
"""
import argparse
import html
import json
import os
import re
import subprocess
import sys

from notices_check import ROOT, linked_crates

OUT = os.path.join(ROOT, "THIRD-PARTY-LICENSES.txt")
# A crate published without its licence file, and the crate of the same
# repository whose file is used for it.
SAME_REPOSITORY = {"zune-inflate": "zune-core"}
# The crates inside the standard library that end up in a Windows
# program. The rest of it belongs to the Rust project, and cfg-if and
# windows-link are in the list of crates anyway.
STD_CRATES = ("hashbrown", "rustc-demangle")
# How the terms of the licences that name no one begin, after the title and the
# copyright notices.
TITLES = {
    "Permission is hereby granted": "MIT License",
    "Redistribution and use": "BSD License",
    "This software is provided 'as-is'": "zlib License",
}
RULE = "=" * 72


def read(path):
    with open(path, encoding="utf-8-sig") as f:
        return f.read()


def licence_files(folder, name):
    files = [f for f in os.listdir(folder) if re.match(r"licen[cs]e|copying", f, re.I) and os.path.isfile(os.path.join(folder, f))]
    mit = [f for f in files if "mit" in f.lower()]
    files = mit + [f for f in files if "unicode" in f.lower()] if mit else files
    if not files:
        sys.exit(f"licences: {name} has no licence file in {os.path.basename(folder)}; see SAME_REPOSITORY")
    return sorted(files)


def crate_texts():
    """(crate, licence text) pairs, one for each file taken."""
    out = subprocess.run(["cargo", "metadata", "--format-version", "1", "--locked"], cwd=ROOT,
                         capture_output=True, text=True, encoding="utf-8", check=True).stdout
    linked = linked_crates()
    folders = {}
    for p in json.loads(out)["packages"]:
        if p["name"] in linked:
            folders.setdefault(p["name"], set()).add(os.path.dirname(p["manifest_path"]))
    for name in sorted(folders):
        texts = set()
        for folder in folders.get(SAME_REPOSITORY.get(name, name)):
            texts |= {read(os.path.join(folder, f)) for f in licence_files(folder, name)}
        for t in sorted(texts):
            yield name, t


def std_texts():
    sysroot = subprocess.run(["rustc", "--print", "sysroot"], cwd=ROOT, capture_output=True, text=True,
                             encoding="utf-8", check=True).stdout.strip()
    docs = os.path.join(sysroot, "share", "doc", "rust")
    page = os.path.join(docs, "COPYRIGHT-library.html")
    if not os.path.isfile(page):
        sys.exit("licences: the toolchain's documentation is missing: rustup component add rust-docs")
    terms = read(os.path.join(docs, "licenses", "MIT.txt"))
    terms = terms[terms.index("Permission is hereby granted"):]
    yield "Rust standard library", "Copyright (c) The Rust Project Developers (see https://thanks.rust-lang.org)\n\n" + terms
    yield "Rust standard library (std::sync::mpsc)", "Copyright (c) 2019 The Crossbeam Project Developers\n\n" + terms
    unicode = read(os.path.join(docs, "licenses", "Unicode-3.0.txt"))
    yield "Rust standard library (Unicode data)", "Copyright (c) 1991-2024 Unicode, Inc.\n\n" + unicode
    sections = re.split(r"<h3>", read(page))
    for name in STD_CRATES:
        found = set()
        for s in sections:
            if re.match(rf"\W*{re.escape(name)}-\d", s):
                m = re.search(r"<code>LICENSE-MIT</code></summary>\s*<pre>(.*?)</pre>", s, re.S)
                found |= {html.unescape(m.group(1))} if m else set()
        if not found:
            sys.exit(f"licences: {os.path.basename(page)} has no MIT text for {name}")
        for t in sorted(found):
            yield f"{name} (in the Rust standard library)", t


def split(text):
    """The copyright notices before a known licence's terms, the terms,
    and the licence's name; no notices and no name for any other text."""
    text = "\n".join(line.rstrip() for line in text.replace("\r\n", "\n").strip("\n").split("\n"))
    indent = min((len(l) - len(l.lstrip()) for l in text.split("\n") if l), default=0)
    text = "\n".join(l[indent:] for l in text.split("\n")).strip()
    # Unicode's terms open as the MIT licence does, but after an agreement
    # that is part of them.
    if text.startswith("#") or "NOTICE TO USER" in text:
        return [], text, None
    for start, title in TITLES.items():
        i = text.find(start)
        if i < 0:
            continue
        head = [l.strip() for l in text[:i].split("\n") if l.strip()]
        # A title of its own ("The MIT License (MIT)") is no notice.
        head = [l for l in head if not re.fullmatch(r"(the )?(mit|bsd|zlib)?[\w\s-]*licen[cs]e[\s(\w)]*", l, re.I)]
        return head, text[i:], title
    return [], text, None


def build():
    groups = {}
    for name, text in [*crate_texts(), *std_texts()]:
        notices, terms, title = split(text)
        key = re.sub(r"\W+", " ", terms).lower()
        g = groups.setdefault(key, {"title": title, "terms": terms, "by": {}})
        users = g["by"].setdefault("\n".join(notices), [])
        if name not in users:
            users.append(name)
    parts = ["Licences of the code linked into paintSimple.exe\n\n"
             "THIRD-PARTY-NOTICES.md says what each is used for. Written by tools/licences.py."]
    for g in sorted(groups.values(), key=lambda g: (g["title"] or "~", -len(g["by"]), min(g["by"].values()))):
        lines = [RULE, ""]
        if g["title"]:
            lines += [g["title"], ""]
        for notices, names in sorted(g["by"].items(), key=lambda kv: kv[1][0].lower()):
            lines.append(", ".join(names) + ":")
            lines += ["    " + n for n in notices.split("\n")] if notices else ["    (no copyright notice of its own)"] if g["title"] else []
        parts.append("\n".join([*lines, "", g["terms"]]))
    return "\n\n".join(parts) + "\n"


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--check", action="store_true", help="only compare")
    a = ap.parse_args()
    text = build()
    if a.check:
        if not os.path.isfile(OUT) or read(OUT) != text:
            sys.exit("licences: THIRD-PARTY-LICENSES.txt is out of date; run py -3 tools/licences.py")
        print("licences: THIRD-PARTY-LICENSES.txt is up to date")
        return
    with open(OUT, "w", encoding="utf-8", newline="\n") as f:
        f.write(text)
    print(f"licences: wrote {os.path.basename(OUT)}, {len(text.encode())} bytes")


if __name__ == "__main__":
    main()
