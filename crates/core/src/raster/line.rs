//! One-pixel ("cosmetic") lines by GDI's grid intersection quantization
//! (GIQ) rule.
//!
//! Pixel centres sit on the integer grid. Each pixel owns the diamond
//! `|x - i| + |y - j| < 1/2` around its centre; a line lights the pixels
//! whose diamonds it passes through. For a line that is wider than tall
//! that means one pixel per column: the one whose diamond holds the point
//! where the line crosses the column's centre line, the upper one when
//! that point falls exactly between two. Taller lines work the same with
//! rows and columns swapped, the left one winning ties. A segment lights
//! the pixel whose diamond holds its start point and never the one whose
//! diamond holds its end point, so the segments of a polyline join
//! without gaps or doubled pixels.

use super::Fix;
use crate::Sink;

/// The segment from `(x0, y0)` to `(x1, y1)`, end point excluded, as GDI's
/// `LineTo` draws it with a one-pixel pen.
pub fn segment(x0: i32, y0: i32, x1: i32, y1: i32, sink: &mut impl Sink) {
    segment_fix(x0 * 16, y0 * 16, x1 * 16, y1 * 16, sink);
}

/// The line from `(x0, y0)` to `(x1, y1)` with both ends, as Paint's
/// pencil and Line tool draw it (`LineTo`, then the end pixel).
pub fn line_spans(x0: i32, y0: i32, x1: i32, y1: i32, sink: &mut impl Sink) {
    segment(x0, y0, x1, y1, sink);
    sink.pixel(x1, y1);
}

/// A segment between 28.4 fixed-point points, end excluded.
pub fn segment_fix(ax: Fix, ay: Fix, bx: Fix, by: Fix, sink: &mut impl Sink) {
    let dx = (bx - ax) as i64;
    let dy = (by - ay) as i64;
    if dx == 0 && dy == 0 {
        return;
    }
    if dx.abs() >= dy.abs() {
        walk(ax, ay, bx, by, &mut |i, j| sink.pixel(i, j));
    } else {
        walk(ay, ax, by, bx, &mut |j, i| sink.pixel(i, j));
    }
}

/// Lights the pixels of a segment whose major axis is the first
/// coordinate (`|b.0 - a.0| >= |b.1 - a.1|`), calling `plot(major,
/// minor)` in order from the start.
fn walk(ax: Fix, ay: Fix, bx: Fix, by: Fix, plot: &mut impl FnMut(i32, i32)) {
    let (ax, ay, bx, by) = (ax as i64, ay as i64, bx as i64, by as i64);
    let dx = bx - ax;
    let dy = by - ay;
    // The minor pixel where the line crosses major centre `16 * i`:
    // ceil((y - 8) / 16) with y = ay + (16i - ax) * dy / dx.
    let minor_at = |i: i64| -> i64 {
        let num = (ay - 8) * dx + (16 * i - ax) * dy;
        div_ceil(num, 16 * dx)
    };
    // Only a 45-degree line is walked untransposed with |dx| == |dy|, so
    // the class is the same in both frames.
    let slope = if dx.abs() != dy.abs() {
        Slope::Other
    } else if (dx > 0) == (dy > 0) {
        Slope::Down
    } else {
        Slope::Up
    };
    let start = diamond_of(ax, ay, slope);
    let end = diamond_of(bx, by, slope);
    let step = if dx > 0 { 1 } else { -1 };
    // Major centres within the closed span from a to b, in order.
    let (first, last) =
        if dx > 0 { (div_ceil(ax, 16), bx.div_euclid(16)) } else { (ax.div_euclid(16), div_ceil(bx, 16)) };
    if let Some((si, sj)) = start {
        let crossed = if dx > 0 { si >= first && si <= last } else { si <= first && si >= last };
        // The start's own pixel, unless the walk below lights it anyway or
        // it is the end's.
        if (!crossed || minor_at(si) != sj) && Some((si, sj)) != end {
            plot(si as i32, sj as i32);
        }
    }
    let mut i = first;
    while (dx > 0 && i <= last) || (dx < 0 && i >= last) {
        let j = minor_at(i);
        if Some((i, j)) != end {
            plot(i as i32, j as i32);
        }
        i += step;
    }
}

/// The pixel whose diamond holds the point, if any.
fn diamond_of(x: i64, y: i64, slope: Slope) -> Option<(i64, i64)> {
    let (i0, j0) = (x.div_euclid(16), y.div_euclid(16));
    for (i, j) in [(i0, j0), (i0 + 1, j0), (i0, j0 + 1), (i0 + 1, j0 + 1)] {
        let ex = x - 16 * i;
        let ey = y - 16 * j;
        let owned = match ex.abs() + ey.abs() {
            d if d < 8 => true,
            8 => match slope {
                // A point halfway between two centres goes to the upper
                // or the left pixel: diamonds own their bottom and right
                // tips.
                Slope::Other => (ex == 0 && ey == 8) || (ex == 8 && ey == 0),
                // A diagonal line can run along a diamond's edge; the
                // diamonds own their lower edge on the side the line
                // runs along, tips included, which hands the tip between
                // two side-by-side centres to the right pixel on a
                // falling (`+1`) diagonal.
                Slope::Down => ex <= 0 && ey >= 0,
                Slope::Up => ex >= 0 && ey >= 0,
            },
            _ => false,
        };
        if owned {
            return Some((i, j));
        }
    }
    None
}

/// The direction class that decides which diamond boundary points belong
/// to a diamond.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Slope {
    /// Not a 45-degree line.
    Other,
    /// Along `x - y = c` (dx and dy of equal sign).
    Down,
    /// Along `x + y = c`.
    Up,
}

fn div_ceil(n: i64, d: i64) -> i64 {
    let q = n.div_euclid(d);
    if q * d == n {
        q
    } else if d > 0 {
        q + 1
    } else {
        q
    }
}
