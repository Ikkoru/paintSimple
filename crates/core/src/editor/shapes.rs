//! Line, Curve, Rectangle, Polygon, Ellipse and Rounded Rectangle.
//!
//! How each tool takes its points, closes, cancels, snaps with Shift and
//! picks its colours is ported from jspaint (MIT; see
//! `THIRD-PARTY-NOTICES.md`): the six tools' entries and the shared
//! `shape` handling in `src/tools.js`, `canvas_pointer_move` and
//! `update_fill_and_stroke_colors_and_lineWidth` in `src/app.js`. The
//! pixels are classic Paint's: each shape is the GDI call Paint makes,
//! with Paint's pen, rasterised by `raster::shapes`
//! (`research/gdi-raster.md` section 6).
//!
//! A shape being made shows in the editor's preview layer; committing
//! writes the preview's pixels into the document, so a release leaves
//! exactly what was shown. A polygon shows its open outline while its
//! corners are placed and commits the closed figure.

use std::f64::consts::FRAC_PI_4;
use std::time::Duration;

use super::{Button, Colors, Editor, FillStyle, Layer, Mods, Options, Pointer, Press, Response, ToolId, View, union};
use crate::paint::Swatch;
use crate::raster::polygon::FillRule;
use crate::raster::shapes::{self as gdi, Path, Pen};
use crate::{Rect, Sink};

/// A press of the Polygon tool this soon after the one before, and within
/// [`DOUBLE_CLICK_DIST2`] of it, is a double click: it closes the polygon
/// instead of adding a corner (jspaint's time limit).
const DOUBLE_CLICK_TIME: Duration = Duration::from_millis(250);

/// The squared distance, in image pixels, within which two presses make a
/// double click: jspaint's `d < 4.1010101` on whole-pixel positions.
const DOUBLE_CLICK_DIST2: i64 = 16;

/// A press of the Polygon tool released closer than this many line widths
/// to the first corner closes the polygon (jspaint's factor).
const CLOSE_PER_WIDTH: f64 = 5.101_010_1;

/// Rounded Rectangle's corner ellipse, as classic Paint passes it to
/// `RoundRect`.
const CORNER: i32 = 16;

/// A polygon being made in the Fill style shows as a line this wide in the
/// inverse of the pixels under it, as jspaint shows it, rather than in the
/// drawing colour.
const INVERT_WIDTH: u32 = 2;

#[derive(Debug)]
pub(crate) struct State {
    /// The corners of a polygon, or the points of a curve, in progress, in
    /// the order placed: a curve's two ends, then its bends. The last
    /// follows the pointer while a button is held.
    points: Vec<(i32, i32)>,
    /// The Line or box shape being dragged: the press and the pointer,
    /// after Shift's snapping.
    drag: Option<((i32, i32), (i32, i32))>,
    /// The button of the latest press and the modifiers of the latest
    /// event: jspaint picks the colours afresh at every event.
    button: Button,
    mods: Mods,
    /// The latest press while a polygon is in progress, and its time, for
    /// the double click.
    last_down: Option<((i32, i32), Duration)>,
    /// The options and colours the preview was last drawn with, so a hover
    /// redraws a polygon or curve in progress only when they change.
    shown: Option<(Options, Colors)>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            points: Vec::new(),
            drag: None,
            button: Button::Left,
            mods: Mods::default(),
            last_down: None,
            shown: None,
        }
    }
}

/// What a shape tool draws: a figure and the colour of each part.
struct Drawing {
    path: Path,
    /// The inside, filled with `ALTERNATE` before the outline.
    fill: Option<Swatch>,
    outline: Option<Ink>,
    /// Paint's Line sets the end pixel after `LineTo`, which leaves it out.
    end_pixel: Option<(i32, i32)>,
}

#[derive(Clone, Copy)]
enum Ink {
    Color(Swatch),
    /// The pixel under it with red, green and blue inverted, opaque.
    Invert,
}

fn dist2(a: (i32, i32), b: (i32, i32)) -> i64 {
    let (dx, dy) = ((a.0 - b.0) as i64, (a.1 - b.1) as i64);
    dx * dx + dy * dy
}

/// JavaScript's `Math.round`: halves go up.
fn js_round(v: f64) -> i32 {
    (v + 0.5).floor() as i32
}

/// `to` moved to the nearest of the eight directions from `from`, at the
/// same distance (jspaint's snapping of Line and Curve).
fn snap_45(from: (i32, i32), to: (i32, i32)) -> (i32, i32) {
    let (dx, dy) = ((to.0 - from.0) as f64, (to.1 - from.1) as f64);
    let dist = (dy * dy + dx * dx).sqrt();
    let angle = js_round(dy.atan2(dx) / FRAC_PI_4) as f64 * FRAC_PI_4;
    (js_round(from.0 as f64 + angle.cos() * dist), js_round(from.1 as f64 + angle.sin() * dist))
}

/// `to` moved so the box from `from` is a square, the shorter side
/// winning (jspaint's rule for the box shapes).
pub(crate) fn square(from: (i32, i32), to: (i32, i32)) -> (i32, i32) {
    let (w, h) = ((to.0 - from.0).abs(), (to.1 - from.1).abs());
    if w < h {
        (to.0, if to.1 > from.1 { from.1 + w } else { from.1 - w })
    } else {
        (if to.0 > from.0 { from.0 + h } else { from.0 - h }, to.1)
    }
}

/// The far corner of a box dragged from `start`: the pointer, or with
/// Shift held the corner that makes the box a square. The Select and
/// Text tools' boxes take it, as the box shapes do (an addition to
/// Paint, whose Shift does neither).
pub(crate) fn box_corner(start: (i32, i32), p: Pointer) -> (i32, i32) {
    if p.mods.shift { square(start, p.pos()) } else { p.pos() }
}

/// Where the pointer puts the point it moves, Shift's snapping applied:
/// lines and curves snap around the press, box shapes become squares.
fn place(ed: &Editor, p: Pointer, start: (i32, i32)) -> (i32, i32) {
    if !p.mods.shift {
        return p.pos();
    }
    match ed.tool {
        ToolId::Line | ToolId::Curve => snap_45(start, p.pos()),
        // Classic Paint's polygon keeps each side to multiples of 45
        // degrees with Shift (its help: "To use only 45- and 90-degree
        // angles, hold down SHIFT while dragging"), around the corner the
        // side starts from; jspaint lacks this.
        ToolId::Polygon => match ed.shapes.points.len() {
            n if n >= 2 => snap_45(ed.shapes.points[n - 2], p.pos()),
            _ => p.pos(),
        },
        _ => square(start, p.pos()),
    }
}

/// The outline's and the fill's colours, `None` for a part not drawn.
fn inks(ed: &Editor) -> (Option<Swatch>, Option<Swatch>) {
    let (button, mods) = (ed.shapes.button, ed.shapes.mods);
    if matches!(ed.tool, ToolId::Line | ToolId::Curve) {
        return (Some(ed.draw_swatch(button, mods)), None);
    }
    // jspaint's filled shapes take no notice of Ctrl: the ternary colour
    // never reaches them.
    let other = if button == Button::Left { Button::Right } else { Button::Left };
    let (draw, other) = (ed.draw_swatch(button, Mods::default()), ed.draw_swatch(other, Mods::default()));
    match ed.options.fill_style {
        FillStyle::Outline => (Some(draw), None),
        FillStyle::OutlineFill => (Some(draw), Some(other)),
        // Classic Paint keeps its pen in the Fill style, in the fill's
        // colour, so a filled shape covers its outline's pixels too.
        FillStyle::Fill => (Some(draw), Some(draw)),
    }
}

/// Paint's Line: `LineTo` with a solid pen, then the end pixel.
fn line(a: (i32, i32), b: (i32, i32), w: u32, color: Swatch) -> Drawing {
    let path = gdi::poly(&[a, b], false, Pen::Solid(w));
    Drawing { path, fill: None, outline: Some(Ink::Color(color)), end_pixel: Some(b) }
}

/// The curve through `p` at its stage: the line between its ends; with
/// one bend the cubic `[p0, p2, p2, p1]`, with two `[p0, p2, p3, p1]`.
fn curve(p: &[(i32, i32)], w: u32, color: Swatch) -> Option<Drawing> {
    let pen = Pen::Solid(w);
    let path = match *p {
        [a, b] => return Some(line(a, b, w, color)),
        [a, b, c] => gdi::bezier([a, c, c, b], pen),
        [a, b, c, d, ..] => gdi::bezier([a, c, d, b], pen),
        _ => return None,
    };
    Some(Drawing { path, fill: None, outline: Some(Ink::Color(color)), end_pixel: None })
}

/// The shape in progress as it shows now, if any.
fn current(ed: &Editor) -> Option<Drawing> {
    let st = &ed.shapes;
    let w = ed.options.stroke;
    let (outline, fill) = inks(ed);
    match ed.tool {
        ToolId::Polygon if !st.points.is_empty() => {
            let (pen, ink) = match ed.options.fill_style {
                FillStyle::Fill => (Pen::Solid(INVERT_WIDTH), Ink::Invert),
                _ => (Pen::Solid(w), Ink::Color(outline?)),
            };
            Some(Drawing { path: gdi::poly(&st.points, false, pen), fill: None, outline: Some(ink), end_pixel: None })
        }
        ToolId::Curve => curve(&st.points, w, outline?),
        ToolId::Line => {
            let (a, b) = st.drag?;
            Some(line(a, b, w, outline?))
        }
        ToolId::Rectangle | ToolId::Ellipse | ToolId::RoundedRectangle => {
            let ((l, t), (r, b)) = st.drag?;
            let pen = Pen::InsideFrame(w);
            let path = match ed.tool {
                ToolId::Rectangle => gdi::rectangle(l, t, r, b, pen),
                ToolId::Ellipse => gdi::ellipse(l, t, r, b, pen),
                _ => gdi::round_rect(l, t, r, b, CORNER, CORNER, pen),
            };
            Some(Drawing { path, fill, outline: outline.map(Ink::Color), end_pixel: None })
        }
        _ => None,
    }
}

/// Paint's `Polygon`: the corners closed, filled and outlined with a solid
/// pen.
fn closed_polygon(ed: &Editor) -> Drawing {
    let (outline, fill) = inks(ed);
    let path = gdi::poly(&ed.shapes.points, true, Pen::Solid(ed.options.stroke));
    Drawing { path, fill, outline: outline.map(Ink::Color), end_pixel: None }
}

/// The image pixels `d` covers, coloured: what the preview shows and
/// committing writes.
fn rasterise(ed: &Editor, d: &Drawing) -> Layer {
    let clip = ed.doc.bounds();
    let mut fill = Vec::new();
    let mut outline = Vec::new();
    if d.fill.is_some() {
        d.path.fill(FillRule::EvenOdd, clip, &mut |y: i32, a: i32, b: i32| fill.push((y, a, b)));
    }
    if d.outline.is_some() {
        // A brush changes how GDI widens curves.
        d.path.stroke(d.fill.is_some(), clip, &mut |y: i32, a: i32, b: i32| outline.push((y, a, b)));
        if let Some((x, y)) = d.end_pixel
            && clip.intersect(&Rect::new(x, y, 1, 1)).w == 1
        {
            outline.push((y, x, x + 1));
        }
    }
    let rect = fill
        .iter()
        .chain(&outline)
        .filter(|s| s.1 < s.2)
        .fold(Rect::default(), |r, &(y, a, b)| union(r, Rect::new(a, y, b - a, 1)))
        .intersect(&clip);
    let mut layer = Layer::new(rect);
    if let Some(c) = d.fill {
        let mut paint = layer.painter(c);
        for &(y, a, b) in &fill {
            paint.span(y, a, b);
        }
    }
    match d.outline {
        Some(Ink::Color(c)) => {
            let mut paint = layer.painter(c);
            for &(y, a, b) in &outline {
                paint.span(y, a, b);
            }
        }
        Some(Ink::Invert) => {
            for &(y, a, b) in &outline {
                for x in a..b {
                    if let Some(c) = ed.doc.get(x, y) {
                        layer.put(x, y, (c ^ 0x00FF_FFFF) | 0xFF00_0000);
                    }
                }
            }
        }
        None => {}
    }
    if ed.options.blend {
        layer.blend_over(&ed.doc);
    }
    layer
}

/// Shows the shape in progress in the preview layer, or nothing.
fn show(ed: &mut Editor, r: &mut Response) {
    let layer = current(ed).map(|d| rasterise(ed, &d)).unwrap_or_default();
    ed.shapes.shown = Some((ed.options, ed.colors));
    ed.set_preview(layer, r);
}

/// Writes the preview into the document as one undo step named `name`.
fn commit_preview(ed: &mut Editor, name: &str, r: &mut Response) {
    let layer = std::mem::take(&mut ed.preview);
    ed.begin();
    for (y, x0, px) in layer.runs() {
        if let Some((a, dst)) = ed.doc.span_mut(y, x0, x0 + px.len() as i32) {
            let from = (a - x0) as usize;
            dst.copy_from_slice(&px[from..from + dst.len()]);
        }
    }
    ed.commit(name);
    ed.touch(layer.rect(), r);
}

/// Forgets the shape in progress and its preview.
fn reset(ed: &mut Editor, r: &mut Response) {
    let st = &mut ed.shapes;
    st.points.clear();
    st.drag = None;
    st.last_down = None;
    st.shown = None;
    ed.clear_preview(r);
    r.status = true;
}

/// Closes the polygon in progress: one of three corners or more is
/// committed, a shorter one dropped (jspaint's `complete`).
fn finish_polygon(ed: &mut Editor, r: &mut Response) {
    if ed.shapes.points.len() >= 3 {
        let layer = rasterise(ed, &closed_polygon(ed));
        ed.set_preview(layer, r);
        commit_preview(ed, ToolId::Polygon.name(), r);
    }
    reset(ed, r);
}

pub(crate) fn down(ed: &mut Editor, _view: &mut View, p: Pointer, button: Button, r: &mut Response) {
    ed.shapes.button = button;
    ed.shapes.mods = p.mods;
    let at = p.pos();
    match ed.tool {
        ToolId::Polygon => {
            let st = &mut ed.shapes;
            let double = st.last_down.is_some_and(|(q, t)| {
                dist2(q, at) <= DOUBLE_CLICK_DIST2 && p.time.saturating_sub(t) < DOUBLE_CLICK_TIME
            });
            if st.points.is_empty() {
                // The first press places two points, so its drag draws
                // the first side.
                st.points = vec![at, at];
            } else if double {
                finish_polygon(ed, r);
            } else {
                st.points.push(at);
            }
            ed.shapes.last_down = Some((at, p.time));
        }
        ToolId::Curve => {
            let st = &mut ed.shapes;
            if st.points.is_empty() {
                st.points = vec![at, at];
            } else if st.points.len() < 4 {
                st.points.push(at);
            }
        }
        _ => ed.shapes.drag = Some((at, at)),
    }
    show(ed, r);
    r.status = true;
}

pub(crate) fn drag(ed: &mut Editor, _view: &mut View, p: Pointer, press: Press, r: &mut Response) {
    ed.shapes.mods = p.mods;
    let at = place(ed, p, press.start.pos());
    let st = &mut ed.shapes;
    match ed.tool {
        ToolId::Polygon | ToolId::Curve => match st.points.last_mut() {
            Some(last) => *last = at,
            None => return,
        },
        _ => match &mut st.drag {
            Some((_, end)) => *end = at,
            None => return,
        },
    }
    show(ed, r);
}

pub(crate) fn up(ed: &mut Editor, view: &mut View, p: Pointer, press: Press, r: &mut Response) {
    // The release is the last position the point takes, and leaves the
    // shape there in the preview: the commits below write that preview.
    drag(ed, view, p, press, r);
    match ed.tool {
        ToolId::Polygon => {
            let st = &ed.shapes;
            if let (Some(&first), Some(&last)) = (st.points.first(), st.points.last()) {
                let reach = ed.options.stroke as f64 * CLOSE_PER_WIDTH;
                if (dist2(first, last) as f64) < reach * reach {
                    finish_polygon(ed, r);
                }
            }
        }
        ToolId::Curve => {
            if ed.shapes.points.len() >= 4 {
                commit_preview(ed, ToolId::Curve.name(), r);
                reset(ed, r);
            }
        }
        tool => {
            if ed.shapes.drag.is_some() {
                commit_preview(ed, tool.name(), r);
            }
            reset(ed, r);
        }
    }
    r.status = true;
}

/// The other button or the loss of the capture during a press: the press
/// is undone, and with it a polygon or curve in progress, whole
/// (jspaint's `cancel` resets the tool's points).
pub(crate) fn cancel(ed: &mut Editor, r: &mut Response) {
    reset(ed, r);
}

/// The look under the pointer: nothing of its own, but a polygon or curve
/// in progress stays shown, redrawn when the options or colours change.
pub(crate) fn hover(ed: &mut Editor, _p: Option<Pointer>, r: &mut Response) {
    ed.tool_marks.clear();
    if ed.shapes.points.is_empty() && ed.shapes.drag.is_none() {
        ed.clear_preview(r);
    } else if ed.shapes.shown != Some((ed.options, ed.colors)) {
        show(ed, r);
    }
}

/// Finishes a polygon or curve in progress, as choosing another tool does:
/// a polygon closes (jspaint's `end`); a curve is committed as it stands,
/// as ReactOS Paint, which follows classic Paint, commits it on a tool
/// change, where jspaint drops it.
pub(crate) fn end(ed: &mut Editor, r: &mut Response) {
    if ed.shapes.points.is_empty() {
        return;
    }
    match ed.tool {
        ToolId::Polygon => finish_polygon(ed, r),
        ToolId::Curve => {
            show(ed, r);
            commit_preview(ed, ToolId::Curve.name(), r);
            reset(ed, r);
        }
        _ => reset(ed, r),
    }
}

/// Esc with no button held: abandons a polygon or curve in progress.
/// Returns whether there was one. jspaint's Esc reaches only a press in
/// progress; ReactOS Paint's cancels the drawing between presses too.
pub(crate) fn escape(ed: &mut Editor, r: &mut Response) -> bool {
    if ed.shapes.points.is_empty() {
        return false;
    }
    reset(ed, r);
    true
}

/// Whether a press off the image goes to the tool: never for the shape
/// tools. jspaint's tools get presses on the image only, so a polygon or
/// curve in progress waits for the next press there; a drag can still
/// take a point off the image.
pub(crate) fn takes_points_off_image(_ed: &Editor) -> bool {
    false
}

/// The size the status bar shows while a shape is made, as jspaint shows
/// it (Paint "is afraid of the number zero": a zero shows as 1): a dragged
/// Line or box shape's extent from the press to the pointer, signed; a
/// curve's from its first point to the point last moved; a polygon's
/// bounding box.
pub(crate) fn status_size(ed: &Editor) -> Option<(i32, i32)> {
    let nz = |v: i32| if v == 0 { 1 } else { v };
    let st = &ed.shapes;
    if let Some((a, b)) = st.drag {
        return Some((nz(b.0 - a.0), nz(b.1 - a.1)));
    }
    let (first, last) = (st.points.first()?, st.points.last()?);
    match ed.tool {
        ToolId::Curve => Some((nz(last.0 - first.0), nz(last.1 - first.1))),
        ToolId::Polygon => {
            let xs = st.points.iter().map(|p| p.0);
            let ys = st.points.iter().map(|p| p.1);
            let w = xs.clone().max()? - xs.min()?;
            let h = ys.clone().max()? - ys.min()?;
            Some((nz(w), nz(h)))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::super::testing::Rig;
    use super::super::*;
    use super::{CORNER, DOUBLE_CLICK_TIME, snap_45, square};
    use crate::paint::{Painter, Swatch};
    use crate::raster::polygon::FillRule;
    use crate::raster::shapes::{self as gdi, Path, Pen};
    use crate::{Document, Sink};

    const W: u32 = 48;
    const H: u32 = 40;
    const WHITE: u32 = 0xFFFF_FFFF;
    const BLACK: u32 = 0xFF00_0000;
    const RED: u32 = 0xFFC0_1020;
    const BLUE: u32 = 0xFF20_40D0;
    const GREEN: u32 = 0xFF10_B040;
    const NONE: Mods = Mods { shift: false, ctrl: false, alt: false };
    const SHIFT: Mods = Mods { shift: true, ctrl: false, alt: false };
    const CTRL: Mods = Mods { shift: false, ctrl: true, alt: false };

    /// The image a shape should leave: `fill`, then the outline and the
    /// end pixel in `outline`, drawn by the rasterisers straight into a
    /// white document.
    fn expected(path: &Path, fill: Option<u32>, outline: Option<u32>, end_pixel: Option<(i32, i32)>) -> Vec<u32> {
        let mut doc = Document::new(W, H, WHITE);
        let clip = doc.bounds();
        if let Some(c) = fill {
            path.fill(FillRule::EvenOdd, clip, &mut Painter::new(&mut doc, Swatch::Color(c)));
        }
        if let Some(c) = outline {
            let mut paint = Painter::new(&mut doc, Swatch::Color(c));
            path.stroke(fill.is_some(), clip, &mut paint);
            if let Some((x, y)) = end_pixel {
                paint.pixel(x, y);
            }
        }
        doc.pixels().to_vec()
    }

    fn white() -> Vec<u32> {
        vec![WHITE; (W * H) as usize]
    }

    /// The image as shown, the preview included.
    fn shown(t: &Rig) -> Vec<u32> {
        let mut out = vec![0; (W * H) as usize];
        for (y, row) in out.chunks_mut(W as usize).enumerate() {
            t.ed.compose_row(y as u32, 0, row);
        }
        out
    }

    fn doc(t: &Rig) -> Vec<u32> {
        t.ed.doc().pixels().to_vec()
    }

    fn step(t: &Rig) -> String {
        t.ed.history().name(t.ed.history().current()).to_string()
    }

    fn rig(tool: ToolId, stroke: u32, fill_style: FillStyle) -> Rig {
        let mut t = Rig::new(W, H);
        let _ = t.ed.select_tool(tool);
        let o = Options { stroke, fill_style, ..t.ed.options() };
        let _ = t.ed.set_options(o);
        let _ = t.ed.set_colors(Colors::solid(RED, BLUE, None));
        t
    }

    /// A click (press and release in place) well after the last event, so
    /// it is no double click.
    fn click(t: &mut Rig, x: i32, y: i32) {
        t.t += Duration::from_secs(1);
        t.drag(&[(x, y)], Button::Left);
    }

    fn escape(t: &mut Rig) -> Option<Response> {
        t.ed.key(&mut t.view, Key::Escape, NONE)
    }

    #[test]
    fn line_is_gdi_line_to_and_the_end_pixel() {
        for w in 1..=5 {
            let mut t = rig(ToolId::Line, w, FillStyle::Outline);
            let _ = t.down(4, 30, Button::Left);
            let _ = t.move_to(20, 12);
            let _ = t.move_to(41, 7);
            let want = expected(&gdi::poly(&[(4, 30), (41, 7)], false, Pen::Solid(w)), None, Some(RED), Some((41, 7)));
            assert_eq!(shown(&t), want, "preview, width {w}");
            assert_eq!(doc(&t), white(), "nothing written while dragging");
            assert_eq!(t.ed.status_size(), Some((37, -23)));
            let _ = t.up(41, 7, Button::Left);
            assert_eq!(doc(&t), want, "commit, width {w}");
            assert_eq!(shown(&t), want, "no preview left over");
            assert_eq!(step(&t), "Line");
            assert_eq!(t.ed.status_size(), None);
            if w == 1 {
                let mut line = Vec::new();
                crate::raster::line(4, 30, 41, 7, |x, y| line.push((x, y)));
                line.sort_by_key(|&(x, y)| (y, x));
                assert_eq!(t.ink(), line, "one pixel wide: raster::line");
            }
            let _ = t.ed.undo();
            assert_eq!(doc(&t), white());
        }
    }

    #[test]
    fn a_click_with_the_line_draws_a_dot() {
        let mut t = rig(ToolId::Line, 1, FillStyle::Outline);
        t.drag(&[(9, 9)], Button::Left);
        assert_eq!(t.ink(), vec![(9, 9)]);
        assert_eq!(t.ed.status_size(), None);
    }

    #[test]
    fn box_shapes_are_inside_frame_gdi_shapes_in_every_style() {
        let tools = [ToolId::Rectangle, ToolId::Ellipse, ToolId::RoundedRectangle];
        let styles = [FillStyle::Outline, FillStyle::OutlineFill, FillStyle::Fill];
        // A large box dragged up and left, and one narrower than the
        // widest pens.
        let boxes = [((40, 33), (6, 5)), ((10, 30), (13, 8))];
        for tool in tools {
            for style in styles {
                for w in [1, 2, 3, 5] {
                    for button in [Button::Left, Button::Right] {
                        for (a, b) in boxes {
                            let mut t = rig(tool, w, style);
                            let pen = Pen::InsideFrame(w);
                            let path = match tool {
                                ToolId::Rectangle => gdi::rectangle(a.0, a.1, b.0, b.1, pen),
                                ToolId::Ellipse => gdi::ellipse(a.0, a.1, b.0, b.1, pen),
                                _ => gdi::round_rect(a.0, a.1, b.0, b.1, CORNER, CORNER, pen),
                            };
                            let (draw, other) = if button == Button::Left { (RED, BLUE) } else { (BLUE, RED) };
                            let want = match style {
                                FillStyle::Outline => expected(&path, None, Some(draw), None),
                                FillStyle::OutlineFill => expected(&path, Some(other), Some(draw), None),
                                FillStyle::Fill => expected(&path, Some(draw), Some(draw), None),
                            };
                            let what = format!("{tool:?} {style:?} width {w} {button:?} {a:?}-{b:?}");
                            let _ = t.down(a.0, a.1, button);
                            let _ = t.move_to((a.0 + b.0) / 2, (a.1 + b.1) / 2);
                            let _ = t.move_to(b.0, b.1);
                            assert_eq!(shown(&t), want, "preview: {what}");
                            assert_eq!(doc(&t), white(), "{what}");
                            assert_eq!(t.ed.status_size(), Some((b.0 - a.0, b.1 - a.1)));
                            let _ = t.up(b.0, b.1, button);
                            assert_eq!(doc(&t), want, "commit: {what}");
                            assert_eq!(shown(&t), want, "{what}");
                            assert_eq!(step(&t), tool.name());
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn inside_frame_keeps_the_outline_in_the_dragged_box() {
        for tool in [ToolId::Rectangle, ToolId::Ellipse, ToolId::RoundedRectangle] {
            let mut t = rig(tool, 5, FillStyle::Outline);
            t.drag(&[(10, 8), (30, 25)], Button::Left);
            let ink = t.ink();
            assert!(!ink.is_empty());
            assert!(ink.iter().all(|&(x, y)| (10..30).contains(&x) && (8..25).contains(&y)), "{tool:?}");
            if tool == ToolId::Rectangle {
                for (x, y) in [(10, 16), (29, 16), (20, 8), (20, 24)] {
                    assert_eq!(t.px(x, y), RED, "the outline reaches the box's edge at ({x},{y})");
                }
            }
        }
    }

    #[test]
    fn a_click_with_a_box_shape_makes_an_empty_step() {
        let mut t = rig(ToolId::Rectangle, 1, FillStyle::Outline);
        t.drag(&[(9, 9)], Button::Left);
        assert!(t.ink().is_empty());
        assert_eq!(step(&t), "Rectangle", "jspaint commits the empty shape");
    }

    #[test]
    fn shift_snaps_lines_to_eight_directions_and_boxes_to_squares() {
        assert_eq!(snap_45((10, 10), (30, 13)), (30, 10));
        assert_eq!(snap_45((10, 10), (20, 22)), (21, 21));
        assert_eq!(snap_45((10, 10), (7, 30)), (10, 30));
        assert_eq!(snap_45((10, 10), (-5, 7)), (-5, 10));
        assert_eq!(snap_45((10, 10), (-5, -3)), (-4, -4));
        assert_eq!(snap_45((10, 10), (10, 10)), (10, 10));
        // The shorter side wins.
        assert_eq!(square((10, 10), (30, 18)), (18, 18));
        assert_eq!(square((10, 10), (4, 30)), (4, 16));
        assert_eq!(square((10, 10), (2, 4)), (4, 4));

        let mut t = rig(ToolId::Line, 1, FillStyle::Outline);
        let _ = t.down(10, 10, Button::Left);
        let _ = t.move_with(20, 22, SHIFT);
        assert_eq!(t.ed.status_size(), Some((11, 11)));
        let _ = t.up_with(20, 22, Button::Left, SHIFT);
        let want = expected(&gdi::poly(&[(10, 10), (21, 21)], false, Pen::Solid(1)), None, Some(RED), Some((21, 21)));
        assert_eq!(doc(&t), want);

        let mut t = rig(ToolId::Ellipse, 2, FillStyle::OutlineFill);
        let _ = t.down(10, 10, Button::Left);
        let _ = t.move_with(30, 18, SHIFT);
        assert_eq!(t.ed.status_size(), Some((8, 8)));
        let _ = t.up_with(30, 18, Button::Left, SHIFT);
        let want = expected(&gdi::ellipse(10, 10, 18, 18, Pen::InsideFrame(2)), Some(BLUE), Some(RED), None);
        assert_eq!(doc(&t), want, "a circle");
    }

    #[test]
    fn colours_follow_the_button_and_ctrl_reaches_lines_only() {
        // Ctrl with no ternary colour set draws as without it.
        let mut t = rig(ToolId::Line, 1, FillStyle::Outline);
        let _ = t.down_with(5, 5, Button::Right, CTRL);
        let _ = t.up_with(5, 5, Button::Right, CTRL);
        assert_eq!(t.px(5, 5), BLUE);
        let _ = t.ed.set_colors(Colors::solid(RED, BLUE, Some(GREEN)));
        let _ = t.down_with(7, 7, Button::Left, CTRL);
        let _ = t.up_with(7, 7, Button::Left, CTRL);
        assert_eq!(t.px(7, 7), GREEN, "the line takes the ternary colour");

        let mut t = rig(ToolId::Curve, 1, FillStyle::Outline);
        let _ = t.ed.set_colors(Colors::solid(RED, BLUE, Some(GREEN)));
        let _ = t.down_with(5, 5, Button::Left, CTRL);
        let _ = t.move_with(9, 5, CTRL);
        assert_eq!(t.shown(7, 5), GREEN, "so does the curve");

        // The filled shapes ignore Ctrl, as jspaint's do.
        for (button, draw, other) in [(Button::Left, RED, BLUE), (Button::Right, BLUE, RED)] {
            let mut t = rig(ToolId::Rectangle, 1, FillStyle::OutlineFill);
            let _ = t.ed.set_colors(Colors::solid(RED, BLUE, Some(GREEN)));
            let _ = t.down_with(4, 4, button, CTRL);
            let _ = t.move_with(20, 20, CTRL);
            let _ = t.up_with(20, 20, button, CTRL);
            assert_eq!(t.px(4, 4), draw, "outline, {button:?}");
            assert_eq!(t.px(10, 10), other, "fill, {button:?}");
        }
    }

    #[test]
    fn polygon_takes_drags_and_clicks_and_closes_on_a_double_click() {
        let mut t = rig(ToolId::Polygon, 1, FillStyle::Outline);
        let (a, b, c, d) = ((5, 5), (30, 5), (30, 25), (5, 25));
        let _ = t.down(a.0, a.1, Button::Left);
        let _ = t.move_to(20, 5);
        let _ = t.move_to(b.0, b.1);
        let side = expected(&gdi::poly(&[a, b], false, Pen::Solid(1)), None, Some(RED), None);
        assert_eq!(shown(&t), side, "the first side follows the drag");
        let _ = t.up(b.0, b.1, Button::Left);
        assert_eq!(shown(&t), side, "and stays after the release");
        assert_eq!(t.ed.status_size(), Some((25, 1)));
        click(&mut t, c.0, c.1);
        let before = shown(&t);
        let _ = t.move_to(40, 39);
        assert_eq!(shown(&t), before, "with no button held the pointer moves nothing");
        click(&mut t, d.0, d.1);
        let open = expected(&gdi::poly(&[a, b, c, d], false, Pen::Solid(1)), None, Some(RED), None);
        assert_eq!(shown(&t), open);
        assert_eq!(t.ed.status_size(), Some((25, 20)));
        assert_eq!(doc(&t), white(), "nothing written before it closes");
        // A second press at once at the same place: a double click.
        let _ = t.down(d.0 + 1, d.1, Button::Left);
        let _ = t.up(d.0 + 1, d.1, Button::Left);
        let want = expected(&gdi::poly(&[a, b, c, d], true, Pen::Solid(1)), None, Some(RED), None);
        assert_eq!(doc(&t), want);
        assert_eq!(shown(&t), want);
        assert_eq!(step(&t), "Polygon");
        assert_eq!(t.ed.status_size(), None);
        assert!(t.ed.history().can_undo());
        let _ = t.ed.undo();
        assert_eq!(doc(&t), white(), "one step");
    }

    /// A polygon of corners `a`, `b` (dragged) and then `rest` (clicked).
    fn polygon(t: &mut Rig, a: (i32, i32), b: (i32, i32), rest: &[(i32, i32)]) {
        t.t += Duration::from_secs(1);
        t.drag(&[a, b], Button::Left);
        for &(x, y) in rest {
            click(t, x, y);
        }
    }

    #[test]
    fn only_quick_presses_in_one_place_make_a_double_click() {
        let mut t = rig(ToolId::Polygon, 1, FillStyle::Outline);
        polygon(&mut t, (5, 5), (30, 5), &[(30, 25)]);
        // Pressed there again once the double-click time is over: a corner.
        t.t += DOUBLE_CLICK_TIME;
        t.drag(&[(30, 25)], Button::Left);
        assert_eq!(doc(&t), white());
        // Pressed at once, but 5 pixels away: a corner.
        let _ = t.down(30, 30, Button::Left);
        let _ = t.up(30, 30, Button::Left);
        assert_eq!(doc(&t), white());
        assert_eq!(t.ed.status_size(), Some((25, 25)));
        // Pressed at once 4 pixels away: closed.
        let _ = t.down(30, 26, Button::Left);
        let pts = [(5, 5), (30, 5), (30, 25), (30, 25), (30, 30)];
        assert_eq!(doc(&t), expected(&gdi::poly(&pts, true, Pen::Solid(1)), None, Some(RED), None));
        assert_eq!(step(&t), "Polygon");
    }

    #[test]
    fn polygon_closes_on_a_release_near_its_first_corner() {
        for w in [1, 3] {
            let mut t = rig(ToolId::Polygon, w, FillStyle::OutlineFill);
            // Released 7 pixels from the first corner: within 5.1 widths
            // of 3 pixels, not of 1.
            polygon(&mut t, (5, 5), (30, 5), &[(30, 25), (12, 5)]);
            if w == 1 {
                assert_eq!(doc(&t), white(), "still open");
                assert_eq!(escape(&mut t).map(|r| r.status), Some(true));
                continue;
            }
            let pts = [(5, 5), (30, 5), (30, 25), (12, 5)];
            let want = expected(&gdi::poly(&pts, true, Pen::Solid(w)), Some(BLUE), Some(RED), None);
            assert_eq!(doc(&t), want);
            assert_eq!(step(&t), "Polygon");
        }
    }

    #[test]
    fn polygon_fill_style_shows_an_inverted_outline_then_fills_in_the_drawing_colour() {
        let mut t = rig(ToolId::Polygon, 3, FillStyle::Fill);
        polygon(&mut t, (5, 5), (30, 5), &[(30, 25)]);
        // Inverted white is black, two pixels wide.
        let open = expected(&gdi::poly(&[(5, 5), (30, 5), (30, 25)], false, Pen::Solid(2)), None, Some(BLACK), None);
        assert_eq!(shown(&t), open);
        let _ = t.ed.select_tool(ToolId::Pencil);
        let pts = [(5, 5), (30, 5), (30, 25)];
        let want = expected(&gdi::poly(&pts, true, Pen::Solid(3)), Some(RED), Some(RED), None);
        assert_eq!(doc(&t), want, "choosing another tool closes the polygon");
        assert_eq!(step(&t), "Polygon");
    }

    #[test]
    fn polygon_fills_with_alternate() {
        let mut t = rig(ToolId::Polygon, 1, FillStyle::OutlineFill);
        let star = [(24, 2), (35, 35), (7, 14), (41, 14), (13, 35)];
        polygon(&mut t, star[0], star[1], &star[2..]);
        let _ = t.down(13, 35, Button::Left);
        assert_eq!(doc(&t), expected(&gdi::poly(&star, true, Pen::Solid(1)), Some(BLUE), Some(RED), None));
        assert_eq!(t.px(24, 6), BLUE, "a point of the star is filled");
        assert_eq!(t.px(24, 20), WHITE, "its middle, wound twice, is not");
    }

    #[test]
    fn polygon_right_button_swaps_the_colours() {
        let mut t = rig(ToolId::Polygon, 1, FillStyle::OutlineFill);
        t.drag(&[(5, 5), (40, 5)], Button::Right);
        t.t += Duration::from_secs(1);
        t.drag(&[(40, 35)], Button::Right);
        let _ = t.down(40, 35, Button::Right);
        let pts = [(5, 5), (40, 5), (40, 35)];
        let want = expected(&gdi::poly(&pts, true, Pen::Solid(1)), Some(RED), Some(BLUE), None);
        assert_eq!(doc(&t), want);
    }

    #[test]
    fn polygon_shift_keeps_sides_to_45_degrees_from_their_start() {
        let mut t = rig(ToolId::Polygon, 1, FillStyle::Outline);
        t.drag(&[(5, 5), (30, 5)], Button::Left);
        t.t += Duration::from_secs(1);
        let _ = t.down(31, 27, Button::Left);
        let _ = t.move_with(32, 28, SHIFT);
        let _ = t.up_with(32, 28, Button::Left, SHIFT);
        // From (30, 5): 23 down and 2 across snaps straight down.
        let open = expected(&gdi::poly(&[(5, 5), (30, 5), (30, 28)], false, Pen::Solid(1)), None, Some(RED), None);
        assert_eq!(shown(&t), open);
    }

    #[test]
    fn polygon_escape_tool_switch_and_presses_off_the_image() {
        // Esc abandons a polygon in progress, and with none passes.
        let mut t = rig(ToolId::Polygon, 1, FillStyle::Outline);
        polygon(&mut t, (5, 5), (30, 5), &[(30, 25)]);
        assert!(escape(&mut t).is_some());
        assert_eq!(shown(&t), white());
        assert_eq!(t.ed.status_size(), None);
        assert!(!t.ed.history().can_undo());
        assert!(escape(&mut t).is_none());

        // Another tool drops a polygon of two corners.
        polygon(&mut t, (5, 5), (30, 5), &[]);
        let _ = t.ed.select_tool(ToolId::Line);
        assert_eq!(shown(&t), white());
        assert!(!t.ed.history().can_undo());

        // A press off the image, beyond the canvas handles' reach, adds
        // nothing and keeps the polygon.
        let _ = t.ed.select_tool(ToolId::Polygon);
        polygon(&mut t, (5, 5), (30, 5), &[]);
        let before = shown(&t);
        t.t += Duration::from_secs(1);
        let r = t.down(-20, 20, Button::Left);
        assert_eq!(r.capture, None);
        let _ = t.up(-20, 20, Button::Left);
        assert_eq!(shown(&t), before);
        assert_eq!(t.ed.status_size(), Some((25, 1)));
        // A drag from the image can take a corner off it.
        t.t += Duration::from_secs(1);
        t.drag(&[(30, 30), (60, 30)], Button::Left);
        assert_eq!(t.ed.status_size(), Some((55, 25)));
        let r = t.ed.commit_pending();
        assert!(r.dirty.is_some());
        let want = expected(&gdi::poly(&[(5, 5), (30, 5), (60, 30)], true, Pen::Solid(1)), None, Some(RED), None);
        assert_eq!(doc(&t), want, "committing pending work closes it");
    }

    #[test]
    fn the_other_button_abandons_a_polygon_in_progress() {
        let mut t = rig(ToolId::Polygon, 1, FillStyle::Outline);
        polygon(&mut t, (5, 5), (30, 5), &[(30, 25)]);
        t.t += Duration::from_secs(1);
        let _ = t.down(5, 25, Button::Left);
        let _ = t.move_to(6, 30);
        let r = t.down(6, 30, Button::Right);
        assert_eq!(r.capture, Some(false));
        let _ = t.up(6, 30, Button::Left);
        assert_eq!(shown(&t), white());
        assert_eq!(t.ed.status_size(), None);
        assert!(!t.ed.history().can_undo());
        assert!(!t.ed.history().is_open());
    }

    #[test]
    fn curve_line_then_one_bend_then_two() {
        let (p0, p1, p2, p3) = ((5, 30), (40, 30), (22, 5), (32, 39));
        for w in [1, 2, 4] {
            let mut t = rig(ToolId::Curve, w, FillStyle::Outline);
            // The line between the ends.
            let _ = t.down(p0.0, p0.1, Button::Left);
            let _ = t.move_to(20, 30);
            let _ = t.move_to(p1.0, p1.1);
            let line = expected(&gdi::poly(&[p0, p1], false, Pen::Solid(w)), None, Some(RED), Some(p1));
            assert_eq!(shown(&t), line, "width {w}");
            let _ = t.up(p1.0, p1.1, Button::Left);
            assert_eq!(shown(&t), line);
            assert_eq!(t.ed.status_size(), Some((35, 1)));
            // One bend: the cubic [p0, p2, p2, p1].
            t.t += Duration::from_secs(1);
            let _ = t.down(20, 10, Button::Left);
            let _ = t.move_to(p2.0, p2.1);
            let one = expected(&gdi::bezier([p0, p2, p2, p1], Pen::Solid(w)), None, Some(RED), None);
            assert_eq!(shown(&t), one, "width {w}");
            let _ = t.up(p2.0, p2.1, Button::Left);
            assert_eq!(t.ed.status_size(), Some((17, -25)));
            assert_eq!(doc(&t), white());
            // Two bends: [p0, p2, p3, p1], committed on the release.
            t.t += Duration::from_secs(1);
            let _ = t.down(30, 38, Button::Left);
            let _ = t.move_to(p3.0, p3.1);
            let two = expected(&gdi::bezier([p0, p2, p3, p1], Pen::Solid(w)), None, Some(RED), None);
            assert_eq!(shown(&t), two, "width {w}");
            assert_eq!(doc(&t), white());
            let _ = t.up(p3.0, p3.1, Button::Left);
            assert_eq!(doc(&t), two, "width {w}");
            assert_eq!(shown(&t), two);
            assert_eq!(step(&t), "Curve");
            assert_eq!(t.ed.status_size(), None);
            let _ = t.ed.undo();
            assert_eq!(doc(&t), white(), "one step");
        }
    }

    #[test]
    fn curve_shift_snaps_around_each_press() {
        let mut t = rig(ToolId::Curve, 1, FillStyle::Outline);
        let _ = t.down(5, 30, Button::Left);
        let _ = t.move_with(40, 27, SHIFT);
        let _ = t.up_with(40, 27, Button::Left, SHIFT);
        let line = expected(&gdi::poly(&[(5, 30), (40, 30)], false, Pen::Solid(1)), None, Some(RED), Some((40, 30)));
        assert_eq!(shown(&t), line);
        // The bend snaps around where its press was.
        t.t += Duration::from_secs(1);
        let _ = t.down(20, 20, Button::Left);
        let _ = t.move_with(23, 9, SHIFT);
        let bend = snap_45((20, 20), (23, 9));
        assert_eq!(bend, (20, 9));
        let one = expected(&gdi::bezier([(5, 30), bend, bend, (40, 30)], Pen::Solid(1)), None, Some(RED), None);
        assert_eq!(shown(&t), one);
    }

    #[test]
    fn curve_tool_switch_commits_it_as_it_stands_and_escape_drops_it() {
        let (p0, p1, p2) = ((5, 30), (40, 30), (22, 5));
        let mut t = rig(ToolId::Curve, 2, FillStyle::Outline);
        t.drag(&[p0, p1], Button::Left);
        t.t += Duration::from_secs(1);
        t.drag(&[(20, 10), p2], Button::Left);
        let _ = t.ed.select_tool(ToolId::Pencil);
        let one = expected(&gdi::bezier([p0, p2, p2, p1], Pen::Solid(2)), None, Some(RED), None);
        assert_eq!(doc(&t), one);
        assert_eq!(step(&t), "Curve");

        let mut t = rig(ToolId::Curve, 2, FillStyle::Outline);
        t.drag(&[p0, p1], Button::Left);
        assert!(escape(&mut t).is_some());
        assert_eq!(shown(&t), white());
        assert!(!t.ed.history().can_undo());
        // A new curve starts afresh.
        t.drag(&[p0, p2], Button::Left);
        let line = expected(&gdi::poly(&[p0, p2], false, Pen::Solid(2)), None, Some(RED), Some(p2));
        assert_eq!(shown(&t), line);
    }

    #[test]
    fn the_other_button_abandons_a_curve_in_progress() {
        let mut t = rig(ToolId::Curve, 1, FillStyle::Outline);
        t.drag(&[(5, 30), (40, 30)], Button::Left);
        t.t += Duration::from_secs(1);
        let _ = t.down(20, 10, Button::Left);
        let _ = t.down(20, 10, Button::Right);
        let _ = t.up(20, 10, Button::Left);
        assert_eq!(shown(&t), white());
        assert!(!t.ed.history().can_undo());
        assert!(!t.ed.history().is_open());
        assert_eq!(t.ed.status_size(), None);
    }

    #[test]
    fn cancel_leaves_the_document_and_history_as_they_were() {
        for tool in [ToolId::Line, ToolId::Rectangle, ToolId::Ellipse, ToolId::RoundedRectangle] {
            let mut t = rig(tool, 3, FillStyle::OutlineFill);
            let _ = t.down(5, 5, Button::Left);
            let _ = t.move_to(30, 30);
            assert_ne!(shown(&t), white(), "{tool:?}");
            let r = t.ed.cancel();
            assert_eq!(r.capture, Some(false));
            assert_eq!(shown(&t), white(), "{tool:?}");
            assert_eq!(doc(&t), white());
            assert!(!t.ed.history().can_undo());
            assert!(!t.ed.history().is_open());
            assert_eq!(t.ed.status_size(), None);
            // The release that follows does nothing.
            let _ = t.up(30, 30, Button::Left);
            assert_eq!(doc(&t), white());
            assert!(!t.ed.history().can_undo());
        }
    }

    #[test]
    fn options_changed_mid_polygon_redraw_its_outline() {
        let mut t = rig(ToolId::Polygon, 1, FillStyle::Outline);
        polygon(&mut t, (5, 5), (30, 5), &[(30, 25)]);
        let _ = t.move_to(1, 1);
        let o = Options { stroke: 4, ..t.ed.options() };
        let _ = t.ed.set_options(o);
        let pts = [(5, 5), (30, 5), (30, 25)];
        assert_eq!(shown(&t), expected(&gdi::poly(&pts, false, Pen::Solid(4)), None, Some(RED), None));
        let _ = t.ed.set_colors(Colors::solid(GREEN, BLUE, None));
        assert_eq!(shown(&t), expected(&gdi::poly(&pts, false, Pen::Solid(4)), None, Some(GREEN), None));
    }
}
