"""Print size, linker version and imported DLLs of PE files.

Usage: pe_info.py <file>...
"""
import os
import struct
import sys


def rva_to_off(sections, rva):
    for va, vsz, raw, rsz in sections:
        if va <= rva < va + max(vsz, rsz):
            return rva - va + raw
    return None


for path in sys.argv[1:]:
    with open(path, "rb") as f:
        d = f.read()
    pe = struct.unpack_from("<I", d, 0x3C)[0]
    nsec = struct.unpack_from("<H", d, pe + 6)[0]
    optsz = struct.unpack_from("<H", d, pe + 20)[0]
    opt = pe + 24
    magic = struct.unpack_from("<H", d, opt)[0]
    major, minor = d[opt + 2], d[opt + 3]
    dd = opt + (112 if magic == 0x20B else 96)
    imp_rva = struct.unpack_from("<I", d, dd + 8)[0]
    sec = []
    so = opt + optsz
    for i in range(nsec):
        vsz, va, rsz, raw = struct.unpack_from("<IIII", d, so + i * 40 + 8)
        sec.append((va, vsz, raw, rsz))
    dlls = []
    off = rva_to_off(sec, imp_rva) if imp_rva else None
    while off is not None:
        name_rva = struct.unpack_from("<I", d, off + 12)[0]
        if name_rva == 0:
            break
        no = rva_to_off(sec, name_rva)
        dlls.append(d[no:d.index(b"\0", no)].decode())
        off += 20
    print(f"{path}\n  size {os.path.getsize(path):,} bytes ({os.path.getsize(path)/1024:.0f} KiB)"
          f"  linker {major}.{minor}\n  imports: {', '.join(dlls)}")
