"""Proves a check fails: breaks what it guards, runs it, restores the file.

    py -3 tools/break_check.py <file> <old text> <new text> -- <cargo test arguments>

Replaces <old text>, which must occur exactly once in <file> (a path
from the repository root), with <new text>, runs `cargo test` with the
arguments after `--` from the repository root, and writes the file back
byte for byte, whatever happened. Prints the test's panics and result
lines, then FAILED AS EXPECTED (exit 0) or DID NOT FAIL (exit 1). A
break that does not compile counts as not failing: the check never ran.

Example:

    py -3 tools/break_check.py crates/app/src/codec/encode.rs "0.92;" "0.3;" -- -p paintsimple jpeg_stays_close
"""
import os
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def main():
    if "--" not in sys.argv or sys.argv.index("--") != 4:
        sys.exit(__doc__)
    rel, old, new = sys.argv[1:4]
    test_args = sys.argv[5:]
    path = os.path.join(ROOT, rel)
    with open(path, "rb") as f:
        orig = f.read()
    n = orig.count(old.encode())
    if n != 1:
        sys.exit(f"the old text occurs {n} times in {rel}; it must occur once")
    try:
        with open(path, "wb") as f:
            f.write(orig.replace(old.encode(), new.encode()))
        r = subprocess.run(["cargo", "test", *test_args], cwd=ROOT, capture_output=True, text=True,
                           encoding="utf-8", errors="replace")
    finally:
        with open(path, "wb") as f:
            f.write(orig)
    out = r.stdout + r.stderr
    for line in out.splitlines():
        if "panicked" in line or line.startswith("test result") or line.startswith("error"):
            print(line)
    if r.returncode != 0 and "test result: FAILED" in out:
        print("FAILED AS EXPECTED")
        return 0
    print("DID NOT FAIL")
    return 1


if __name__ == "__main__":
    sys.exit(main())
