//! The canvas's eight resize handles, in the workspace around the image.
//!
//! Behaviour follows jspaint's `Handles.js` and its canvas handles in
//! `app.js`, with PLAN.md's additions: all eight handles drag (a top or
//! left one grows or crops that side and shifts the content), a middle
//! handle sits at the middle of the visible part of its edge (worked out
//! by `render::handle_rects` from the view), and the view scrolls so the
//! content under the pointer stays put.
//!
//! A drag changes nothing until the button is released: meanwhile a
//! dotted outline shows the canvas the drag would give and the status bar
//! its size. The release resizes the canvas in one undo step.

use super::{Button, Cursor, Editor, Handle, HandleKind, Mark, Pointer, Response, ToolId, View};
use crate::render::handle_rects;
use crate::{ImageOp, Rect};

/// The side of the square around a handle that grabs it, in screen pixels
/// at a UI scale of 1: jspaint's grab regions, which reach 16 pixels past
/// a handle, so it is grabbed without aiming at its three pixels.
const GRAB: i32 = 32;

#[derive(Debug, Default)]
pub(crate) struct State {
    drag: Option<Drag>,
}

#[derive(Clone, Copy, Debug)]
struct Drag {
    handle: Handle,
    /// The press, in screen pixels from the image's top-left corner, and
    /// the zoom then: the dragged edges move by the pointer's motion since
    /// the press, so grabbing a handle off its edge does not jump the edge
    /// to the pointer.
    from: (i32, i32),
    zoom: u32,
    /// The canvas the drag gives, in the image's coordinates before the
    /// resize: a negative corner grows the canvas on that side.
    rect: Rect,
    /// Set by the first move; until then nothing is shown, as in jspaint.
    moved: bool,
}

impl Drag {
    fn target(&self, view: &View, p: Pointer, w: i32, h: i32) -> Rect {
        let (ox, oy) = view.origin();
        let mx = moved_by(p.sx - ox, view.zoom_pct, self.from.0, self.zoom);
        let my = moved_by(p.sy - oy, view.zoom_pct, self.from.1, self.zoom);
        let (col, row) = self.handle.grid();
        let (x0, x1) = edges(col, w, mx);
        let (y0, y1) = edges(row, h, my);
        Rect::new(x0, y0, x1 - x0, y1 - y0)
    }
}

/// Image pixels from `then` to `now`, screen offsets from the image's
/// corner each at its own zoom, rounded to the nearest: a press released
/// where it started moves nothing. Measured over the image rather than the
/// screen, so after a scroll or zoom during the drag the edge still
/// follows the part of the image under the pointer.
fn moved_by(now: i32, zoom_now: u32, then: i32, zoom_then: u32) -> i32 {
    let (zn, zt) = (i64::from(zoom_now), i64::from(zoom_then));
    let num = 100 * (i64::from(now) * zt - i64::from(then) * zn);
    let den = zn * zt;
    (2 * num + den).div_euclid(2 * den) as i32
}

/// The new start and end of a `len`-pixel axis whose handle sits at grid
/// position `at` (0 at the start, 1 in the middle, 2 at the end) and moved
/// by `by` pixels. The far side stays, and so does at least one pixel of
/// the old image's.
fn edges(at: usize, len: i32, by: i32) -> (i32, i32) {
    match at {
        0 => (by.min(len - 1), len),
        2 => (0, (len + by).max(1)),
        _ => (0, len),
    }
}

/// The pointer shape over a handle and while dragging it.
fn resize_cursor(h: Handle) -> Cursor {
    match h {
        Handle::TopLeft | Handle::BottomRight => Cursor::SizeNWSE,
        Handle::TopRight | Handle::BottomLeft => Cursor::SizeNESW,
        Handle::Top | Handle::Bottom => Cursor::SizeNS,
        Handle::Left | Handle::Right => Cursor::SizeWE,
    }
}

/// The handle that view-client pixel `(sx, sy)` grabs: the nearest one
/// whose [`GRAB`] square holds it, outside the image, which lies over the
/// grab regions in jspaint.
fn hit(image: Rect, view: &View, sx: i32, sy: i32) -> Option<Handle> {
    let on = view.image_rect_on_screen(image);
    if sx >= on.x && sx < on.right() && sy >= on.y && sy < on.bottom() {
        return None;
    }
    let reach = GRAB * view.ui_scale.max(1);
    handle_rects(image, HandleKind::Canvas, view)
        .into_iter()
        .filter_map(|(h, r)| {
            // Twice the distance from the handle's centre to the pixel's.
            let dx = i64::from((2 * sx + 1 - (2 * r.x + r.w)).abs());
            let dy = i64::from((2 * sy + 1 - (2 * r.y + r.h)).abs());
            (dx <= i64::from(reach) && dy <= i64::from(reach)).then_some((dx * dx + dy * dy, h))
        })
        .min_by_key(|&(d, _)| d)
        .map(|(_, h)| h)
}

/// Whether the handles are on screen: [`marks`] left them out of the last
/// marks collected when jspaint hides them.
fn shown(ed: &Editor) -> bool {
    ed.marks.iter().any(|m| matches!(m, Mark::Handles { kind: HandleKind::Canvas, .. }))
}

/// A press on a canvas handle starts resizing; returns whether the press
/// was the canvas's.
pub(crate) fn pointer_down(ed: &mut Editor, view: &mut View, p: Pointer, button: Button, r: &mut Response) -> bool {
    if ed.canvas.drag.is_some() {
        // The other button cancels, as it cancels a stroke.
        cancel(ed, r);
        r.capture = Some(false);
        return true;
    }
    if !shown(ed) {
        return false;
    }
    let Some(handle) = hit(ed.doc.bounds(), view, p.sx, p.sy) else { return false };
    // Only the left button drags; jspaint's grab region takes a right
    // press too and does nothing with it.
    if button == Button::Left {
        let (ox, oy) = view.origin();
        ed.canvas.drag = Some(Drag {
            handle,
            from: (p.sx - ox, p.sy - oy),
            zoom: view.zoom_pct,
            rect: ed.doc.bounds(),
            moved: false,
        });
        r.capture = Some(true);
    }
    true
}

pub(crate) fn dragging(ed: &Editor) -> bool {
    ed.canvas.drag.is_some()
}

pub(crate) fn drag(ed: &mut Editor, view: &mut View, p: Pointer, r: &mut Response) {
    let (w, h) = (ed.doc.width() as i32, ed.doc.height() as i32);
    let Some(d) = &ed.canvas.drag else { return };
    let rect = d.target(view, p, w, h);
    if !ed.may_make(rect.w, rect.h, i64::from(d.rect.w) * i64::from(d.rect.h)) {
        // Past the cap the outline stays where it last was; a smaller
        // canvas is always allowed.
        return;
    }
    let Some(d) = &mut ed.canvas.drag else { return };
    if !d.moved || rect != d.rect {
        d.moved = true;
        d.rect = rect;
        r.status = true;
    }
}

/// The release resizes the canvas to the outline, as one undo step, and
/// scrolls the view so the image's content stays where it was on screen.
pub(crate) fn up(ed: &mut Editor, view: &mut View, p: Pointer, r: &mut Response) {
    drag(ed, view, p, r);
    let Some(d) = ed.canvas.drag.take() else { return };
    r.status = true;
    if (d.rect.w, d.rect.h) == (ed.doc.width() as i32, ed.doc.height() as i32) {
        // jspaint makes no step for a resize to the same size. A handle
        // moves one side of each axis at most, so the same size is the
        // same canvas.
        return;
    }
    // A polygon or curve in progress is in the old image's coordinates.
    r.merge(ed.commit_pending());
    let op = ImageOp::ResizeCanvas {
        width: d.rect.w as u32,
        height: d.rect.h as u32,
        dx: -d.rect.x,
        dy: -d.rect.y,
        // jspaint fills the new area with the background colour, or leaves
        // it transparent in a transparent document: what the eraser writes.
        fill: ed.erase_color(),
    };
    let meta = ed.snapshot();
    ed.history.apply(&mut ed.doc, op, "Resize Canvas", meta);

    // Where the image is scrolled, the image pixel under the pointer keeps
    // its screen position; at a zoom that is no whole multiple, pixels
    // elsewhere may move by one screen pixel. On an axis where the new
    // image fits in the view, or where the scroll cannot go that far
    // (cropping at the top or left, whose edge is on screen), the view
    // centres or clamps it and the content moves.
    let (ix, iy) = view.screen_to_image(p.sx, p.sy);
    let before = view.image_to_screen(ix, iy);
    view.image_w = d.rect.w;
    view.image_h = d.rect.h;
    let after = view.image_to_screen(ix - d.rect.x, iy - d.rect.y);
    view.scroll_x += after.0 - before.0;
    view.scroll_y += after.1 - before.1;
    view.clamp_scroll();
    ed.view = *view;
    r.view_changed = true;
    r.redraw_all = true;

    // The tool's hover preview is in the old image's coordinates.
    let p = Pointer::at(view, p.sx, p.sy, p.mods, p.time);
    ed.hover = Some(p);
    r.merge(ed.route_hover(p));
}

pub(crate) fn cancel(ed: &mut Editor, r: &mut Response) {
    if ed.canvas.drag.take().is_some() {
        r.status = true;
    }
}

/// The resize cursor while the pointer is over a shown handle or one is
/// being dragged. [`Editor::cursor`] asks this before the tools' own
/// hover cursor, so the canvas never writes or clears that one.
pub(crate) fn cursor(ed: &Editor) -> Option<Cursor> {
    let handle = match ed.canvas.drag {
        Some(d) => d.handle,
        None => {
            let p = ed.hover?;
            if !shown(ed) {
                return None;
            }
            hit(ed.doc.bounds(), &ed.view, p.sx, p.sy)?
        }
    };
    Some(resize_cursor(handle))
}

/// The canvas's handles, and while one is dragged the outline of the
/// canvas it would give.
///
/// jspaint hides the handles while a selection or text box is open, and
/// while the Select or Text tool drags one out. An open one is known by
/// its handles in `out`: this must run after `select::marks` and
/// `text::marks` in `Editor::collect_marks`, or the canvas's handles show
/// (and grab presses) under a selection's.
pub(crate) fn marks(ed: &Editor, out: &mut Vec<Mark>) {
    let making_box = ed.press.is_some() && matches!(ed.tool, ToolId::Select | ToolId::Text);
    let box_open = out.iter().any(|m| matches!(m, Mark::Handles { kind: HandleKind::Selection, .. }));
    if making_box || box_open {
        return;
    }
    out.push(Mark::Handles { rect: ed.doc.bounds(), kind: HandleKind::Canvas });
    if let Some(d) = ed.canvas.drag.filter(|d| d.moved) {
        out.push(Mark::DottedOutline { rect: d.rect });
    }
}

/// The size a drag would give, for the status bar.
pub(crate) fn status_size(ed: &Editor) -> Option<(i32, i32)> {
    ed.canvas.drag.filter(|d| d.moved).map(|d| (d.rect.w, d.rect.h))
}

#[cfg(test)]
mod tests {
    use super::super::testing::Rig;
    use super::super::*;
    use super::{GRAB, dragging, hit};
    use crate::render::handle_rects;

    const PAD: i32 = 4;
    const RED: u32 = 0xFFFF_0000;
    const GREEN: u32 = 0xFF00_FF00;
    const WHITE: u32 = 0xFFFF_FFFF;

    /// A rig whose view has a pad, as the app's has, and room around the
    /// image, which it centres: every handle lies on screen.
    fn rig(w: u32, h: u32) -> Rig {
        let mut t = Rig::new(w, h);
        t.view.set_pad(PAD);
        t.view.set_viewport(w as i32 + 2 * PAD + 64, h as i32 + 2 * PAD + 64);
        t
    }

    /// Writes one pixel as an undo step of its own.
    fn put(t: &mut Rig, x: i32, y: i32, c: u32) {
        t.ed.begin();
        t.ed.doc.put(x, y, c);
        t.ed.commit("Pencil");
    }

    fn handle_rect(t: &Rig, h: Handle) -> Rect {
        handle_rects(t.ed.doc().bounds(), HandleKind::Canvas, &t.view).into_iter().find(|&(k, _)| k == h).unwrap().1
    }

    /// The middle pixel of a handle as drawn.
    fn at(t: &Rig, h: Handle) -> (i32, i32) {
        let r = handle_rect(t, h);
        (r.x + r.w / 2, r.y + r.h / 2)
    }

    fn size(t: &Rig) -> (u32, u32) {
        (t.ed.doc().width(), t.ed.doc().height())
    }

    fn outline(t: &Rig) -> Option<Rect> {
        t.ed.marks().iter().find_map(|m| match m {
            Mark::DottedOutline { rect } => Some(*rect),
            _ => None,
        })
    }

    fn canvas_handles(t: &Rig) -> Option<Rect> {
        t.ed.marks().iter().find_map(|m| match m {
            Mark::Handles { rect, kind: HandleKind::Canvas } => Some(*rect),
            _ => None,
        })
    }

    /// Outward along each axis for a handle: -1 before the image, +1 after
    /// it, 0 along it.
    fn outward(h: Handle) -> (i32, i32) {
        let (c, r) = h.grid();
        (c as i32 - 1, r as i32 - 1)
    }

    #[test]
    fn each_handle_grows_and_crops_its_sides() {
        let (w, h) = (20, 12);
        for handle in Handle::ALL {
            // Outward by 6 grows; inward by 3 crops.
            for d in [6, -3] {
                let mut t = rig(w, h);
                let _ = t.ed.set_colors(Colors::solid(RED, GREEN, None));
                put(&mut t, 10, 6, RED);
                let (ux, uy) = outward(handle);
                let (sx, sy) = at(&t, handle);
                t.drag(&[(sx, sy), (sx + ux * d, sy + uy * d)], Button::Left);

                let (nw, nh) = (w as i32 + ux.abs() * d, h as i32 + uy.abs() * d);
                assert_eq!(size(&t), (nw as u32, nh as u32), "{handle:?} by {d}");
                // The content shifts by what the top or left side grew.
                let (ox, oy) = (if ux < 0 { d } else { 0 }, if uy < 0 { d } else { 0 });
                assert_eq!(t.px(10 + ox, 6 + oy), RED, "{handle:?} by {d}");
                assert_eq!(t.ink().len(), if d > 0 { (nw * nh - w as i32 * h as i32 + 1) as usize } else { 1 });
                if d > 0 {
                    // The new strips take the secondary colour.
                    let (gx, gy) = (if ux < 0 { 0 } else { nw - 1 }, if uy < 0 { 0 } else { nh - 1 });
                    if ux != 0 {
                        assert_eq!(t.px(gx, nh / 2), GREEN, "{handle:?}");
                    }
                    if uy != 0 {
                        assert_eq!(t.px(nw / 2, gy), GREEN, "{handle:?}");
                    }
                }
                assert_eq!(t.ed.history().name(t.ed.history().current()), "Resize Canvas");
                assert_eq!(canvas_handles(&t), Some(Rect::new(0, 0, nw, nh)), "the handles follow");
            }
        }
    }

    #[test]
    fn undo_and_redo_restore_the_size_and_pixels() {
        let mut t = rig(16, 10);
        for (i, (x, y)) in [(0, 0), (1, 0), (2, 3), (15, 9), (7, 1), (8, 8)].into_iter().enumerate() {
            put(&mut t, x, y, 0xFF00_0000 | (i as u32 * 0x30_2010));
        }
        let before = t.ed.doc().pixels().to_vec();
        // Crop two columns and three rows off the top left: pixels go.
        let (sx, sy) = at(&t, Handle::TopLeft);
        t.drag(&[(sx, sy), (sx + 2, sy + 3)], Button::Left);
        assert_eq!(size(&t), (14, 7));
        let cropped = t.ed.doc().pixels().to_vec();
        assert_eq!(t.px(0, 0), 0xFF00_0000 | (2 * 0x30_2010), "(2, 3) is the new corner");

        let r = t.ed.undo();
        assert!(r.view_changed && r.redraw_all);
        assert_eq!(size(&t), (16, 10));
        assert_eq!(t.ed.doc().pixels(), &before[..]);
        let r = t.ed.redo();
        assert!(r.view_changed);
        assert_eq!(size(&t), (14, 7));
        assert_eq!(t.ed.doc().pixels(), &cropped[..]);
    }

    #[test]
    fn a_transparent_document_grows_transparent() {
        let mut t = rig(10, 10);
        let _ = t.ed.set_transparent(true);
        let (sx, sy) = at(&t, Handle::BottomRight);
        t.drag(&[(sx, sy), (sx + 4, sy + 4)], Button::Left);
        assert_eq!(size(&t), (14, 14));
        assert_eq!(t.px(12, 12), 0);
        assert_eq!(t.px(9, 9), WHITE);
    }

    #[test]
    fn at_least_one_pixel_stays() {
        let mut t = rig(10, 8);
        put(&mut t, 0, 0, RED);
        put(&mut t, 9, 7, GREEN);
        // The right handle past the left edge keeps the first column.
        let (sx, sy) = at(&t, Handle::Right);
        t.drag(&[(sx, sy), (sx - 50, sy)], Button::Left);
        assert_eq!(size(&t), (1, 8));
        assert_eq!(t.px(0, 0), RED);
        let _ = t.ed.undo();
        // The top-left handle past the far corner keeps that corner's
        // pixel.
        let (sx, sy) = at(&t, Handle::TopLeft);
        t.drag(&[(sx, sy), (sx + 50, sy + 50)], Button::Left);
        assert_eq!(size(&t), (1, 1));
        assert_eq!(t.px(0, 0), GREEN);
    }

    #[test]
    fn a_click_on_a_handle_changes_nothing() {
        let mut t = rig(10, 8);
        let (sx, sy) = at(&t, Handle::Left);
        t.drag(&[(sx, sy)], Button::Left);
        // A move back to the press point resizes to the same size.
        t.drag(&[(sx, sy), (sx - 5, sy), (sx, sy)], Button::Left);
        assert_eq!(size(&t), (10, 8));
        assert!(!t.ed.history().can_undo());
    }

    #[test]
    fn dragging_shows_an_outline_and_the_size_and_leaves_the_image() {
        let mut t = rig(30, 20);
        let (sx, sy) = at(&t, Handle::Left);
        assert!(!t.ed.resizing_canvas());
        let r = t.down(sx, sy, Button::Left);
        assert_eq!(r.capture, Some(true));
        assert!(t.ed.resizing_canvas());
        assert_eq!(outline(&t), None, "nothing shows before the pointer moves");
        assert_eq!(t.ed.status_size(), None);
        assert_eq!(t.ed.shown_size(), (30, 20), "the status bar shows the picture's size");
        let r = t.move_to(sx - 5, sy);
        assert_eq!(outline(&t), Some(Rect::new(-5, 0, 35, 20)));
        assert_eq!(canvas_handles(&t), Some(Rect::new(0, 0, 30, 20)), "the handles stay until the release");
        assert_eq!(t.ed.status_size(), Some((35, 20)));
        assert_eq!(t.ed.shown_size(), (35, 20), "and the new size while a handle is dragged");
        assert!(r.status);
        let d = r.dirty.expect("the outline is repainted");
        assert!(d.x <= -5 && d.right() >= 30 && d.y <= 0 && d.bottom() >= 20, "{d:?}");
        assert_eq!(size(&t), (30, 20), "the document waits for the release");
        assert!(!t.ed.history().can_undo());

        let r = t.up(sx - 5, sy, Button::Left);
        assert_eq!(r.capture, Some(false));
        assert!(!t.ed.resizing_canvas());
        assert!(r.view_changed && r.redraw_all);
        assert_eq!(size(&t), (35, 20));
        assert_eq!((t.view.image_w, t.view.image_h), (35, 20));
        assert_eq!(outline(&t), None);
        assert_eq!(t.ed.status_size(), None);
        assert_eq!(t.ed.shown_size(), (35, 20), "then the resized picture's");
        assert_eq!(canvas_handles(&t), Some(Rect::new(0, 0, 35, 20)));
    }

    #[test]
    fn escape_the_other_button_and_lost_capture_cancel() {
        for how in ["escape", "right button", "capture lost"] {
            let mut t = rig(30, 20);
            let (sx, sy) = at(&t, Handle::BottomRight);
            let _ = t.down(sx, sy, Button::Left);
            let _ = t.move_to(sx + 10, sy + 5);
            assert_eq!(t.ed.status_size(), Some((40, 25)));
            let r = match how {
                "escape" => t.ed.key(&mut t.view, Key::Escape, Mods::default()).expect("Esc is the editor's"),
                "right button" => t.down(sx + 10, sy + 5, Button::Right),
                _ => t.ed.cancel(),
            };
            assert_eq!(r.capture, Some(false), "{how}");
            assert_eq!(outline(&t), None, "{how}");
            assert_eq!(t.ed.status_size(), None, "{how}");
            let _ = t.up(sx + 10, sy + 5, Button::Right);
            let r = t.up(sx + 10, sy + 5, Button::Left);
            assert!(!r.view_changed, "{how}");
            assert_eq!(size(&t), (30, 20), "{how}");
            assert!(!t.ed.history().can_undo(), "{how}");
        }
    }

    #[test]
    fn only_the_left_button_drags() {
        let mut t = rig(30, 20);
        let (sx, sy) = at(&t, Handle::Bottom);
        let r = t.down(sx, sy, Button::Right);
        assert_eq!(r.capture, None, "taken, as jspaint's grab region takes it, but nothing starts");
        let _ = t.move_to(sx, sy + 9);
        let _ = t.up(sx, sy + 9, Button::Right);
        assert_eq!(size(&t), (30, 20));
        // A right button held from before does not end a left drag.
        let _ = t.down(sx, sy, Button::Left);
        let _ = t.move_to(sx, sy + 9);
        let _ = t.up(sx, sy + 9, Button::Right);
        assert_eq!(size(&t), (30, 20));
        let _ = t.up(sx, sy + 9, Button::Left);
        assert_eq!(size(&t), (30, 29));
    }

    /// Growing at the top or left scrolls the view by what was added, so
    /// the image's content does not move on screen.
    #[test]
    fn the_content_under_the_pointer_stays_put() {
        for zoom in [100, 300, 119, 58] {
            for handle in [Handle::Left, Handle::Top, Handle::TopLeft] {
                let mut t = rig(200, 150);
                t.view.zoom_pct = zoom;
                t.view.set_viewport(90, 70);
                let (ux, uy) = outward(handle);
                let (sx, sy) = at(&t, handle);
                let (ex, ey) = (sx + ux * 23, sy + uy * 17);
                let _ = t.down(sx, sy, Button::Left);
                let _ = t.move_to(ex, ey);
                let grown = outline(&t).expect("moved");
                // The image pixel under the release point, and one far
                // from it, with where each shows.
                let near = t.view.screen_to_image(ex, ey);
                let far = (near.0 + 40, near.1 + 30);
                let near_at = t.view.image_to_screen(near.0, near.1);
                let far_at = t.view.image_to_screen(far.0, far.1);
                let _ = t.up(ex, ey, Button::Left);

                assert_eq!(size(&t), (grown.w as u32, grown.h as u32));
                let moved = |(x, y): (i32, i32)| t.view.image_to_screen(x - grown.x, y - grown.y);
                assert_eq!(moved(near), near_at, "{zoom}% {handle:?}");
                let f = moved(far);
                assert!((f.0 - far_at.0).abs() <= 1 && (f.1 - far_at.1).abs() <= 1, "{zoom}% {handle:?}");
                if zoom % 100 == 0 {
                    assert_eq!(f, far_at, "{zoom}% {handle:?}: at whole multiples every pixel stays");
                }
                assert_eq!(t.ed.view, t.view, "the editor sees the new view");
            }
        }
    }

    /// Cropping at the left with the left edge on screen would need a
    /// scroll below zero: the image stays at the view's left, as in Paint.
    #[test]
    fn cropping_the_left_keeps_the_image_at_the_view_s_left() {
        let mut t = rig(200, 150);
        t.view.zoom_pct = 300;
        t.view.set_viewport(90, 70);
        let (sx, sy) = at(&t, Handle::Left);
        t.drag(&[(sx, sy), (sx + 30, sy)], Button::Left);
        assert_eq!(size(&t), (190, 150));
        assert_eq!((t.view.scroll_x, t.view.scroll_y), (0, 0));
        assert_eq!(t.view.origin(), (PAD, PAD));
    }

    #[test]
    fn middle_handles_sit_mid_way_along_the_visible_edge() {
        let mut t = rig(100, 80);
        // Fully on screen: centred on the edges, touching the image.
        let (ox, oy) = t.view.origin();
        assert_eq!(handle_rect(&t, Handle::Top), Rect::new(ox + (100 - 3) / 2, oy - 3, 3, 3));
        assert_eq!(handle_rect(&t, Handle::Right), Rect::new(ox + 100, oy + (80 - 3) / 2, 3, 3));
        assert_eq!(handle_rect(&t, Handle::TopLeft), Rect::new(ox - 3, oy - 3, 3, 3));
        assert_eq!(handle_rect(&t, Handle::BottomRight), Rect::new(ox + 100, oy + 80, 3, 3));

        // At 400% in a small view scrolled to the bottom: 400 x 320 screen
        // pixels, the view shows x 0..150 and y 0..120 of the content.
        t.view.zoom_pct = 400;
        t.view.set_viewport(150, 120);
        t.view.scroll_by(0, 10_000);
        let bottom = PAD - t.view.scroll_y + 320;
        assert!(bottom < 120, "the bottom edge is on screen");
        // The bottom edge shows from its start (x = PAD) to the view's
        // right; the left edge from the view's top to the image's bottom.
        assert_eq!(handle_rect(&t, Handle::Bottom), Rect::new((PAD + 150 - 3) / 2, bottom, 3, 3));
        assert_eq!(handle_rect(&t, Handle::Left), Rect::new(PAD - 3, (bottom - 3) / 2, 3, 3));

        // Scrolled right as well: the bottom edge shows from the view's
        // left.
        t.view.scroll_by(100, 0);
        assert_eq!(handle_rect(&t, Handle::Bottom).x, (150 - 3) / 2);

        // Zoomed out the whole edge shows again, the image centred.
        t.view.zoom_pct = 100;
        t.view.clamp_scroll();
        assert_eq!(t.view.origin(), ((150 - 100) / 2, (120 - 80) / 2));
        assert_eq!(handle_rect(&t, Handle::Bottom), Rect::new(25 + (100 - 3) / 2, 20 + 80, 3, 3));

        // The handle drawn there grabs: dragging it 8 screen pixels down
        // at 400% adds two rows and leaves the width.
        t.view.zoom_pct = 400;
        t.view.scroll_by(0, 10_000);
        let (sx, sy) = at(&t, Handle::Bottom);
        assert_eq!(hit(t.ed.doc().bounds(), &t.view, sx, sy), Some(Handle::Bottom));
        t.drag(&[(sx, sy), (sx, sy + 8)], Button::Left);
        assert_eq!(size(&t), (100, 82));
    }

    #[test]
    fn hit_tests_match_the_drawn_handles() {
        for scale in [1, 2] {
            for zoom in [100, 33, 250, 800] {
                let mut t = rig(40, 30);
                t.view.ui_scale = scale;
                t.view.set_pad(PAD * scale);
                t.view.zoom_pct = zoom;
                t.view.set_viewport(400, 300);
                let image = t.ed.doc().bounds();
                let rects = handle_rects(image, HandleKind::Canvas, &t.view);
                for (h, r) in rects {
                    for y in r.y..r.bottom() {
                        for x in r.x..r.right() {
                            assert_eq!(hit(image, &t.view, x, y), Some(h), "{scale}x {zoom}% ({x},{y})");
                        }
                    }
                }
                // Inside the image nothing is grabbed, next to its edge.
                let on = t.view.image_rect_on_screen(image);
                let mid_y = on.y + on.h / 2;
                assert_eq!(hit(image, &t.view, on.right() - 1, mid_y), None);
                // Past a handle within half the grab square, and no
                // further.
                let r = rects[4].1;
                let reach = GRAB * scale / 2;
                assert_eq!(hit(image, &t.view, r.x + r.w / 2 + reach - 1, mid_y), Some(Handle::Right));
                assert_eq!(hit(image, &t.view, r.x + r.w / 2 + reach + 2, mid_y), None);
                // Beside the top-left corner's handle, outside the image,
                // where the top edge is long enough for the middle
                // handle's square to stay clear of it.
                if on.w > GRAB * scale {
                    assert_eq!(hit(image, &t.view, on.x + 4 * scale, on.y - 1), Some(Handle::TopLeft));
                }
            }
        }
    }

    #[test]
    fn hover_shows_the_resize_direction() {
        let mut t = rig(30, 20);
        for (h, c) in [
            (Handle::TopLeft, Cursor::SizeNWSE),
            (Handle::Top, Cursor::SizeNS),
            (Handle::TopRight, Cursor::SizeNESW),
            (Handle::Left, Cursor::SizeWE),
            (Handle::Right, Cursor::SizeWE),
            (Handle::BottomLeft, Cursor::SizeNESW),
            (Handle::Bottom, Cursor::SizeNS),
            (Handle::BottomRight, Cursor::SizeNWSE),
        ] {
            let (x, y) = at(&t, h);
            let _ = t.move_to(x, y);
            assert_eq!(t.ed.cursor(), c, "{h:?}");
        }
        let (ox, oy) = t.view.origin();
        let _ = t.move_to(ox + 10, oy + 10);
        assert_eq!(t.ed.cursor(), Cursor::Pencil, "the tool's over the image");
        let _ = t.move_to(ox + 30 + 20, oy + 10);
        assert_eq!(t.ed.cursor(), Cursor::Arrow, "the workspace's far from a handle");

        // The cursor another module set is left alone.
        t.ed.hover_cursor = Some(Cursor::Move);
        let (x, y) = at(&t, Handle::Right);
        let _ = t.move_to(x, y);
        assert_eq!(t.ed.cursor(), Cursor::SizeWE);
        let _ = t.move_to(ox + 30 + 20, oy + 10);
        assert_eq!(t.ed.hover_cursor, Some(Cursor::Move));
        t.ed.hover_cursor = None;

        // Dragging keeps the handle's cursor wherever the pointer goes.
        let _ = t.down(x, y, Button::Left);
        let _ = t.move_to(x - 25, y);
        assert_eq!(t.ed.cursor(), Cursor::SizeWE);
        let _ = t.ed.cancel();
        assert_eq!(t.ed.cursor(), Cursor::Pencil, "over the image once the drag ends");
        let _ = t.ed.pointer_leave();
        assert_ne!(t.ed.cursor(), Cursor::SizeWE);
    }

    #[test]
    fn a_drag_stops_at_max_pixels() {
        // 8000 x 1 at 3%: a screen pixel down the bottom handle is about
        // 33 rows, 8000 x 33 pixels; the cap is at 33,554 rows.
        let mut t = rig(8000, 1);
        t.view.zoom_pct = 3;
        let (x, y) = at(&t, Handle::Bottom);
        let _ = t.down(x, y, Button::Left);
        let _ = t.move_to(x, y + 1000);
        let (w, h) = t.ed.status_size().expect("dragging");
        assert!(i64::from(w) * i64::from(h) <= MAX_PIXELS && h > 33_000, "{w}x{h} is within the cap");
        let _ = t.move_to(x, y + 1100);
        assert_eq!(t.ed.status_size(), Some((w, h)), "past it the outline stays");
        let _ = t.move_to(x, y + 100);
        let (_, smaller) = t.ed.status_size().expect("dragging");
        assert!(smaller < h, "and follows the pointer back");
        let _ = t.move_to(x, y + 1100);
        let _ = t.up(x, y + 1100, Button::Left);
        assert_eq!(t.ed.doc().height() as i32, smaller, "the release takes the last size within it");
    }

    #[test]
    fn a_drag_stops_where_memory_would_run_out() {
        let mut t = rig(100, 100);
        // Enough for 20,000 pixels.
        t.ed.set_free_memory(|| 400_000);
        let (x, y) = at(&t, Handle::Bottom);
        let _ = t.down(x, y, Button::Left);
        let _ = t.move_to(x, y + 100);
        assert_eq!(t.ed.status_size(), Some((100, 200)));
        let _ = t.move_to(x, y + 101);
        assert_eq!(t.ed.status_size(), Some((100, 200)), "one row more has no room");
        t.ed.set_free_memory(|| 0);
        let _ = t.move_to(x, y - 50);
        assert_eq!(t.ed.status_size(), Some((100, 50)), "a smaller canvas needs none");
    }

    #[test]
    fn handles_hide_while_a_box_is_made_or_open() {
        let mut t = rig(30, 20);
        assert_eq!(canvas_handles(&t), Some(Rect::new(0, 0, 30, 20)));
        // The Select and Text tools hide them while dragging a box out,
        // and while the box it leaves is open; Esc puts that down.
        let (ox, oy) = t.view.origin();
        for tool in [ToolId::Select, ToolId::Text] {
            let _ = t.ed.select_tool(tool);
            let _ = t.down(ox + 5, oy + 5, Button::Left);
            assert_eq!(canvas_handles(&t), None, "{tool:?}");
            let _ = t.up(ox + 9, oy + 9, Button::Left);
            let open = t.ed.marks().iter().any(|m| matches!(m, Mark::Handles { kind: HandleKind::Selection, .. }));
            assert_eq!(canvas_handles(&t).is_none(), open, "{tool:?}");
            if tool == ToolId::Text {
                assert!(open, "a text box is open");
            }
            let _ = t.ed.key(&mut t.view, Key::Escape, Mods::default());
            assert!(canvas_handles(&t).is_some(), "{tool:?}");
        }
        let _ = t.ed.select_tool(ToolId::Pencil);

        // A selection's or text box's handles stand in for the canvas's,
        // which then grab nothing. `tool_marks` come before the canvas's
        // marks as `select::marks` and `text::marks` do.
        t.ed.tool_marks.push(Mark::Handles { rect: Rect::new(2, 2, 5, 5), kind: HandleKind::Selection });
        let r = t.ed.set_transparent(false);
        assert!(r.redraw_all, "the handles went");
        assert_eq!(canvas_handles(&t), None);
        // Set rather than moved to: the pencil's hover replaces
        // `tool_marks`.
        let (x, y) = at(&t, Handle::BottomRight);
        t.ed.hover = Some(t.ptr(x, y, Mods::default()));
        assert_eq!(t.ed.cursor(), Cursor::Arrow);
        let _ = t.down(x, y, Button::Left);
        assert!(!dragging(&t.ed));
        let _ = t.up(x, y, Button::Left);
        t.ed.tool_marks.clear();
        let _ = t.ed.set_transparent(false);
        assert!(canvas_handles(&t).is_some());
    }

    /// The edge follows where the pointer is over the image, through a
    /// scroll or zoom during the drag.
    #[test]
    fn the_edge_follows_the_pointer_over_the_image_as_the_view_changes() {
        let mut t = rig(50, 40);
        t.view.zoom_pct = 200;
        t.view.set_viewport(80, 60);
        t.view.scroll_by(0, 10_000);
        let (sx, sy) = at(&t, Handle::Bottom);
        let _ = t.down(sx, sy, Button::Left);
        // The press is half a row into the handle: image y 40.5.
        assert_eq!(sy - t.view.origin().1, 81);
        let _ = t.move_to(sx, sy + 2);
        assert_eq!(outline(&t), Some(Rect::new(0, 0, 50, 41)));
        // Scrolled up by 10: 10 screen pixels lower is the same place.
        t.view.scroll_by(0, -10);
        let _ = t.move_to(sx, sy + 2 + 10);
        assert_eq!(outline(&t), Some(Rect::new(0, 0, 50, 41)));
        // At 400%, image y 43.5 is three rows past the press.
        t.view.zoom_pct = 400;
        t.view.clamp_scroll();
        let oy = t.view.origin().1;
        let _ = t.move_to(sx, oy + 4 * 43 + 2);
        assert_eq!(outline(&t), Some(Rect::new(0, 0, 50, 43)));
    }
}
