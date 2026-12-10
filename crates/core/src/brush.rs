//! Brush shapes and freehand strokes: pencil, brush, eraser, airbrush.
//!
//! Ported from jspaint (MIT; see `THIRD-PARTY-NOTICES.md`):
//! `src/image-manipulation.js` (`render_brush`, `draw_ellipse`,
//! `stamp_brush_canvas`, `get_circumference_points_for_brush`,
//! `bresenham_line`, `bresenham_dense_line`, and the WebGL polygon fill the
//! circle goes through) and `src/tools.js` (the eraser, pencil, brush and
//! airbrush tools and the stroke of tools with `get_brush`).
//!
//! Everything here reports coverage through a [`Sink`] and knows nothing
//! about colours; `paint` writes coverage into the document.
//!
//! A stroke is a chain of segments, one per pointer move, each from the
//! previous pointer position to the new one in whole image pixels; a press
//! is a segment from the press point to itself. A brush segment walks the
//! line between the two points, covers the brush's outline at every step
//! and the whole brush at both ends. The walk is 4-connected
//! (`bresenham_dense_line`) for brushes larger than one pixel: with an
//! 8-connected walk a thin diagonal brush moving across its own direction
//! leaves holes. Over a 4-connected walk the outline shortcut covers
//! exactly what stamping the whole brush at every step covers, for any
//! shape: a pixel that one step leaves behind sits, relative to that step,
//! on a brush pixel with a 4-neighbour outside the brush, so the outline
//! covered it; a pixel no step leaves behind is in the last stamp. The
//! tests check both.

use std::time::Duration;

use crate::{Rect, Sink};

/// The shape of a brush tip.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Shape {
    /// The pencil's tip and the first row of the Brush options.
    Circle,
    Square,
    /// `/`: jspaint's `"reverse_diagonal"`.
    ForwardDiagonal,
    /// `\`: jspaint's `"diagonal"`.
    BackDiagonal,
}

/// The Brush tool's options in the order the options area lists them
/// (jspaint's `$choose_brush`, as in Paint 98).
pub const BRUSH_OPTIONS: [(Shape, u32); 12] = [
    (Shape::Circle, 7),
    (Shape::Circle, 4),
    (Shape::Circle, 1),
    (Shape::Square, 8),
    (Shape::Square, 5),
    (Shape::Square, 2),
    (Shape::ForwardDiagonal, 8),
    (Shape::ForwardDiagonal, 5),
    (Shape::ForwardDiagonal, 2),
    (Shape::BackDiagonal, 8),
    (Shape::BackDiagonal, 5),
    (Shape::BackDiagonal, 2),
];

/// The Eraser's options.
pub const ERASER_SIZES: [u32; 4] = [4, 6, 8, 10];

/// The Airbrush's options (diameters).
pub const AIRBRUSH_SIZES: [u32; 3] = [9, 16, 24];

/// The largest pencil `+` reaches; the brush, eraser and airbrush stop at
/// [`MAX_SIZE`]. The smallest of all is 1.
pub const MAX_PENCIL_SIZE: u32 = 50;
pub const MAX_SIZE: u32 = 500;

/// Pixels of a brush on one row, relative to the pointer: row `dy`,
/// columns `dx0..dx1`.
type Run = (i32, i32, i32);

/// A brush tip of one shape and size, as jspaint draws it: its pixels and
/// its outline (the pixels with a 4-neighbour outside it), both as runs
/// relative to the pointer. Building one renders the shape once, so a tool
/// keeps it for as long as the shape and size stay the same.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Brush {
    shape: Shape,
    size: u32,
    runs: Vec<Run>,
    outline: Vec<Run>,
}

impl Brush {
    /// The brush of `shape` and `size` (at least 1).
    pub fn new(shape: Shape, size: u32) -> Self {
        let size = size.max(1);
        let canvas = BrushCanvas::render(shape, size);
        let runs = canvas.runs(|x, y| canvas.at(x, y));
        let outline = canvas.runs(|x, y| canvas.on_outline(x, y));
        Self { shape, size, runs, outline }
    }

    /// The pencil of `size`: a circle (jspaint's pencil `get_brush`).
    pub fn pencil(size: u32) -> Self {
        Self::new(Shape::Circle, size)
    }

    pub fn shape(&self) -> Shape {
        self.shape
    }

    pub fn size(&self) -> u32 {
        self.size
    }

    /// The brush's pixels relative to the pointer, as runs `(dy, dx0, dx1)`.
    pub fn runs(&self) -> &[(i32, i32, i32)] {
        &self.runs
    }

    /// The pixels of the brush with a 4-neighbour outside it, as runs
    /// `(dy, dx0, dx1)`.
    pub fn outline(&self) -> &[(i32, i32, i32)] {
        &self.outline
    }

    /// The smallest rectangle, relative to the pointer, holding the brush.
    pub fn extent(&self) -> Rect {
        let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
        for &(dy, a, b) in &self.runs {
            x0 = x0.min(a);
            x1 = x1.max(b);
            y0 = y0.min(dy);
            y1 = y1.max(dy + 1);
        }
        Rect::new(x0, y0, x1 - x0, y1 - y0)
    }

    /// Covers the whole brush with the pointer at `(x, y)`.
    pub fn stamp<S: Sink + ?Sized>(&self, x: i32, y: i32, sink: &mut S) {
        for &(dy, a, b) in &self.runs {
            sink.span(y + dy, x + a, x + b);
        }
    }

    /// Covers one segment of a stroke, from the previous pointer position
    /// `from` to the new one `to` (the module docs say how).
    pub fn segment<S: Sink + ?Sized>(&self, from: (i32, i32), to: (i32, i32), sink: &mut S) {
        let mut outline_at = |x: i32, y: i32| {
            for &(dy, a, b) in &self.outline {
                sink.span(y + dy, x + a, x + b);
            }
        };
        if self.size > 1 {
            bresenham_dense_line(from.0, from.1, to.0, to.1, &mut outline_at);
        } else {
            bresenham_line(from.0, from.1, to.0, to.1, &mut outline_at);
        }
        self.stamp(from.0, from.1, sink);
        self.stamp(to.0, to.1, sink);
    }
}

/// jspaint's `bresenham_line`: every point from `(x0, y0)` to `(x1, y1)`,
/// both ends included, 8-connected. It is the walk of jspaint's freehand
/// tools, kept apart from `raster`, whose lines follow GDI's rule.
pub fn bresenham_line(x0: i32, y0: i32, x1: i32, y1: i32, mut f: impl FnMut(i32, i32)) {
    let dx = (i64::from(x1) - i64::from(x0)).abs();
    let dy = (i64::from(y1) - i64::from(y0)).abs();
    let sx = if x0 < x1 { 1 } else { -1 };
    let sy = if y0 < y1 { 1 } else { -1 };
    let mut err = dx - dy;
    let (mut x, mut y) = (x0, y0);
    loop {
        f(x, y);
        if x == x1 && y == y1 {
            break;
        }
        let e2 = err * 2;
        if e2 > -dy {
            err -= dy;
            x += sx;
        }
        if e2 < dx {
            err += dx;
            y += sy;
        }
    }
}

/// jspaint's `bresenham_dense_line`: [`bresenham_line`] with an extra point
/// between the x step and the y step, so the walk is 4-connected. jspaint
/// calls back twice for a point when no x step happens; each point comes
/// once here, which covers the same pixels.
pub fn bresenham_dense_line(x0: i32, y0: i32, x1: i32, y1: i32, mut f: impl FnMut(i32, i32)) {
    let dx = (i64::from(x1) - i64::from(x0)).abs();
    let dy = (i64::from(y1) - i64::from(y0)).abs();
    let sx = if x0 < x1 { 1 } else { -1 };
    let sy = if y0 < y1 { 1 } else { -1 };
    let mut err = dx - dy;
    let (mut x, mut y) = (x0, y0);
    f(x, y);
    while x != x1 || y != y1 {
        let e2 = err * 2;
        if e2 > -dy {
            err -= dy;
            x += sx;
            f(x, y);
        }
        if e2 < dx {
            err += dx;
            y += sy;
            f(x, y);
        }
    }
}

/// jspaint's brush canvas: the square canvas `render_brush` draws a brush
/// into, and from which `stamp_brush_canvas` and
/// `get_circumference_points_for_brush` take it.
struct BrushCanvas {
    side: i32,
    cells: Vec<bool>,
}

impl BrushCanvas {
    fn render(shape: Shape, size: u32) -> Self {
        let size = f64::from(size);
        // get_brush_canvas_size: rounded up to an even side.
        let factor = if shape == Shape::Circle { 2.1 } else { 1.0 };
        let side = (size * factor / 2.0).ceil() as i32 * 2;
        let mut c = Self { side, cells: vec![false; side as usize * side as usize] };
        let s = match shape {
            Shape::ForwardDiagonal | Shape::BackDiagonal => size - 0.4,
            Shape::Circle | Shape::Square => size,
        };
        let mid = js_round(f64::from(side) / 2.0);
        let lo = js_round(mid - s / 2.0);
        let hi = js_round(mid + s / 2.0);
        let (lo_i, hi_i) = (lo as i32, hi as i32);
        match shape {
            Shape::Circle => fill_polygon_like_webgl(&ellipse_points(lo, lo, s, s), |x, y| c.set(x, y)),
            Shape::Square => {
                let n = s.trunc() as i32;
                for y in lo_i..lo_i + n {
                    for x in lo_i..lo_i + n {
                        c.set(x, y);
                    }
                }
            }
            Shape::BackDiagonal => bresenham_line(lo_i, lo_i, hi_i, hi_i, |x, y| c.set(x, y)),
            Shape::ForwardDiagonal => bresenham_line(lo_i, hi_i, hi_i, lo_i, |x, y| c.set(x, y)),
        }
        c
    }

    /// Drawing outside the canvas is lost, as on a browser canvas: the
    /// diagonals' end points can fall there.
    fn set(&mut self, x: i32, y: i32) {
        if (0..self.side).contains(&x) && (0..self.side).contains(&y) {
            self.cells[(y * self.side + x) as usize] = true;
        }
    }

    fn at(&self, x: i32, y: i32) -> bool {
        (0..self.side).contains(&x) && (0..self.side).contains(&y) && self.cells[(y * self.side + x) as usize]
    }

    fn on_outline(&self, x: i32, y: i32) -> bool {
        self.at(x, y) && !(self.at(x, y - 1) && self.at(x, y + 1) && self.at(x - 1, y) && self.at(x + 1, y))
    }

    /// The pixels `keep` selects as runs relative to the pointer, which
    /// `stamp_brush_canvas` puts at `-ceil(side / 2)` from the canvas's
    /// top-left corner.
    fn runs(&self, keep: impl Fn(i32, i32) -> bool) -> Vec<Run> {
        let off = -((self.side + 1) / 2);
        let mut out = Vec::new();
        for y in 0..self.side {
            let mut x = 0;
            while x < self.side {
                if !keep(x, y) {
                    x += 1;
                    continue;
                }
                let start = x;
                while x < self.side && keep(x, y) {
                    x += 1;
                }
                out.push((y + off, start + off, x + off));
            }
        }
        out
    }
}

/// JavaScript's `Math.round`: halves round up.
fn js_round(v: f64) -> f64 {
    (v + 0.5).floor()
}

/// jspaint's `draw_ellipse` with aliasing on: the polygon through
/// `centre + (cos t, sin t) * size / 2` for `t = 0, 0.05, ...` below one
/// turn, `t` accumulated by repeated addition as jspaint's loop does.
fn ellipse_points(x: f64, y: f64, w: f64, h: f64) -> Vec<(f64, f64)> {
    let cx = x + w / 2.0;
    let cy = y + h / 2.0;
    let mut points = Vec::new();
    let mut t = 0.0f64;
    while t < std::f64::consts::TAU {
        points.push((cx + t.cos() * w / 2.0, cy + t.sin() * h / 2.0));
        t += 0.05;
    }
    points
}

/// Sub-pixel steps per pixel of GPU vertex positions: Direct3D 11 snaps
/// them to 16.8 fixed point, rounding to even.
const SUB: i64 = 256;

/// jspaint's filled polygon (`draw_polygon_or_line_strip`), as WebGL
/// without antialiasing draws it in Chromium on Windows (ANGLE on Direct3D
/// 11). WebGL draws into a canvas spanning the points' bounding box widened
/// by 1 on each side, `trunc` of that wide and high; that canvas is drawn at
/// the box's fractional top-left corner with nearest-neighbour sampling.
///
/// So the polygon is sampled at `min + i + 0.5`, not at the destination's
/// pixel centres, and canvas pixel `i` lands on destination pixel
/// `i + ceil(min - 0.5)`. The vertices reach the GPU as `Float32Array`
/// clip coordinates and are snapped to 1/[`SUB`] of a pixel; the snap is
/// load-bearing: without it some circles from size 51 up gain or lose a
/// pixel against jspaint's (brush tests, `circles_match_jspaint`). The
/// edge tests run on the snapped integers, so they are exact. A sample
/// counts when it is inside the polygon or on a left or top edge (the
/// top-left rule, in the canvas's y-down coordinates): rows take edges
/// whose y range contains the sample half-open `[top, bottom)`, and columns
/// run from the left crossing included to the right one excluded. No sample
/// of jspaint's brushes lies exactly on an edge, so whether the rule is
/// top-left or bottom-left there is not settled by them.
fn fill_polygon_like_webgl(points: &[(f64, f64)], mut plot: impl FnMut(i32, i32)) {
    if points.is_empty() {
        return;
    }
    let (mut x_min, mut y_min) = (f64::INFINITY, f64::INFINITY);
    let (mut x_max, mut y_max) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
    for &(x, y) in points {
        x_min = x_min.min(x);
        x_max = x_max.max(x);
        y_min = y_min.min(y);
        y_max = y_max.max(y);
    }
    x_max += 1.0;
    y_max += 1.0;
    x_min -= 1.0;
    y_min -= 1.0;
    // A canvas size is an integer: the browser truncates.
    let w = (x_max - x_min).trunc();
    let h = (y_max - y_min).trunc();
    if w < 1.0 || h < 1.0 {
        return;
    }
    let ox = (x_min - 0.5).ceil() as i32;
    let oy = (y_min - 0.5).ceil() as i32;
    let (wi, hi) = (w as i64, h as i64);
    let snap = |v: f32| (f64::from(v) * SUB as f64).round_ties_even() as i64;
    // Vertices in sub-pixel units of the WebGL canvas, y down. GL's window
    // y runs up from the bottom, hence `h - y`.
    let verts: Vec<(i64, i64)> = points
        .iter()
        .map(|&(x, y)| {
            let nx = ((x - x_min) / w * 2.0 - 1.0) as f32;
            let ny = (1.0 - (y - y_min) / h * 2.0) as f32;
            let xw = (nx + 1.0) * (w as f32 / 2.0);
            let yw = (ny + 1.0) * (h as f32 / 2.0);
            (snap(xw), hi * SUB - snap(yw))
        })
        .collect();
    // Each crossing is the fraction `num / den`, `den > 0`, in sub-pixels.
    let mut crossings: Vec<(i64, i64)> = Vec::new();
    for j in 0..hi {
        let sy = j * SUB + SUB / 2;
        crossings.clear();
        for (k, &a) in verts.iter().enumerate() {
            let b = verts[(k + 1) % verts.len()];
            let (top, bottom) = if a.1 < b.1 { (a, b) } else { (b, a) };
            if top.1 <= sy && sy < bottom.1 {
                let den = bottom.1 - top.1;
                crossings.push((top.0 * den + (sy - top.1) * (bottom.0 - top.0), den));
            }
        }
        crossings.sort_by(|a, b| (i128::from(a.0) * i128::from(b.1)).cmp(&(i128::from(b.0) * i128::from(a.1))));
        // The first sample column at or right of a crossing.
        let first = |(num, den): (i64, i64)| ceil_div(num - SUB / 2 * den, SUB * den);
        for &[left, right] in crossings.as_chunks::<2>().0 {
            for i in first(left).max(0)..first(right).min(wi) {
                plot(ox + i as i32, oy + j as i32);
            }
        }
    }
}

fn ceil_div(a: i64, b: i64) -> i64 {
    -(-a).div_euclid(b)
}

/// The eraser's square of `size` pixels, interpolated along the pointer's
/// path by [`bresenham_line`] (jspaint's Eraser tool).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Eraser {
    size: u32,
}

impl Eraser {
    /// The eraser of `size` (at least 1).
    pub fn new(size: u32) -> Self {
        Self { size: size.max(1) }
    }

    pub fn size(&self) -> u32 {
        self.size
    }

    /// The square erased with the pointer at `(x, y)`: its corner at
    /// `ceil(x - size / 2)`, so an odd size centres on the pointer and an
    /// even one has the pointer just right of and below its centre.
    pub fn rect(&self, x: i32, y: i32) -> Rect {
        let s = self.size as i32;
        Rect::new(x - s / 2, y - s / 2, s, s)
    }

    /// Covers one segment of a stroke from `from` to `to`, one run per row.
    /// The union of the squares along an 8-connected walk is one run per
    /// row, because the walk is monotone and each step moves a square by at
    /// most one pixel, so it is gathered per row first instead of writing
    /// `size` rows at every step.
    pub fn segment<S: Sink + ?Sized>(&self, from: (i32, i32), to: (i32, i32), sink: &mut S) {
        let s = self.size as i32;
        let top = from.1.min(to.1) - s / 2;
        let bottom = from.1.max(to.1) - s / 2 + s;
        let mut rows = vec![(i32::MAX, i32::MIN); (bottom - top) as usize];
        bresenham_line(from.0, from.1, to.0, to.1, |x, y| {
            let r = self.rect(x, y);
            for row in &mut rows[(r.y - top) as usize..(r.bottom() - top) as usize] {
                row.0 = row.0.min(r.x);
                row.1 = row.1.max(r.right());
            }
        });
        for (y, &(a, b)) in (top..).zip(&rows) {
            if a < b {
                sink.span(y, a, b);
            }
        }
    }
}

/// How often jspaint's airbrush sprays while the button is held
/// (`paint_on_time_interval`).
pub const AIRBRUSH_TICK: Duration = Duration::from_millis(5);

/// The airbrush of jspaint: each tick, `6 + r / 5` tries (rounded up, as
/// its loop counts) at a point uniform in the square around the pointer,
/// kept when inside the circle of radius `r = size / 2` and plotted at
/// `pointer + trunc(offset)`.
///
/// jspaint sprays from a 5 ms timer and on every pointer move. Here the
/// caller says how much time passed instead: the dots come from whole ticks
/// of elapsed time, the remainder carried to the next call, so the density
/// depends neither on timer jitter nor on how often the pointer moves.
/// Holding still sprays too: the caller calls [`Airbrush::spray`] from a
/// timer as well as on moves.
#[derive(Clone, Debug)]
pub struct Airbrush {
    size: u32,
    rng: Rng,
    carry: Duration,
}

impl Airbrush {
    /// The airbrush of `size` (at least 1), its dots drawn from a generator
    /// seeded with `seed`.
    pub fn new(size: u32, seed: u64) -> Self {
        Self { size: size.max(1), rng: Rng::new(seed), carry: Duration::ZERO }
    }

    pub fn size(&self) -> u32 {
        self.size
    }

    /// The tries in one tick.
    pub fn tries_per_tick(&self) -> u32 {
        let r = f64::from(self.size) / 2.0;
        (6.0 + r / 5.0).ceil() as u32
    }

    /// Starts a spray at `(x, y)`: one tick of dots at once, as jspaint
    /// sprays on the press, and the clock starts from zero.
    pub fn press<S: Sink + ?Sized>(&mut self, x: i32, y: i32, sink: &mut S) {
        self.carry = Duration::ZERO;
        self.tick(x, y, sink);
    }

    /// Sprays at `(x, y)` the dots due for `elapsed`, the time since the
    /// last call; returns the number of ticks sprayed.
    pub fn spray<S: Sink + ?Sized>(&mut self, x: i32, y: i32, elapsed: Duration, sink: &mut S) -> u32 {
        let total = self.carry + elapsed;
        let ticks = (total.as_nanos() / AIRBRUSH_TICK.as_nanos()) as u32;
        self.carry = total - AIRBRUSH_TICK * ticks;
        for _ in 0..ticks {
            self.tick(x, y, sink);
        }
        ticks
    }

    /// One tick of jspaint's `paint_mask` at `(x, y)`.
    pub fn tick<S: Sink + ?Sized>(&mut self, x: i32, y: i32, sink: &mut S) {
        let r = f64::from(self.size) / 2.0;
        for _ in 0..self.tries_per_tick() {
            let rx = (self.rng.f64() * 2.0 - 1.0) * r;
            let ry = (self.rng.f64() * 2.0 - 1.0) * r;
            if rx * rx + ry * ry <= r * r {
                sink.pixel(x + rx.trunc() as i32, y + ry.trunc() as i32);
            }
        }
    }
}

/// A small seeded generator (SplitMix64): the airbrush's dots and the
/// tests' random inputs, reproducible from the seed.
#[derive(Clone, Debug)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in `[0, 1)`, as `Math.random()`.
    pub fn f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Uniform in `lo..hi`; `hi` must be above `lo`.
    pub fn range(&mut self, lo: i32, hi: i32) -> i32 {
        let n = (i64::from(hi) - i64::from(lo)) as u64;
        lo + ((u128::from(self.next_u64()) * u128::from(n)) >> 64) as i32
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::Mask;

    type Pixels = BTreeSet<(i32, i32)>;

    fn pixels(runs: &[Run]) -> Pixels {
        runs.iter().flat_map(|&(y, a, b)| (a..b).map(move |x| (x, y))).collect()
    }

    /// The brush as text, top row first: `#` covered, `.` not; the
    /// pointer's pixel is `O` when covered and `+` when not.
    fn picture(b: &Brush) -> String {
        let px = pixels(b.runs());
        let e = b.extent();
        let mut rows = Vec::new();
        for y in e.y.min(0)..e.bottom().max(1) {
            let row: String = (e.x.min(0)..e.right().max(1))
                .map(|x| match (px.contains(&(x, y)), x == 0 && y == 0) {
                    (true, true) => 'O',
                    (false, true) => '+',
                    (true, false) => '#',
                    (false, false) => '.',
                })
                .collect();
            rows.push(row);
        }
        rows.join("\n")
    }

    /// `px` mapped through `f`, which takes a pixel and the extent's
    /// corners `(x0, y0, x1, y1)`, ends included.
    fn mapped(px: &Pixels, f: impl Fn((i32, i32), (i32, i32, i32, i32)) -> (i32, i32)) -> Pixels {
        let x0 = px.iter().map(|p| p.0).min().unwrap();
        let x1 = px.iter().map(|p| p.0).max().unwrap();
        let y0 = px.iter().map(|p| p.1).min().unwrap();
        let y1 = px.iter().map(|p| p.1).max().unwrap();
        px.iter().map(|&p| f(p, (x0, y0, x1, y1))).collect()
    }

    fn mirror_x(px: &Pixels) -> Pixels {
        mapped(px, |(x, y), (x0, _, x1, _)| (x0 + x1 - x, y))
    }

    fn mirror_y(px: &Pixels) -> Pixels {
        mapped(px, |(x, y), (_, y0, _, y1)| (x, y0 + y1 - y))
    }

    fn turn_half(px: &Pixels) -> Pixels {
        mirror_x(&mirror_y(px))
    }

    /// Mirrored about the extent's `\` diagonal (the extent is square for
    /// every brush).
    fn transpose(px: &Pixels) -> Pixels {
        mapped(px, |(x, y), (x0, y0, _, _)| (x0 + (y - y0), y0 + (x - x0)))
    }

    /// The covered pixels as text, row runs `y,x0,x1;` top to bottom and
    /// left to right: the encoding of the jspaint digests below.
    fn encode(runs: impl IntoIterator<Item = (i32, i32, i32)>) -> String {
        runs.into_iter().map(|(y, a, b)| format!("{y},{a},{b};")).collect()
    }

    fn fnv1a64(s: &str) -> u64 {
        s.bytes().fold(0xCBF2_9CE4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01B3))
    }

    /// `segment` without the outline shortcut: the whole brush at every
    /// step of the same walk.
    fn stamped_every_step(b: &Brush, from: (i32, i32), to: (i32, i32), sink: &mut Mask) {
        let walk = if b.size() > 1 { bresenham_dense_line } else { bresenham_line };
        walk(from.0, from.1, to.0, to.1, |x, y| b.stamp(x, y, sink));
    }

    #[test]
    fn walks_step_as_jspaint() {
        let mut p = Vec::new();
        bresenham_line(0, 0, 5, 2, |x, y| p.push((x, y)));
        assert_eq!(p, [(0, 0), (1, 0), (2, 1), (3, 1), (4, 2), (5, 2)]);
        p.clear();
        bresenham_dense_line(0, 0, 2, 1, |x, y| p.push((x, y)));
        assert_eq!(p, [(0, 0), (1, 0), (2, 0), (2, 1)]);

        let mut rng = Rng::new(1);
        for _ in 0..2000 {
            let (x0, y0, x1, y1) = (rng.range(-30, 30), rng.range(-30, 30), rng.range(-30, 30), rng.range(-30, 30));
            let (mut line, mut dense) = (Vec::new(), Vec::new());
            bresenham_line(x0, y0, x1, y1, |x, y| line.push((x, y)));
            bresenham_dense_line(x0, y0, x1, y1, |x, y| dense.push((x, y)));
            assert_eq!(line.len() as i32, (x1 - x0).abs().max((y1 - y0).abs()) + 1);
            assert_eq!(dense.len() as i32, (x1 - x0).abs() + (y1 - y0).abs() + 1, "each point once");
            assert_eq!((line[0], dense[0]), ((x0, y0), (x0, y0)));
            assert_eq!((*line.last().unwrap(), *dense.last().unwrap()), ((x1, y1), (x1, y1)));
            assert!(line.windows(2).all(|w| (w[0].0 - w[1].0).abs() <= 1 && (w[0].1 - w[1].1).abs() <= 1));
            assert!(dense.windows(2).all(|w| (w[0].0 - w[1].0).abs() + (w[0].1 - w[1].1).abs() == 1));
            assert!(line.iter().all(|p| dense.contains(p)), "the dense walk only adds corners");
        }
    }

    /// The Brush options, as jspaint draws them. Even sizes have the
    /// pointer just right of and below the centre; jspaint's `/` loses its
    /// end pixels to its canvas edge at even sizes, so `/` 8 has 7 pixels
    /// and `/` 2 has one, while `\` keeps all of them.
    #[test]
    fn option_shapes() {
        let want = [
            "..###..\n.#####.\n#######\n###O###\n#######\n.#####.\n..###..",
            ".##.\n####\n##O#\n.##.",
            "O",
            "########\n########\n########\n########\n####O###\n########\n########\n########",
            "#####\n#####\n##O##\n#####\n#####",
            "##\n#O",
            "......#\n.....#.\n....#..\n...O...\n..#....\n.#.....\n#......",
            "....#\n...#.\n..O..\n.#...\n#....",
            "O",
            "#.......\n.#......\n..#.....\n...#....\n....O...\n.....#..\n......#.\n.......#",
            "#....\n.#...\n..O..\n...#.\n....#",
            "#.\n.O",
        ];
        for ((shape, size), want) in BRUSH_OPTIONS.into_iter().zip(want) {
            let b = Brush::new(shape, size);
            let pic = picture(&b);
            println!("{shape:?} {size}:\n{pic}\n");
            assert_eq!(pic, want, "{shape:?} {size}");
            let px = pixels(b.runs());
            assert_eq!(turn_half(&px), px, "{shape:?} {size}");
            match shape {
                Shape::Circle | Shape::Square => {
                    assert_eq!(mirror_x(&px), px, "{shape:?} {size}");
                    assert_eq!(transpose(&px), px, "{shape:?} {size}");
                }
                Shape::BackDiagonal => assert_eq!(transpose(&px), px, "{shape:?} {size}"),
                Shape::ForwardDiagonal => assert_eq!(transpose(&mirror_x(&px)), mirror_x(&px), "{shape:?} {size}"),
            }
        }
    }

    #[test]
    fn size_one_is_the_pointer_pixel() {
        for shape in [Shape::Circle, Shape::Square, Shape::ForwardDiagonal, Shape::BackDiagonal] {
            assert_eq!(Brush::new(shape, 1).runs(), &[(0, 0, 1)], "{shape:?}");
        }
        assert_eq!(Brush::new(Shape::Square, 0), Brush::new(Shape::Square, 1));
    }

    #[test]
    fn pencil_circles_are_symmetric() {
        for size in 1..=MAX_PENCIL_SIZE {
            let px = pixels(Brush::pencil(size).runs());
            assert_eq!(mirror_x(&px), px, "pencil {size}");
            assert_eq!(mirror_y(&px), px, "pencil {size}");
            assert_eq!(transpose(&px), px, "pencil {size}");
            let e = Brush::pencil(size).extent();
            assert_eq!((e.w, e.h), (size as i32, size as i32), "pencil {size}");
        }
    }

    /// jspaint's own brushes, read back in Chromium on Windows (WebGL
    /// through ANGLE on Direct3D 11): for each shape, sizes 1-100, 150,
    /// 200, 333 and 500, the lines `<Shape> <size> runs <encoding>` and
    /// `<Shape> <size> outline <encoding>` of `stamp_brush_canvas` (alpha
    /// above 127) and `get_circumference_points_for_brush`, hashed.
    #[test]
    fn brushes_match_jspaint() {
        let jspaint = [
            (Shape::Circle, "Circle", 0x3331_E15C_A591_9783),
            (Shape::Square, "Square", 0x88FC_A721_F205_810F),
            (Shape::ForwardDiagonal, "ForwardDiagonal", 0x228E_284A_5E75_37D1),
            (Shape::BackDiagonal, "BackDiagonal", 0x89D5_DCB3_AC7A_B6CD),
        ];
        for (shape, name, digest) in jspaint {
            let mut text = String::new();
            for size in (1..=100).chain([150, 200, 333, 500]) {
                let b = Brush::new(shape, size);
                text += &format!("{name} {size} runs {}\n", encode(b.runs().iter().copied()));
                text += &format!("{name} {size} outline {}\n", encode(b.outline().iter().copied()));
            }
            assert_eq!(fnv1a64(&text), digest, "{name} brushes differ from jspaint's");
        }
    }

    /// jspaint's `mulberry32`, the generator of the recorded strokes.
    struct Mulberry32(u32);

    impl Mulberry32 {
        fn next(&mut self) -> f64 {
            self.0 = self.0.wrapping_add(0x6D2B_79F5);
            let s = self.0;
            let mut t = (s ^ (s >> 15)).wrapping_mul(1 | s);
            t = t.wrapping_add((t ^ (t >> 7)).wrapping_mul(61 | t)) ^ t;
            f64::from(t ^ (t >> 14)) / 4_294_967_296.0
        }

        fn int(&mut self, lo: i32, hi: i32) -> i32 {
            lo + (self.next() * f64::from(hi - lo)).floor() as i32
        }
    }

    /// Whole strokes through jspaint's own Brush, Pencil and Eraser tools
    /// (`tools.js` `paint` on the tool's mask, in Chromium as above): six
    /// random strokes of one to six segments for each shape and size
    /// below, the points from `mulberry32(12345)` drawn in this order. Each
    /// line is `<kind> <shape> <size> <x,y;...> <encoding of the mask>`;
    /// each group's lines are hashed.
    #[test]
    fn strokes_match_jspaint() {
        let brush_sizes = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 12, 15, 19, 24, 31];
        let mut jobs = Vec::new();
        for name in ["circle", "square", "reverse_diagonal", "diagonal"] {
            jobs.extend(brush_sizes.map(|s| ("brush", name, s)));
        }
        jobs.extend((1..=12).map(|s| ("pencil", "circle", s)));
        jobs.extend([1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 25].map(|s| ("eraser", "square", s)));
        let mut rnd = Mulberry32(12345);
        let mut groups: Vec<(String, String)> = Vec::new();
        for (kind, name, size) in jobs {
            for _ in 0..6 {
                let n = rnd.int(1, 7);
                let mut pts: Vec<(i32, i32)> = Vec::new();
                for _ in 0..n {
                    let far = rnd.next() < 0.4;
                    let p = match pts.last() {
                        Some(&(x, y)) if !far => (x + rnd.int(-4, 5), y + rnd.int(-4, 5)),
                        _ => (rnd.int(120, 280), rnd.int(120, 280)),
                    };
                    pts.push(p);
                }
                let shape = match name {
                    "circle" => Shape::Circle,
                    "square" => Shape::Square,
                    "reverse_diagonal" => Shape::ForwardDiagonal,
                    _ => Shape::BackDiagonal,
                };
                let mut mask = Mask::new(Rect::new(0, 0, 400, 400));
                for i in 0..pts.len() {
                    let (a, b) = (pts[i.saturating_sub(1)], pts[i]);
                    match kind {
                        "eraser" => Eraser::new(size).segment(a, b, &mut mask),
                        "pencil" => Brush::pencil(size).segment(a, b, &mut mask),
                        _ => Brush::new(shape, size).segment(a, b, &mut mask),
                    }
                }
                let pts: Vec<String> = pts.iter().map(|(x, y)| format!("{x},{y}")).collect();
                let line = format!("{kind} {name} {size} {} {}\n", pts.join(";"), encode(mask.spans()));
                let group = if kind == "brush" { format!("{kind} {name}") } else { kind.to_string() };
                match groups.last_mut() {
                    Some((g, text)) if *g == group => *text += &line,
                    _ => groups.push((group, line)),
                }
            }
        }
        let jspaint = [
            ("brush circle", 0x5D59_D3D9_2419_DD56),
            ("brush square", 0xCE6B_B01D_F540_F17C),
            ("brush reverse_diagonal", 0x8960_6F02_1546_4AC6),
            ("brush diagonal", 0xA0FC_72AD_3E93_5F5F),
            ("pencil", 0xEF4B_4A31_7358_4A56),
            ("eraser", 0xC1A1_1861_62FC_0929),
        ];
        assert_eq!(groups.len(), jspaint.len());
        for ((group, text), (name, digest)) in groups.iter().zip(jspaint) {
            assert_eq!(group, name);
            assert_eq!(fnv1a64(text), digest, "{group} strokes differ from jspaint's");
        }
    }

    /// The outline shortcut covers exactly what the whole brush stamped at
    /// every step of the walk covers, for every shape; an 8-connected walk
    /// would not do for the diagonals, which is why brushes above one
    /// pixel walk 4-connected.
    #[test]
    fn outline_shortcut_equals_stamping_every_step() {
        let mut rng = Rng::new(7);
        let bounds = Rect::new(-60, -60, 160, 160);
        let (mut segments, mut diagonal_holes) = (0, 0);
        for shape in [Shape::Circle, Shape::Square, Shape::ForwardDiagonal, Shape::BackDiagonal] {
            for size in (1..=16).chain([24, 31, 50]) {
                let b = Brush::new(shape, size);
                for _ in 0..40 {
                    segments += 1;
                    let from = (rng.range(-10, 50), rng.range(-10, 50));
                    let to = (rng.range(-10, 50), rng.range(-10, 50));
                    let mut fast = Mask::new(bounds);
                    b.segment(from, to, &mut fast);
                    let mut full = Mask::new(bounds);
                    stamped_every_step(&b, from, to, &mut full);
                    assert_eq!(fast.diff(&full), [], "{shape:?} {size} {from:?} -> {to:?}");

                    if matches!(shape, Shape::ForwardDiagonal | Shape::BackDiagonal) && size > 2 {
                        let mut sparse = Mask::new(bounds);
                        bresenham_line(from.0, from.1, to.0, to.1, |x, y| b.stamp(x, y, &mut sparse));
                        diagonal_holes += usize::from(sparse != full);
                    }
                }
            }
        }
        println!("{segments} segments equal; {diagonal_holes} diagonal ones with holes when walked 8-connected");
        assert!(diagonal_holes > 0, "an 8-connected walk leaves holes in some diagonal strokes");
    }

    #[test]
    fn eraser_square_placement() {
        assert_eq!(Eraser::new(4).rect(10, 10), Rect::new(8, 8, 4, 4));
        assert_eq!(Eraser::new(5).rect(10, 10), Rect::new(8, 8, 5, 5));
        assert_eq!(Eraser::new(1).rect(-3, 7), Rect::new(-3, 7, 1, 1));
        assert_eq!(Eraser::new(0).size(), 1);
    }

    #[test]
    fn eraser_segment_equals_its_squares() {
        let mut rng = Rng::new(3);
        let bounds = Rect::new(-60, -60, 160, 160);
        for size in (1..=12).chain([25]) {
            let e = Eraser::new(size);
            for _ in 0..40 {
                let from = (rng.range(-10, 50), rng.range(-10, 50));
                let to = (rng.range(-10, 50), rng.range(-10, 50));
                let mut rows = Mask::new(bounds);
                let mut calls = 0;
                e.segment(from, to, &mut |y, a, b| {
                    calls += 1;
                    rows.span(y, a, b);
                });
                let mut squares = Mask::new(bounds);
                bresenham_line(from.0, from.1, to.0, to.1, |x, y| {
                    let r = e.rect(x, y);
                    for yy in r.y..r.bottom() {
                        squares.span(yy, r.x, r.right());
                    }
                });
                assert_eq!(rows.diff(&squares), [], "eraser {size} {from:?} -> {to:?}");
                assert_eq!(calls, (from.1 - to.1).abs() + size as i32, "one run per row");
            }
        }
    }

    #[test]
    fn airbrush_sprays_inside_its_circle() {
        let tries: Vec<u32> = AIRBRUSH_SIZES.iter().map(|&s| Airbrush::new(s, 0).tries_per_tick()).collect();
        assert_eq!(tries, [7, 8, 9], "6 + r/5 rounded up, r = size/2");
        for size in AIRBRUSH_SIZES.into_iter().chain([1, 2, 51]) {
            let mut a = Airbrush::new(size, u64::from(size));
            let r = f64::from(size) / 2.0;
            let mut dots = 0;
            for _ in 0..500 {
                a.tick(100, 200, &mut |y: i32, x0: i32, x1: i32| {
                    assert_eq!(x1, x0 + 1);
                    let (dx, dy) = (f64::from(x0 - 100), f64::from(y - 200));
                    // Truncation moves a point towards the centre, so a dot
                    // never leaves the circle.
                    assert!(dx * dx + dy * dy <= r * r, "{size}: {dx},{dy}");
                    dots += 1;
                });
            }
            let expected = 500.0 * f64::from(a.tries_per_tick()) * std::f64::consts::PI / 4.0;
            assert!((f64::from(dots) - expected).abs() < expected * 0.1, "{size}: {dots} dots, {expected} expected");
        }
    }

    #[test]
    fn airbrush_density_follows_elapsed_time() {
        let collect = |a: &mut Airbrush, steps: &[u64]| {
            let mut dots = Vec::new();
            let mut ticks = 0;
            let mut sink = |y: i32, x: i32, _| dots.push((x, y));
            a.press(50, 50, &mut sink);
            for &us in steps {
                ticks += a.spray(50, 50, Duration::from_micros(us), &mut sink);
            }
            (ticks, dots)
        };
        // One second held, reported once, as 1 ms ticks, and as jittery
        // timer ticks and moves that add up to the same second.
        let mut rng = Rng::new(9);
        let mut jitter = Vec::new();
        let mut left = 1_000_000;
        while left > 0 {
            let us = (rng.range(1, 20_000) as u64).min(left);
            jitter.push(us);
            left -= us;
        }
        let once = collect(&mut Airbrush::new(16, 42), &[1_000_000]);
        let ms = collect(&mut Airbrush::new(16, 42), &[1_000; 1000]);
        let jittery = collect(&mut Airbrush::new(16, 42), &jitter);
        assert_eq!(once.0, 200);
        assert_eq!(once, ms);
        assert_eq!(once, jittery);
    }

    #[test]
    fn rng_is_seeded_and_in_range() {
        let a: Vec<u64> = (0..4).scan(Rng::new(5), |r, _| Some(r.next_u64())).collect();
        let b: Vec<u64> = (0..4).scan(Rng::new(5), |r, _| Some(r.next_u64())).collect();
        assert_eq!(a, b);
        let mut r = Rng::new(6);
        for _ in 0..10_000 {
            let f = r.f64();
            assert!((0.0..1.0).contains(&f));
            assert!((-3..4).contains(&r.range(-3, 4)));
        }
    }
}
