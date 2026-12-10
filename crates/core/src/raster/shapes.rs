//! The shapes classic Paint draws through GDI, built and rasterised as GDI
//! does it.
//!
//! Coordinates are GDI's call arguments in pixels, in the default
//! `GM_COMPATIBLE` mode: a box `(l, t, r, b)` whose right and bottom edges
//! are excluded, in either corner order. GDI turns every shape into a path
//! (ellipse quadrants and rounded corners become cubic Béziers), flattens
//! it in 28.4 fixed point, fills the inside with the brush and then strokes
//! the outline with the pen. A [`Path`] here is that flattened path
//! together with its pen; [`Path::fill`] and [`Path::stroke`] report the
//! pixels of each part, so a tool can fill in one colour and outline in
//! another.

use super::bezier;
use super::line::segment_fix;
use super::polygon::{self, FillRule};
use super::{Fix, wide};
use crate::{Rect, Sink};

/// The pen a shape is drawn with. It decides the outline and where the
/// figure (and so its fill) lies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pen {
    /// `NULL_PEN`: no outline.
    Null,
    /// `CreatePen(PS_SOLID, width, ..)`: one pixel wide at 0 and 1 (a
    /// cosmetic pen), else a geometric pen with round caps and joins
    /// centred on the figure.
    Solid(u32),
    /// `CreatePen(PS_INSIDEFRAME, width, ..)`: as `Solid`, except that a
    /// rectangle, ellipse or rounded rectangle shrinks so the whole pen
    /// stays inside its box.
    InsideFrame(u32),
}

impl Pen {
    fn width(self) -> u32 {
        match self {
            Pen::Null => 0,
            Pen::Solid(w) | Pen::InsideFrame(w) => w.max(1),
        }
    }
}

/// A flattened path in 28.4 fixed point and the pen it is drawn with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Path {
    figures: Vec<Figure>,
    pen: Pen,
    outline: Outline,
}

/// How a wide pen covers the path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outline {
    /// Round caps and joins: every shape but `Rectangle`.
    Round,
    /// `Rectangle`: mitred corners.
    Mitred,
    /// An inside frame pen wider than its box: GDI paints the whole
    /// figure with the pen instead of widening it.
    Solid,
}

/// One closed or open polyline of a [`Path`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Figure {
    pub points: Vec<(Fix, Fix)>,
    pub closed: bool,
    /// Per segment (the closing one last; missing entries count as zero),
    /// the heading a wide pen takes its tangents from, or `(0, 0)` for the
    /// segment's own direction. Without a brush GDI widens the first and
    /// last piece of a curve flattened into two or more pieces along the
    /// curve's end tangents, `p1 - p0` and `p3 - p2`, rather than along the
    /// piece; a zero tangent leaves the piece its own direction.
    pub headings: Vec<(Fix, Fix)>,
}

impl Path {
    fn empty(pen: Pen) -> Self {
        Path { figures: Vec::new(), pen, outline: Outline::Round }
    }

    fn one(points: Vec<(Fix, Fix)>, closed: bool, pen: Pen) -> Self {
        Self::with_headings(points, Vec::new(), closed, pen)
    }

    fn with_headings(points: Vec<(Fix, Fix)>, headings: Vec<(Fix, Fix)>, closed: bool, pen: Pen) -> Self {
        Path { figures: vec![Figure { points, closed, headings }], pen, outline: Outline::Round }
    }

    /// Marks a box shape whose inside frame pen does not fit its box
    /// `(l, t, r, b)` (see [`pen_box`]).
    fn cramped(mut self, l: i32, t: i32, r: i32, b: i32) -> Self {
        let w = self.pen.width() as i32;
        if matches!(self.pen, Pen::InsideFrame(_)) && w > 1 && ((r - l).abs() < w || (b - t).abs() < w) {
            self.outline = Outline::Solid;
        }
        self
    }

    pub fn figures(&self) -> &[Figure] {
        &self.figures
    }

    pub fn pen(&self) -> Pen {
        self.pen
    }

    /// The pixels a brush fills, every figure taken as closed.
    pub fn fill(&self, rule: FillRule, clip: Rect, sink: &mut impl Sink) {
        let contours: Vec<&[(Fix, Fix)]> = self.figures.iter().map(|f| f.points.as_slice()).collect();
        polygon::fill(&contours, rule, clip, sink);
    }

    /// The pixels the pen draws. `brush` says whether the same call fills
    /// the figure too (a brush other than `NULL_BRUSH` selected), which
    /// changes how GDI widens curves.
    pub fn stroke(&self, brush: bool, clip: Rect, sink: &mut impl Sink) {
        if self.pen.width() == 1 {
            let mut clipped = Clipped { sink, clip };
            for f in &self.figures {
                stroke_cosmetic(f, &mut clipped);
            }
        } else if let Some(outline) = self.widened(brush) {
            wide::fill(&outline, clip, sink);
        }
    }

    /// For a pen two or more pixels wide, the closed outline GDI fills with
    /// the non-zero winding rule to stroke the path (with no brush, what
    /// `WidenPath` returns, up to where each contour starts); `None` for a
    /// cosmetic or null pen. With a brush GDI widens each flattened piece
    /// of a curve along its own direction, as though the curve had been
    /// flattened before it reached the widener.
    pub fn widened(&self, brush: bool) -> Option<Vec<Vec<(Fix, Fix)>>> {
        let w = self.pen.width();
        if w < 2 {
            return None;
        }
        match self.outline {
            Outline::Round => {}
            Outline::Mitred => {
                let p = &self.figures.first()?.points;
                return Some(wide::rect_outline(p[1].0, p[1].1, p[0].0, p[2].1, w));
            }
            Outline::Solid => return Some(self.figures.iter().map(|f| f.points.clone()).collect()),
        }
        if brush {
            let straight: Vec<Figure> =
                self.figures.iter().map(|f| Figure { headings: Vec::new(), ..f.clone() }).collect();
            return Some(wide::outline(&straight, w));
        }
        Some(wide::outline(&self.figures, w))
    }
}

/// Every segment of the figure, each lighting its start and not its end,
/// so a closed figure's corners are lit once and an open one's last point
/// not at all.
fn stroke_cosmetic(f: &Figure, sink: &mut impl Sink) {
    let p = &f.points;
    if p.is_empty() {
        return;
    }
    for w in p.windows(2) {
        segment_fix(w[0].0, w[0].1, w[1].0, w[1].1, sink);
    }
    if f.closed {
        let (a, b) = (p[p.len() - 1], p[0]);
        segment_fix(a.0, a.1, b.0, b.1, sink);
    }
}

struct Clipped<'a, S> {
    sink: &'a mut S,
    clip: Rect,
}

impl<S: Sink> Sink for Clipped<'_, S> {
    fn span(&mut self, y: i32, x0: i32, x1: i32) {
        if y < self.clip.y || y >= self.clip.bottom() {
            return;
        }
        let a = x0.max(self.clip.x);
        let b = x1.min(self.clip.right());
        if a < b {
            self.sink.span(y, a, b);
        }
    }
}

/// A box in 28.4, as GDI places a figure after its pen adjustments.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FixBox {
    x0: Fix,
    y0: Fix,
    x1: Fix,
    y1: Fix,
}

fn ordered(l: i32, t: i32, r: i32, b: i32) -> (i32, i32, i32, i32) {
    (l.min(r), t.min(b), l.max(r), t.max(b))
}

/// The box a figure drawn in `(l, t, r, b)` with a pen is built in, or
/// `None` when GDI draws nothing. GDI's compatible mode leaves out the
/// right column and bottom row. An inside frame pen of width `w` instead
/// keeps the figure's centre line `w / 2` inside every edge, so the pen
/// ends at the edges; a box too small for that gets the whole box,
/// unshrunk.
fn pen_box(l: i32, t: i32, r: i32, b: i32, pen: Pen) -> Option<FixBox> {
    let (l, t, r, b) = ordered(l, t, r, b);
    if r == l || b == t {
        return None;
    }
    let w = pen.width() as i32;
    if matches!(pen, Pen::InsideFrame(_)) && w > 1 {
        if r - l >= w && b - t >= w {
            let h = 8 * w;
            return Some(FixBox { x0: 16 * l + h, y0: 16 * t + h, x1: 16 * r - h, y1: 16 * b - h });
        }
        return Some(FixBox { x0: 16 * l, y0: 16 * t, x1: 16 * r, y1: 16 * b });
    }
    Some(FixBox { x0: 16 * l, y0: 16 * t, x1: 16 * r - 16, y1: 16 * b - 16 })
}

/// The box an ellipse or rounded rectangle is built in. Without a pen GDI
/// shifts the box a quarter pixel up and left and leaves out a further
/// half pixel on the right and bottom.
fn curved_box(l: i32, t: i32, r: i32, b: i32, pen: Pen) -> Option<FixBox> {
    if pen == Pen::Null {
        let (l, t, r, b) = ordered(l, t, r, b);
        if r - l < 2 || b - t < 2 {
            return None;
        }
        return Some(FixBox { x0: 16 * l - 4, y0: 16 * t - 4, x1: 16 * r - 28, y1: 16 * b - 28 });
    }
    pen_box(l, t, r, b, pen)
}

/// `ceil(a * K)` and `floor(b * K)` for the quadrant constant
/// `K = 4/3 (sqrt 2 - 1)`: the control-point distances of GDI's quarter
/// ellipse with radii `a` and `b` (28.4).
fn quadrant_offsets(a: i64, b: i64) -> (Fix, Fix) {
    // K rounded down in 0.40 fixed point. Radii stay below 2^31, so the
    // products fit in i128.
    const K40: i128 = 607_243_504_282;
    let ox = (a as i128 * K40 + (1 << 40) - 1) >> 40;
    let oy = (b as i128 * K40) >> 40;
    (ox as Fix, oy as Fix)
}

/// A flattened figure under construction: its points and, per segment,
/// the heading override described at [`Figure::headings`].
#[derive(Default)]
struct Builder {
    points: Vec<(Fix, Fix)>,
    headings: Vec<(Fix, Fix)>,
}

impl Builder {
    fn new(start: (Fix, Fix)) -> Self {
        Builder { points: vec![start], headings: Vec::new() }
    }

    fn line_to(&mut self, p: (Fix, Fix)) {
        self.points.push(p);
        self.headings.push((0, 0));
    }

    /// Appends cubic `c`, which starts at the last point.
    fn bezier(&mut self, c: [(Fix, Fix); 4]) {
        let first = self.points.len();
        bezier::flatten(c, |x, y| self.points.push((x, y)));
        let pieces = self.points.len() - first;
        if pieces < 2 {
            // A curve flattened to one piece is widened as that piece.
            self.headings.extend(std::iter::repeat_n((0, 0), pieces));
            return;
        }
        // A control point on its end point leaves that end's piece to its
        // own direction: the zero heading.
        self.headings.push((c[1].0 - c[0].0, c[1].1 - c[0].1));
        self.headings.extend(std::iter::repeat_n((0, 0), pieces - 2));
        self.headings.push((c[3].0 - c[2].0, c[3].1 - c[2].1));
    }

    fn path(self, closed: bool, pen: Pen) -> Path {
        Path::with_headings(self.points, self.headings, closed, pen)
    }
}

/// `Ellipse(l, t, r, b)`.
pub fn ellipse(l: i32, t: i32, r: i32, b: i32, pen: Pen) -> Path {
    let Some(FixBox { x0, y0, x1, y1 }) = curved_box(l, t, r, b, pen) else { return Path::empty(pen) };
    let cx = (x0 + x1) / 2;
    let cy = (y0 + y1) / 2;
    let (ox, oy) = quadrant_offsets((x1 - x0) as i64 / 2, (y1 - y0) as i64 / 2);
    // Counter-clockwise on screen from the rightmost point.
    let arcs = [
        [(x1, cy), (x1, cy - oy), (cx + ox, y0), (cx, y0)],
        [(cx, y0), (cx - ox, y0), (x0, cy - oy), (x0, cy)],
        [(x0, cy), (x0, cy + oy), (cx - ox, y1), (cx, y1)],
        [(cx, y1), (cx + ox, y1), (x1, cy + oy), (x1, cy)],
    ];
    let mut f = Builder::new(arcs[0][0]);
    for a in arcs {
        f.bezier(a);
    }
    // The last point repeats the first: the last segment is the closing one.
    f.points.pop();
    f.path(true, pen).cramped(l, t, r, b)
}

/// `RoundRect(l, t, r, b, cw, ch)`: a rectangle whose corners are quarters
/// of a `cw` by `ch` ellipse. Classic Paint's corner ellipse is 16 by 16.
pub fn round_rect(l: i32, t: i32, r: i32, b: i32, cw: i32, ch: i32, pen: Pen) -> Path {
    if cw == 0 || ch == 0 {
        return rectangle(l, t, r, b, pen);
    }
    let (ol, ot, or, ob) = ordered(l, t, r, b);
    let Some(FixBox { x0, y0, x1, y1 }) = curved_box(l, t, r, b, pen) else { return Path::empty(pen) };
    // GDI scales the corner by the ratio of the figure's box to the box
    // passed in, rounding halves up, and caps it at half the figure.
    let radius = |c: i32, fig: Fix, orig: i32| -> Fix {
        let num = (c.unsigned_abs() as i64) * 8 * fig as i64;
        let den = 16 * orig as i64;
        let r = (2 * num + den).div_euclid(2 * den);
        r.min(fig as i64 / 2) as Fix
    };
    let rx = radius(cw, x1 - x0, or - ol);
    let ry = radius(ch, y1 - y0, ob - ot);
    let (ox, oy) = quadrant_offsets(rx as i64, ry as i64);
    let mut f = Builder::new((x1, y0 + ry));
    f.bezier([(x1, y0 + ry), (x1, y0 + ry - oy), (x1 - rx + ox, y0), (x1 - rx, y0)]);
    f.line_to((x0 + rx, y0));
    f.bezier([(x0 + rx, y0), (x0 + rx - ox, y0), (x0, y0 + ry - oy), (x0, y0 + ry)]);
    f.line_to((x0, y1 - ry));
    f.bezier([(x0, y1 - ry), (x0, y1 - ry + oy), (x0 + rx - ox, y1), (x0 + rx, y1)]);
    f.line_to((x1 - rx, y1));
    f.bezier([(x1 - rx, y1), (x1 - rx + ox, y1), (x1, y1 - ry + oy), (x1, y1 - ry)]);
    // The closing segment back to the first point.
    f.headings.push((0, 0));
    f.path(true, pen).cramped(l, t, r, b)
}

/// `Rectangle(l, t, r, b)`. Without a pen GDI fills one pixel less on the
/// right and bottom than the pen's outline covers.
pub fn rectangle(l: i32, t: i32, r: i32, b: i32, pen: Pen) -> Path {
    let Some(FixBox { x0, y0, x1, y1 }) = pen_box(l, t, r, b, pen) else { return Path::empty(pen) };
    let mut p = Path::one(vec![(x1, y0), (x0, y0), (x0, y1), (x1, y1)], true, pen);
    p.outline = Outline::Mitred;
    p.cramped(l, t, r, b)
}

/// `Polygon` (`closed`) or `Polyline` through whole-pixel points. GDI
/// refuses either call with fewer than two points.
pub fn poly(points: &[(i32, i32)], closed: bool, pen: Pen) -> Path {
    if points.len() < 2 {
        return Path::empty(pen);
    }
    Path::one(points.iter().map(|&(x, y)| (16 * x, 16 * y)).collect(), closed, pen)
}

/// `PolyBezier` with one cubic through whole-pixel points: an open figure,
/// so a one-pixel outline leaves out the end point. Paint's Curve tool
/// draws its first stage, with three points known, as the cubic
/// `[p0, p2, p2, p1]`.
pub fn bezier(p: [(i32, i32); 4], pen: Pen) -> Path {
    let c = p.map(|(x, y)| (16 * x, 16 * y));
    let mut f = Builder::new(c[0]);
    f.bezier(c);
    f.path(false, pen)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Mask;

    const CLIP: Rect = Rect::new(-50, -50, 200, 200);

    fn stroke(p: &Path, brush: bool) -> Mask {
        let mut m = Mask::new(CLIP);
        p.stroke(brush, CLIP, &mut m);
        m
    }

    #[test]
    fn corner_order_does_not_matter() {
        for pen in [Pen::Null, Pen::Solid(1), Pen::Solid(3), Pen::InsideFrame(4)] {
            assert_eq!(ellipse(2, 3, 30, 20, pen), ellipse(30, 20, 2, 3, pen));
            assert_eq!(rectangle(2, 3, 30, 20, pen), rectangle(2, 20, 30, 3, pen));
            assert_eq!(round_rect(2, 3, 30, 20, 16, 16, pen), round_rect(30, 3, 2, 20, 16, 16, pen));
        }
    }

    #[test]
    fn cosmetic_rectangle_leaves_out_right_column_and_bottom_row() {
        // A 4 x 3 box is outlined on columns 0 to 3 and rows 0 to 2.
        let m = stroke(&rectangle(0, 0, 4, 3, Pen::Solid(1)), false);
        assert_eq!(m.count(), 4 + 4 + 2);
        assert!(m.get(3, 2) && !m.get(4, 2) && !m.get(3, 3) && !m.get(1, 1));
    }

    #[test]
    fn empty_boxes_draw_nothing() {
        for pen in [Pen::Null, Pen::Solid(1), Pen::Solid(4), Pen::InsideFrame(3)] {
            assert!(ellipse(5, 5, 5, 20, pen).figures().is_empty());
            assert!(rectangle(5, 5, 20, 5, pen).figures().is_empty());
        }
        // Without a pen an ellipse needs a box two pixels across.
        assert!(ellipse(5, 5, 6, 20, Pen::Null).figures().is_empty());
        assert!(poly(&[(1, 1)], true, Pen::Solid(1)).figures().is_empty());
    }

    #[test]
    fn inside_frame_keeps_the_pen_inside_the_box() {
        for w in 2..=5 {
            let e = stroke(&ellipse(10, 10, 60, 40, Pen::InsideFrame(w)), false).extent();
            assert!(e.x >= 10 && e.y >= 10 && e.right() <= 60 && e.bottom() <= 40, "width {w}: {e:?}");
            // A solid pen straddles the box edge, except that GDI's
            // 2-pixel one does not reach past the top and left here.
            let s = stroke(&ellipse(10, 10, 60, 40, Pen::Solid(w)), false).extent();
            assert!(w == 2 || (s.x < 10 && s.y < 10), "width {w}: {s:?}");
        }
    }

    #[test]
    fn inside_frame_wider_than_its_box_paints_the_figure() {
        // A 2 x 6 box with a 3-pixel inside frame pen: the box itself.
        let m = stroke(&rectangle(10, 10, 12, 16, Pen::InsideFrame(3)), false);
        assert_eq!(m.count(), 12);
        assert!(m.get(10, 10) && m.get(11, 15) && !m.get(12, 15) && !m.get(9, 10));
    }

    #[test]
    fn a_brush_changes_how_curves_are_widened() {
        // A curved figure's outline follows the curve's end tangents
        // without a brush and its own pieces with one.
        let p = ellipse(0, 0, 9, 30, Pen::Solid(3));
        assert_ne!(p.widened(false), p.widened(true));
        // Shapes without curves widen the same either way.
        let q = poly(&[(0, 0), (20, 5), (3, 17)], true, Pen::Solid(3));
        assert_eq!(q.widened(false), q.widened(true));
    }

    #[test]
    fn brush_and_pen_meet_without_gaps() {
        let p = ellipse(0, 0, 41, 23, Pen::Solid(2));
        let mut m = Mask::new(CLIP);
        p.fill(FillRule::EvenOdd, CLIP, &mut m);
        p.stroke(true, CLIP, &mut m);
        for (y, row) in (-3..27).map(|y| (y, (-5..50).filter(|&x| m.get(x, y)).collect::<Vec<i32>>())) {
            if let (Some(&a), Some(&b)) = (row.first(), row.last()) {
                assert_eq!(row.len() as i32, b - a + 1, "row {y} has a hole");
            }
        }
    }

    /// Builds and fills a 10000 x 10000 ellipse and prints the time taken:
    /// `cargo test --release -p paint-core -- --ignored --nocapture
    /// large_fill`.
    #[test]
    #[ignore = "timing; run with --ignored --nocapture"]
    fn large_fill_timing() {
        let n = 10_000;
        let start = std::time::Instant::now();
        let p = ellipse(0, 0, n, n, Pen::Null);
        let built = start.elapsed();
        let mut area: i64 = 0;
        let clip = Rect::new(0, 0, n, n);
        p.fill(FillRule::EvenOdd, clip, &mut |_y: i32, a: i32, b: i32| area += (b - a) as i64);
        let total = start.elapsed();
        println!("10000 x 10000 ellipse: path built in {built:?}, built and filled in {total:?}, {area} pixels");
        let ideal = std::f64::consts::PI / 4.0 * (n as f64) * (n as f64);
        assert!((area as f64 - ideal).abs() < ideal * 0.001);
    }
}
