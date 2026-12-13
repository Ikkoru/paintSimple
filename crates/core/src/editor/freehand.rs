//! Pencil, Brush, Airbrush and Eraser/Color Eraser: strokes written into
//! the document as the pointer moves, one undo step per press.
//!
//! The pencil at its usual size of 1 draws GDI's line between pointer
//! positions (`raster::line`), as Paint's pencil does; wider pencils, the
//! brush and the eraser walk jspaint's Bresenham line and cover the tip at
//! each step (`brush`). The press covers the tip once at the press point.

use std::time::Duration;

use super::{Button, Editor, Layer, Mark, MarkStyle, Pointer, Press, Response, ToolId, View, union};
use crate::brush::{AIRBRUSH_TICK, Airbrush, Brush, Eraser};
use crate::paint::{Painter, Replacer, Swatch};
use crate::{Document, Mask, Rect, Sink, raster};

#[derive(Debug, Default)]
pub(crate) struct State {
    /// The brush tip last built, kept while its shape and size stay.
    tip: Option<Brush>,
    airbrush: Option<Airbrush>,
    /// The colour of the stroke in progress, fixed at the press.
    color: Swatch,
    /// The right button's eraser: replaces the primary colour only.
    color_eraser: bool,
    /// With Blend Transparency, the pixels the pencil or brush stroke in
    /// progress has blended, so each is blended once.
    blended: Option<Mask>,
    /// When the airbrush last sprayed.
    sprayed: Duration,
    /// Seeds each airbrush press differently.
    presses: u64,
}

/// A sink that passes runs on and keeps their bounding box, so a stroke
/// segment repaints only what it touched.
struct Bounds<'a, S: Sink> {
    inner: &'a mut S,
    r: Rect,
}

impl<S: Sink> Sink for Bounds<'_, S> {
    fn span(&mut self, y: i32, x0: i32, x1: i32) {
        if x0 < x1 {
            self.r = union(self.r, Rect::new(x0, y, x1 - x0, 1));
        }
        self.inner.span(y, x0, x1);
    }
}

fn tip(ed: &mut Editor) -> &Brush {
    let (shape, size) = match ed.tool {
        ToolId::Pencil => (crate::brush::Shape::Circle, ed.options.pencil_size),
        _ => (ed.options.brush_shape, ed.options.brush_size),
    };
    let st = &mut ed.freehand;
    if !st.tip.as_ref().is_some_and(|b| b.shape() == shape && b.size() == size) {
        st.tip = Some(Brush::new(shape, size));
    }
    st.tip.as_ref().expect("just built")
}

/// The pencil's and brush's ink: as-is, or blended once a pixel per
/// stroke through `blended`.
fn ink<'a>(doc: &'a mut Document, color: Swatch, blended: &'a mut Option<Mask>) -> Painter<'a> {
    match blended {
        Some(done) => Painter::blending_once(doc, color, done),
        None => Painter::new(doc, color),
    }
}

/// Covers one segment of the stroke, `from` to `to`, in the document.
fn segment(ed: &mut Editor, from: (i32, i32), to: (i32, i32), r: &mut Response) {
    let color = ed.freehand.color;
    let touched = match ed.tool {
        ToolId::Pencil if ed.options.pencil_size <= 1 => {
            let mut b = Bounds { inner: &mut ink(&mut ed.doc, color, &mut ed.freehand.blended), r: Rect::default() };
            raster::line(from.0, from.1, to.0, to.1, |x, y| b.pixel(x, y));
            b.r
        }
        ToolId::Pencil | ToolId::Brush => {
            let brush = tip(ed).clone();
            let mut b = Bounds { inner: &mut ink(&mut ed.doc, color, &mut ed.freehand.blended), r: Rect::default() };
            brush.segment(from, to, &mut b);
            b.r
        }
        ToolId::Eraser => {
            let eraser = Eraser::new(ed.options.eraser_size);
            if ed.freehand.color_eraser {
                // jspaint matches and writes single colours here, a
                // pattern's at its origin (`get_rgba_from_color`).
                let (from_color, to_color) = (ed.colors.primary.color(), ed.erase_color());
                let mut b = Bounds { inner: &mut Replacer::new(&mut ed.doc, from_color, to_color), r: Rect::default() };
                eraser.segment(from, to, &mut b);
                b.r
            } else {
                let ink = ed.erase_swatch();
                let mut b = Bounds { inner: &mut Painter::new(&mut ed.doc, ink), r: Rect::default() };
                eraser.segment(from, to, &mut b);
                b.r
            }
        }
        _ => Rect::default(),
    };
    r.touch(touched);
}

/// Sprays the airbrush's dots due since it last sprayed.
fn spray(ed: &mut Editor, at: (i32, i32), now: Duration, r: &mut Response) {
    let color = ed.freehand.color;
    let elapsed = now.saturating_sub(ed.freehand.sprayed);
    ed.freehand.sprayed = now;
    let Some(mut ab) = ed.freehand.airbrush.take() else { return };
    let blend = ed.options.blend;
    let mut b = Bounds { inner: &mut Painter::with(&mut ed.doc, color, blend), r: Rect::default() };
    ab.spray(at.0, at.1, elapsed, &mut b);
    r.touch(b.r);
    ed.freehand.airbrush = Some(ab);
}

pub(crate) fn down(ed: &mut Editor, _view: &mut View, p: Pointer, button: Button, r: &mut Response) {
    ed.begin();
    ed.freehand.color_eraser = ed.tool == ToolId::Eraser && button == Button::Right;
    ed.freehand.color = ed.draw_swatch(button, p.mods);
    let blend_once = ed.options.blend && matches!(ed.tool, ToolId::Pencil | ToolId::Brush);
    ed.freehand.blended = blend_once.then(|| Mask::new(ed.doc.bounds()));
    match ed.tool {
        ToolId::Airbrush => {
            ed.freehand.presses += 1;
            let mut ab = Airbrush::new(ed.options.airbrush_size, 0x5EED ^ ed.freehand.presses);
            let blend = ed.options.blend;
            let mut b = Bounds { inner: &mut Painter::with(&mut ed.doc, ed.freehand.color, blend), r: Rect::default() };
            ab.press(p.x, p.y, &mut b);
            r.touch(b.r);
            ed.freehand.airbrush = Some(ab);
            ed.freehand.sprayed = p.time;
            r.tick = Some(AIRBRUSH_TICK);
        }
        _ => segment(ed, p.pos(), p.pos(), r),
    }
    hover(ed, Some(p), r);
}

pub(crate) fn drag(ed: &mut Editor, _view: &mut View, p: Pointer, press: Press, r: &mut Response) {
    match ed.tool {
        ToolId::Airbrush => spray(ed, p.pos(), p.time, r),
        _ => {
            if press.last.pos() != p.pos() {
                segment(ed, press.last.pos(), p.pos(), r);
            }
        }
    }
    hover(ed, Some(p), r);
}

pub(crate) fn up(ed: &mut Editor, _view: &mut View, p: Pointer, _press: Press, r: &mut Response) {
    if ed.tool == ToolId::Airbrush {
        spray(ed, p.pos(), p.time, r);
        ed.freehand.airbrush = None;
    }
    ed.freehand.blended = None;
    // jspaint's English step names (tools.js, the eraser's `undoable`).
    let name = match ed.tool {
        ToolId::Eraser if ed.freehand.color_eraser => "Color Eraser",
        ToolId::Eraser => "Eraser",
        t => t.name(),
    };
    ed.commit(name);
    hover(ed, Some(p), r);
}

pub(crate) fn tick(ed: &mut Editor, now: Duration, r: &mut Response) {
    if let Some(press) = ed.press {
        spray(ed, press.last.pos(), now, r);
        r.tick = Some(AIRBRUSH_TICK);
    }
}

pub(crate) fn cancel(ed: &mut Editor, r: &mut Response) {
    ed.freehand.airbrush = None;
    ed.freehand.blended = None;
    hover(ed, ed.hover, r);
}

/// The tool's look under the pointer: the brush's tip in the drawing
/// colour, the eraser's square in the background colour with a black
/// frame (jspaint's `dynamic_preview_cursor` and the eraser's previews).
pub(crate) fn hover(ed: &mut Editor, p: Option<Pointer>, r: &mut Response) {
    let mut layer = Layer::default();
    let mut marks = Vec::new();
    if let Some(p) = p {
        match ed.tool {
            ToolId::Brush if ed.press.is_none() => {
                let color = ed.draw_swatch(Button::Left, p.mods);
                let brush = tip(ed).clone();
                let e = brush.extent();
                layer = Layer::new(Rect::new(p.x + e.x, p.y + e.y, e.w, e.h));
                brush.stamp(p.x, p.y, &mut layer.painter(color));
                if ed.options.blend {
                    layer.blend_over(&ed.doc);
                }
            }
            ToolId::Eraser => {
                let rect = Eraser::new(ed.options.eraser_size).rect(p.x, p.y);
                // Pressed with the plain eraser, the square shows the
                // erased pixels as they are in the document.
                if ed.press.is_none() {
                    layer = Layer::new(rect);
                    let mut paint = layer.painter(ed.colors.secondary);
                    for y in rect.y..rect.bottom() {
                        paint.span(y, rect.x, rect.right());
                    }
                }
                marks.push(Mark::Outline { rect, style: MarkStyle::Solid(0xFF00_0000) });
            }
            _ => {}
        }
    }
    ed.set_preview(layer, r);
    ed.tool_marks = marks;
}

#[cfg(test)]
mod tests {
    use super::super::testing::Rig;
    use super::super::*;
    use crate::brush::Shape;

    #[test]
    fn pencil_draws_gdi_lines_and_undoes() {
        let mut t = Rig::new(20, 10);
        t.drag(&[(0, 0), (2, 1), (6, 3)], Button::Left);
        // (0,0)-(2,1): the tie at x = 1 goes to the upper pixel.
        for p in [(0, 0), (1, 0), (2, 1), (3, 1), (4, 2), (5, 2), (6, 3)] {
            assert_eq!(t.px(p.0, p.1), 0xFF00_0000, "{p:?}");
        }
        assert_eq!(t.ink().len(), 7);
        assert_eq!(t.ed.history().name(t.ed.history().current()), "Pencil");
        let _ = t.ed.undo();
        assert!(t.ink().is_empty());
        let _ = t.ed.redo();
        assert_eq!(t.ink().len(), 7);
    }

    #[test]
    fn right_button_draws_the_secondary_colour() {
        let mut t = Rig::new(10, 10);
        let _ = t.ed.set_colors(Colors::solid(0xFF00_0000, 0xFFFF_0000, None));
        t.drag(&[(3, 3), (5, 3)], Button::Right);
        assert_eq!(t.px(4, 3), 0xFFFF_0000);
    }

    #[test]
    fn ctrl_draws_the_ternary_colour_once_set() {
        let mut t = Rig::new(10, 10);
        let ctrl = Mods { ctrl: true, ..Default::default() };
        let _ = t.down_with(1, 1, Button::Left, ctrl);
        let _ = t.up(1, 1, Button::Left);
        assert_eq!(t.px(1, 1), 0xFF00_0000, "no ternary colour yet: the primary");
        let _ = t.ed.set_colors(Colors::solid(0xFF00_0000, 0xFFFF_FFFF, Some(0xFF00_FF00)));
        let _ = t.down_with(2, 2, Button::Left, ctrl);
        let _ = t.up(2, 2, Button::Left);
        assert_eq!(t.px(2, 2), 0xFF00_FF00);
    }

    #[test]
    fn the_other_button_cancels_the_stroke() {
        let mut t = Rig::new(10, 10);
        let _ = t.down(1, 1, Button::Left);
        let _ = t.move_to(8, 1);
        assert!(!t.ink().is_empty());
        let r = t.down(8, 1, Button::Right);
        assert_eq!(r.capture, Some(false));
        assert!(t.ink().is_empty(), "the stroke is undone");
        let _ = t.up(8, 1, Button::Left);
        assert!(t.ink().is_empty());
        assert!(!t.ed.history().can_undo(), "no step was made");
    }

    #[test]
    fn brush_covers_its_tip_and_previews_it() {
        let mut t = Rig::new(30, 30);
        let _ = t.ed.select_tool(ToolId::Brush);
        let o = Options { brush_shape: Shape::Square, brush_size: 5, ..t.ed.options() };
        let _ = t.ed.set_options(o);
        let _ = t.move_to(10, 10);
        assert_eq!(t.shown(10, 10), 0xFF00_0000, "the tip shows under the pointer");
        assert_eq!(t.px(10, 10), 0xFFFF_FFFF, "but is not drawn");
        t.drag(&[(10, 10), (14, 10)], Button::Left);
        let mut want = crate::Mask::new(Rect::new(0, 0, 30, 30));
        crate::brush::Brush::new(Shape::Square, 5).segment((10, 10), (14, 10), &mut want);
        let mut got = crate::Mask::new(Rect::new(0, 0, 30, 30));
        for (x, y) in t.ink() {
            got.set(x, y);
        }
        assert_eq!(got, want);
    }

    #[test]
    fn eraser_and_colour_eraser() {
        let mut t = Rig::new(20, 20);
        let _ = t.ed.set_colors(Colors::solid(0xFFFF_0000, 0xFF00_00FF, None));
        // Red and green pixels to erase.
        t.drag(&[(2, 5), (17, 5)], Button::Left);
        let _ = t.ed.set_colors(Colors::solid(0xFF00_FF00, 0xFF00_00FF, None));
        t.drag(&[(2, 6), (17, 6)], Button::Left);
        let _ = t.ed.select_tool(ToolId::Eraser);
        // The colour eraser turns only the primary colour (green) into the
        // secondary (blue).
        t.drag(&[(10, 6), (10, 6)], Button::Right);
        assert_eq!(t.px(10, 6), 0xFF00_00FF);
        assert_eq!(t.px(10, 5), 0xFFFF_0000, "red stays");
        assert_eq!(t.ed.history().name(t.ed.history().current()), "Color Eraser");
        // The eraser writes the secondary colour over everything in its square.
        t.drag(&[(4, 5), (4, 5)], Button::Left);
        let sq = crate::brush::Eraser::new(8).rect(4, 5);
        for y in sq.y.max(0)..sq.bottom() {
            for x in sq.x.max(0)..sq.right() {
                assert_eq!(t.px(x, y), 0xFF00_00FF, "({x},{y})");
            }
        }
        // In a transparent document it writes transparent pixels.
        let _ = t.ed.set_transparent(true);
        t.drag(&[(15, 15), (15, 15)], Button::Left);
        assert_eq!(t.px(15, 15), 0);
    }

    #[test]
    fn eraser_frame_follows_the_pointer() {
        let mut t = Rig::new(20, 20);
        let _ = t.ed.select_tool(ToolId::Eraser);
        let r = t.move_to(10, 10);
        let rect = crate::brush::Eraser::new(8).rect(10, 10);
        assert!(t.ed.marks().contains(&Mark::Outline { rect, style: MarkStyle::Solid(0xFF00_0000) }));
        assert!(r.dirty.is_some_and(|d| d.intersect(&rect) == rect));
        let _ = t.ed.pointer_leave();
        assert!(!t.ed.marks().contains(&Mark::Outline { rect, style: MarkStyle::Solid(0xFF00_0000) }));
        assert_eq!(t.shown(10, 10), 0xFFFF_FFFF);
    }

    #[test]
    fn airbrush_sprays_with_time_held_still() {
        let mut t = Rig::new(40, 40);
        let _ = t.ed.select_tool(ToolId::Airbrush);
        let r = t.down(20, 20, Button::Left);
        assert_eq!(r.tick, Some(crate::brush::AIRBRUSH_TICK));
        let after_press = t.ink().len();
        assert!(after_press > 0);
        let mut now = t.t;
        for _ in 0..200 {
            now += crate::brush::AIRBRUSH_TICK;
            let _ = t.ed.tick(now);
        }
        let held = t.ink().len();
        assert!(held > after_press * 3, "{held} dots after holding, {after_press} after the press");
        for (x, y) in t.ink() {
            assert!((x - 20).pow(2) + (y - 20).pow(2) <= 5 * 5, "({x},{y}) within the radius");
        }
        let _ = t.up(20, 20, Button::Left);
        assert_eq!(t.ed.history().name(t.ed.history().current()), "Airbrush");
    }
}
