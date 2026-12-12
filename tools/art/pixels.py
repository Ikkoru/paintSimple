"""A small pixel-art kit for the art in sprites.py: a canvas of palette
letters, axis-aligned grids, and shapes rasterised onto it (lines,
dashed paths, polygons, ellipses, rods with shaded segments), each with
an optional one-pixel outline.

Coordinates are pixel indices; a shape's geometry is in pixel units with
pixel (x, y) covering [x, x+1) x [y, y+1), so centres are at x + 0.5.
"""
import math

from PIL import Image

# Windows 98's 16 colours, plus a few the art needs between them.
PALETTE = {
    "k": (0, 0, 0), "w": (255, 255, 255), "g": (192, 192, 192), "d": (128, 128, 128),
    "r": (255, 0, 0), "m": (128, 0, 0), "y": (255, 255, 0), "o": (128, 128, 0),
    "G": (0, 128, 0), "l": (0, 255, 0), "t": (0, 128, 128), "c": (0, 255, 255),
    "n": (0, 0, 128), "b": (0, 0, 255), "p": (128, 0, 128), "M": (255, 0, 255),
    # Between them: light grey, pink, tan, brown, orange, dark red, grey.
    "s": (224, 224, 224), "P": (255, 160, 160), "T": (224, 192, 128), "B": (160, 96, 32),
    "O": (255, 160, 0), "R": (192, 0, 0), "D": (96, 96, 96),
}


class Canvas:
    def __init__(self, w, h):
        self.w, self.h = w, h
        self.px = [["."] * w for _ in range(h)]

    def get(self, x, y):
        return self.px[y][x] if 0 <= x < self.w and 0 <= y < self.h else "."

    def set(self, x, y, c):
        if 0 <= x < self.w and 0 <= y < self.h and c is not None:
            self.px[y][x] = c

    def grid(self, rows, x=0, y=0):
        """Rows of palette letters; `.` leaves the pixel as it is."""
        width = len(rows[0])
        for j, row in enumerate(rows):
            assert len(row) == width, f"row {j} is {len(row)} wide, not {width}: {row!r}"
            for i, c in enumerate(row):
                if c != ".":
                    self.set(x + i, y + j, c)

    def paint(self, mask, colour, outline=None):
        """`mask` is a set of (x, y); `colour` a letter or a function of
        (x, y). With `outline`, the mask's pixels next to a pixel outside
        it (4-neighbours) get that letter."""
        for (x, y) in mask:
            c = colour(x, y) if callable(colour) else colour
            if outline and any((x + dx, y + dy) not in mask for dx, dy in ((1, 0), (-1, 0), (0, 1), (0, -1))):
                c = outline
            self.set(x, y, c)

    def image(self):
        im = Image.new("RGBA", (self.w, self.h), (0, 0, 0, 0))
        for y in range(self.h):
            for x in range(self.w):
                c = self.px[y][x]
                if c != ".":
                    im.putpixel((x, y), PALETTE[c] + (255,))
        return im

    def text(self):
        return ["".join(r) for r in self.px]


def line(x0, y0, x1, y1):
    """Bresenham's line from pixel to pixel, both ends included, in order."""
    pts = []
    dx, dy = abs(x1 - x0), -abs(y1 - y0)
    sx, sy = (1 if x0 < x1 else -1), (1 if y0 < y1 else -1)
    err = dx + dy
    while True:
        pts.append((x0, y0))
        if (x0, y0) == (x1, y1):
            return pts
        e2 = 2 * err
        if e2 >= dy:
            err += dy
            x0 += sx
        if e2 <= dx:
            err += dx
            y0 += sy


def path(points, closed=False):
    """The pixels of a polyline through pixel `points`, in order, each
    once."""
    out = []
    pts = list(points) + ([points[0]] if closed else [])
    for a, b in zip(pts, pts[1:]):
        seg = line(*a, *b)
        out.extend(seg if not out else seg[1:])
    if closed and len(out) > 1 and out[-1] == out[0]:
        out.pop()
    return out


def dashed(pixels, on, off, phase=0):
    return {p for i, p in enumerate(pixels) if (i + phase) % (on + off) < on}


def polygon(points):
    """Pixels whose centres are inside the polygon (even-odd), plus its
    outline through the vertices' pixels."""
    inside = set()
    xs = [p[0] for p in points]
    ys = [p[1] for p in points]
    for y in range(min(ys), max(ys) + 1):
        for x in range(min(xs), max(xs) + 1):
            cx, cy, n = x + 0.5, y + 0.5, False
            for (ax, ay), (bx, by) in zip(points, points[1:] + points[:1]):
                ax, ay, bx, by = ax + 0.5, ay + 0.5, bx + 0.5, by + 0.5
                if (ay > cy) != (by > cy) and cx < ax + (cy - ay) * (bx - ax) / (by - ay):
                    n = not n
            if n:
                inside.add((x, y))
    return inside | set(path(points, closed=True))


def ellipse(cx, cy, rx, ry):
    """Pixels whose centres are within the ellipse."""
    return {(x, y) for y in range(math.floor(cy - ry), math.ceil(cy + ry) + 1)
            for x in range(math.floor(cx - rx), math.ceil(cx + rx) + 1)
            if ((x + 0.5 - cx) / rx) ** 2 + ((y + 0.5 - cy) / ry) ** 2 <= 1.0}


def rect(x0, y0, x1, y1):
    return {(x, y) for y in range(y0, y1 + 1) for x in range(x0, x1 + 1)}


def round_rect(x0, y0, x1, y1, r):
    out = set()
    for (x, y) in rect(x0, y0, x1, y1):
        cx = min(max(x + 0.5, x0 + r), x1 + 1 - r)
        cy = min(max(y + 0.5, y0 + r), y1 + 1 - r)
        if (x + 0.5 - cx) ** 2 + (y + 0.5 - cy) ** 2 <= r * r:
            out.add((x, y))
    return out


def rod(tip, end, segments):
    """A rod from `tip` to `end` (points in pixel units) in segments
    `(t_end, r0, r1, light, mid, dark)`: from the previous segment's end
    to `t_end` (0 at the tip, 1 at the end) its half-width goes from r0
    to r1. Returns (mask, colour function): the side left of the axis,
    looking from tip to end, is lit."""
    (tx, ty), (ex, ey) = tip, end
    length = math.hypot(ex - tx, ey - ty)
    ax, ay = (ex - tx) / length, (ey - ty) / length
    mask, colours = set(), {}
    for y in range(-2, 34):
        for x in range(-2, 34):
            px, py = x + 0.5 - tx, y + 0.5 - ty
            t = (px * ax + py * ay) / length
            d = px * ay - py * ax
            t0 = 0.0
            for t1, r0, r1, light, mid, dark in segments:
                if t0 <= t <= t1:
                    r = r0 + (r1 - r0) * (t - t0) / (t1 - t0)
                    if abs(d) <= r:
                        mask.add((x, y))
                        k = d / r if r else 0
                        colours[(x, y)] = light if k < -0.34 else (mid if k < 0.34 else dark)
                    break
                t0 = t1
    return mask, lambda x, y: colours[(x, y)]
