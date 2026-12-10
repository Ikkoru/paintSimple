# GDI's rasterisation rules, as paint-core reproduces them

Classic Paint draws its lines and shapes through GDI. paint-core's rasterisers (`crates/core/src/raster/`) cover the same pixels without calling GDI. This file records the rules they follow, how each was established, and which pens and calls classic Paint uses. Every rule below was measured on Windows 11 (GDI as shipped there) against drawing into a white 32-bit top-down DIB section selected into a memory DC; no window was involved.

## 1. Method

`crates/gdi-oracle` wraps the GDI side: a `Canvas` (the DIB and its DC), the drawing calls Paint uses (`LineTo`, `Polyline`, `Polygon`, `PolyBezier`, `Rectangle`, `Ellipse`, `RoundRect`) with a chosen pen and brush, and `GetPath` read-back of the path GDI builds for a call, optionally after `FlattenPath` or `WidenPath`. A `Canvas::new_fix` canvas maps one logical unit to a sixteenth of a pixel (`MM_ANISOTROPIC`, window extent 16, viewport extent 1), so `GetPath` reports coordinates exactly as GDI stores them, in 28.4 fixed point; with `GM_ADVANCED` set, fractional coordinates reach the rasteriser unrounded.

Its tests (`crates/gdi-oracle/tests/`) draw seeded random cases both ways and compare:

| File | Compares |
|---|---|
| `lines.rs` | one-pixel `LineTo` segments: whole-pixel ends, and 28.4 ends with a share of exact diagonals |
| `polygon.rs` | `Polygon` fills with no pen, `ALTERNATE` and `WINDING`, whole-pixel and 28.4 vertices |
| `shapes.rs` | pixels of every shape with no pen, solid pens 1 to 6 wide and inside-frame pens 1 to 6 wide, with and without a brush; boxes in either corner order, empty, one pixel across, crossing the canvas edges and far off it |
| `paths.rs` | vertex lists: flattened Béziers (`FlattenPath`), the figures built for each shape, and widened outlines (`WidenPath`) for pens 2 to 6 wide |

Each test runs a few thousand to fifty thousand cases by default (each file finishes in about two seconds at the dev profile); an `#[ignore]`d twin of each runs a million (`cargo test --release -p gdi-oracle --tests -- --ignored --nocapture`). Results are in section 7.

## 2. One-pixel lines

GDI draws cosmetic lines by grid intersection quantization (GIQ). Pixel centres sit on the integer grid; each pixel owns the diamond `|x - i| + |y - j| < 1/2` around its centre, and a line lights the pixels whose diamonds it crosses. For an x-major line that is one pixel per column, the one whose diamond holds the line's crossing of the column's centre line.

- Ties (the crossing exactly between two centres) go to the upper pixel for x-major lines and the left pixel for y-major ones, in either direction of travel. A Bresenham walk from the left (jspaint's `bresenham_line`) picks the lower pixel instead, so the two differ on such lines, e.g. `(0,0)-(2,1)`.
- A segment lights the pixel whose diamond holds its start and never the one whose diamond holds its end, so a polyline's segments join without gaps or doubled pixels. A start point on a diamond's edge that the line then runs along is decided by which edges a diamond owns: its bottom and right tips for lines that are not at 45 degrees; for an exact diagonal, its lower edges on the side the line runs along (`line.rs`, `diamond_of`).
- In 28.4 the same rule holds with centres at multiples of 16 (`segment_fix`); the walk computes each column's pixel exactly in integers.

Paint's pencil and Line tool draw `LineTo` and then the end pixel, which `raster::line` reproduces (both ends lit). ReactOS Paint does the same: `drawing.cpp:27-30` (`LineTo`, then `SetPixelV` at the end).

## 3. Polygon fill

A pixel is filled when its centre is inside the polygon, with GDI's top-left convention for centres exactly on an edge: on a scanline through pixel centres at `y = 16 j`, an edge crossing at `x` (28.4) bounds the span at column `ceil(x / 16)`, and a pixel `c` is in a span `[xl, xr)` when `ceil(xl / 16) <= c < ceil(xr / 16)`. An edge covers the rows `ceil(top / 16)` up to but not including `ceil(bottom / 16)`, so horizontal edges and bottom vertices add nothing. `ALTERNATE` is the even-odd rule over these crossings, `WINDING` non-zero. This holds for whole-pixel vertices in `GM_COMPATIBLE` and 28.4 vertices in `GM_ADVANCED` alike.

## 4. Paths GDI builds

In `GM_COMPATIBLE` GDI rounds the points of `Polygon`, `Polyline`, `PolyBezier` and `LineTo` to whole device pixels and builds every shape as a path in 28.4, which it then flattens (curves to lines) and either fills, strokes with a cosmetic pen, or widens.

**Boxes.** `Rectangle`, `Ellipse` and `RoundRect` take the box `(l, t, r, b)` in either corner order and build the figure in a box that depends on the pen (`shapes.rs`, `pen_box` and `curved_box`):

- Solid or cosmetic pen: `(16 l, 16 t, 16 r - 16, 16 b - 16)`, so the right column and bottom row are left out. An empty box (`l == r` or `t == b`) draws nothing.
- Inside-frame pen of width `w >= 2`: `(16 l + 8 w, 16 t + 8 w, 16 r - 8 w, 16 b - 8 w)` when the box is at least `w` pixels in both directions, else the whole box `(16 l, 16 t, 16 r, 16 b)` (see section 5 for how that case is drawn). An inside-frame pen of width 1 behaves as a solid one.
- No pen, `Ellipse` and `RoundRect`: `(16 l - 4, 16 t - 4, 16 r - 28, 16 b - 28)`, a quarter pixel up and left with a further half pixel left out; a box under two pixels in either direction draws nothing. `Rectangle` without a pen fills the solid pen's box.

**Ellipses.** Four cubic Béziers, counter-clockwise on screen from the rightmost point, with control-point distances `ceil(a K)` along x and `floor(b K)` along y from the quadrant ends, for radii `a` and `b` in 28.4 and `K = 4/3 (sqrt 2 - 1)` truncated to 40 fractional bits (`607_243_504_282 / 2^40`). Checked on the 17495 distinct radii between 1 and 20000 (28.4) that a sweep of `RoundRect` calls produced, with no difference.

**Rounded rectangles.** The corner radius is the call's corner size scaled by the ratio of the figure's box to the box passed in, halves rounded up, and capped at half the figure: `rx = min(round(cw * 8 * W / (16 * (r - l))), W / 2)` with `W` the figure box's width in 28.4, likewise `ry`. A zero corner width or height gives a plain rectangle.

**Flattening.** GDI flattens cubics by hybrid forward differencing in 28.4, with the step-size tests of the HFD flattener published in the .NET Foundation's WPF sources (MIT); `bezier.rs` is a port of that flattener with GDI's constants and reproduces `FlattenPath` vertex for vertex.

## 5. Wide pens

`CreatePen(PS_SOLID or PS_INSIDEFRAME, w)` with `w >= 2` is a geometric pen with round caps and joins. GDI widens the flattened path into closed contours and fills them with the non-zero rule; drawing with the pen equals filling the `WidenPath` outline for every case tested. `wide.rs` builds the same outline vertex for vertex:

- **The nib.** Around each path point the pen is a fixed convex polygon per width (`ideal_nib`), in 28.4: a hexagon at width 2, an octagon at 3, 12-gon at 4, 16-gons at 5 and 6. From width 7 GDI's widener builds its outline differently (around a lone point, eight directions instead of a nib, at every width tried from 7 to 10), not modelled here; wider pens use the width-6 nib scaled, an approximation. Paint's widths stop at 5.
- **Tangents.** A segment runs along the two nib vertices furthest left and right of its heading. Where two vertices tie (the heading parallel to a nib edge), GDI picks as though the heading leaned a hair down and a little left; the proportion differs with the width: lexicographic "down, then left" at widths 3 to 6, and `(-2, 3)` at width 2, where headings along `(1, -2)` and `(-1, 2)` resolve the other way from the wider nibs. Measured on every edge direction of every nib.
- **Joins.** The inner side of a turn runs through the point itself; the outer side walks the nib vertices strictly between the two tangents. A reversal counts as a right turn, except one arriving heading straight left or straight down, which counts as a left turn.
- **Pixel centres.** At a path point exactly on a pixel centre, every nib vertex other than the two tangents in use moves a sixteenth of a pixel toward the point on each axis. On the left side's outer join, when the arriving segment's tangent is the first nib vertex at or past the horizontal axis, the walk also takes that vertex in its moved form before the tangent itself.
- **Caps.** An open figure's ends take half a nib: from the left tangent round the back to the right one at the start, round the front at the end. A lone point is widened as a segment heading right.
- **Curves.** Without a brush, the first and last piece of a curve flattened into two or more pieces take their tangents from the curve's end tangents `p1 - p0` and `p3 - p2` instead of the piece's own direction (a zero tangent, a control point on its end point, leaves the piece its own direction); a curve flattened to a single piece is widened as that piece. With a brush selected, GDI widens every piece along its own direction, as though the curve had been flattened first; the brush fill itself is unchanged.
- **Rectangle.** `Rectangle` is stroked with mitred corners: the box grown and shrunk by half the width, the inner contour through the corners. A box with no width or no height (a one-pixel box after the right and bottom are left out) is a line traced there and back whose mitres are cut flat at its ends; a box with neither is a single point, which gets the round nib.
- **Inside-frame pen wider than its box.** When the box is under `w` pixels in either direction, GDI paints the whole figure built in the unshrunk box with the pen, rather than the widened outline of that figure (which `WidenPath` still reports).

## 6. Classic Paint's calls and pens

| Tool | Call | Pen | Evidence |
|---|---|---|---|
| Pencil, Line | `LineTo`, then the end pixel | cosmetic, or solid of the chosen width | ReactOS `drawing.cpp:27-30` |
| Curve | `PolyBezier`; with three points `[p0, p2, p2, p1]`, with four `[p0, p2, p3, p1]` | solid | ReactOS `mouse.cpp:921-928`. jspaint's three-point stage is the same cubic: its `draw_quadratic_curve` (`tools.js:895-902`) draws a cubic with both control points at the bend point (`image-manipulation.js:1155-1157`) |
| Rectangle, Ellipse, Rounded Rectangle | `Rectangle`, `Ellipse`, `RoundRect(.., 16, 16)` | inside frame | below |
| Polygon | `Polygon`, fill mode `ALTERNATE` | solid | below |

**Inside frame for the box tools.** Classic Paint keeps a box shape's outline inside the dragged box: jspaint, written against MS Paint, says the Ellipse, Rectangle and Rounded Rectangle tools "show the outline inside" (`tools.js:74`), and its Rectangle draws the stroke inside the box and fills the whole box with the stroke colour when the box is too small for two strokes (`tools.js:966-989`), the behaviour of `PS_INSIDEFRAME` (section 5), though jspaint's threshold of twice the width differs from GDI's. ReactOS Paint uses `PS_SOLID` (`drawing.cpp:59, 102, 145`), whose outline straddles the box; ReactOS is not pixel-faithful to classic Paint elsewhere either. Undecidable from source alone, inside frame is the choice; it is one argument at the call site (`Pen::InsideFrame` against `Pen::Solid`).

**Corner size.** ReactOS passes 16 by 16 (`drawing.cpp:150`); jspaint's corner radius is 8 capped at half the box, the same figure.

**Polygon fill mode.** GDI's default is `ALTERNATE`. jspaint fills polygons through libtess with its default odd winding rule (the positive-winding line is commented out at `image-manipulation.js:1369`), which is `ALTERNATE`. ReactOS sets `WINDING` on its DC when it widens a path (`drawing.cpp:236`), which then also governs its later polygon fills, apparently as a side effect. `ALTERNATE` is the choice; the rule is the caller's argument to `Path::fill`.

**Shape styles.** Paint's three fill styles are outline only, an outline in the foreground colour over a fill in the background colour, and outline and fill both in the foreground colour (ReactOS `drawing.cpp:59-61`: the pen is always the foreground colour; the brush is hollow for style 0, background for 1, foreground for 2). `Path::fill` and `Path::stroke` report the two parts separately so the caller can colour each; `stroke` takes whether a brush is in use, since that changes how curves are widened.

## 7. Results

Every `#[ignore]`d million-case run reported no difference from GDI: integer and 28.4 segments, polygons, shapes (all kinds, pens and brush states in section 1), flattened curves, built paths and widened outlines, a million cases each with seeds other than the default runs'. Each default test was also shown to fail by breaking the rule it guards (the diagonal tie ownership, the even-odd rule, the ellipse constant, the axis rule of section 5, the inside-frame fallback, one flattener step) and restoring it.

Not matched: pens 7 or more pixels wide (section 5), which Paint does not offer.

`shapes.rs` in paint-core has an ignored test, `large_fill_timing`, that builds and fills a 10000 by 10000 ellipse into a span counter: `cargo test --release -p paint-core -- --ignored --nocapture large_fill`. Fills report spans, one per row and run, so their cost grows with the height and the path's vertex count rather than the area.
