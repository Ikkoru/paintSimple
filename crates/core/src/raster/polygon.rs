//! Polygon fill as GDI does it: a pixel is filled when its centre (the
//! integer grid point) is inside the polygon; a centre exactly on an edge
//! counts as inside on the left and top of the shape and outside on the
//! right and bottom, so polygons that share an edge never share a pixel.
//! Vertices are in 28.4 fixed point and the arithmetic is exact.

use super::Fix;
use crate::{Rect, Sink};

/// Which pixels a self-intersecting or multi-contour polygon fills
/// (`SetPolyFillMode`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FillRule {
    /// `ALTERNATE`: odd crossing count, GDI's default.
    EvenOdd,
    /// `WINDING`: non-zero winding number.
    NonZero,
}

struct Edge {
    /// First and one-past-last pixel row whose centre the edge spans.
    row0: i32,
    row1: i32,
    x0: i64,
    y0: i64,
    dx: i64,
    dy: i64,
    /// +1 for an edge going down the screen, -1 going up.
    dir: i32,
}

impl Edge {
    /// The first pixel column whose centre is at or right of the edge on
    /// row `row`: `ceil(x / 16)` for the edge's exact crossing `x`.
    fn column(&self, row: i32) -> i32 {
        let num = self.x0 * self.dy + (16 * row as i64 - self.y0) * self.dx;
        div_ceil(num, 16 * self.dy) as i32
    }
}

/// Fills the closed polygons `contours` (each implicitly closed) under
/// `rule`, reporting the rows of `clip` that it covers as spans.
pub fn fill(contours: &[&[(Fix, Fix)]], rule: FillRule, clip: Rect, sink: &mut impl Sink) {
    if clip.is_empty() {
        return;
    }
    let mut edges = Vec::new();
    for c in contours {
        for k in 0..c.len() {
            let p = c[k];
            let q = c[(k + 1) % c.len()];
            if p.1 == q.1 {
                continue;
            }
            let (top, bot, dir) = if p.1 < q.1 { (p, q, 1) } else { (q, p, -1) };
            // Rows whose centre 16*row lies in [top.y, bot.y).
            let row0 = div_ceil(top.1 as i64, 16) as i32;
            let row1 = div_ceil(bot.1 as i64, 16) as i32;
            let row0 = row0.max(clip.y);
            let row1 = row1.min(clip.bottom());
            if row0 >= row1 {
                continue;
            }
            edges.push(Edge {
                row0,
                row1,
                x0: top.0 as i64,
                y0: top.1 as i64,
                dx: (bot.0 - top.0) as i64,
                dy: (bot.1 - top.1) as i64,
                dir,
            });
        }
    }
    if edges.is_empty() {
        return;
    }
    edges.sort_unstable_by_key(|e| e.row0);
    let first = edges[0].row0;
    let last = edges.iter().map(|e| e.row1).max().unwrap();
    let mut active: Vec<usize> = Vec::new();
    let mut next = 0;
    let mut xs: Vec<(i32, i32)> = Vec::new();
    for row in first..last {
        while next < edges.len() && edges[next].row0 <= row {
            active.push(next);
            next += 1;
        }
        active.retain(|&k| edges[k].row1 > row);
        if active.is_empty() {
            continue;
        }
        xs.clear();
        xs.extend(active.iter().map(|&k| (edges[k].column(row), edges[k].dir)));
        xs.sort_unstable_by_key(|c| c.0);
        let mut wind = 0;
        let mut start = 0;
        for &(x, dir) in &xs {
            let was_in = inside(wind, rule);
            wind += dir;
            let now_in = inside(wind, rule);
            if !was_in && now_in {
                start = x;
            } else if was_in && !now_in {
                emit(sink, row, start, x, clip);
            }
        }
    }
}

fn inside(wind: i32, rule: FillRule) -> bool {
    match rule {
        FillRule::EvenOdd => wind & 1 != 0,
        FillRule::NonZero => wind != 0,
    }
}

fn emit(sink: &mut impl Sink, row: i32, x0: i32, x1: i32, clip: Rect) {
    let a = x0.max(clip.x);
    let b = x1.min(clip.right());
    if a < b {
        sink.span(row, a, b);
    }
}

pub(crate) fn div_ceil(n: i64, d: i64) -> i64 {
    let q = n.div_euclid(d);
    if q * d == n || d < 0 { q } else { q + 1 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Mask;

    const CLIP: Rect = Rect::new(-20, -20, 60, 60);

    fn px(contours: &[&[(Fix, Fix)]], rule: FillRule) -> Mask {
        let mut m = Mask::new(CLIP);
        fill(contours, rule, CLIP, &mut m);
        m
    }

    #[test]
    fn edges_through_pixel_centres_belong_to_the_top_and_left() {
        // The square from pixel centre (2, 3) to (6, 7): rows 3 to 6,
        // columns 2 to 5.
        let sq = [(32, 48), (96, 48), (96, 112), (32, 112)];
        let m = px(&[&sq], FillRule::EvenOdd);
        assert_eq!(m.extent(), Rect::new(2, 3, 4, 4));
        assert_eq!(m.count(), 16);
    }

    #[test]
    fn overlaps_cancel_only_under_even_odd() {
        let a = [(0, 0), (160, 0), (160, 160), (0, 160)];
        let b = [(80, 80), (240, 80), (240, 240), (80, 240)];
        let even = px(&[&a, &b], FillRule::EvenOdd);
        let nonzero = px(&[&a, &b], FillRule::NonZero);
        assert!(!even.get(7, 7) && nonzero.get(7, 7));
        assert_eq!(nonzero.count(), 100 + 100 - 25);
        assert_eq!(even.count(), 100 + 100 - 50);
    }

    #[test]
    fn spans_stay_inside_the_clip() {
        let big = [(-16000, -16000), (16000, -16000), (0, 16000)];
        let m = px(&[&big], FillRule::NonZero);
        assert!(m.count() > 0 && m.extent().x >= CLIP.x && m.extent().right() <= CLIP.right());
    }
}
