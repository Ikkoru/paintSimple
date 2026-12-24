//! Select and Free-Form Select, and the floating selection they make.
//!
//! Ported from jspaint (MIT; see `THIRD-PARTY-NOTICES.md`): the two tools
//! and the rectangle they drag (`src/tools.js`), the floating selection
//! (`src/OnCanvasSelection.js`, `src/Handles.js`), its keys (`src/app.js`)
//! and the Edit menu's functions (`src/functions.js`).
//!
//! Making a selection lifts its pixels out of the document at once: the
//! document keeps the hole, filled with the background colour, and the
//! pixels float in [`State::layer`] until put down. Every step that
//! changes the floating selection is an undo step whose [`Snapshot`]
//! holds it, so moving through the history shows the selection floating
//! wherever it floated at the step reached. The steps are jspaint's:
//! "Select", "Free-Form Select", "Move Selection", "Smear Selection",
//! "Stamp Selection", "Resize Selection", "Select All", "Paste" and the
//! Image menu's steps on it, named "... (Selection)", are soft (undo and
//! redo pass over them); "Deselect" (putting it down), "Clear Selection",
//! "Cut" and "Crop" are not.

use std::sync::Arc;

use super::transform::{self, Mono, Raster};
use super::{
    Button, Cursor, Editor, Handle, HandleKind, Key, Layer, Mark, MarkStyle, Mods, Pointer, Press, Response, ToolId,
    View,
};
use crate::paint::Swatch;
use crate::par;
use crate::render::handle_rects;
use crate::{ImageOp, NodeId, Rect};

const MOVE: &str = "Move Selection";
const SMEAR: &str = "Smear Selection";
const STAMP: &str = "Stamp Selection";
const RESIZE: &str = "Resize Selection";
const DESELECT: &str = "Deselect";
const CLEAR: &str = "Clear Selection";
const CROP: &str = "Crop";
const SELECT_ALL: &str = "Select All";
const PASTE: &str = "Paste";
const CUT: &str = "Cut";

#[derive(Debug, Default)]
pub(crate) struct State {
    floating: Option<Floating>,
    /// The floating selection as shown: see [`shown`].
    layer: Layer,
    /// What `layer` was made with: see [`shown_key`].
    shown_with: (bool, u32, bool),
    action: Action,
}

impl State {
    /// The floating selection as shown over the document.
    pub(crate) fn layer(&self) -> &Layer {
        &self.layer
    }
}

/// A selection lifted out of the document or pasted.
#[derive(Clone, Debug)]
struct Floating {
    /// Shared with the undo steps that hold the selection at this size.
    image: Arc<Image>,
    x: i32,
    y: i32,
    /// Where it was lifted from, its hole under it; `None` once its size
    /// or outline changed, and for a paste.
    home: Option<(i32, i32)>,
}

impl Floating {
    fn rect(&self) -> Rect {
        Rect::new(self.x, self.y, self.image.w, self.image.h)
    }

    /// Whether it lies on the hole it was lifted from. There it replaces
    /// the image even with Blend Transparency on: blended with its own
    /// hole, translucent paint would change colour by being selected.
    fn at_home(&self) -> bool {
        self.home == Some((self.x, self.y))
    }
}

#[derive(Clone, Debug)]
struct Image {
    w: i32,
    h: i32,
    /// Row after row. Shared with the layer that shows the selection.
    pixels: Arc<Vec<u32>>,
    /// Which pixels belong to the selection: all of a rectangle's, those
    /// inside a free-form selection's outline.
    mask: Vec<bool>,
}

/// What a press that started on the canvas is doing.
#[derive(Debug, Default)]
enum Action {
    #[default]
    None,
    /// Select: the rectangle dragged out, shown once the pointer moved.
    Band { start: (i32, i32), rect: Rect, moved: bool },
    /// Free-Form Select: the pointer's positions, which are the outline's
    /// corners, and jspaint's bounds of them, `x1` and `y1` excluded.
    Trail { points: Vec<(i32, i32)>, x0: i32, y0: i32, x1: i32, y1: i32 },
    /// The floating selection follows the pointer.
    Move(Moving),
    /// A handle is dragged; `to` is the rectangle a release stretches to.
    Resize { handle: Handle, start: (i32, i32), from: Rect, to: Rect },
}

#[derive(Debug)]
struct Moving {
    /// The pointer's offset from the selection's top-left corner.
    grip: (i32, i32),
    /// The selection at the press, which a cancel puts back.
    before: Floating,
    /// The step current before a Shift or Ctrl press stamped a copy, which
    /// a cancel goes back to, as jspaint's `cancel` does.
    unstamp: Option<NodeId>,
    /// Where a smear last stamped the selection.
    smeared_at: Option<(i32, i32)>,
    moved: bool,
    /// Shift was held at the last move: the step is a smear.
    shift: bool,
}

/// What an undo step remembers of the floating selection.
#[derive(Clone, Debug, Default)]
pub(crate) struct Snapshot {
    floating: Option<Floating>,
}

impl Snapshot {
    /// Bytes of selection pixels this step keeps alive, not counting an
    /// image it shares with the step before it, `parent`.
    pub(crate) fn bytes(&self, parent: Option<&Snapshot>) -> usize {
        let image = |s: &Snapshot| s.floating.as_ref().map(|f| Arc::clone(&f.image));
        let Some(own) = image(self) else { return 0 };
        if parent.and_then(image).is_some_and(|p| Arc::ptr_eq(&p, &own)) {
            return 0;
        }
        own.pixels.capacity() * size_of::<u32>() + own.mask.capacity()
    }
}

fn is_select_tool(t: ToolId) -> bool {
    matches!(t, ToolId::Select | ToolId::FreeFormSelect)
}

// ---- Events.

pub(crate) fn down(ed: &mut Editor, _view: &mut View, p: Pointer, _button: Button, r: &mut Response) {
    r.merge(finish(ed));
    ed.select.action = match ed.tool {
        ToolId::FreeFormSelect => Action::Trail { points: vec![p.pos()], x0: p.x, y0: p.y, x1: p.x + 1, y1: p.y + 1 },
        _ => Action::Band { start: p.pos(), rect: Rect::new(p.x, p.y, 1, 1), moved: false },
    };
    r.status = true;
}

pub(crate) fn drag(ed: &mut Editor, _view: &mut View, p: Pointer, _press: Press, r: &mut Response) {
    let (w, h) = (ed.doc.width() as i32, ed.doc.height() as i32);
    match &mut ed.select.action {
        Action::None => {}
        Action::Band { start, rect, moved } => {
            *rect = band(*start, super::shapes::box_corner(*start, p), w, h);
            *moved = true;
        }
        Action::Trail { points, x0, y0, x1, y1 } => {
            // jspaint keeps the outline within the image, its right and
            // bottom edges included.
            let q = (p.x.clamp(0, w), p.y.clamp(0, h));
            points.push(q);
            *x0 = (*x0).min(q.0);
            *y0 = (*y0).min(q.1);
            *x1 = (*x1).max(q.0);
            *y1 = (*y1).max(q.1);
        }
        Action::Move(m) => {
            let grip = m.grip;
            let f = ed.select.floating.as_ref().expect("a moved selection floats");
            // jspaint lets a selection go off the image until it no longer
            // overlaps it, but no further.
            let x = (p.x - grip.0).clamp(-f.image.w, w);
            let y = (p.y - grip.1).clamp(-f.image.h, h);
            let moved = (x, y) != (f.x, f.y);
            move_to(ed, x, y, r);
            let Action::Move(m) = &mut ed.select.action else { unreachable!("matched above") };
            m.moved |= moved;
            m.shift = p.mods.shift;
            if p.mods.shift && m.smeared_at != Some((x, y)) {
                m.smeared_at = Some((x, y));
                m.moved = true;
                ed.begin();
                let placed = place(ed);
                r.touch(placed);
            }
        }
        Action::Resize { handle, start, from, to } => {
            *to = resized(*from, *handle, p.x - start.0, p.y - start.1);
        }
    }
    r.status = true;
}

pub(crate) fn up(ed: &mut Editor, _view: &mut View, p: Pointer, _press: Press, r: &mut Response) {
    match std::mem::take(&mut ed.select.action) {
        Action::None => {}
        // jspaint's `selectBox` makes nothing of a rectangle one pixel wide
        // or high, which a click without a drag is.
        Action::Band { rect, .. } if rect.w > 1 && rect.h > 1 => {
            if p.mods.ctrl {
                crop(ed, rect, r);
            } else {
                lift(ed, rect, vec![true; (rect.w * rect.h) as usize], ToolId::Select.name(), r);
            }
        }
        Action::Band { .. } => {}
        Action::Trail { points, x0, y0, x1, y1 } => {
            let bounds = Rect::new(x0, y0, x1.max(x0 + 1) - x0, y1.max(y0 + 1) - y0);
            let mask = polygon_mask(&points, bounds);
            // jspaint floats an empty selection when the outline encloses
            // no pixel centre (a click, a straight line); nothing does here.
            if mask.contains(&true) {
                lift(ed, bounds, mask, ToolId::FreeFormSelect.name(), r);
            }
        }
        Action::Move(m) => {
            if m.moved {
                if m.shift {
                    record(ed, SMEAR, |n| n == SMEAR || n == STAMP || n == MOVE);
                } else {
                    record(ed, MOVE, |n| n == MOVE);
                }
            }
        }
        Action::Resize { from, to, .. } => {
            if to != from && ed.may_make(to.w, to.h, i64::from(from.w) * i64::from(from.h)) {
                stretch_to(ed, to, r);
                record(ed, RESIZE, |_| false);
            }
        }
    }
    r.status = true;
    hover(ed, Some(p), r);
}

/// The press was cancelled: the selection goes back to where the press
/// found it, a stamp it made included. The pixels a smear wrote are put
/// back by the caller's `cancel_op`.
pub(crate) fn cancel(ed: &mut Editor, r: &mut Response) {
    if let Action::Move(m) = std::mem::take(&mut ed.select.action) {
        if let Some(node) = m.unstamp {
            // Going back also abandons the open operation, the smear's.
            let _ = ed.history.go_to(&mut ed.doc, node);
            r.redraw_all = true;
        }
        move_to(ed, m.before.x, m.before.y, r);
    }
    r.status = true;
    let p = ed.hover;
    hover(ed, p, r);
}

/// The pointer shape over the floating selection: a handle's direction on
/// a handle, Move inside.
pub(crate) fn hover(ed: &mut Editor, p: Option<Pointer>, r: &mut Response) {
    ed.clear_preview(r);
    ed.tool_marks.clear();
    ed.hover_cursor = p.and_then(|p| {
        let rect = ed.select.floating.as_ref()?.rect();
        if let Some(h) = handle_at(rect, &ed.view, p) {
            return Some(handle_cursor(h));
        }
        inside(rect, p).then_some(Cursor::Move)
    });
}

/// A press while a selection floats, whatever the tool. With Select or
/// Free-Form Select, a press on a handle (left button) starts stretching
/// the selection and one inside it (either button) starts moving it, after
/// stamping a copy with Shift or Ctrl; true then. Any other press puts the
/// selection down and goes on to the tool, except with Pick Color and the
/// Magnifier, which leave it floating and act on what is shown.
pub(crate) fn grab(ed: &mut Editor, view: &mut View, p: Pointer, button: Button, r: &mut Response) -> bool {
    let Some(f) = &ed.select.floating else { return false };
    if ed.tool.returns_after_use() {
        return false;
    }
    let rect = f.rect();
    if is_select_tool(ed.tool) {
        if let Some(handle) = handle_at(rect, view, p) {
            // jspaint's handles drag with the left button only; a press of
            // the other on one does nothing.
            if button == Button::Left {
                ed.select.action = Action::Resize { handle, start: p.pos(), from: rect, to: rect };
                ed.press = Some(Press { button, start: p, last: p });
                ed.hover_cursor = Some(handle_cursor(handle));
                r.capture = Some(true);
                r.status = true;
            }
            return true;
        }
        if inside(rect, p) {
            let before = f.clone();
            let unstamp = (p.mods.shift || p.mods.ctrl).then(|| {
                let at = ed.history.current();
                ed.begin();
                let placed = place(ed);
                r.touch(placed);
                record(ed, STAMP, |_| false);
                at
            });
            ed.select.action = Action::Move(Moving {
                grip: (p.x - rect.x, p.y - rect.y),
                before,
                unstamp,
                smeared_at: None,
                moved: false,
                shift: p.mods.shift,
            });
            ed.press = Some(Press { button, start: p, last: p });
            ed.hover_cursor = Some(Cursor::Move);
            r.capture = Some(true);
            return true;
        }
    }
    r.merge(finish(ed));
    false
}

/// Puts the floating selection down into the document as the step
/// "Deselect" (jspaint's `meld_selection_into_canvas`).
pub(crate) fn finish(ed: &mut Editor) -> Response {
    let mut r = Response::default();
    ed.select.action = Action::None;
    if ed.select.floating.is_none() {
        return r;
    }
    ed.begin();
    let placed = place(ed);
    r.touch(placed);
    drop_floating(ed, &mut r);
    ed.commit(DESELECT);
    r
}

/// Another tool is about to be chosen: puts the floating selection down,
/// as jspaint's `select_tool` does, except when the tool is Pick Color or
/// the Magnifier, or one of those hands back to the tool it came from.
pub(crate) fn tool_changing(ed: &mut Editor, to: ToolId) -> Response {
    if is_select_tool(ed.tool) {
        // Set by this module's hover, which the next tool's does not clear.
        ed.hover_cursor = None;
    }
    let handing_back = ed.tool.returns_after_use() && to == ed.return_to;
    if to.returns_after_use() || handing_back {
        return Response::default();
    }
    finish(ed)
}

/// Undo or redo is about to move through the history (`moves`): a
/// floating selection is dropped instead of being put down as a step of
/// its own, since the step reached shows whatever floated there. jspaint's
/// `go_to_history_node` does the same (`deselect(true)` makes no step).
/// When the history will not move, the selection is left for
/// `commit_pending` to put down.
pub(crate) fn before_history_move(ed: &mut Editor, moves: bool) -> Response {
    let mut r = Response::default();
    if !moves || (ed.select.floating.is_none() && matches!(ed.select.action, Action::None)) {
        return r;
    }
    r.merge(ed.cancel_press());
    if ed.select.floating.is_some() {
        drop_floating(ed, &mut r);
    }
    r
}

/// The colours, Draw Opaque or Blend Transparency changed: drawn
/// transparent, the selection hides the pixels of the secondary colour,
/// and blending, those with alpha 0 or 1.
pub(crate) fn options_changed(ed: &mut Editor) -> Response {
    let mut r = Response::default();
    if ed.select.floating.is_some() && ed.select.shown_with != shown_key(ed) {
        reshow(ed, &mut r);
    }
    r
}

/// What the shown layer depends on besides the selection's pixels: Draw
/// Opaque, the secondary colour (a pattern's at its origin, the colour
/// jspaint leaves out), and whether the selection blends with the image.
fn shown_key(ed: &Editor) -> (bool, u32, bool) {
    let home = ed.select.floating.as_ref().is_some_and(Floating::at_home);
    (ed.options.draw_opaque, ed.colors.secondary.color(), ed.options.blend && !home)
}

/// jspaint's keys for a floating selection (`app.js`): the arrows nudge it
/// a pixel, Enter and Esc put it down, Delete and Backspace clear it, `+`
/// and `-` double and halve it. Shift+Delete is Cut, left to the app.
pub(crate) fn key(ed: &mut Editor, _view: &mut View, key: Key, mods: Mods, r: &mut Response) -> bool {
    let Some(f) = &ed.select.floating else { return false };
    if ed.press.is_some() {
        // Esc during a drag cancels the drag, which the caller does.
        return false;
    }
    let (x, y) = (f.x, f.y);
    match key {
        Key::Left | Key::Right | Key::Up | Key::Down => {
            let (dx, dy) = match key {
                Key::Left => (-1, 0),
                Key::Right => (1, 0),
                Key::Up => (0, -1),
                _ => (0, 1),
            };
            move_to(ed, x + dx, y + dy, r);
            record(ed, MOVE, |n| n == MOVE);
        }
        Key::Escape | Key::Enter => r.merge(finish(ed)),
        Key::Delete if !mods.shift => clear(ed, r),
        Key::Backspace if !mods.alt => clear(ed, r),
        Key::Plus | Key::Minus => scale(ed, key == Key::Plus, r),
        _ => return false,
    }
    r.status = true;
    true
}

pub(crate) fn marks(ed: &Editor, out: &mut Vec<Mark>) {
    if let Some(f) = &ed.select.floating {
        let rect = f.rect();
        out.push(Mark::Outline { rect, style: MarkStyle::Dashed });
        out.push(Mark::Handles { rect, kind: HandleKind::Selection });
    }
    match &ed.select.action {
        Action::Band { rect, moved: true, .. } => out.push(Mark::Outline { rect: *rect, style: MarkStyle::Dashed }),
        Action::Trail { points, .. } => {
            // The outline may run along the image's right and bottom edges,
            // one past its last pixels; the trail is drawn inside.
            let (w, h) = (ed.doc.width() as i32, ed.doc.height() as i32);
            let points = points.iter().map(|&(x, y)| (x.min(w - 1), y.min(h - 1))).collect();
            out.push(Mark::Path { points, closed: false, style: MarkStyle::Invert });
        }
        // jspaint's resize ghost: an inverted frame where the selection
        // will be.
        Action::Resize { to, .. } => out.push(Mark::Outline { rect: *to, style: MarkStyle::Invert }),
        _ => {}
    }
}

pub(crate) fn snapshot(ed: &Editor) -> Snapshot {
    Snapshot { floating: ed.select.floating.clone() }
}

/// Undo or redo arrived at a step: shows the selection as it floated
/// there. The document already holds that step's pixels, hole included.
pub(crate) fn restore(ed: &mut Editor, s: &Snapshot) -> Response {
    let mut r = Response { status: true, ..Default::default() };
    ed.select.action = Action::None;
    ed.select.floating = s.floating.clone();
    reshow(ed, &mut r);
    if ed.select.floating.is_some() && !ed.tool.returns_after_use() {
        // jspaint's `go_to_history_node` chooses the tool by the step's
        // name.
        let tool = if ed.history.name(ed.history.current()) == ToolId::FreeFormSelect.name() {
            ToolId::FreeFormSelect
        } else {
            ToolId::Select
        };
        if ed.tool != tool {
            ed.tool = tool;
            ed.status.clear();
            ed.clear_preview(&mut r);
            ed.tool_marks.clear();
            ed.hover_cursor = None;
            r.chrome = true;
        }
    }
    r
}

/// The size the status bar shows: the rectangle or outline being dragged,
/// the stretch a handle would make, else the floating selection's.
pub(crate) fn status_size(ed: &Editor) -> Option<(i32, i32)> {
    match &ed.select.action {
        Action::Band { rect, .. } => Some((rect.w, rect.h)),
        Action::Trail { x0, y0, x1, y1, .. } => Some((x1 - x0, y1 - y0)),
        Action::Resize { to, .. } => Some((to.w, to.h)),
        _ => ed.select.floating.as_ref().map(|f| (f.image.w, f.image.h)),
    }
}

// ---- The Edit menu's selection commands, for the menus.

impl Editor {
    /// Whether a selection floats over the image, for Cut, Copy and Clear
    /// Selection.
    pub fn has_selection(&self) -> bool {
        self.select.floating.is_some()
    }

    /// The floating selection as shown, which Copy takes (jspaint copies
    /// the selection's canvas): its rectangle, and its pixels where it
    /// covers the image. Uncovered pixels (outside a free-form outline,
    /// fully transparent ones, the secondary colour's when drawn
    /// transparent) copy as transparent.
    pub fn selection_layer(&self) -> Option<&Layer> {
        self.select.floating.as_ref().map(|_| &self.select.layer)
    }

    /// Edit > Select All: the whole image floats as a selection, chosen
    /// with the Select tool.
    pub fn select_all(&mut self) -> Response {
        let mut r = self.commit_pending();
        r.merge(self.select_tool(ToolId::Select));
        let rect = self.doc.bounds();
        lift(self, rect, vec![true; (rect.w * rect.h) as usize], SELECT_ALL, &mut r);
        self.finish(r)
    }

    /// Edit > Clear Selection (Delete): the floating selection goes, its
    /// hole stays.
    pub fn clear_selection(&mut self) -> Response {
        let mut r = self.cancel_press();
        if self.select.floating.is_some() {
            clear(self, &mut r);
        }
        self.finish(r)
    }

    /// Crops the image to the floating selection's rectangle, after putting
    /// the selection down; nothing without one. The steps are "Deselect"
    /// and "Crop", as Ctrl+Select's are.
    pub fn crop_to_selection(&mut self) -> Response {
        let Some(rect) = self.select.floating.as_ref().map(Floating::rect) else {
            return self.finish(Response::default());
        };
        let mut r = self.commit_pending();
        let keep = rect.intersect(&self.doc.bounds());
        if !keep.is_empty() {
            crop(self, keep, &mut r);
        }
        self.finish(r)
    }

    /// Edit > Paste: a `w` x `h` image (`pixels` row after row) floats at
    /// the top-left of what `view` shows, chosen with the Select tool.
    ///
    /// An empty canvas ([`empty_color`](Self::empty_color)) takes the
    /// image's size, and any other one smaller than the image grows to
    /// hold it, the new area in the background colour (transparent in a
    /// transparent document); the image then lies wholly on the canvas. A
    /// canvas that would be larger than the editor takes stays as it is;
    /// warning of that is the caller's ([`paste_overflow`](Self::paste_overflow)).
    /// The canvas and the selection change in one step, so one undo goes
    /// back to before the paste; jspaint asks first and makes two ("Enlarge
    /// Canvas For Paste").
    pub fn paste(&mut self, view: &View, w: u32, h: u32, pixels: Vec<u32>) -> Response {
        assert!(w > 0 && h > 0 && pixels.len() == w as usize * h as usize, "a pixel for each of w x h");
        let mut r = self.commit_pending();
        r.merge(self.select_tool(ToolId::Select));
        let old = (self.doc.width(), self.doc.height());
        let empty = self.empty_color();
        let mut new = if empty.is_some() { (w, h) } else { (old.0.max(w), old.1.max(h)) };
        if !self.may_resize(new.0, new.1) {
            new = old;
        }
        // Where the view scrolls to once the canvas has its size.
        let mut view = *view;
        (view.image_w, view.image_h) = (new.0 as i32, new.1 as i32);
        view.clamp_scroll();
        let (mut x, mut y) = view_top_left(&view);
        if new != old {
            x = x.min((new.0 - w) as i32);
            y = y.min((new.1 - h) as i32);
        }
        let n = pixels.len();
        let image = Image { w: w as i32, h: h as i32, pixels: Arc::new(pixels), mask: vec![true; n] };
        self.select.floating = Some(Floating { image: Arc::new(image), x, y, home: None });
        if new != old {
            let fill = empty.unwrap_or_else(|| self.erase_color());
            let op = ImageOp::ResizeCanvas { width: new.0, height: new.1, dx: 0, dy: 0, fill };
            let meta = self.snapshot();
            let id = self.history.apply(&mut self.doc, op, PASTE, meta);
            self.history.set_soft(id, true);
            self.picture_changed(&mut r);
            reshow(self, &mut r);
        } else {
            reshow(self, &mut r);
            record(self, PASTE, |_| false);
        }
        self.finish(r)
    }

    /// The size the canvas would need to hold a pasted `w` x `h` image,
    /// where that is larger than the editor takes and [`paste`](Self::paste)
    /// would leave part of the image outside the canvas; `None` where the
    /// paste goes well. Changes nothing: what is still pending (a floating
    /// selection, a shape) counts as put down, as the paste will do.
    pub fn paste_overflow(&self, w: u32, h: u32) -> Option<(u32, u32)> {
        let canvas = (self.doc.width(), self.doc.height());
        overflow(canvas, (w, h), self.max_pixels(), || self.shows_empty())
    }

    /// Whether the picture as shown, what is pending over the canvas
    /// included, is empty as [`empty_color`](Self::empty_color) has it.
    fn shows_empty(&self) -> bool {
        let blank = self.blank.unwrap_or(0xFFFF_FFFF);
        let mut row = vec![0; self.doc.width() as usize];
        let mut shows_only = |f: &dyn Fn(u32) -> bool| {
            (0..self.doc.height()).all(|y| {
                self.compose_row(y, 0, &mut row);
                row.iter().all(|&p| f(p))
            })
        };
        shows_only(&|p| p == blank) || shows_only(&|p| p >> 24 == 0)
    }

    /// The colour of an empty canvas: every pixel the colour a blank
    /// picture has (white without one, see
    /// [`set_blank`](Self::set_blank)), or every pixel transparent. `None`
    /// for a canvas that holds anything else.
    fn empty_color(&self) -> Option<u32> {
        let blank = self.blank.unwrap_or(0xFFFF_FFFF);
        let pixels = self.doc.pixels();
        if pixels.iter().all(|&p| p == blank) { Some(blank) } else { pixels.iter().all(|&p| p >> 24 == 0).then_some(0) }
    }
}

/// [`Editor::paste_overflow`] for a canvas and an image of these sizes,
/// where a canvas may grow to `max` pixels ([`Editor::max_pixels`]).
/// `empty`, which reads the whole canvas, is asked only where it matters.
/// A canvas that gets no larger needs nothing, even one past `max`, which
/// falls as memory gets short.
fn overflow(canvas: (u32, u32), image: (u32, u32), max: i64, empty: impl FnOnce() -> bool) -> Option<(u32, u32)> {
    let area = |(w, h): (u32, u32)| i64::from(w) * i64::from(h);
    let over = |size| area(size) > max.max(area(canvas));
    let grown = (canvas.0.max(image.0), canvas.1.max(image.1));
    if grown == canvas || !over(grown) {
        return None;
    }
    let need = if empty() { image } else { grown };
    over(need).then_some(need)
}

// ---- Changing the floating selection.

/// Lifts the pixels of `rect` (inside the image) that `mask` marks into a
/// floating selection, leaving the hole, as the soft step `name`. Where
/// the image is transparent already ([`visible`]) it stays so instead of
/// taking the hole's colour, which would show through the selection's own
/// transparent pixels when it is moved a little while blending. Nothing
/// where memory is too short for it, which would abort the program.
fn lift(ed: &mut Editor, rect: Rect, mask: Vec<bool>, name: &str, r: &mut Response) {
    if !ed.may_make(rect.w, rect.h, 0) {
        return;
    }
    ed.begin();
    let pixels = ed.doc.copy_rect(rect);
    let hole = hole_swatch(ed);
    let w = rect.w as usize;
    ed.doc.write_rows(rect, |y, row| {
        let at = (y - rect.y) as usize * w;
        let lifted = mask[at..at + w].iter().zip(&pixels[at..at + w]);
        for (x, (out, (&inside, &p))) in (rect.x..).zip(row.iter_mut().zip(lifted)) {
            if inside && visible(p) {
                *out = hole.at(x, y);
            }
        }
    });
    let image = Image { w: rect.w, h: rect.h, pixels: Arc::new(pixels), mask };
    let home = Some((rect.x, rect.y));
    ed.select.floating = Some(Floating { image: Arc::new(image), x: rect.x, y: rect.y, home });
    reshow(ed, r);
    record(ed, name, |_| false);
}

/// What a lifted selection leaves behind: the background colour, except
/// in a transparent document with Draw Opaque on, where the hole is
/// transparent (jspaint's `cut_out_background`; drawing transparent there
/// is how jspaint lets a hole keep the background colour).
fn hole_swatch(ed: &Editor) -> Swatch {
    if ed.transparent && ed.options.draw_opaque { Swatch::Color(0) } else { ed.colors.secondary }
}

/// The floating selection as shown, and as placed when put down, stamped
/// or smeared: its pixels inside its outline, except, drawn transparent,
/// those exactly of the secondary colour. With Blend Transparency on, and
/// away from where it was lifted ([`Floating::at_home`]), the pixels are laid over the image by their alpha and those with alpha 0
/// or 1 are dropped, as jspaint's `update_tool_transparent_mode` drops
/// them; off, every pixel replaces the image's, as a tool's write does,
/// so a pasted picture's transparent parts stay transparent.
fn shown(f: &Floating, (opaque, background, blend): (bool, u32, bool)) -> Layer {
    let img = &f.image;
    let mut cover = vec![false; img.pixels.len()];
    let w = img.w as usize;
    par::rows(&mut cover, w, |first, band| {
        let shown = img.pixels[first * w..].iter().zip(&img.mask[first * w..]);
        for (c, (&p, &m)) in band.iter_mut().zip(shown) {
            *c = m && (!blend || visible(p)) && (opaque || p != background);
        }
    });
    Layer::from_parts(f.rect(), Arc::clone(&img.pixels), cover).blended(blend)
}

/// Whether a selection shows pixel `p` at all: not with alpha 0 or 1.
fn visible(p: u32) -> bool {
    p >> 24 > 1
}

/// Rebuilds the shown layer from the floating selection, repainting what
/// either covers.
fn reshow(ed: &mut Editor, r: &mut Response) {
    let old = std::mem::take(&mut ed.select.layer);
    ed.touch(old.rect(), r);
    let key = shown_key(ed);
    if let Some(f) = &ed.select.floating {
        ed.select.layer = shown(f, key);
    }
    ed.select.shown_with = key;
    let rect = ed.select.layer.rect();
    ed.touch(rect, r);
}

fn move_to(ed: &mut Editor, x: i32, y: i32, r: &mut Response) {
    let Some(f) = &mut ed.select.floating else { return };
    if (f.x, f.y) == (x, y) {
        return;
    }
    f.x = x;
    f.y = y;
    // Leaving the place it was lifted from, or coming back to it.
    if ed.select.shown_with != shown_key(ed) {
        reshow(ed, r);
        return;
    }
    let old = ed.select.layer.rect();
    ed.select.layer.move_to(x, y);
    ed.touch(old, r);
    let new = ed.select.layer.rect();
    ed.touch(new, r);
}

/// Writes the shown selection into the document where it is; returns the
/// area written.
fn place(ed: &mut Editor) -> Rect {
    let layer = &ed.select.layer;
    let rect = layer.rect().intersect(&ed.doc.bounds());
    ed.doc.write_rows(rect, |y, row| layer.compose_row(y, rect.x, row));
    rect
}

/// Forgets the floating selection without writing it.
fn drop_floating(ed: &mut Editor, r: &mut Response) {
    ed.select.floating = None;
    reshow(ed, r);
    if is_select_tool(ed.tool) {
        ed.hover_cursor = None;
    }
    r.status = true;
}

/// Delete: the selection goes as the step "Clear Selection".
fn clear(ed: &mut Editor, r: &mut Response) {
    clear_as(ed, CLEAR, r);
}

/// The selection goes as the step `name`, as jspaint's `delete_selection`.
fn clear_as(ed: &mut Editor, name: &str, r: &mut Response) {
    ed.begin();
    drop_floating(ed, r);
    ed.commit(name);
}

/// Replaces the selection by its pixels stretched to `to`'s size, nearest
/// neighbour, at `to`'s position. Each stretch starts from the last one's
/// pixels, as jspaint's does.
fn stretch_to(ed: &mut Editor, to: Rect, r: &mut Response) {
    let Some(f) = &ed.select.floating else { return };
    let image = Arc::new(stretch(&f.image, to.w, to.h));
    ed.select.floating = Some(Floating { image, x: to.x, y: to.y, home: None });
    reshow(ed, r);
}

/// `+` and `-`: twice or half the size about the same centre, as
/// jspaint's `scale` rounds it.
fn scale(ed: &mut Editor, up: bool, r: &mut Response) {
    let Some(f) = &ed.select.floating else { return };
    let (w, h) = (f.image.w, f.image.h);
    let (nw, nh) = if up { (w * 2, h * 2) } else { ((w / 2).max(1), (h / 2).max(1)) };
    if (nw, nh) == (w, h) || !ed.may_make(nw, nh, i64::from(w) * i64::from(h)) {
        return;
    }
    let to = Rect::new(centred(f.x, w, nw), centred(f.y, h, nh), nw, nh);
    stretch_to(ed, to, r);
    record(ed, RESIZE, |_| false);
}

/// Where a selection at `pos`, `old` long, starts once `new` long about the
/// same centre: jspaint's `~~(centre - new_size / 2)`, which truncates
/// toward zero.
fn centred(pos: i32, old: i32, new: i32) -> i32 {
    ((2 * i64::from(pos) + i64::from(old) - i64::from(new)) / 2) as i32
}

// ---- The Image and Colors menus on the floating selection.

/// The floating selection's size.
pub(crate) fn size(ed: &Editor) -> Option<(i32, i32)> {
    ed.select.floating.as_ref().map(|f| (f.image.w, f.image.h))
}

/// The floating selection's own pixels and mask, whatever Draw Opaque
/// hides: what jspaint's Image menu changes (`source_canvas`).
pub(crate) fn raster(ed: &Editor) -> Option<Raster> {
    let f = ed.select.floating.as_ref()?;
    Some(Raster::new(f.image.w, f.image.h, f.image.pixels.to_vec(), Some(f.image.mask.clone())))
}

/// Puts `img` in place of the floating selection's image about the same
/// centre (jspaint's `replace_source_canvas`), as the soft step `name`.
pub(crate) fn replace(ed: &mut Editor, img: Raster, name: &str, r: &mut Response) {
    let Some(f) = &ed.select.floating else { return };
    let (x, y) = (centred(f.x, f.image.w, img.w), centred(f.y, f.image.h, img.h));
    let mask = img.mask.unwrap_or_else(|| vec![true; img.pixels.len()]);
    // The same outline still covers the hole exactly.
    let home = f.home.filter(|_| (img.w, img.h) == (f.image.w, f.image.h) && mask == f.image.mask);
    let image = Image { w: img.w, h: img.h, pixels: Arc::new(img.pixels), mask };
    ed.select.floating = Some(Floating { image: Arc::new(image), x, y, home });
    reshow(ed, r);
    record(ed, name, |_| false);
    r.status = true;
}

/// Edit > Cut's second half: the selection goes as the step "Cut".
pub(crate) fn cut(ed: &mut Editor, r: &mut Response) {
    if ed.select.floating.is_some() {
        clear_as(ed, CUT, r);
    }
}

/// jspaint's `detect_monochrome` on the floating selection's own pixels:
/// `None` without a selection, `Some(None)` when it has more than two
/// colours. Its own pixels rather than as shown, so that a recolour
/// reaches the pixels drawing transparent hides.
pub(crate) fn monochrome_info(ed: &Editor) -> Option<Option<Mono>> {
    let f = ed.select.floating.as_ref()?;
    Some(transform::monochrome_info(&f.image.pixels, Some(&f.image.mask)))
}

/// Black-and-white Edit Colors' recolour of the floating selection: the
/// colour `from` picks among the selection's colours becomes `to`.
pub(crate) fn recolor(ed: &mut Editor, from: &dyn Fn(&[u32]) -> u32, to: u32, r: &mut Response) {
    let Some(f) = &ed.select.floating else { return };
    let Some(info) = transform::monochrome_info(&f.image.pixels, Some(&f.image.mask)) else { return };
    let old = from(&info.colors);
    let mut img = Image::clone(&f.image);
    for (p, &m) in Arc::make_mut(&mut img.pixels).iter_mut().zip(&img.mask) {
        if m && *p == old {
            *p = to;
        }
    }
    let (x, y, home) = (f.x, f.y, f.home);
    ed.select.floating = Some(Floating { image: Arc::new(img), x, y, home });
    reshow(ed, r);
}

/// File > New and Open: the floating selection, the press and any drag go
/// without writing anything.
pub(crate) fn reset(ed: &mut Editor, r: &mut Response) {
    ed.select.action = Action::None;
    if ed.select.floating.is_some() {
        drop_floating(ed, r);
    }
}

fn crop(ed: &mut Editor, rect: Rect, r: &mut Response) {
    let meta = ed.snapshot();
    ed.history.apply(&mut ed.doc, ImageOp::Crop(rect), CROP, meta);
    r.view_changed = true;
    r.redraw_all = true;
    r.status = true;
}

/// Closes the open operation, opening one if none is, as a soft step
/// named `name`, folded into the current step when that has no redo
/// branch and its name `joins`: jspaint's `make_or_update_undoable`, which
/// makes one "Move Selection" of drags and nudges in a row.
fn record(ed: &mut Editor, name: &str, joins: impl Fn(&str) -> bool) {
    ed.begin();
    let meta = ed.snapshot();
    let current = ed.history.current();
    let id = if ed.history.children(current).is_empty() && joins(ed.history.name(current)) {
        ed.history.amend(&mut ed.doc, name, meta)
    } else {
        ed.history.commit(&mut ed.doc, name, meta)
    };
    ed.history.set_soft(id, true);
}

// ---- Geometry.

/// jspaint's `selectBox` rectangle from the press to the pointer, both
/// pixels included, clipped to the `w` x `h` image.
fn band(start: (i32, i32), p: (i32, i32), w: i32, h: i32) -> Rect {
    let x0 = start.0.min(p.0).max(0);
    let y0 = start.1.min(p.1).max(0);
    let x1 = (start.0.max(p.0) + 1).min(w);
    let y1 = (start.1.max(p.1) + 1).min(h);
    Rect::new(x0, y0, x1 - x0, y1 - y0)
}

/// The rectangle a handle dragged by `(dx, dy)` image pixels makes of
/// `from`, by jspaint's `Handles` rules: at least one pixel each way, and
/// a dragged left or top edge stops at the opposite one.
fn resized(from: Rect, handle: Handle, dx: i32, dy: i32) -> Rect {
    let axis = |pos: i32, len: i32, d: i32, side: usize| match side {
        0 => (pos + d, len - d),
        2 => (pos, len + d),
        _ => (pos, len),
    };
    let (gx, gy) = handle.grid();
    let (x, w) = axis(from.x, from.w, dx, gx);
    let (y, h) = axis(from.y, from.h, dy, gy);
    Rect::new(x.min(from.right()), y.min(from.bottom()), w.max(1), h.max(1))
}

fn inside(rect: Rect, p: Pointer) -> bool {
    p.x >= rect.x && p.y >= rect.y && p.x < rect.right() && p.y < rect.bottom()
}

/// The handle under the pointer, where [`handle_rects`] draws it.
fn handle_at(rect: Rect, view: &View, p: Pointer) -> Option<Handle> {
    handle_rects(rect, HandleKind::Selection, view)
        .into_iter()
        .find(|(_, h)| p.sx >= h.x && p.sy >= h.y && p.sx < h.right() && p.sy < h.bottom())
        .map(|(handle, _)| handle)
}

fn handle_cursor(h: Handle) -> Cursor {
    match h {
        Handle::TopLeft | Handle::BottomRight => Cursor::SizeNWSE,
        Handle::TopRight | Handle::BottomLeft => Cursor::SizeNESW,
        Handle::Left | Handle::Right => Cursor::SizeWE,
        Handle::Top | Handle::Bottom => Cursor::SizeNS,
    }
}

/// The first image pixel wholly in view at the view's top-left, as jspaint
/// pastes at the scroll position.
fn view_top_left(view: &View) -> (i32, i32) {
    let (ix, iy) = view.screen_to_image(0, 0);
    let (sx, sy) = view.image_to_screen(ix, iy);
    ((ix + i32::from(sx < 0)).max(0), (iy + i32::from(sy < 0)).max(0))
}

/// Which pixels of `bounds` the closed outline through `points` encloses,
/// row after row, by jspaint's rule: the points are pixel corners, and a
/// pixel is inside when its centre is, by the even-odd rule (jspaint
/// fills the outline with libtess's default odd winding and rasterises the
/// triangles by pixel centre). A centre exactly on the outline is inside
/// on the outline's left side and outside on its right, as a GPU's
/// top-left rule has it.
fn polygon_mask(points: &[(i32, i32)], bounds: Rect) -> Vec<bool> {
    let (w, h) = (bounds.w.max(0) as usize, bounds.h.max(0) as usize);
    let mut mask = vec![false; w * h];
    let n = points.len();
    let mut starts = Vec::new();
    for row in 0..h {
        let y = bounds.y + row as i32;
        starts.clear();
        for i in 0..n {
            let (mut a, mut b) = (points[i], points[(i + 1) % n]);
            if a.1 > b.1 {
                std::mem::swap(&mut a, &mut b);
            }
            // The scanline through the row's centres, y + 1/2, never meets
            // a corner, so an edge crosses it when it spans the row.
            if !(a.1 <= y && y < b.1) {
                continue;
            }
            // The crossing is at num / (2 dy); a pixel x has its centre at
            // or past it when (2x + 1) dy >= num.
            let dy = i64::from(b.1 - a.1);
            let num = 2 * dy * i64::from(a.0) + (2 * i64::from(y - a.1) + 1) * i64::from(b.0 - a.0);
            let first = -(-(num - dy)).div_euclid(2 * dy);
            starts.push(first.clamp(i64::from(bounds.x), i64::from(bounds.right())) as i32);
        }
        starts.sort_unstable();
        let out = &mut mask[row * w..(row + 1) * w];
        for &[a, b] in starts.as_chunks::<2>().0 {
            out[(a - bounds.x) as usize..(b - bounds.x) as usize].fill(true);
        }
    }
    mask
}

/// `img` resized to `w` x `h` by nearest neighbour: each new pixel takes
/// the old pixel under its centre, as a browser's unsmoothed `drawImage`
/// does.
fn stretch(img: &Image, w: i32, h: i32) -> Image {
    let pick = |i: i32, new: i32, old: i32| ((2 * i64::from(i) + 1) * i64::from(old) / (2 * i64::from(new))) as usize;
    let xs: Vec<usize> = (0..w).map(|i| pick(i, w, img.w)).collect();
    let (row, n) = (w as usize, (w * h) as usize);
    let (mut pixels, mut mask) = (vec![0; n], vec![false; n]);
    par::rows2(&mut pixels, row, &mut mask, row, |first, px, inside| {
        for (j, (px, inside)) in px.chunks_exact_mut(row).zip(inside.chunks_exact_mut(row)).enumerate() {
            let from = pick((first + j) as i32, h, img.h) * img.w as usize;
            for ((p, m), &x) in px.iter_mut().zip(inside).zip(&xs) {
                (*p, *m) = (img.pixels[from + x], img.mask[from + x]);
            }
        }
    });
    Image { w, h, pixels: Arc::new(pixels), mask }
}

#[cfg(test)]
mod tests {
    use super::super::testing::Rig;
    use super::super::text::CellText;
    use super::super::*;
    use super::{Action, polygon_mask, resized};
    use crate::render::handle_rects;
    use crate::{Document, Rect};

    const WHITE: u32 = 0xFFFF_FFFF;
    const BLACK: u32 = 0xFF00_0000;
    const RED: u32 = 0xFFFF_0000;
    const LEFT: Button = Button::Left;
    const RIGHT: Button = Button::Right;
    const CTRL: Mods = Mods { shift: false, ctrl: true, alt: false };
    const SHIFT: Mods = Mods { shift: true, ctrl: false, alt: false };

    /// A distinct opaque colour for each pixel, never white.
    fn px(x: i32, y: i32) -> u32 {
        0xFF00_0000 | ((y as u32) << 12) | x as u32
    }

    /// A `w` x `h` image of `px`, the history starting there.
    fn numbered(w: u32, h: u32) -> Rig {
        let mut doc = Document::new(w, h, 0);
        for y in 0..h as i32 {
            for x in 0..w as i32 {
                doc.put(x, y, px(x, y));
            }
        }
        let mut t = Rig::new(w, h);
        t.ed = Editor::new(doc, Box::new(CellText));
        t
    }

    /// The marks but the canvas's handles, which show unless a
    /// rectangle is being dragged out or a selection floats.
    fn own_marks(t: &Rig) -> Vec<Mark> {
        t.ed.marks().iter().filter(|m| !matches!(m, Mark::Handles { kind: HandleKind::Canvas, .. })).cloned().collect()
    }

    fn floating(t: &Rig) -> Option<Rect> {
        t.ed.select.floating.as_ref().map(|f| f.rect())
    }

    fn name(t: &Rig) -> &str {
        t.ed.history().name(t.ed.history().current())
    }

    fn soft(t: &Rig) -> bool {
        t.ed.history().is_soft(t.ed.history().current())
    }

    fn names(t: &Rig) -> Vec<String> {
        let h = t.ed.history();
        h.ids().map(|id| h.name(id).to_string()).collect()
    }

    fn key(t: &mut Rig, k: Key) -> Option<Response> {
        t.ed.key(&mut t.view, k, Mods::default())
    }

    /// Selects from corner pixel `a` to corner pixel `b` with Select.
    fn select(t: &mut Rig, a: (i32, i32), b: (i32, i32)) {
        let _ = t.ed.select_tool(ToolId::Select);
        t.drag(&[a, b], LEFT);
    }

    /// The image as shown over `rect` equals `f(x, y)` everywhere in it.
    fn shows(t: &Rig, rect: Rect, f: impl Fn(i32, i32) -> u32) {
        for y in rect.y..rect.bottom() {
            for x in rect.x..rect.right() {
                assert_eq!(t.shown(x, y), f(x, y), "shown at ({x},{y})");
            }
        }
    }

    /// The centre of `handle` around `rect` on screen.
    fn handle_point(t: &Rig, rect: Rect, handle: Handle) -> (i32, i32) {
        let (_, r) =
            handle_rects(rect, HandleKind::Selection, &t.view).into_iter().find(|(h, _)| *h == handle).unwrap();
        (r.x + r.w / 2, r.y + r.h / 2)
    }

    #[test]
    fn select_lifts_the_rectangle_and_leaves_the_hole() {
        let mut t = numbered(20, 20);
        let _ = t.ed.select_tool(ToolId::Select);
        let _ = t.down(3, 4, LEFT);
        assert_eq!(t.ed.status_size(), Some((1, 1)));
        assert!(t.ed.marks().is_empty(), "the rectangle shows once the pointer moves");
        let _ = t.move_to(8, 9);
        let rect = Rect::new(3, 4, 6, 6);
        assert_eq!(t.ed.status_size(), Some((6, 6)));
        assert_eq!(t.ed.marks(), &[Mark::Outline { rect, style: MarkStyle::Dashed }]);
        let _ = t.up(8, 9, LEFT);
        assert_eq!(floating(&t), Some(rect));
        assert_eq!((name(&t), soft(&t)), ("Select", true));
        // The hole is in the document, the pixels float over it.
        for y in 4..10 {
            for x in 3..9 {
                assert_eq!(t.px(x, y), WHITE);
            }
        }
        shows(&t, Rect::new(0, 0, 20, 20), px);
        assert_eq!(
            t.ed.marks(),
            &[Mark::Outline { rect, style: MarkStyle::Dashed }, Mark::Handles { rect, kind: HandleKind::Selection }]
        );
        assert_eq!(t.ed.status_size(), Some((6, 6)));
        assert!(t.ed.has_selection());
    }

    #[test]
    fn the_rectangle_is_clipped_to_the_image_and_needs_two_pixels_each_way() {
        let mut t = numbered(20, 20);
        select(&mut t, (5, 5), (-10, -3));
        assert_eq!(floating(&t), Some(Rect::new(0, 0, 6, 6)));
        let _ = key(&mut t, Key::Enter);
        select(&mut t, (15, 16), (40, 30));
        assert_eq!(floating(&t), Some(Rect::new(15, 16, 5, 4)));
        let _ = key(&mut t, Key::Enter);
        let before = t.ed.history().node_count();
        // A click, and a rectangle one pixel wide, make nothing.
        select(&mut t, (3, 3), (3, 3));
        select(&mut t, (3, 3), (3, 8));
        assert_eq!(floating(&t), None);
        assert_eq!(t.ed.history().node_count(), before);
    }

    #[test]
    fn free_form_select_lifts_what_the_outline_encloses() {
        let mut t = numbered(20, 20);
        let _ = t.ed.select_tool(ToolId::FreeFormSelect);
        let _ = t.down(2, 2, LEFT);
        let _ = t.move_to(8, 2);
        let trail = Mark::Path { points: vec![(2, 2), (8, 2)], closed: false, style: MarkStyle::Invert };
        assert_eq!(own_marks(&t), [trail]);
        let _ = t.move_to(8, 6);
        assert_eq!(t.ed.status_size(), Some((6, 4)));
        let _ = t.move_to(2, 6);
        let _ = t.up(2, 6, LEFT);
        // The outline's corners are pixel corners: it encloses 6 x 4 pixels.
        let rect = Rect::new(2, 2, 6, 4);
        assert_eq!(floating(&t), Some(rect));
        assert_eq!((name(&t), soft(&t)), ("Free-Form Select", true));
        let ink: usize =
            (0..20).flat_map(|y| (0..20).map(move |x| (x, y))).filter(|&(x, y)| t.px(x, y) == WHITE).count();
        assert_eq!(ink, 24);
        shows(&t, Rect::new(0, 0, 20, 20), px);
    }

    #[test]
    fn free_form_takes_the_pixels_whose_centres_are_inside() {
        let mut t = numbered(20, 20);
        let _ = t.ed.select_tool(ToolId::FreeFormSelect);
        t.drag(&[(0, 0), (8, 0), (0, 8)], LEFT);
        assert_eq!(floating(&t), Some(Rect::new(0, 0, 8, 8)));
        let layer = t.ed.selection_layer().unwrap();
        for y in 0..8 {
            for x in 0..8 {
                // Centres on the slanted edge, x + y = 7, are on its right.
                let inside = x + y < 7;
                assert_eq!(layer.get(x, y).is_some(), inside, "({x},{y})");
                assert_eq!(t.px(x, y) == WHITE, inside, "({x},{y})");
            }
        }
        // The same edge on the outline's left side takes them.
        let m = polygon_mask(&[(8, 0), (8, 8), (0, 8)], Rect::new(0, 0, 8, 8));
        for (i, &v) in m.iter().enumerate() {
            let (x, y) = ((i % 8) as i32, (i / 8) as i32);
            assert_eq!(v, x + y >= 7, "({x},{y})");
        }
        // Even-odd: an outline that goes round twice encloses nothing, so
        // no selection is made.
        let _ = key(&mut t, Key::Enter);
        let before = t.ed.history().node_count();
        t.drag(&[(10, 10), (14, 10), (14, 14), (10, 14), (10, 10), (14, 10), (14, 14), (10, 14)], LEFT);
        assert_eq!(floating(&t), None);
        assert_eq!(t.ed.history().node_count(), before);
    }

    #[test]
    fn dragging_inside_moves_it_and_drags_in_a_row_are_one_step() {
        let mut t = numbered(30, 30);
        select(&mut t, (2, 2), (5, 5));
        let select_step = t.ed.history().current();
        let _ = t.move_to(3, 3);
        assert_eq!(t.ed.cursor(), Cursor::Move);
        let _ = t.move_to(20, 20);
        assert_eq!(t.ed.cursor(), Cursor::Cross);
        t.drag(&[(3, 3), (8, 5), (13, 8)], LEFT);
        assert_eq!(floating(&t), Some(Rect::new(12, 7, 4, 4)));
        assert_eq!((name(&t), soft(&t)), ("Move Selection", true));
        // Floating, not written: the document under it is unchanged.
        assert_eq!(t.px(12, 7), px(12, 7));
        assert_eq!(t.shown(12, 7), px(2, 2));
        assert_eq!(t.px(2, 2), WHITE);
        assert_eq!(t.ed.cursor(), Cursor::Move);
        t.drag(&[(13, 8), (14, 8)], LEFT);
        assert_eq!(floating(&t), Some(Rect::new(13, 7, 4, 4)));
        assert_eq!(t.ed.history().parent(t.ed.history().current()), Some(select_step), "one Move Selection");
        // It goes off the image until it no longer overlaps it.
        t.drag(&[(14, 8), (-100, -100)], LEFT);
        assert_eq!(floating(&t), Some(Rect::new(-4, -4, 4, 4)));
    }

    #[test]
    fn ctrl_drag_leaves_a_copy() {
        let mut t = numbered(30, 30);
        select(&mut t, (2, 2), (5, 5));
        let _ = t.down_with(3, 3, LEFT, CTRL);
        assert_eq!((name(&t), soft(&t)), ("Stamp Selection", true));
        let _ = t.move_to(13, 3);
        let _ = t.up(13, 3, LEFT);
        assert_eq!(floating(&t), Some(Rect::new(12, 2, 4, 4)));
        shows(&t, Rect::new(2, 2, 4, 4), px);
        for y in 2..6 {
            for x in 2..6 {
                assert_eq!(t.px(x, y), px(x, y), "the copy is in the document");
                assert_eq!(t.shown(x + 10, y), px(x, y));
            }
        }
        assert_eq!(name(&t), "Move Selection");
        let parent = t.ed.history().parent(t.ed.history().current()).unwrap();
        assert_eq!(t.ed.history().name(parent), "Stamp Selection");
    }

    #[test]
    fn shift_makes_the_selection_square() {
        let mut t = numbered(30, 30);
        let _ = t.ed.select_tool(ToolId::Select);
        let _ = t.down_with(2, 2, LEFT, SHIFT);
        let _ = t.move_with(12, 6, SHIFT);
        let _ = t.up_with(12, 6, LEFT, SHIFT);
        assert_eq!(floating(&t), Some(Rect::new(2, 2, 5, 5)));
    }

    #[test]
    fn shift_drag_smears() {
        let mut t = numbered(30, 30);
        select(&mut t, (2, 2), (5, 5));
        let select_step = t.ed.history().current();
        let _ = t.down_with(3, 3, LEFT, SHIFT);
        let _ = t.move_with(5, 3, SHIFT);
        let _ = t.move_with(7, 3, SHIFT);
        let _ = t.up_with(7, 3, LEFT, SHIFT);
        assert_eq!(floating(&t), Some(Rect::new(6, 2, 4, 4)));
        // Copies at x = 2, 4 and 6, each over the one before.
        for y in 2..6 {
            assert_eq!(t.px(2, y), px(2, y));
            assert_eq!(t.px(3, y), px(3, y));
            assert_eq!(t.px(4, y), px(2, y));
            assert_eq!(t.px(5, y), px(3, y));
            for x in 6..10 {
                assert_eq!(t.px(x, y), px(x - 4, y));
            }
        }
        assert_eq!((name(&t), soft(&t)), ("Smear Selection", true));
        assert_eq!(t.ed.history().parent(t.ed.history().current()), Some(select_step), "the stamp became the smear");
    }

    #[test]
    fn each_handle_stretches_with_its_cursor() {
        let from = Rect::new(10, 10, 4, 4);
        let cases = [
            (Handle::TopLeft, (-2, -3), Rect::new(8, 7, 6, 7), Cursor::SizeNWSE),
            (Handle::Top, (-2, -3), Rect::new(10, 7, 4, 7), Cursor::SizeNS),
            (Handle::TopRight, (2, -3), Rect::new(10, 7, 6, 7), Cursor::SizeNESW),
            (Handle::Left, (-2, -3), Rect::new(8, 10, 6, 4), Cursor::SizeWE),
            (Handle::Right, (2, 3), Rect::new(10, 10, 6, 4), Cursor::SizeWE),
            (Handle::BottomLeft, (-2, 3), Rect::new(8, 10, 6, 7), Cursor::SizeNESW),
            (Handle::Bottom, (2, 3), Rect::new(10, 10, 4, 7), Cursor::SizeNS),
            (Handle::BottomRight, (2, 3), Rect::new(10, 10, 6, 7), Cursor::SizeNWSE),
        ];
        for (handle, (dx, dy), want, cursor) in cases {
            let mut t = numbered(30, 30);
            select(&mut t, (10, 10), (13, 13));
            let (sx, sy) = handle_point(&t, from, handle);
            let _ = t.move_to(sx, sy);
            assert_eq!(t.ed.cursor(), cursor, "{handle:?}");
            let r = t.down(sx, sy, LEFT);
            assert_eq!(r.capture, Some(true), "{handle:?}");
            let _ = t.move_to(sx + dx, sy + dy);
            assert!(t.ed.marks().contains(&Mark::Outline { rect: want, style: MarkStyle::Invert }), "{handle:?}");
            assert_eq!(t.ed.status_size(), Some((want.w, want.h)));
            assert_eq!(floating(&t), Some(from), "stretched on release");
            let _ = t.up(sx + dx, sy + dy, LEFT);
            assert_eq!(floating(&t), Some(want), "{handle:?}");
            assert_eq!((name(&t), soft(&t)), ("Resize Selection", true));
            // Nearest neighbour: each pixel takes the one under its centre.
            shows(&t, want, |x, y| {
                let pick = |i: i32, new: i32| 10 + (2 * i + 1) * 4 / (2 * new);
                px(pick(x - want.x, want.w), pick(y - want.y, want.h))
            });
        }
        // A left or top edge dragged past the opposite one stops there.
        assert_eq!(resized(from, Handle::TopLeft, 10, 10), Rect::new(14, 14, 1, 1));
    }

    #[test]
    fn handles_are_grabbed_where_drawn_at_any_zoom() {
        let mut t = numbered(30, 30);
        select(&mut t, (10, 10), (13, 13));
        t.view.zoom_pct = 400;
        let (sx, sy) = handle_point(&t, Rect::new(10, 10, 4, 4), Handle::BottomRight);
        // 8 screen pixels at 400% are 2 image pixels.
        t.drag(&[(sx, sy), (sx + 8, sy + 8)], LEFT);
        assert_eq!(floating(&t), Some(Rect::new(10, 10, 6, 6)));
        // The right button on a handle does nothing.
        let (sx, sy) = handle_point(&t, Rect::new(10, 10, 6, 6), Handle::Right);
        let r = t.down(sx, sy, RIGHT);
        assert_eq!(r.capture, None);
        let _ = t.move_to(sx + 40, sy);
        let _ = t.up(sx + 40, sy, RIGHT);
        assert_eq!(floating(&t), Some(Rect::new(10, 10, 6, 6)));
    }

    #[test]
    fn arrows_nudge_by_a_pixel_as_one_step() {
        let mut t = numbered(20, 20);
        select(&mut t, (2, 2), (5, 5));
        let select_step = t.ed.history().current();
        assert!(key(&mut t, Key::Right).is_some());
        let _ = key(&mut t, Key::Right);
        let _ = key(&mut t, Key::Down);
        let _ = key(&mut t, Key::Up);
        let _ = key(&mut t, Key::Down);
        let _ = key(&mut t, Key::Left);
        assert_eq!(floating(&t), Some(Rect::new(3, 3, 4, 4)));
        assert_eq!((name(&t), soft(&t)), ("Move Selection", true));
        assert_eq!(t.ed.history().parent(t.ed.history().current()), Some(select_step));
        assert_eq!(t.shown(3, 3), px(2, 2));
    }

    #[test]
    fn delete_clears_it_and_leaves_the_hole() {
        let mut t = numbered(20, 20);
        select(&mut t, (2, 2), (5, 5));
        assert!(t.ed.key(&mut t.view, Key::Delete, SHIFT).is_none(), "Shift+Delete is Cut, the app's");
        assert!(key(&mut t, Key::Delete).is_some());
        assert_eq!(floating(&t), None);
        assert_eq!((name(&t), soft(&t)), ("Clear Selection", false));
        shows(&t, Rect::new(2, 2, 4, 4), |_, _| WHITE);
        assert!(own_marks(&t).is_empty());
        // Undo passes over the soft Select back to before it.
        let _ = t.ed.undo();
        shows(&t, Rect::new(0, 0, 20, 20), px);
        assert_eq!(floating(&t), None);
        let _ = t.ed.redo();
        assert_eq!(name(&t), "Clear Selection");
        shows(&t, Rect::new(2, 2, 4, 4), |_, _| WHITE);
        // Backspace too, and the menu's command.
        select(&mut t, (8, 8), (9, 9));
        assert!(key(&mut t, Key::Backspace).is_some());
        assert_eq!(floating(&t), None);
        select(&mut t, (8, 8), (9, 9));
        let _ = t.ed.clear_selection();
        assert_eq!((floating(&t), name(&t)), (None, "Clear Selection"));
        // Without a selection the keys are the app's.
        assert!(key(&mut t, Key::Delete).is_none());
    }

    #[test]
    fn plus_and_minus_double_and_halve_about_the_centre() {
        let mut t = numbered(30, 30);
        select(&mut t, (4, 4), (7, 7));
        assert!(key(&mut t, Key::Plus).is_some());
        assert_eq!(floating(&t), Some(Rect::new(2, 2, 8, 8)));
        assert_eq!((name(&t), soft(&t)), ("Resize Selection", true));
        shows(&t, Rect::new(2, 2, 8, 8), |x, y| px(4 + (x - 2) / 2, 4 + (y - 2) / 2));
        let _ = key(&mut t, Key::Minus);
        assert_eq!(floating(&t), Some(Rect::new(4, 4, 4, 4)));
        shows(&t, Rect::new(4, 4, 4, 4), px);
        // Halving rounds the size down, at least one pixel, and the
        // position toward zero.
        let _ = key(&mut t, Key::Enter);
        select(&mut t, (20, 20), (22, 22));
        let _ = key(&mut t, Key::Minus);
        assert_eq!(floating(&t), Some(Rect::new(21, 21, 1, 1)));
        let steps = t.ed.history().node_count();
        let _ = key(&mut t, Key::Minus);
        assert_eq!(floating(&t), Some(Rect::new(21, 21, 1, 1)));
        assert_eq!(t.ed.history().node_count(), steps, "nothing to halve, no step");
    }

    #[test]
    fn ctrl_select_crops() {
        let mut t = numbered(20, 20);
        let _ = t.ed.select_tool(ToolId::Select);
        let _ = t.down(3, 4, LEFT);
        let _ = t.move_to(8, 9);
        let r = t.up_with(8, 9, LEFT, CTRL);
        assert!(r.view_changed && r.redraw_all);
        assert_eq!((t.ed.doc().width(), t.ed.doc().height()), (6, 6));
        shows(&t, Rect::new(0, 0, 6, 6), |x, y| px(x + 3, y + 4));
        assert_eq!((name(&t), soft(&t)), ("Crop", false));
        assert_eq!(floating(&t), None);
        let r = t.ed.undo();
        assert!(r.view_changed);
        assert_eq!((t.ed.doc().width(), t.ed.doc().height()), (20, 20));
        shows(&t, Rect::new(0, 0, 20, 20), px);
        let _ = t.ed.redo();
        assert_eq!((t.ed.doc().width(), t.ed.doc().height()), (6, 6));
        // A Ctrl+click crops nothing; Free-Form Select never crops.
        let _ = t.down(1, 1, LEFT);
        let _ = t.up_with(1, 1, LEFT, CTRL);
        assert_eq!(t.ed.doc().width(), 6);
        let _ = t.ed.select_tool(ToolId::FreeFormSelect);
        let _ = t.down(0, 0, LEFT);
        let _ = t.move_to(4, 0);
        let _ = t.move_to(4, 4);
        let _ = t.up_with(4, 4, LEFT, CTRL);
        assert_eq!(t.ed.doc().width(), 6);
        assert_eq!(name(&t), "Free-Form Select");
    }

    #[test]
    fn crop_to_selection_puts_it_down_and_keeps_its_rectangle() {
        let mut t = numbered(20, 20);
        let before = t.ed.history().node_count();
        let _ = t.ed.crop_to_selection();
        assert_eq!(t.ed.history().node_count(), before, "nothing without a selection");
        select(&mut t, (2, 2), (5, 5));
        t.drag(&[(3, 3), (11, 4)], LEFT);
        let r = t.ed.crop_to_selection();
        assert!(r.view_changed);
        assert_eq!((t.ed.doc().width(), t.ed.doc().height()), (4, 4));
        shows(&t, Rect::new(0, 0, 4, 4), |x, y| px(x + 2, y + 2));
        assert_eq!(name(&t), "Crop");
        let parent = t.ed.history().parent(t.ed.history().current()).unwrap();
        assert_eq!(t.ed.history().name(parent), "Deselect");
        // Partly off the image: what is on it.
        select(&mut t, (0, 0), (2, 2));
        t.drag(&[(1, 1), (3, 3)], LEFT);
        let _ = t.ed.crop_to_selection();
        assert_eq!((t.ed.doc().width(), t.ed.doc().height()), (2, 2));
        shows(&t, Rect::new(0, 0, 2, 2), |x, y| px(x + 2, y + 2));
    }

    #[test]
    fn drawn_transparent_the_secondary_colour_does_not_show_or_get_placed() {
        let mut doc = Document::new(20, 20, WHITE);
        doc.put(3, 3, BLACK);
        doc.fill_rect(Rect::new(10, 10, 4, 4), RED);
        let mut t = Rig::new(20, 20);
        t.ed = Editor::new(doc, Box::new(CellText));
        select(&mut t, (2, 2), (5, 5));
        let r = t.ed.set_options(Options { draw_opaque: false, ..t.ed.options() });
        assert!(r.dirty.is_some_and(|d| d.intersect(&Rect::new(2, 2, 4, 4)) == Rect::new(2, 2, 4, 4)));
        let layer = t.ed.selection_layer().unwrap();
        assert_eq!((layer.get(2, 2), layer.get(3, 3)), (None, Some(BLACK)));
        t.drag(&[(3, 3), (11, 11)], LEFT);
        assert_eq!(floating(&t), Some(Rect::new(10, 10, 4, 4)));
        assert_eq!((t.shown(10, 10), t.shown(11, 11)), (RED, BLACK));
        // A new secondary colour shows through instead.
        let colors = t.ed.colors();
        let _ = t.ed.set_colors(Colors { secondary: Swatch::Color(BLACK), ..colors });
        assert_eq!((t.shown(10, 10), t.shown(11, 11)), (WHITE, RED));
        let _ = t.ed.set_colors(colors);
        let _ = key(&mut t, Key::Enter);
        assert_eq!((t.px(10, 10), t.px(11, 11)), (RED, BLACK));
        // Opaque again, the white is placed too.
        let _ = t.ed.set_options(Options { draw_opaque: true, ..t.ed.options() });
        select(&mut t, (10, 10), (13, 13));
        t.drag(&[(11, 11), (3, 3)], LEFT);
        let _ = key(&mut t, Key::Enter);
        assert_eq!((t.px(2, 2), t.px(3, 3), t.px(4, 4)), (RED, BLACK, RED));
    }

    #[test]
    fn the_hole_in_a_transparent_document() {
        let mut t = numbered(20, 20);
        let _ = t.ed.set_transparent(true);
        select(&mut t, (2, 2), (5, 5));
        assert_eq!(t.px(3, 3), 0, "opaque: the hole is transparent");
        // A selection over part of that hole carries its transparent
        // pixels and puts them down with the rest.
        t.drag(&[(3, 3), (13, 3)], LEFT);
        select(&mut t, (0, 2), (3, 5));
        assert_eq!(t.ed.selection_layer().unwrap().get(2, 3), Some(0));
        t.drag(&[(1, 3), (1, 13)], LEFT);
        let _ = key(&mut t, Key::Enter);
        assert_eq!(t.px(2, 13), 0, "the transparent part replaced what was there");
        assert_eq!(t.px(0, 13), px(0, 3));
        // Blending, they are neither shown nor placed once moved.
        let _ = t.ed.set_options(Options { blend: true, ..t.ed.options() });
        select(&mut t, (0, 12), (3, 15));
        assert_eq!(t.ed.selection_layer().unwrap().get(2, 13), Some(0), "still on its hole");
        t.drag(&[(1, 13), (11, 13)], LEFT);
        assert_eq!(t.ed.selection_layer().unwrap().get(12, 13), None);
        let _ = key(&mut t, Key::Enter);
        assert_eq!(t.px(12, 13), px(12, 13), "the transparent part left the document as it was");
        assert_eq!(t.px(10, 13), px(0, 3));
        let _ = t.ed.set_options(Options { blend: false, ..t.ed.options() });
        // Drawn transparent, jspaint fills the hole with the background
        // colour even here.
        let _ = t.ed.set_options(Options { draw_opaque: false, ..t.ed.options() });
        select(&mut t, (15, 15), (16, 16));
        assert_eq!(t.px(15, 15), WHITE);
    }

    #[test]
    fn each_way_of_putting_it_down() {
        let put_down = |t: &Rig, at: Rect| {
            assert_eq!(floating(t), None);
            assert_eq!(name(t), "Deselect");
            assert!(!soft(t));
            shows(t, at, |x, y| px(x - at.x + 2, y - at.y + 2));
            for y in at.y..at.bottom() {
                for x in at.x..at.right() {
                    assert_eq!(t.px(x, y), px(x - at.x + 2, y - at.y + 2), "written at ({x},{y})");
                }
            }
        };
        let moved = |t: &mut Rig| {
            select(t, (2, 2), (5, 5));
            t.drag(&[(3, 3), (11, 3)], LEFT);
        };
        let at = Rect::new(10, 2, 4, 4);
        // A press outside it, on the image or around it.
        let mut t = numbered(30, 30);
        moved(&mut t);
        let _ = t.down(20, 20, LEFT);
        let _ = t.up(20, 20, LEFT);
        put_down(&t, at);
        let mut t = numbered(30, 30);
        moved(&mut t);
        let _ = t.down(40, 40, RIGHT);
        put_down(&t, at);
        // Another tool.
        let mut t = numbered(30, 30);
        moved(&mut t);
        let _ = t.ed.select_tool(ToolId::Pencil);
        put_down(&t, at);
        // Enter, Esc, and anything that needs the image whole.
        for k in [Key::Enter, Key::Escape] {
            let mut t = numbered(30, 30);
            moved(&mut t);
            assert!(key(&mut t, k).is_some());
            put_down(&t, at);
        }
        let mut t = numbered(30, 30);
        moved(&mut t);
        let _ = t.ed.commit_pending();
        put_down(&t, at);
    }

    #[test]
    fn pick_color_and_the_magnifier_leave_it_floating() {
        let mut t = numbered(30, 30);
        select(&mut t, (2, 2), (5, 5));
        t.drag(&[(3, 3), (11, 3)], LEFT);
        let steps = t.ed.history().node_count();
        let _ = t.ed.select_tool(ToolId::PickColor);
        assert_eq!(floating(&t), Some(Rect::new(10, 2, 4, 4)));
        // The press picks what is shown, the selection's pixel.
        let _ = t.down(11, 3, LEFT);
        assert_eq!(t.ed.picked_color(), Some(px(3, 3)));
        let _ = t.up(11, 3, LEFT);
        assert_eq!(t.ed.tool(), ToolId::Select);
        assert_eq!(floating(&t), Some(Rect::new(10, 2, 4, 4)));
        let _ = t.ed.select_tool(ToolId::Magnifier);
        t.drag(&[(11, 3)], LEFT);
        assert_eq!(t.ed.tool(), ToolId::Select);
        assert_eq!(floating(&t), Some(Rect::new(10, 2, 4, 4)));
        assert_eq!(t.ed.history().node_count(), steps);
    }

    #[test]
    fn undo_drops_it_and_redo_brings_it_back_floating() {
        let mut t = numbered(30, 30);
        select(&mut t, (2, 2), (5, 5));
        t.drag(&[(3, 3), (11, 3)], LEFT);
        let _ = t.ed.undo();
        assert_eq!(floating(&t), None);
        shows(&t, Rect::new(0, 0, 30, 30), px);
        assert!(!names(&t).iter().any(|n| n == "Deselect"), "undo made no step");
        let r = t.ed.redo();
        assert!(r.redraw_all);
        assert_eq!(floating(&t), Some(Rect::new(10, 2, 4, 4)));
        assert_eq!(name(&t), "Move Selection");
        assert_eq!(t.px(3, 3), WHITE, "the hole is back");
        assert_eq!(t.shown(11, 3), px(3, 3));
        // The History window can reach the soft Select step itself.
        let step = t.ed.history().parent(t.ed.history().current()).unwrap();
        let m = t.ed.history.go_to(&mut t.ed.doc, step).unwrap();
        let _ = t.ed.after_move(m);
        assert_eq!(floating(&t), Some(Rect::new(2, 2, 4, 4)));
        // A step that put it down comes back put down.
        let mut t = numbered(30, 30);
        select(&mut t, (2, 2), (5, 5));
        t.drag(&[(3, 3), (11, 3)], LEFT);
        let _ = key(&mut t, Key::Enter);
        let _ = t.ed.undo();
        shows(&t, Rect::new(0, 0, 30, 30), px);
        let _ = t.ed.redo();
        assert_eq!((floating(&t), name(&t)), (None, "Deselect"));
        assert_eq!(t.px(11, 3), px(3, 3));
        // With nothing to redo, Repeat puts it down.
        select(&mut t, (20, 20), (22, 22));
        let _ = t.ed.redo();
        assert_eq!((floating(&t), name(&t)), (None, "Deselect"));
    }

    #[test]
    fn undo_and_redo_of_each_step() {
        // (what to do after selecting, the step, where it floats after redo)
        type Step = fn(&mut Rig);
        let cases: [(Step, &str, Option<Rect>); 5] = [
            (|_| {}, "Select", Some(Rect::new(2, 2, 4, 4))),
            (|t| t.drag(&[(3, 3), (11, 3)], LEFT), "Move Selection", Some(Rect::new(10, 2, 4, 4))),
            (
                |t| {
                    let _ = t.down_with(3, 3, LEFT, CTRL);
                    let _ = t.up(3, 3, LEFT);
                },
                "Stamp Selection",
                Some(Rect::new(2, 2, 4, 4)),
            ),
            (
                |t| {
                    let _ = t.ed.key(&mut t.view, Key::Plus, Mods::default());
                },
                "Resize Selection",
                Some(Rect::new(0, 0, 8, 8)),
            ),
            (
                |t| {
                    let _ = t.ed.key(&mut t.view, Key::Delete, Mods::default());
                },
                "Clear Selection",
                None,
            ),
        ];
        for (step, want, at) in cases {
            let mut t = numbered(30, 30);
            select(&mut t, (2, 2), (5, 5));
            step(&mut t);
            assert_eq!(name(&t), want);
            let after: Vec<u32> = t.ed.doc().pixels().to_vec();
            let _ = t.ed.undo();
            assert_eq!(floating(&t), None, "{want}");
            shows(&t, Rect::new(0, 0, 30, 30), px);
            let _ = t.ed.redo();
            assert_eq!((name(&t), floating(&t)), (want, at));
            assert_eq!(t.ed.doc().pixels(), &after[..], "{want}");
        }
        // Free-Form Select, Select All and Paste.
        let mut t = numbered(30, 30);
        let _ = t.ed.select_tool(ToolId::FreeFormSelect);
        t.drag(&[(2, 2), (6, 2), (6, 6), (2, 6)], LEFT);
        let _ = t.ed.undo();
        let _ = t.ed.select_tool(ToolId::Pencil);
        let _ = t.ed.redo();
        assert_eq!((name(&t), floating(&t)), ("Free-Form Select", Some(Rect::new(2, 2, 4, 4))));
        assert_eq!(t.ed.tool(), ToolId::FreeFormSelect, "chosen by the step's name");
        let mut t = numbered(10, 10);
        let _ = t.ed.select_all();
        assert_eq!((name(&t), soft(&t), floating(&t)), ("Select All", true, Some(Rect::new(0, 0, 10, 10))));
        let _ = t.ed.undo();
        assert_eq!(floating(&t), None);
        let _ = t.ed.redo();
        assert_eq!(floating(&t), Some(Rect::new(0, 0, 10, 10)));
        let view = t.view;
        let _ = t.ed.paste(&view, 2, 1, vec![RED, BLACK]);
        assert_eq!((name(&t), floating(&t)), ("Paste", Some(Rect::new(0, 0, 2, 1))));
        let _ = t.ed.undo();
        assert_eq!(floating(&t), None);
        let _ = t.ed.redo();
        assert_eq!((t.shown(0, 0), t.shown(1, 0)), (RED, BLACK));
    }

    #[test]
    fn another_tool_grabs_a_selection_it_did_not_make() {
        let mut t = numbered(30, 30);
        let _ = t.ed.select_tool(ToolId::FreeFormSelect);
        t.drag(&[(2, 2), (8, 2), (2, 8)], LEFT);
        t.drag(&[(3, 3), (13, 3)], LEFT);
        let _ = t.ed.undo();
        let _ = t.ed.redo();
        // jspaint chooses Select for any step but "Free-Form Select".
        assert_eq!(t.ed.tool(), ToolId::Select);
        assert_eq!(floating(&t), Some(Rect::new(12, 2, 6, 6)));
        t.drag(&[(13, 3), (13, 13)], LEFT);
        assert_eq!(floating(&t), Some(Rect::new(12, 12, 6, 6)));
        let layer = t.ed.selection_layer().unwrap();
        assert_eq!((layer.get(12, 12), layer.get(17, 17)), (Some(px(2, 2)), None), "still free-form");
    }

    #[test]
    fn the_other_button_cancels_mid_drag() {
        // The rectangle and the trail.
        for tool in [ToolId::Select, ToolId::FreeFormSelect] {
            let mut t = numbered(20, 20);
            let _ = t.ed.select_tool(tool);
            let _ = t.down(2, 2, LEFT);
            let _ = t.move_to(6, 2);
            let _ = t.move_to(6, 6);
            assert!(!own_marks(&t).is_empty());
            let r = t.down(6, 6, RIGHT);
            assert_eq!(r.capture, Some(false));
            assert!(own_marks(&t).is_empty());
            assert_eq!(t.ed.status_size(), None);
            let _ = t.up(6, 6, LEFT);
            assert_eq!(floating(&t), None);
            assert_eq!(t.ed.history().node_count(), 1);
        }
        // A smear after a stamp: all of it goes, the selection goes back.
        let mut t = numbered(30, 30);
        select(&mut t, (2, 2), (5, 5));
        let select_step = t.ed.history().current();
        let before: Vec<u32> = t.ed.doc().pixels().to_vec();
        let _ = t.down_with(3, 3, LEFT, SHIFT);
        let _ = t.move_with(8, 3, SHIFT);
        let _ = t.move_with(13, 3, SHIFT);
        assert_ne!(t.ed.doc().pixels(), &before[..]);
        let r = t.down(13, 3, RIGHT);
        assert!(r.redraw_all);
        assert_eq!(floating(&t), Some(Rect::new(2, 2, 4, 4)));
        assert_eq!(t.ed.doc().pixels(), &before[..]);
        assert_eq!(t.ed.history().current(), select_step);
        let _ = t.up(13, 3, LEFT);
        assert_eq!(floating(&t), Some(Rect::new(2, 2, 4, 4)));
        // A plain move, cancelled by Esc.
        let _ = t.down(3, 3, LEFT);
        let _ = t.move_to(9, 9);
        assert!(key(&mut t, Key::Escape).is_some());
        assert_eq!(floating(&t), Some(Rect::new(2, 2, 4, 4)));
        assert_eq!(t.ed.history().current(), select_step);
        // A stretch.
        let (sx, sy) = handle_point(&t, Rect::new(2, 2, 4, 4), Handle::BottomRight);
        let _ = t.down(sx, sy, LEFT);
        let _ = t.move_to(sx + 5, sy + 5);
        let _ = t.down(sx + 5, sy + 5, RIGHT);
        let _ = t.up(sx + 5, sy + 5, LEFT);
        assert_eq!(floating(&t), Some(Rect::new(2, 2, 4, 4)));
        assert!(!t.ed.marks().iter().any(|m| matches!(m, Mark::Outline { style: MarkStyle::Invert, .. })));
        assert!(matches!(t.ed.select.action, Action::None));
    }

    #[test]
    fn paste_floats_at_the_views_top_left() {
        let mut t = numbered(40, 40);
        let _ = t.ed.select_tool(ToolId::Pencil);
        let view = t.view;
        let _ = t.ed.paste(&view, 2, 2, vec![RED, BLACK, BLACK, RED]);
        assert_eq!(t.ed.tool(), ToolId::Select);
        assert_eq!(floating(&t), Some(Rect::new(0, 0, 2, 2)));
        assert_eq!((name(&t), soft(&t)), ("Paste", true));
        assert_eq!((t.px(0, 0), t.shown(0, 0), t.shown(1, 0)), (px(0, 0), RED, BLACK), "no hole");
        // Scrolled at 200%: the first image column wholly in view.
        let mut view = t.view;
        view.zoom_pct = 200;
        view.scroll_x = 10;
        view.scroll_y = 11;
        let _ = t.ed.paste(&view, 1, 1, vec![RED]);
        assert_eq!(floating(&t), Some(Rect::new(5, 6, 1, 1)));
        assert_eq!((t.px(0, 0), t.px(1, 0)), (RED, BLACK), "the first paste was put down");
    }

    #[test]
    fn a_paste_that_enlarges_the_canvas_is_one_step() {
        let mut t = numbered(4, 3);
        // A translucent pixel: enlarging leaves it alone.
        t.ed.doc.put(1, 1, 0x8000_FF00);
        let _ = t.ed.select_tool(ToolId::Pencil);
        t.drag(&[(0, 0), (1, 0)], LEFT);
        let before = (t.ed.doc.width(), t.ed.doc.height(), t.ed.doc.pixels().to_vec());
        let steps = t.ed.history().node_count();
        let view = t.view;
        let _ = t.ed.paste(&view, 6, 2, vec![RED; 12]);
        let pasted = t.ed.doc.pixels().to_vec();
        let check = |t: &Rig, what: &str| {
            assert_eq!((t.ed.doc.width(), t.ed.doc.height()), (6, 3), "{what}");
            assert_eq!(floating(t), Some(Rect::new(0, 0, 6, 2)), "{what}");
            assert_eq!((t.px(1, 1), t.px(5, 2), t.shown(5, 1)), (0x8000_FF00, WHITE, RED), "{what}");
            assert_eq!((name(t), soft(t)), ("Paste", true), "{what}");
        };
        check(&t, "pasted");
        assert_eq!(t.ed.history().node_count(), steps + 1);
        let _ = t.ed.undo();
        assert_eq!((t.ed.doc.width(), t.ed.doc.height(), t.ed.doc.pixels().to_vec()), before);
        assert_eq!(floating(&t), None);
        let _ = t.ed.redo();
        check(&t, "redone");
        assert_eq!(t.ed.doc.pixels(), pasted);
        // Put down, then one undo still goes to before the paste.
        let _ = t.ed.commit_pending();
        let _ = t.ed.undo();
        assert_eq!((t.ed.doc.width(), t.ed.doc.height(), t.ed.doc.pixels().to_vec()), before);
    }

    #[test]
    fn a_paste_on_an_empty_canvas_gives_it_the_pictures_size() {
        let size = |t: &Rig| (t.ed.doc.width(), t.ed.doc.height());
        // Smaller both ways, larger both ways, and one of each.
        for (w, h) in [(3, 2), (20, 30), (20, 2)] {
            let mut t = Rig::new(10, 8);
            let _ = t.ed.set_colors(Colors::solid(BLACK, RED, None));
            // Scrolled at 400%: the picture still lies on the canvas.
            let mut view = t.view;
            view.zoom_pct = 400;
            view.set_viewport(12, 12);
            view.scroll_x = 20;
            view.scroll_y = 16;
            let whole = Rect::new(0, 0, w as i32, h as i32);
            let _ = t.ed.paste(&view, w, h, vec![RED; (w * h) as usize]);
            assert_eq!((size(&t), floating(&t)), ((w, h), Some(whole)));
            assert!(t.ed.doc.pixels().iter().all(|&p| p == WHITE), "blank under it, not the background colour");
            let back = |t: &Rig| assert_eq!((size(t), t.ed.doc.pixels()), ((10, 8), &[WHITE; 80][..]), "undone");
            let _ = t.ed.undo();
            back(&t);
            let _ = t.ed.redo();
            assert_eq!((size(&t), floating(&t)), ((w, h), Some(whole)), "redone");
            // Moved and put down, then undone: the old size, still blank.
            let _ = key(&mut t, Key::Right);
            let _ = t.ed.commit_pending();
            while t.ed.history().can_undo() {
                let _ = t.ed.undo();
            }
            back(&t);
            let _ = t.ed.redo();
            // The picture put down, the canvas is no longer empty: it keeps
            // its size under a smaller one.
            let view = t.view;
            let _ = t.ed.paste(&view, 1, 1, vec![BLACK]);
            assert_eq!(size(&t), (w, h));
        }
    }

    #[test]
    fn an_empty_canvas_is_all_blank_colour_or_all_transparent() {
        let red = 0xFFFF_0000;
        let pasted = |blank: Option<u32>, transparent: bool, pixels: Vec<u32>| {
            let mut t = Rig::new(3, 3);
            let _ = t.ed.set_blank(blank);
            let mut doc = Document::new(3, 3, 0);
            for (i, c) in pixels.into_iter().enumerate() {
                doc.put(i as i32 % 3, i as i32 / 3, c);
            }
            let _ = t.ed.replace_document(doc, transparent);
            let view = t.view;
            let _ = t.ed.paste(&view, 2, 2, vec![0xFF12_3456; 4]);
            (t.ed.doc.width(), t.ed.doc.height())
        };
        let one = |c: u32, other: u32| {
            let mut v = vec![c; 9];
            v[8] = other;
            v
        };
        assert_eq!(pasted(None, false, vec![WHITE; 9]), (2, 2));
        assert_eq!(pasted(None, false, one(WHITE, BLACK)), (3, 3), "one pixel drawn");
        assert_eq!(pasted(None, false, vec![red; 9]), (3, 3), "filled with a colour");
        assert_eq!(pasted(Some(red), false, vec![red; 9]), (2, 2), "a theme's blank");
        assert_eq!(pasted(None, true, one(0, 0x00FF_FFFF)), (2, 2), "transparent, whatever colour it hides");
        assert_eq!(pasted(None, true, one(0, 0x0100_0000)), (3, 3));
    }

    #[test]
    fn a_paste_past_the_largest_canvas_is_told_beforehand() {
        // A long row and a long column: small pictures, a huge canvas.
        let mut t = Rig::new(20_000, 2);
        assert_eq!(t.ed.paste_overflow(2, 20_000), None, "an empty canvas takes the picture's size");
        assert_eq!(t.ed.paste_overflow(20_000, 20_000), Some((20_000, 20_000)), "the picture alone is too large");
        assert_eq!(t.ed.paste_overflow(16_384, 16_384), None, "the largest canvas");
        // Only floating over the empty canvas, a pixel counts.
        let view = t.view;
        let mut two = vec![WHITE; 40_000];
        two[7] = RED;
        let _ = t.ed.paste(&view, 20_000, 2, two);
        assert!(t.ed.empty_color().is_some() && floating(&t).is_some());
        assert_eq!(t.ed.paste_overflow(2, 20_000), Some((20_000, 20_000)));
        assert_eq!(t.ed.paste_overflow(20_000, 2), None, "it fits as it is");
        assert_eq!(t.ed.paste_overflow(2, 12_000), None, "it grows to 20,000 x 12,000");
        // A canvas past what memory allows takes a small one as it is.
        assert_eq!(super::overflow((100, 100), (10, 100), 50, || false), None);
        assert_eq!(super::overflow((100, 100), (10, 101), 50, || false), Some((100, 101)));
        assert_eq!(super::overflow((100, 100), (10, 101), 50, || true), None, "an empty one shrinks");
        // Pasted all the same, the canvas keeps its size.
        let _ = t.ed.paste(&view, 2, 20_000, vec![BLACK; 40_000]);
        assert_eq!((t.ed.doc.width(), t.ed.doc.height()), (20_000, 2));
        assert_eq!(floating(&t), Some(Rect::new(0, 0, 2, 20_000)));
    }

    #[test]
    fn edits_that_enlarge_need_free_memory() {
        // A 10 x 10 picture with a 4 x 4 selection; memory for 150 pixels.
        let mut t = numbered(10, 10);
        t.ed.set_free_memory(|| 150 * 20);
        assert_eq!(t.ed.max_pixels(), 150);
        let twice = StretchSkew { stretch_x: 200, ..StretchSkew::default() };
        let half = StretchSkew { stretch_x: 50, ..StretchSkew::default() };
        assert_eq!((t.ed.stretch_skew_size(twice), t.ed.stretch_skew_size(half)), (None, Some((5, 10))));
        let _ = t.ed.stretch_skew(twice);
        assert_eq!(t.ed.doc.width(), 10, "the picture is not stretched");
        assert_eq!(t.ed.flip_rotate_size(FlipRotate::RotateDegrees(45.0)), None);
        let _ = t.ed.flip_rotate(FlipRotate::RotateDegrees(45.0));
        assert_eq!(t.ed.doc.width(), 10, "nor turned");
        assert!(t.ed.flip_rotate_size(FlipRotate::Rotate(crate::Turn::Cw90)).is_some(), "no larger, so no need");
        assert!(t.ed.may_resize(15, 10) && !t.ed.may_resize(16, 10));
        let _ = t.ed.set_attributes(Attributes { width: 16, ..t.ed.attributes() });
        assert_eq!(t.ed.doc.width(), 10, "nor enlarged");
        let view = t.view;
        let _ = t.ed.paste(&view, 4, 4, vec![RED; 16]);
        let size = |t: &Rig| floating(t).map(|r| (r.w, r.h));
        let _ = key(&mut t, Key::Plus);
        assert_eq!(size(&t), Some((8, 8)));
        let _ = key(&mut t, Key::Plus);
        assert_eq!(size(&t), Some((8, 8)), "256 pixels have no room");
        t.ed.set_free_memory(|| 0);
        let _ = key(&mut t, Key::Minus);
        assert_eq!(size(&t), Some((4, 4)), "getting smaller needs none");
        assert_eq!(t.ed.paste_overflow(11, 1), Some((11, 10)));
        assert_eq!(t.ed.paste_overflow(10, 1), None);
        let _ = key(&mut t, Key::Enter);
        let step = t.ed.history().current();
        let _ = t.ed.select_all();
        assert_eq!((size(&t), t.ed.history().current()), (None, step), "no room to lift the picture");
    }

    #[test]
    fn steps_count_the_selections_they_keep() {
        let mut t = numbered(300, 10);
        let bytes = |t: &Rig| t.ed.history().bytes();
        let view = t.view;
        let before = bytes(&t);
        let _ = t.ed.paste(&view, 200, 10, vec![RED; 2000]);
        let pasted = bytes(&t);
        assert!(pasted >= before + 2000 * 5, "a paste's pixels and mask");
        t.drag(&[(5, 5), (9, 5)], Button::Left);
        assert_eq!(floating(&t), Some(Rect::new(4, 0, 200, 10)), "moved");
        assert!(bytes(&t) < pasted + 2000, "the move shares them");
        // The floating selection itself never drives out the steps before
        // it: no eviction would free it.
        let id = t.ed.history().current();
        t.ed.history_mut().set_budget(6000);
        assert!(t.ed.history().contains(t.ed.history().root()) && t.ed.history().parent(id).is_some());
        // Put down, it is only the steps' to keep.
        let _ = key(&mut t, Key::Enter);
        assert!(bytes(&t) <= 6000, "{} bytes", bytes(&t));
    }

    #[test]
    fn a_paste_that_enlarges_lies_wholly_on_the_canvas() {
        let mut t = numbered(40, 10);
        let mut view = t.view;
        view.zoom_pct = 400;
        view.set_viewport(20, 20);
        view.scroll_x = 1000;
        view.clamp_scroll();
        let _ = t.ed.paste(&view, 20, 30, vec![RED; 600]);
        assert_eq!((t.ed.doc.width(), t.ed.doc.height()), (40, 30));
        assert_eq!(floating(&t), Some(Rect::new(20, 0, 20, 30)));
    }

    #[test]
    fn lifting_transparent_paint_changes_nothing_on_screen() {
        let clear = 0x0012_3456;
        let faint = 0x0100_00FF;
        let half = 0x8000_FF00;
        let rig = |blend: bool| {
            let mut t = numbered(4, 1);
            let _ = t.ed.set_options(Options { blend, ..t.ed.options() });
            t.ed.doc_mut().put(1, 0, clear);
            t.ed.doc_mut().put(2, 0, faint);
            t.ed.doc_mut().put(3, 0, half);
            let _ = t.ed.select_all();
            t
        };
        for blend in [false, true] {
            let mut t = rig(blend);
            assert_eq!(t.ed.doc().pixels(), &[WHITE, clear, faint, WHITE][..], "the hole, blend {blend}");
            let same = |t: &Rig| shows(t, Rect::new(0, 0, 4, 1), |x, _| [px(0, 0), clear, faint, half][x as usize]);
            same(&t);
            let _ = t.ed.set_options(Options { blend: !blend, ..t.ed.options() });
            same(&t);
            let _ = key(&mut t, Key::Enter);
            assert_eq!(t.ed.doc().pixels(), &[px(0, 0), clear, faint, half][..], "put down where it was");
        }
    }

    #[test]
    fn blending_starts_where_the_selection_leaves_its_hole() {
        let half = 0x8000_FF00;
        let mut t = numbered(6, 1);
        let _ = t.ed.set_options(Options { blend: true, ..t.ed.options() });
        t.ed.doc_mut().put(0, 0, half);
        t.ed.doc_mut().put(1, 0, 0);
        let mut r = Response::default();
        super::lift(&mut t.ed, Rect::new(0, 0, 2, 1), vec![true; 2], "Select", &mut r);
        super::move_to(&mut t.ed, 3, 0, &mut r);
        let blended = crate::paint::blend(half, px(3, 0));
        assert_eq!((t.shown(3, 0), t.shown(4, 0)), (blended, px(4, 0)), "away, it blends");
        assert_eq!((t.shown(0, 0), t.shown(1, 0)), (WHITE, 0), "the hole; what was transparent stays");
        super::move_to(&mut t.ed, 0, 0, &mut r);
        assert_eq!((t.shown(0, 0), t.shown(1, 0)), (half, 0), "back, it is as it was");
        assert_eq!(t.shown(3, 0), px(3, 0));
    }

    #[test]
    fn a_fully_transparent_pixel_copies_without_its_colour() {
        let mut t = numbered(3, 1);
        t.ed.doc_mut().put(0, 0, 0x00FF_FFFF);
        t.ed.doc_mut().put(1, 0, 0x8000_FF00);
        let _ = t.ed.select_all();
        assert_eq!(t.ed.copy_selection().unwrap().pixels, [0, 0x8000_FF00, px(2, 0)]);
    }

    #[test]
    fn a_pasted_pictures_transparent_part_follows_blend_transparency() {
        let half = 0x8000_00FF;
        let picture = vec![RED, 0, half, RED];
        let rig = |blend: bool| {
            let mut t = numbered(4, 4);
            let _ = t.ed.set_options(Options { blend, ..t.ed.options() });
            let view = t.view;
            let _ = t.ed.paste(&view, 2, 2, picture.clone());
            t
        };
        // Replacing: the picture as it is, its transparent pixel included,
        // on screen and once put down.
        let mut t = rig(false);
        shows(&t, Rect::new(0, 0, 2, 2), |x, y| picture[(y * 2 + x) as usize]);
        let _ = key(&mut t, Key::Enter);
        assert_eq!([t.px(0, 0), t.px(1, 0), t.px(0, 1), t.px(1, 1)], [RED, 0, half, RED]);
        assert_eq!(t.px(2, 0), px(2, 0), "nothing outside it changed");
        // Blending: laid over the image, which shows through.
        let mut t = rig(true);
        let over = [RED, px(1, 0), crate::paint::blend(half, px(0, 1)), RED];
        shows(&t, Rect::new(0, 0, 2, 2), |x, y| over[(y * 2 + x) as usize]);
        let _ = key(&mut t, Key::Enter);
        assert_eq!([t.px(0, 0), t.px(1, 0), t.px(0, 1), t.px(1, 1)], over);
    }

    #[test]
    fn select_all_lifts_the_whole_image() {
        let mut t = numbered(10, 10);
        let _ = t.ed.select_tool(ToolId::Brush);
        let _ = t.ed.select_all();
        assert_eq!(t.ed.tool(), ToolId::Select);
        assert_eq!(floating(&t), Some(Rect::new(0, 0, 10, 10)));
        assert_eq!(t.ed.doc().pixels(), &[WHITE; 100][..]);
        shows(&t, Rect::new(0, 0, 10, 10), px);
        let layer = t.ed.selection_layer().unwrap();
        assert_eq!((layer.rect(), layer.get(9, 9)), (Rect::new(0, 0, 10, 10), Some(px(9, 9))));
    }

    /// How long selecting everything and putting it down take on large
    /// pictures, every tile of which undo must keep:
    /// `cargo test --release -p paint-core measure_select_all -- --ignored --nocapture`.
    #[test]
    #[ignore = "a measurement"]
    fn measure_select_all() {
        for side in [8192, 16_384] {
            let noise = (0..side * side).map(|i: u32| BLACK | i.wrapping_mul(2_654_435_761) >> 8).collect();
            let mut doc = Document::new(side, side, WHITE);
            let _ = doc.replace(side, side, noise);
            let mut t = Rig::new(1, 1);
            let _ = t.ed.replace_document(doc, false);
            for _ in 0..2 {
                let start = std::time::Instant::now();
                let _ = t.ed.select_all();
                let lifted = start.elapsed();
                let _ = key(&mut t, Key::Right);
                let start = std::time::Instant::now();
                let _ = key(&mut t, Key::Enter);
                println!("{side} x {side}: select all {lifted:?}, put down {:?}", start.elapsed());
            }
        }
    }
}
