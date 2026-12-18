"""Write the `.idx` file the app embeds beside each PNG in art/, which
tools/art/sprites.py draws, and app.ico, the executable's icon, from
art/icon-16.png and art/icon-32.png.

    py -3 convert.py

An `.idx` file is the PNG's pixels as a palette and one palette index per
pixel, all little-endian, so the app reads it with no decoder:

    u16 width, u16 height, u16 palette length n (1..=256)
    n x u32 colour, 0xAARRGGBB
    width x height x u8 index, rows top to bottom

Every pixel is either opaque or fully transparent (the script stops on
any other alpha), and every transparent pixel becomes 0x00000000, so the
app can test transparency with `alpha == 0` and draw without blending.

app.ico holds each size as a 32-bit DIB with its AND mask, the form
every part of Windows reads; app.rc embeds it as icon 1, the first icon
in the file, which Explorer's entries name as `paintSimple.exe,0`.

The script stops before writing anything while MANIFEST.md and art/
disagree: each PNG needs a row, and each row its PNG. Needs Pillow.
"""
import pathlib
import struct
import sys

from PIL import Image

HERE = pathlib.Path(__file__).resolve().parent
ART = HERE / "art"


def manifest_files():
    """The `File` column of MANIFEST.md's table: paths relative to HERE."""
    out = []
    for line in (HERE / "MANIFEST.md").read_text(encoding="utf-8").splitlines():
        cells = [c.strip() for c in line.strip().strip("|").split("|")]
        if line.startswith("| `") and cells[0].startswith("`"):
            out.append(cells[0].strip("`"))
    return out


def convert(png):
    im = Image.open(png).convert("RGBA")
    w, h = im.size
    palette, index, pixels = [], {}, bytearray()
    for y in range(h):
        for x in range(w):
            r, g, b, a = im.getpixel((x, y))
            if a not in (0, 255):
                sys.exit(f"{png}: alpha {a} at {x},{y}; only opaque or transparent pixels are supported")
            argb = 0 if a == 0 else (a << 24) | (r << 16) | (g << 8) | b
            if argb not in index:
                index[argb] = len(palette)
                palette.append(argb)
            pixels.append(index[argb])
    if len(palette) > 256:
        sys.exit(f"{png}: {len(palette)} colours, more than 256")
    data = struct.pack("<HHH", w, h, len(palette))
    data += b"".join(struct.pack("<I", c) for c in palette) + bytes(pixels)
    return data


def ico(pngs):
    """An .ico file holding each PNG as a 32-bit DIB with an AND mask."""
    images = []
    for png in pngs:
        im = Image.open(png).convert("RGBA")
        w, h = im.size
        xor = bytearray()
        mask_row = ((w + 31) // 32) * 4
        mask = bytearray(mask_row * h)
        for y in reversed(range(h)):
            row = (h - 1) - y
            for x in range(w):
                r, g, b, a = im.getpixel((x, y))
                xor += bytes((b, g, r, a))
                if a == 0:
                    mask[row * mask_row + x // 8] |= 0x80 >> (x % 8)
        header = struct.pack("<IiiHHIIiiII", 40, w, h * 2, 1, 32, 0, len(xor) + len(mask), 0, 0, 0, 0)
        images.append((w, h, header + bytes(xor) + bytes(mask)))
    out = struct.pack("<HHH", 0, 1, len(images))
    offset = 6 + 16 * len(images)
    for w, h, data in images:
        out += struct.pack("<BBBBHHII", w % 256, h % 256, 0, 0, 1, 32, len(data), offset)
        offset += len(data)
    return out + b"".join(d for _, _, d in images)


def main():
    listed = set(manifest_files())
    present = {p.relative_to(HERE).as_posix() for p in ART.rglob("*.png")}
    if listed != present:
        for f in sorted(present - listed):
            print(f"not in MANIFEST.md: {f}")
        for f in sorted(listed - present):
            print(f"in MANIFEST.md but missing: {f}")
        sys.exit(1)
    for rel in sorted(present):
        png = HERE / rel
        out = png.with_suffix(".idx")
        data = convert(png)
        if not out.exists() or out.read_bytes() != data:
            out.write_bytes(data)
            print(f"wrote {out.relative_to(HERE).as_posix()} ({len(data)} bytes)")
    icon = ico([ART / "icon-16.png", ART / "icon-32.png"])
    out = HERE / "app.ico"
    if not out.exists() or out.read_bytes() != icon:
        out.write_bytes(icon)
        print(f"wrote app.ico ({len(icon)} bytes)")


if __name__ == "__main__":
    main()
