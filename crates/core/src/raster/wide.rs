//! Wide pens as GDI draws them. `CreatePen(PS_SOLID or PS_INSIDEFRAME, w)`
//! with `w` of 2 or more is a geometric pen with round caps and joins:
//! GDI widens the flattened path into a closed outline and fills that
//! with the non-zero winding rule. This module builds the same outline,
//! vertex for vertex.
//!
//! The pen tip is a small convex polygon around each path point, the
//! "nib", fixed per width. A segment's outline runs along the nib's two
//! tangent vertices, the ones furthest to its left and right of its
//! heading. Where two segments meet, the outside of the turn walks the
//! nib vertices between the two tangents and the inside runs through the
//! point itself; an open figure's ends get half a nib each. At a point
//! exactly on a pixel centre GDI moves every nib vertex except the
//! tangents a sixteenth of a pixel toward the point on each axis, so no
//! pixel centre lands on the outline there.
//!
//! A segment's heading is its own direction, except on the first and last
//! piece of a flattened curve, which take the curve's end tangents (see
//! [`Figure::headings`]).
//!
//! `Rectangle` is the exception: GDI strokes it with mitred corners, its
//! sides offset by exactly half the width.
//!
//! Every rule here was measured against `WidenPath`; `gdi-oracle`'s tests
//! compare whole outlines vertex for vertex.

use super::Fix;
use super::polygon::{self, FillRule};
use super::shapes::Figure;
use crate::{Rect, Sink};

type Pt = (i64, i64);

/// GDI's nib for widths 2 to 6, in 28.4 around the point and
/// counter-clockwise on screen, as `WidenPath` reports it around points
/// off the pixel centres. From width 7 GDI builds its outline another way;
/// wider pens here get the width-6 nib scaled, an approximation that does
/// not match GDI pixel for pixel. Paint's widths stop at 5.
fn ideal_nib(w: u32) -> &'static [Pt] {
    match w {
        2 => &[(8, -16), (-8, -16), (-16, 0), (-8, 16), (8, 16), (16, 0)],
        3 => &[(8, -24), (-8, -24), (-24, -8), (-24, 8), (-8, 24), (8, 24), (24, 8), (24, -8)],
        4 => &[
            (8, -32),
            (-8, -32),
            (-24, -24),
            (-32, -8),
            (-32, 8),
            (-24, 24),
            (-8, 32),
            (8, 32),
            (24, 24),
            (32, 8),
            (32, -8),
            (24, -24),
        ],
        5 => &[
            (8, -40),
            (-8, -40),
            (-24, -32),
            (-32, -24),
            (-40, -8),
            (-40, 8),
            (-32, 24),
            (-24, 32),
            (-8, 40),
            (8, 40),
            (24, 32),
            (32, 24),
            (40, 8),
            (40, -8),
            (32, -24),
            (24, -32),
        ],
        _ => &[
            (8, -48),
            (-8, -48),
            (-24, -40),
            (-40, -24),
            (-48, -8),
            (-48, 8),
            (-40, 24),
            (-24, 40),
            (-8, 48),
            (8, 48),
            (24, 40),
            (40, 24),
            (48, 8),
            (48, -8),
            (40, -24),
            (24, -40),
        ],
    }
}

/// A pen's nib and the hair it leans its headings by (see [`Seg::new`]).
struct Nib {
    v: Vec<Pt>,
    lean: Pt,
}

fn nib(w: u32) -> Nib {
    let scale = |v: i64| if w > 6 { v * w as i64 / 6 } else { v };
    let v = ideal_nib(w).iter().map(|&(x, y)| (scale(x), scale(y))).collect();
    // Measured on every edge direction of the nibs for widths 2 to 6. The
    // second form is "down, then left" taken lexicographically.
    let lean = if w == 2 { (-2, 3) } else { (-1, 1 << 20) };
    Nib { v, lean }
}

fn cross(a: Pt, b: Pt) -> i64 {
    a.0 * b.1 - a.1 * b.0
}

fn dot(a: Pt, b: Pt) -> i64 {
    a.0 * b.0 + a.1 * b.1
}

fn sub(a: Pt, b: Pt) -> Pt {
    (a.0 - b.0, a.1 - b.1)
}

fn add(a: Pt, b: Pt) -> Pt {
    (a.0 + b.0, a.1 + b.1)
}

fn on_centre(p: Pt) -> bool {
    p.0 % 16 == 0 && p.1 % 16 == 0
}

/// Nib vertex `k` around point `p`, for a join or cap whose tangents are
/// `keep`.
fn vertex(nib: &[Pt], k: usize, p: Pt, keep: [usize; 2]) -> Pt {
    let (x, y) = nib[k];
    if on_centre(p) && !keep.contains(&k) { (x - x.signum(), y - y.signum()) } else { (x, y) }
}

/// A segment heading `d` and its tangent vertices.
struct Seg {
    /// Nib indices of the tangent vertices on the left and right of travel.
    left: usize,
    right: usize,
    d: Pt,
}

impl Seg {
    fn new(nib: &Nib, d: Pt) -> Self {
        // A lone point is widened as a segment heading right.
        let (dx, dy) = if d == (0, 0) { (1, 0) } else { d };
        // The tangents are the vertices furthest along the left normal
        // (dy, -dx) and the right one (screen y points down). Where two
        // tie, GDI picks as though the heading had a hair of `nib.lean`
        // added: mostly downward and a little leftward, in a proportion
        // that differs with the width.
        let (lean, nib) = (nib.lean, &nib.v);
        let key = |v: Pt, sign: i64| (sign * dot(v, (dy, -dx)), sign * dot(v, (lean.1, -lean.0)));
        let pick = |sign: i64| (0..nib.len()).max_by_key(|&k| key(nib[k], sign)).unwrap();
        Seg { left: pick(1), right: pick(-1), d }
    }
}

/// The nib vertices strictly between tangent vertices `a` and `b` of a
/// round join or cap at `p`, walking the nib counter-clockwise on screen
/// from `a`.
fn arc(nib: &[Pt], p: Pt, a: usize, b: usize, out: &mut Vec<Pt>) {
    let mut k = (a + 1) % nib.len();
    while k != b {
        out.push(add(p, vertex(nib, k, p, [a, b])));
        k = (k + 1) % nib.len();
    }
}

/// Whether nib vertex `k` is the first, counter-clockwise, on or past the
/// horizontal axis: the previous vertex lies strictly on the other side.
fn past_axis(nib: &[Pt], k: usize) -> bool {
    let prev = nib[(k + nib.len() - 1) % nib.len()].1;
    let y = nib[k].1;
    (prev < 0 && y >= 0) || (prev > 0 && y <= 0)
}

/// The outline of one figure widened with a round pen of width `w`.
fn figure(pen: &Nib, f: &Figure, out: &mut Vec<Vec<Pt>>) {
    let nib = &pen.v;
    // The points without repeats, each with the heading override of the
    // segment leaving it.
    let head = |i: usize| f.headings.get(i).map_or((0, 0), |&(x, y)| (x as i64, y as i64));
    let mut p: Vec<Pt> = Vec::with_capacity(f.points.len());
    let mut h: Vec<Pt> = Vec::with_capacity(f.points.len());
    for (i, &(x, y)) in f.points.iter().enumerate() {
        let q = (x as i64, y as i64);
        if let Some(last) = h.last_mut().filter(|_| p.last() == Some(&q)) {
            *last = head(i);
            continue;
        }
        p.push(q);
        h.push(head(i));
    }
    let closed = f.closed;
    if closed {
        // A last point back on the first makes the closing segment empty.
        while p.len() > 1 && p.last() == p.first() {
            p.pop();
            h.pop();
        }
    }
    if p.is_empty() {
        return;
    }
    if p.len() == 1 {
        let s = Seg::new(pen, (0, 0));
        out.push((0..nib.len()).map(|k| add(p[0], vertex(nib, k, p[0], [s.left, s.right]))).collect());
        return;
    }
    let n = p.len();
    let nseg = if closed { n } else { n - 1 };
    let segs: Vec<Seg> =
        (0..nseg).map(|i| Seg::new(pen, if h[i] != (0, 0) { h[i] } else { sub(p[(i + 1) % n], p[i]) })).collect();

    // The join at `v` on one side, in the order that side is walked: the
    // walk arrives on tangent `first` and leaves on tangent `second`.
    let join = |v: Pt, first: usize, second: usize, inner: bool, c: &mut Vec<Pt>| {
        c.push(add(v, nib[first]));
        if first == second {
            return;
        }
        if inner {
            c.push(v);
        } else {
            arc(nib, v, first, second, c);
        }
        c.push(add(v, nib[second]));
    };
    // The left side's outer join, walked backward from the leaving
    // segment's tangent `first` to the arriving one's `second`. Where
    // `second` is the first nib vertex past the horizontal axis, GDI's arc
    // also takes that vertex in its pulled form before the tangent itself.
    let left_join = |v: Pt, first: usize, second: usize, inner: bool, c: &mut Vec<Pt>| {
        join(v, first, second, inner, c);
        if !inner && first != second && on_centre(v) && past_axis(nib, second) {
            let t = c.pop();
            c.push(add(v, vertex(nib, second, v, [first, first])));
            c.extend(t);
        }
    };
    // A right turn on screen puts the right side inside, a left turn the
    // left side. GDI turns a reversal to the right, except one arriving
    // heading straight left or straight down.
    let turn = |a: &Seg, b: &Seg| -> i64 {
        let t = cross(a.d, b.d);
        if t != 0 || dot(a.d, b.d) > 0 {
            return t.signum();
        }
        let (x, y) = a.d;
        if (y == 0 && x < 0) || (x == 0 && y > 0) { -1 } else { 1 }
    };
    let right_inner = |a: &Seg, b: &Seg| turn(a, b) > 0;
    let left_inner = |a: &Seg, b: &Seg| turn(a, b) < 0;

    if closed {
        // Right side forward, then left side backward.
        let mut c = Vec::new();
        for k in 0..n {
            let (a, b) = (&segs[(k + nseg - 1) % nseg], &segs[k]);
            join(p[k], a.right, b.right, right_inner(a, b), &mut c);
        }
        out.push(c);
        let mut c = Vec::new();
        for k in (0..n).rev() {
            let (a, b) = (&segs[(k + nseg - 1) % nseg], &segs[k]);
            left_join(p[k], b.left, a.left, left_inner(a, b), &mut c);
        }
        out.push(c);
    } else {
        let mut c = Vec::new();
        // Start cap: left tangent round the back to the right tangent.
        let s0 = &segs[0];
        c.push(add(p[0], nib[s0.left]));
        arc(nib, p[0], s0.left, s0.right, &mut c);
        c.push(add(p[0], nib[s0.right]));
        for k in 1..n - 1 {
            let (a, b) = (&segs[k - 1], &segs[k]);
            join(p[k], a.right, b.right, right_inner(a, b), &mut c);
        }
        // End cap: right tangent round the front to the left tangent.
        let sl = &segs[nseg - 1];
        c.push(add(p[n - 1], nib[sl.right]));
        arc(nib, p[n - 1], sl.right, sl.left, &mut c);
        c.push(add(p[n - 1], nib[sl.left]));
        for k in (1..n - 1).rev() {
            let (a, b) = (&segs[k - 1], &segs[k]);
            left_join(p[k], b.left, a.left, left_inner(a, b), &mut c);
        }
        out.push(c);
    }
}

/// The outline GDI fills (non-zero winding) to stroke `figures` with a
/// round pen of width `w` (2 or more).
pub(crate) fn outline(figures: &[Figure], w: u32) -> Vec<Vec<(Fix, Fix)>> {
    let nib = nib(w);
    let mut contours: Vec<Vec<Pt>> = Vec::new();
    for f in figures {
        figure(&nib, f, &mut contours);
    }
    to_fix(contours)
}

/// The mitred outline GDI strokes `Rectangle` with: the path box
/// `(x0, y0)`-`(x1, y1)` in 28.4 grown by half the width, and inside it
/// the box shrunk by half the width, walked the other way round. The
/// inner outline follows each side to the corners and passes through
/// them, as GDI's does, so where the shrunk box turns inside out the
/// winding rule decides as it does for GDI.
pub(crate) fn rect_outline(x0: Fix, y0: Fix, x1: Fix, y1: Fix, w: u32) -> Vec<Vec<(Fix, Fix)>> {
    let h = 8 * w as i64;
    if x0 == x1 && y0 == y1 {
        // A lone point gets the round nib.
        let dot = Figure { points: vec![(x0, y0)], closed: true, headings: Vec::new() };
        return outline(std::slice::from_ref(&dot), w);
    }
    let (x0, y0, x1, y1) = (x0 as i64, y0 as i64, x1 as i64, y1 as i64);
    // A box without width or height is a line traced there and back; the
    // mitres at its reversals are cut off flat at the line's ends.
    if x0 == x1 {
        return to_fix(vec![vec![(x0 - h, y0), (x0 - h, y1), (x0 + h, y1), (x0 + h, y0)]]);
    }
    if y0 == y1 {
        return to_fix(vec![vec![(x0, y0 - h), (x0, y0 + h), (x1, y0 + h), (x1, y0 - h)]]);
    }
    let outer = vec![(x0 - h, y0 - h), (x0 - h, y1 + h), (x1 + h, y1 + h), (x1 + h, y0 - h)];
    let inner = vec![
        (x1, y0 + h),
        (x1, y0),
        (x1 - h, y0),
        (x1 - h, y1),
        (x1, y1),
        (x1, y1 - h),
        (x0, y1 - h),
        (x0, y1),
        (x0 + h, y1),
        (x0 + h, y0),
        (x0, y0),
        (x0, y0 + h),
    ];
    to_fix(vec![outer, inner])
}

fn to_fix(contours: Vec<Vec<Pt>>) -> Vec<Vec<(Fix, Fix)>> {
    contours.into_iter().map(|c| c.into_iter().map(|(x, y)| (x as Fix, y as Fix)).collect()).collect()
}

/// Fills an outline from `outline` or `rect_outline`.
pub(crate) fn fill(contours: &[Vec<(Fix, Fix)>], clip: Rect, sink: &mut impl Sink) {
    let refs: Vec<&[(Fix, Fix)]> = contours.iter().map(|c| c.as_slice()).collect();
    polygon::fill(&refs, FillRule::NonZero, clip, sink);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn widen(points: &[(Fix, Fix)], w: u32) -> Vec<Vec<Pt>> {
        let f = Figure { points: points.to_vec(), closed: false, headings: Vec::new() };
        let mut out = Vec::new();
        figure(&nib(w), &f, &mut out);
        out
    }

    #[test]
    fn reversals_turn_right_except_heading_left_or_down() {
        // A -> B -> A: the outline passes through B on the inner side,
        // the right side (walked first) for a right turn.
        let b = (160, 160);
        for (d, right) in [((16, 0), true), ((0, -16), true), ((16, 16), true), ((-16, 0), false), ((0, 16), false)] {
            let a = (b.0 - d.0, b.1 - d.1);
            let c = &widen(&[a, b, a], 3)[0];
            let i = c.iter().position(|&p| p == (b.0 as i64, b.1 as i64)).unwrap();
            assert_eq!(i < c.len() / 2, right, "heading {d:?}");
        }
    }

    #[test]
    fn only_points_on_pixel_centres_pull_the_nib_in() {
        let n = nib(3).v;
        // A lone point is widened as a segment heading right, whose
        // tangents are vertices 0 and 4.
        let around = |p: (Fix, Fix)| -> Vec<Pt> {
            widen(&[p], 3)[0].iter().map(|&(x, y)| (x - p.0 as i64, y - p.1 as i64)).collect()
        };
        assert_eq!(around((163, 165)), n);
        let pulled: Vec<Pt> = n
            .iter()
            .enumerate()
            .map(|(k, &(x, y))| if k == 0 || k == 4 { (x, y) } else { (x - x.signum(), y - y.signum()) })
            .collect();
        assert_eq!(around((160, 160)), pulled);
    }

    #[test]
    fn half_starts_are_the_first_vertices_across_the_horizontal_axis() {
        let starts = |w: u32| -> Vec<Pt> {
            let n = nib(w).v;
            (0..n.len()).filter(|&k| past_axis(&n, k)).map(|k| n[k]).collect()
        };
        assert_eq!(starts(2), vec![(-16, 0), (16, 0)]);
        assert_eq!(starts(3), vec![(-24, 8), (24, -8)]);
    }

    #[test]
    fn ties_lean_with_the_width() {
        // A heading of (1, -2) lies along an edge of both nibs below; GDI
        // takes the later vertex at width 2 and the earlier at width 4.
        let (a, b) = (Seg::new(&nib(2), (16, -32)), Seg::new(&nib(4), (16, -32)));
        assert_eq!((nib(2).v[a.left], nib(4).v[b.left]), ((-16, 0), (-24, -24)));
    }
}
