"""FNV-1a 64 digests of jspaint's recorded brushes and strokes, one per
group, over each line of the group followed by a newline."""
import sys
from collections import OrderedDict


def fnv1a64(data):
    h = 0xCBF29CE484222325
    for b in data:
        h ^= b
        h = (h * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
    return h


def digests(path, key):
    groups = OrderedDict()
    with open(path, encoding="ascii") as f:
        for line in f:
            line = line.rstrip("\n")
            if line:
                groups.setdefault(key(line), []).append(line)
    for k, lines in groups.items():
        data = "".join(l + "\n" for l in lines).encode("ascii")
        print(f"{k!r}: 0x{fnv1a64(data):016X} ({len(lines)} lines)")


d = sys.argv[1]
digests(d + "/jspaint_brushes.txt", lambda l: l.split(" ")[0])
digests(d + "/jspaint_strokes.txt", lambda l: " ".join(l.split(" ")[:2]) if l.startswith("brush") else l.split(" ")[0])
