//! The editor: the document, its undo history, the sixteen tools and what
//! they show over the image, driven by pointer and keyboard events. Every
//! behaviour of the canvas lives here, so it runs under `cargo test`; the
//! app turns window messages into these events and acts on the
//! [`Response`] each returns.
//!
//! Tool behaviour follows jspaint's `src/tools.js` and `src/app.js` (MIT;
//! see `THIRD-PARTY-NOTICES.md`), except where PLAN.md puts classic Paint's
//! (GDI's) pixels first.
//!
//! Each group of tools keeps its state in a module of its own and gets
//! every event through the functions [`Editor`] routes to it: `freehand`
//! (pencil, brush, airbrush, eraser), `fill` (fill, pick colour,
//! magnifier), `shapes` (line, curve, rectangle, polygon, ellipse, rounded
//! rectangle), `select` (both selections and the floating selection),
//! `text` (the text box) and `canvas` (the canvas's resize handles).

pub mod layer;

mod canvas;
mod colors;
mod fill;
mod freehand;
mod ops;
mod resample;
mod saved;
mod select;
mod shapes;
mod text;
mod transform;

use std::time::Duration;

pub use colors::{DEFAULT_PALETTE, monochrome_palette};
pub use layer::{DASH, Handle, HandleKind, Layer, MARK_MARGIN, Mark, MarkStyle};
pub use ops::{Attributes, FlipRotate, Pixels, StretchSkew};
pub use resample::Resampling;
pub use text::{Font, TextImage, TextRenderer, TextRun, east_asian};

use crate::brush::{MAX_PENCIL_SIZE, MAX_SIZE, Shape};
pub use crate::paint::{Pattern, Swatch};
use crate::paint::{erase_color, erase_swatch};
use crate::{Document, History, NodeId, Rect, View};

/// The sixteen tools.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ToolId {
    FreeFormSelect,
    Select,
    Eraser,
    Fill,
    PickColor,
    Magnifier,
    Pencil,
    Brush,
    Airbrush,
    Text,
    Line,
    Curve,
    Rectangle,
    Polygon,
    Ellipse,
    RoundedRectangle,
}

impl ToolId {
    /// In the tool box's order: two to a row, left then right.
    pub const ALL: [ToolId; 16] = [
        ToolId::FreeFormSelect,
        ToolId::Select,
        ToolId::Eraser,
        ToolId::Fill,
        ToolId::PickColor,
        ToolId::Magnifier,
        ToolId::Pencil,
        ToolId::Brush,
        ToolId::Airbrush,
        ToolId::Text,
        ToolId::Line,
        ToolId::Curve,
        ToolId::Rectangle,
        ToolId::Polygon,
        ToolId::Ellipse,
        ToolId::RoundedRectangle,
    ];

    pub fn name(self) -> &'static str {
        match self {
            ToolId::FreeFormSelect => "Free-Form Select",
            ToolId::Select => "Select",
            ToolId::Eraser => "Eraser/Color Eraser",
            ToolId::Fill => "Fill With Color",
            ToolId::PickColor => "Pick Color",
            ToolId::Magnifier => "Magnifier",
            ToolId::Pencil => "Pencil",
            ToolId::Brush => "Brush",
            ToolId::Airbrush => "Airbrush",
            ToolId::Text => "Text",
            ToolId::Line => "Line",
            ToolId::Curve => "Curve",
            ToolId::Rectangle => "Rectangle",
            ToolId::Polygon => "Polygon",
            ToolId::Ellipse => "Ellipse",
            ToolId::RoundedRectangle => "Rounded Rectangle",
        }
    }

    /// The status bar's text while the tool is chosen.
    pub fn description(self) -> &'static str {
        match self {
            ToolId::FreeFormSelect => "Click and drag to select outline of an area.",
            ToolId::Select => "Click and drag to select a rectangular area. Hold Shift to select square.",
            ToolId::Eraser => {
                "Left click and drag to erase. Right click and drag to replace primary color with secondary."
            }
            ToolId::Fill => "Left or right click to fill an area with primary or secondary color.",
            ToolId::PickColor => "Left or right click to set primary or secondary color.",
            ToolId::Magnifier => "Hold Ctrl and scroll up or down to zoom in or out.",
            ToolId::Pencil => "Left or right click and drag to draw one-pixel wide with primary or secondary color.",
            ToolId::Brush => {
                "Left or right click and drag to draw using selected brush with primary or secondary color."
            }
            ToolId::Airbrush => {
                "Left or right click and drag to draw using selected airbrush with primary or secondary color."
            }
            ToolId::Text => {
                "Click and drag to select a rectangular area to insert text in. Hold Shift to select square."
            }
            ToolId::Line => {
                "Left or right click and drag to draw a straight line of primary or secondary color. Hold Shift to constrain."
            }
            ToolId::Curve => {
                "Left or right click and drag to draw a straight line of primary or secondary color. After letting go, click up to twice to bend."
            }
            ToolId::Rectangle => {
                "Left or right click and drag to draw a rectangle of primary or secondary color. Hold Shift to draw a square."
            }
            ToolId::Polygon => {
                "Left or right click and drag to draw a straight line of primary or secondary color. After letting go, click again to continue. Click next to the beginning or double-click to complete."
            }
            ToolId::Ellipse => {
                "Left or right click and drag to draw an ellipse of primary or secondary color. Hold Shift to draw a circle."
            }
            ToolId::RoundedRectangle => {
                "Left or right click and drag to draw a rounded rectangle of primary or secondary color. Hold Shift to draw a rounded square."
            }
        }
    }

    /// Pick Color and the Magnifier hand back to the tool chosen before
    /// them once used (jspaint's `deselect`).
    pub fn returns_after_use(self) -> bool {
        matches!(self, ToolId::PickColor | ToolId::Magnifier)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Right,
}

/// Where the pointer is, in both the image and the view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pointer {
    /// The image pixel under the pointer; outside the image when the
    /// pointer is over the workspace around it.
    pub x: i32,
    pub y: i32,
    /// The pointer in view-client pixels, for hit tests at screen
    /// resolution (handles).
    pub sx: i32,
    pub sy: i32,
    pub mods: Mods,
    /// Time since any fixed start: double clicks, the airbrush's rate.
    pub time: Duration,
}

impl Pointer {
    /// The pointer at view-client pixel `(sx, sy)`.
    pub fn at(view: &View, sx: i32, sy: i32, mods: Mods, time: Duration) -> Self {
        let (x, y) = view.screen_to_image(sx, sy);
        Self { x, y, sx, sy, mods, time }
    }

    pub fn pos(&self) -> (i32, i32) {
        (self.x, self.y)
    }
}

/// The colour box's choices. The ternary colour, set with Ctrl+click on a
/// swatch, is what Ctrl+drawing uses; until one is set, Ctrl draws with the
/// usual colour. Each is a colour or, in black-and-white mode, a dithered
/// pattern, which the tools paint as it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Colors {
    pub primary: Swatch,
    pub secondary: Swatch,
    pub ternary: Option<Swatch>,
}

impl Colors {
    /// Plain colours, no pattern.
    pub fn solid(primary: u32, secondary: u32, ternary: Option<u32>) -> Self {
        Self {
            primary: Swatch::Color(primary),
            secondary: Swatch::Color(secondary),
            ternary: ternary.map(Swatch::Color),
        }
    }

    /// The colour in `slot`; an unset ternary colour is the primary's, as
    /// Ctrl draws with it until one is set.
    pub fn get(&self, slot: ColorSlot) -> Swatch {
        match slot {
            ColorSlot::Primary => self.primary,
            ColorSlot::Secondary => self.secondary,
            ColorSlot::Ternary => self.ternary.unwrap_or(self.primary),
        }
    }

    /// `self` with `slot` set to `s`.
    pub fn with(self, slot: ColorSlot, s: Swatch) -> Self {
        match slot {
            ColorSlot::Primary => Self { primary: s, ..self },
            ColorSlot::Secondary => Self { secondary: s, ..self },
            ColorSlot::Ternary => Self { ternary: Some(s), ..self },
        }
    }
}

/// Which of [`Colors`] a click or a dialog sets: the left button's, the
/// right button's, or Ctrl's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ColorSlot {
    Primary,
    Secondary,
    Ternary,
}

/// The shape tools' fill styles, as the options area lists them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FillStyle {
    Outline,
    /// Outline in the drawing colour over a fill in the other colour.
    OutlineFill,
    /// Fill only, in the drawing colour.
    Fill,
}

/// The magnifier's choices in the options area, in percent.
pub const MAGNIFIER_ZOOMS: [u32; 4] = [100, 200, 600, 800];

/// Line widths of the Line and Curve options, which every shape's outline
/// uses.
pub const STROKE_WIDTHS: [u32; 5] = [1, 2, 3, 4, 5];

/// The most pixels an edit may give the canvas or a selection: as many as
/// a picture read from a file or the clipboard may have, 16384 x 16384.
/// Past it the canvas outline stays at its last size within it and the
/// selection keeps its size. [`Editor::max_pixels`] is lower while memory
/// is short. The code counts an image's pixels in `i32`, which rules out a
/// limit past 2^30.
pub const MAX_PIXELS: i64 = crate::dib::MAX_PIXELS as i64;

/// Free memory an edit must find for each pixel of the image it makes. A
/// stretched canvas takes four copies at 4 bytes a pixel (the document's,
/// the undo step's, the GPU's and the crash-recovery copy being written)
/// besides one of the smaller picture it is made from. A selection lifted
/// takes its image and the layer shown, 5 bytes each with their masks, and
/// the undo step's copies of what it left. A failed allocation aborts the
/// program, so edits ask first.
const BYTES_PER_PIXEL: u64 = 20;

/// What the options area sets, and the sizes `+` and `-` change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    pub brush_shape: Shape,
    pub brush_size: u32,
    pub eraser_size: u32,
    pub airbrush_size: u32,
    pub pencil_size: u32,
    /// Line width of lines, curves and shape outlines.
    pub stroke: u32,
    pub fill_style: FillStyle,
    /// Off: the background colour of a selection or text box shows the
    /// image under it ("transparent" in the options area).
    pub draw_opaque: bool,
    /// Colors > Blend Transparency: the drawing tools lay a translucent
    /// colour over the picture instead of writing it as-is
    /// (`crate::paint`'s Transparency notes).
    pub blend: bool,
    /// The zoom, in percent, the magnifier goes to from 100% and back
    /// from (jspaint's `return_to_magnification`).
    pub magnifier_zoom: u32,
}

impl Default for Options {
    /// jspaint's defaults (`app-state.js`).
    fn default() -> Self {
        Self {
            brush_shape: Shape::Circle,
            brush_size: 4,
            eraser_size: 8,
            airbrush_size: 9,
            pencil_size: 1,
            stroke: 1,
            fill_style: FillStyle::Outline,
            draw_opaque: true,
            blend: false,
            magnifier_zoom: 400,
        }
    }
}

/// The pointer shape the app shows over the view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cursor {
    Arrow,
    /// A thin cross: shapes, selections and the eraser.
    Cross,
    /// A dotted cross: the brush, whose tip shows under it.
    DottedCross,
    Pencil,
    Fill,
    Picker,
    Magnifier,
    Airbrush,
    IBeam,
    /// Over a floating selection or text box's frame: drag to move.
    Move,
    /// Over a handle: resizing in these directions.
    SizeNS,
    SizeWE,
    SizeNWSE,
    SizeNESW,
}

/// Keys the editor handles itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Escape,
    Enter,
    Delete,
    Backspace,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    /// `+`, `=` or numpad `+`.
    Plus,
    /// `-` or numpad `-`.
    Minus,
}

/// What the app must do after an event.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[must_use]
pub struct Response {
    /// Image area whose shown pixels or marks changed: repaint its screen
    /// rectangle grown by [`MARK_MARGIN`] times the UI scale.
    pub dirty: Option<Rect>,
    /// Repaint the whole view: the image changed size, or a mark changed
    /// that is anchored to all of it.
    pub redraw_all: bool,
    /// The view's zoom or scroll changed: update the scroll bars and
    /// repaint.
    pub view_changed: bool,
    /// Capture the pointer (`Some(true)`) or release it (`Some(false)`).
    pub capture: Option<bool>,
    /// The tool, its options or the colours changed: redraw the chrome.
    pub chrome: bool,
    /// The status bar's text changed.
    pub status: bool,
    /// Call [`Editor::tick`] after this long (the airbrush, held still).
    pub tick: Option<Duration>,
}

impl Response {
    fn merge(&mut self, o: Response) {
        if let Some(r) = o.dirty {
            self.touch(r);
        }
        self.redraw_all |= o.redraw_all;
        self.view_changed |= o.view_changed;
        self.capture = o.capture.or(self.capture);
        self.chrome |= o.chrome;
        self.status |= o.status;
        self.tick = o.tick.or(self.tick);
    }

    /// Adds `r` to the area to repaint.
    pub(crate) fn touch(&mut self, r: Rect) {
        if r.is_empty() {
            return;
        }
        self.dirty = Some(match self.dirty {
            None => r,
            Some(d) => union(d, r),
        });
    }
}

/// The smallest rectangle holding both; an empty one adds nothing.
pub fn union(a: Rect, b: Rect) -> Rect {
    if a.is_empty() {
        return b;
    }
    if b.is_empty() {
        return a;
    }
    let x0 = a.x.min(b.x);
    let y0 = a.y.min(b.y);
    Rect::new(x0, y0, a.right().max(b.right()) - x0, a.bottom().max(b.bottom()) - y0)
}

/// What each undo step remembers besides pixels.
#[derive(Clone, Debug, Default)]
pub struct Meta {
    pub(crate) select: select::Snapshot,
    pub(crate) text: text::Snapshot,
}

/// A history for a document just opened or made. The pixels of the
/// selections its steps keep count towards `budget`.
pub(crate) fn new_history(doc: &Document, budget: usize) -> History<Meta> {
    let mut h = History::new(doc, "New", Meta::default());
    h.set_meta_bytes(|m, parent| m.select.bytes(parent.map(|p| &p.select)));
    h.set_budget(budget);
    h
}

/// Where a press started, and with which button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Press {
    pub button: Button,
    pub start: Pointer,
    pub last: Pointer,
}

pub struct Editor {
    pub(crate) doc: Document,
    pub(crate) history: History<Meta>,
    pub(crate) tool: ToolId,
    /// The tool Pick Color and the Magnifier return to.
    pub(crate) return_to: ToolId,
    pub(crate) options: Options,
    pub(crate) colors: Colors,
    /// The document keeps transparency (Image > Attributes): the eraser
    /// writes transparent pixels and the canvas grows with them.
    pub(crate) transparent: bool,
    /// The button held on the canvas, if any.
    pub(crate) press: Option<Press>,
    /// The pointer's last position over the view, for hover previews.
    pub(crate) hover: Option<Pointer>,
    /// The view as the last event that carried one saw it, for previews
    /// that depend on the zoom (the magnifier's rectangle).
    pub(crate) view: View,
    /// The current tool's preview: a shape being dragged, a brush's
    /// footprint under the pointer.
    pub(crate) preview: Layer,
    /// The current tool's marks: the eraser's frame, the magnifier's
    /// rectangle, a free-form trail.
    pub(crate) tool_marks: Vec<Mark>,
    /// Set by a tool's hover when the pointer is over something with a
    /// pointer shape of its own (a handle, a selection's inside).
    pub(crate) hover_cursor: Option<Cursor>,
    marks: Vec<Mark>,
    pub(crate) status: String,
    pub(crate) freehand: freehand::State,
    pub(crate) fill: fill::State,
    pub(crate) shapes: shapes::State,
    pub(crate) select: select::State,
    pub(crate) text: text::State,
    pub(crate) canvas: canvas::State,
    /// The colour box's swatches and black-and-white mode.
    pub(crate) colorbox: colors::State,
    /// The step File > Save last wrote, or the one the document was
    /// opened or created at. Ids are never reused, so once the budget
    /// drops that step no step matches it and the picture counts as
    /// modified until the next save.
    pub(crate) saved: Option<NodeId>,
    /// What Clear Image fills an opaque picture with in place of the
    /// background colour: the app's theme colour for a blank picture.
    pub(crate) blank: Option<u32>,
    /// Bytes of memory the program can still get; see
    /// [`set_free_memory`](Self::set_free_memory).
    free_memory: fn() -> u64,
}

impl Editor {
    /// An editor on `doc`, its history starting there, with the pencil
    /// chosen and black on white, as Paint starts. `text` draws the text
    /// tool's text.
    pub fn new(doc: Document, text: Box<dyn TextRenderer>) -> Self {
        let history = new_history(&doc, usize::MAX);
        let view = View::new(doc.width() as i32, doc.height() as i32, 0);
        let mut ed = Self {
            view,
            doc,
            history,
            tool: ToolId::Pencil,
            return_to: ToolId::Pencil,
            options: Options::default(),
            colors: Colors::solid(0xFF00_0000, 0xFFFF_FFFF, None),
            transparent: false,
            press: None,
            hover: None,
            preview: Layer::default(),
            tool_marks: Vec::new(),
            hover_cursor: None,
            marks: Vec::new(),
            status: String::new(),
            freehand: freehand::State::default(),
            fill: fill::State::default(),
            shapes: shapes::State::default(),
            select: select::State::default(),
            text: text::State::new(text),
            canvas: canvas::State::default(),
            colorbox: colors::State::default(),
            saved: None,
            blank: None,
            free_memory: || u64::MAX,
        };
        ed.saved = Some(ed.history.root());
        ed.marks = ed.collect_marks();
        ed
    }

    /// `f` tells how many bytes the program can still allocate. Edits that
    /// enlarge the canvas or a selection ask it; without one, memory is
    /// taken to be plentiful.
    pub fn set_free_memory(&mut self, f: fn() -> u64) {
        self.free_memory = f;
    }

    /// The most pixels an edit may give the canvas or a selection at the
    /// moment: [`MAX_PIXELS`], or fewer where memory is short.
    pub fn max_pixels(&self) -> i64 {
        MAX_PIXELS.min(((self.free_memory)() / BYTES_PER_PIXEL).min(i64::MAX as u64) as i64)
    }

    /// Whether an edit may make a `w` x `h` image of one with `now` pixels.
    /// One that makes it no larger may, however short memory is.
    pub(crate) fn may_make(&self, w: i32, h: i32, now: i64) -> bool {
        let n = i64::from(w) * i64::from(h);
        n <= MAX_PIXELS && (n <= now || n <= self.max_pixels())
    }

    /// Whether the canvas may be made `w` x `h`: Image > Attributes.
    pub fn may_resize(&self, w: u32, h: u32) -> bool {
        match (i32::try_from(w), i32::try_from(h)) {
            (Ok(w), Ok(h)) => self.may_make(w, h, self.doc.pixels().len() as i64),
            _ => false,
        }
    }

    // ---- What the presenters read.

    pub fn doc(&self) -> &Document {
        &self.doc
    }

    /// The document, for the presenter's dirty tracking; writing pixels
    /// through it bypasses undo.
    pub fn doc_mut(&mut self) -> &mut Document {
        &mut self.doc
    }

    /// The layers over the document, bottom to top.
    pub fn layers(&self) -> impl Iterator<Item = &Layer> {
        [&self.preview, self.select.layer(), self.text.layer()].into_iter()
    }

    /// Image row `y`, columns `x0..x0 + out.len()` (inside the image), as
    /// shown: the document with the layers over it.
    pub fn compose_row(&self, y: u32, x0: u32, out: &mut [u32]) {
        let row = self.doc.row(y);
        out.copy_from_slice(&row[x0 as usize..x0 as usize + out.len()]);
        for l in self.layers() {
            l.compose_row(y as i32, x0 as i32, out);
        }
    }

    /// The marks to draw over the zoomed image, bottom to top.
    pub fn marks(&self) -> &[Mark] {
        &self.marks
    }

    // ---- State the chrome shows and sets.

    pub fn tool(&self) -> ToolId {
        self.tool
    }

    pub fn options(&self) -> Options {
        self.options
    }

    pub fn colors(&self) -> Colors {
        self.colors
    }

    pub fn is_transparent(&self) -> bool {
        self.transparent
    }

    /// Text for the status bar's message part while the pointer is over the
    /// canvas; empty means the tool's description.
    pub fn status(&self) -> &str {
        if self.status.is_empty() { self.tool.description() } else { &self.status }
    }

    /// The size the status bar shows beside the position: the canvas's
    /// while a handle is dragged; a selection's, a shape's or a text box's
    /// while one is being made, floats or is open.
    pub fn status_size(&self) -> Option<(i32, i32)> {
        canvas::status_size(self)
            .or_else(|| select::status_size(self))
            .or_else(|| shapes::status_size(self))
            .or_else(|| text::status_size(self))
    }

    /// What the status bar's size panel shows: [`Self::status_size`]'s
    /// while there is one, else the picture's size.
    pub fn shown_size(&self) -> (i32, i32) {
        self.status_size().unwrap_or((self.doc.width() as i32, self.doc.height() as i32))
    }

    /// Whether a canvas handle is held. The status bar then shows the new
    /// size alone: the pointer's position would differ from the new edge
    /// by where in its grab area the handle was taken.
    pub fn resizing_canvas(&self) -> bool {
        canvas::dragging(self)
    }

    /// The pointer shape over the view: the tool's over the image, an
    /// arrow over the workspace around it.
    pub fn cursor(&self) -> Cursor {
        if let Some(c) = canvas::cursor(self) {
            return c;
        }
        if let Some(c) = self.hover_cursor {
            return c;
        }
        let on_image = self.hover.is_some_and(|p| self.doc.bounds().contains(p.x, p.y));
        if self.press.is_none() && !on_image {
            return Cursor::Arrow;
        }
        match self.tool {
            ToolId::Pencil => Cursor::Pencil,
            ToolId::Fill => Cursor::Fill,
            ToolId::PickColor => Cursor::Picker,
            ToolId::Magnifier => Cursor::Magnifier,
            ToolId::Airbrush => Cursor::Airbrush,
            ToolId::Brush => Cursor::DottedCross,
            ToolId::Text => Cursor::Cross,
            _ => Cursor::Cross,
        }
    }

    pub fn history(&self) -> &History<Meta> {
        &self.history
    }

    pub fn history_mut(&mut self) -> &mut History<Meta> {
        &mut self.history
    }

    /// Chooses `tool`, finishing whatever the current one has open.
    pub fn select_tool(&mut self, tool: ToolId) -> Response {
        let mut r = Response { chrome: true, status: true, ..Default::default() };
        if tool == self.tool {
            return r;
        }
        r.merge(self.cancel_press());
        r.merge(self.end_tool());
        r.merge(select::tool_changing(self, tool));
        r.merge(text::tool_changing(self, tool));
        if tool.returns_after_use() && !self.tool.returns_after_use() {
            self.return_to = self.tool;
        }
        self.tool = tool;
        self.status.clear();
        if let Some(p) = self.hover {
            r.merge(self.route_hover(p));
        }
        self.finish(r)
    }

    pub fn set_options(&mut self, o: Options) -> Response {
        self.options = o;
        let mut r = Response { chrome: true, ..Default::default() };
        r.merge(select::options_changed(self));
        r.merge(text::options_changed(self));
        if let Some(p) = self.hover {
            r.merge(self.route_hover(p));
        }
        self.finish(r)
    }

    pub fn set_colors(&mut self, c: Colors) -> Response {
        self.colors = c;
        let mut r = Response { chrome: true, ..Default::default() };
        r.merge(select::options_changed(self));
        r.merge(text::options_changed(self));
        if let Some(p) = self.hover {
            r.merge(self.route_hover(p));
        }
        self.finish(r)
    }

    /// The app changed the zoom (wheel, Zoom To Window, the options
    /// area): any zoom but 100% becomes the one the magnifier returns to,
    /// as jspaint's `set_magnification` keeps it.
    pub fn view_zoomed(&mut self, view: &View) -> Response {
        self.view = *view;
        if view.zoom_pct != 100 {
            self.options.magnifier_zoom = view.zoom_pct;
        }
        let mut r = Response { chrome: true, ..Default::default() };
        if let Some(p) = self.hover {
            r.merge(self.route_hover(p));
        }
        self.finish(r)
    }

    pub fn set_transparent(&mut self, on: bool) -> Response {
        self.transparent = on;
        self.finish(Response { chrome: true, ..Default::default() })
    }

    // ---- Colours the tools draw with (jspaint's
    // `update_fill_and_stroke_colors_and_lineWidth`).

    /// The colour a stroke, fill or line draws with: the primary colour
    /// with the left button, the secondary with the right, the ternary
    /// with Ctrl once one is set.
    pub(crate) fn draw_swatch(&self, button: Button, mods: Mods) -> Swatch {
        match (mods.ctrl, self.colors.ternary, button) {
            (true, Some(t), _) => t,
            (_, _, Button::Left) => self.colors.primary,
            (_, _, Button::Right) => self.colors.secondary,
        }
    }

    /// What the eraser writes.
    pub(crate) fn erase_swatch(&self) -> Swatch {
        erase_swatch(self.colors.secondary, self.transparent)
    }

    /// What the eraser writes where one colour is needed: the colour
    /// eraser's replacement, and a canvas grown by a resize, whose undo
    /// step keeps only a colour.
    pub(crate) fn erase_color(&self) -> u32 {
        erase_color(self.colors.secondary.color(), self.transparent)
    }

    // ---- Changing the pixels, for the tool modules.

    /// Marks an image area whose layer pixels changed: the presenter
    /// uploads it again and the app repaints it.
    pub(crate) fn touch(&mut self, r: Rect, resp: &mut Response) {
        self.doc.mark_rect(r);
        resp.touch(r);
    }

    /// Replaces the preview layer, repainting what either covers.
    pub(crate) fn set_preview(&mut self, layer: Layer, resp: &mut Response) {
        let old = std::mem::replace(&mut self.preview, layer);
        if old.rect() != self.preview.rect() || old != self.preview {
            self.touch(old.rect(), resp);
            let r = self.preview.rect();
            self.touch(r, resp);
        }
    }

    pub(crate) fn clear_preview(&mut self, resp: &mut Response) {
        self.set_preview(Layer::default(), resp);
    }

    /// Opens an undoable operation; every write until [`commit`] or
    /// [`cancel_op`] is recorded.
    pub(crate) fn begin(&mut self) {
        if !self.history.is_open() {
            self.history.begin(&mut self.doc);
        }
    }

    /// Closes the open operation as a step named `name`.
    pub(crate) fn commit(&mut self, name: &str) {
        let meta = self.snapshot();
        if self.history.is_open() {
            self.history.commit(&mut self.doc, name, meta);
        }
    }

    /// Puts back the pixels the open operation changed.
    pub(crate) fn cancel_op(&mut self, resp: &mut Response) {
        if self.history.is_open() {
            // The pixels cancelled are marked dirty for the presenter; the
            // app repaints the operation's extent, which the tool knows,
            // so repaint everything rather than track it twice.
            self.history.cancel(&mut self.doc);
            resp.redraw_all = true;
        }
    }

    pub(crate) fn snapshot(&self) -> Meta {
        Meta { select: select::snapshot(self), text: text::snapshot(self) }
    }

    // ---- Events.

    /// A button pressed over the view. A second button while one is held
    /// cancels what the first started, as in Paint.
    pub fn pointer_down(&mut self, view: &mut View, p: Pointer, button: Button) -> Response {
        self.hover = Some(p);
        self.view = *view;
        if self.press.is_some() {
            let r = self.cancel_press();
            return self.finish(r);
        }
        let mut r = Response::default();
        // Handles first: the canvas's lie outside the image, a floating
        // selection's partly outside it.
        if canvas::pointer_down(self, view, p, button, &mut r)
            || select::grab(self, view, p, button, &mut r)
            || text::grab(self, view, p, button, &mut r)
        {
            return self.finish(r);
        }
        let on_image = self.doc.bounds().contains(p.x, p.y);
        if !on_image && !self.tool_starts_off_image() {
            // A press on the workspace around the image puts down a
            // floating selection or text box and draws nothing.
            r.merge(select::finish(self));
            r.merge(text::finish(self));
            return self.finish(r);
        }
        self.press = Some(Press { button, start: p, last: p });
        r.capture = Some(true);
        match self.tool {
            ToolId::Pencil | ToolId::Brush | ToolId::Airbrush | ToolId::Eraser => {
                freehand::down(self, view, p, button, &mut r)
            }
            ToolId::Fill | ToolId::PickColor | ToolId::Magnifier => fill::down(self, view, p, button, &mut r),
            ToolId::Line
            | ToolId::Curve
            | ToolId::Rectangle
            | ToolId::Polygon
            | ToolId::Ellipse
            | ToolId::RoundedRectangle => shapes::down(self, view, p, button, &mut r),
            ToolId::Select | ToolId::FreeFormSelect => select::down(self, view, p, button, &mut r),
            ToolId::Text => text::down(self, view, p, button, &mut r),
        }
        self.finish(r)
    }

    /// Whether the current tool acts on a press over the workspace: the
    /// polygon and curve keep taking points there once started.
    fn tool_starts_off_image(&self) -> bool {
        shapes::takes_points_off_image(self)
    }

    /// The pointer moved over the view, or anywhere while captured.
    pub fn pointer_move(&mut self, view: &mut View, p: Pointer) -> Response {
        self.hover = Some(p);
        self.view = *view;
        let mut r = Response { status: true, ..Default::default() };
        if canvas::dragging(self) {
            canvas::drag(self, view, p, &mut r);
            return self.finish(r);
        }
        let Some(press) = self.press else {
            r.merge(self.route_hover(p));
            return self.finish(r);
        };
        match self.tool {
            ToolId::Pencil | ToolId::Brush | ToolId::Airbrush | ToolId::Eraser => {
                freehand::drag(self, view, p, press, &mut r)
            }
            ToolId::Fill | ToolId::PickColor | ToolId::Magnifier => fill::drag(self, view, p, press, &mut r),
            ToolId::Line
            | ToolId::Curve
            | ToolId::Rectangle
            | ToolId::Polygon
            | ToolId::Ellipse
            | ToolId::RoundedRectangle => shapes::drag(self, view, p, press, &mut r),
            ToolId::Select | ToolId::FreeFormSelect => select::drag(self, view, p, press, &mut r),
            ToolId::Text => text::drag(self, view, p, press, &mut r),
        }
        if let Some(pr) = &mut self.press {
            pr.last = p;
        }
        self.finish(r)
    }

    fn route_hover(&mut self, p: Pointer) -> Response {
        let mut r = Response::default();
        match self.tool {
            ToolId::Pencil | ToolId::Brush | ToolId::Airbrush | ToolId::Eraser => {
                freehand::hover(self, Some(p), &mut r)
            }
            ToolId::Fill | ToolId::PickColor | ToolId::Magnifier => fill::hover(self, Some(p), &mut r),
            ToolId::Line
            | ToolId::Curve
            | ToolId::Rectangle
            | ToolId::Polygon
            | ToolId::Ellipse
            | ToolId::RoundedRectangle => shapes::hover(self, Some(p), &mut r),
            ToolId::Select | ToolId::FreeFormSelect => select::hover(self, Some(p), &mut r),
            ToolId::Text => text::hover(self, Some(p), &mut r),
        }
        r
    }

    /// The pointer left the view.
    pub fn pointer_leave(&mut self) -> Response {
        self.hover = None;
        let mut r = Response { status: true, ..Default::default() };
        if self.press.is_none() {
            match self.tool {
                ToolId::Pencil | ToolId::Brush | ToolId::Airbrush | ToolId::Eraser => {
                    freehand::hover(self, None, &mut r)
                }
                ToolId::Fill | ToolId::PickColor | ToolId::Magnifier => fill::hover(self, None, &mut r),
                ToolId::Line
                | ToolId::Curve
                | ToolId::Rectangle
                | ToolId::Polygon
                | ToolId::Ellipse
                | ToolId::RoundedRectangle => shapes::hover(self, None, &mut r),
                ToolId::Select | ToolId::FreeFormSelect => select::hover(self, None, &mut r),
                ToolId::Text => text::hover(self, None, &mut r),
            }
        }
        self.finish(r)
    }

    /// A button released. Only the button that started the press ends it.
    pub fn pointer_up(&mut self, view: &mut View, p: Pointer, button: Button) -> Response {
        self.hover = Some(p);
        self.view = *view;
        let mut r = Response::default();
        if canvas::dragging(self) && button == Button::Left {
            canvas::up(self, view, p, &mut r);
            r.capture = Some(false);
            return self.finish(r);
        }
        let Some(press) = self.press else { return self.finish(r) };
        if press.button != button {
            return self.finish(r);
        }
        self.press = None;
        r.capture = Some(false);
        match self.tool {
            ToolId::Pencil | ToolId::Brush | ToolId::Airbrush | ToolId::Eraser => {
                freehand::up(self, view, p, press, &mut r)
            }
            ToolId::Fill | ToolId::PickColor | ToolId::Magnifier => fill::up(self, view, p, press, &mut r),
            ToolId::Line
            | ToolId::Curve
            | ToolId::Rectangle
            | ToolId::Polygon
            | ToolId::Ellipse
            | ToolId::RoundedRectangle => shapes::up(self, view, p, press, &mut r),
            ToolId::Select | ToolId::FreeFormSelect => select::up(self, view, p, press, &mut r),
            ToolId::Text => text::up(self, view, p, press, &mut r),
        }
        if self.tool.returns_after_use() {
            let back = self.return_to;
            r.merge(self.select_tool(back));
        }
        self.finish(r)
    }

    /// Time passed while a button is held (the airbrush sprays standing
    /// still). `now` is on the same clock as [`Pointer::time`].
    pub fn tick(&mut self, now: Duration) -> Response {
        let mut r = Response::default();
        if self.press.is_some() && self.tool == ToolId::Airbrush {
            freehand::tick(self, now, &mut r);
        }
        self.finish(r)
    }

    /// The pointer capture was lost, or Esc during a press: undo what the
    /// press started.
    pub fn cancel(&mut self) -> Response {
        let r = self.cancel_press();
        self.finish(r)
    }

    fn cancel_press(&mut self) -> Response {
        let mut r = Response::default();
        if canvas::dragging(self) {
            canvas::cancel(self, &mut r);
            r.capture = Some(false);
        }
        if self.press.take().is_some() {
            r.capture = Some(false);
            match self.tool {
                ToolId::Pencil | ToolId::Brush | ToolId::Airbrush | ToolId::Eraser => freehand::cancel(self, &mut r),
                ToolId::Fill | ToolId::PickColor | ToolId::Magnifier => fill::cancel(self, &mut r),
                ToolId::Line
                | ToolId::Curve
                | ToolId::Rectangle
                | ToolId::Polygon
                | ToolId::Ellipse
                | ToolId::RoundedRectangle => shapes::cancel(self, &mut r),
                ToolId::Select | ToolId::FreeFormSelect => select::cancel(self, &mut r),
                ToolId::Text => text::cancel(self, &mut r),
            }
            self.cancel_op(&mut r);
        }
        r
    }

    /// Finishes what the current tool has open (a polygon or curve in
    /// progress, a floating selection, a text box), as choosing another
    /// tool does.
    fn end_tool(&mut self) -> Response {
        let mut r = Response::default();
        match self.tool {
            ToolId::Pencil | ToolId::Brush | ToolId::Airbrush | ToolId::Eraser => freehand::hover(self, None, &mut r),
            ToolId::Fill | ToolId::PickColor | ToolId::Magnifier => fill::hover(self, None, &mut r),
            ToolId::Line
            | ToolId::Curve
            | ToolId::Rectangle
            | ToolId::Polygon
            | ToolId::Ellipse
            | ToolId::RoundedRectangle => shapes::end(self, &mut r),
            ToolId::Select | ToolId::FreeFormSelect | ToolId::Text => {}
        }
        // A floating selection and a text box stay through Pick Color and
        // the Magnifier, which hand back to the tool they came from.
        r
    }

    /// Puts down a floating selection and a text box, and finishes a
    /// polygon or curve in progress: before undo, saving, or anything that
    /// works on the whole image.
    pub fn commit_pending(&mut self) -> Response {
        let mut r = self.cancel_press();
        shapes::end(self, &mut r);
        r.merge(select::finish(self));
        r.merge(text::finish(self));
        self.finish(r)
    }

    /// A key the app passes on; returns `None` when the editor did not use
    /// it, so the app can.
    pub fn key(&mut self, view: &mut View, key: Key, mods: Mods) -> Option<Response> {
        self.view = *view;
        let mut r = Response::default();
        if text::key(self, view, key, mods, &mut r) || select::key(self, view, key, mods, &mut r) {
            return Some(self.finish(r));
        }
        match key {
            Key::Escape => {
                if self.press.is_some() || canvas::dragging(self) {
                    r.merge(self.cancel_press());
                } else if !shapes::escape(self, &mut r) {
                    return None;
                }
            }
            Key::Plus | Key::Minus => {
                let d = if key == Key::Plus { 1 } else { -1 };
                if !self.resize_tool(d) {
                    return None;
                }
                r.chrome = true;
                if let Some(p) = self.hover {
                    r.merge(self.route_hover(p));
                }
            }
            _ => return None,
        }
        Some(self.finish(r))
    }

    /// `+` and `-` with no selection: the current tool's size, one step
    /// (jspaint's `app.js:1011-1052`).
    fn resize_tool(&mut self, d: i32) -> bool {
        let step = |v: u32, max: u32| (v as i32 + d).clamp(1, max as i32) as u32;
        let o = &mut self.options;
        match self.tool {
            ToolId::Brush => o.brush_size = step(o.brush_size, MAX_SIZE),
            ToolId::Eraser => o.eraser_size = step(o.eraser_size, MAX_SIZE),
            ToolId::Airbrush => o.airbrush_size = step(o.airbrush_size, MAX_SIZE),
            ToolId::Pencil => o.pencil_size = step(o.pencil_size, MAX_PENCIL_SIZE),
            ToolId::Line
            | ToolId::Curve
            | ToolId::Rectangle
            | ToolId::Polygon
            | ToolId::Ellipse
            | ToolId::RoundedRectangle => o.stroke = step(o.stroke, MAX_SIZE),
            _ => return false,
        }
        true
    }

    /// Typed text, for the text box.
    pub fn text_input(&mut self, s: &str) -> Response {
        let mut r = Response::default();
        text::input(self, s, &mut r);
        self.finish(r)
    }

    /// Edit > Undo: puts down a text box first; a floating selection is
    /// dropped, since the step undo reaches shows what floated there.
    pub fn undo(&mut self) -> Response {
        let moves = self.history.can_undo();
        let mut r = select::before_history_move(self, moves);
        r.merge(self.commit_pending());
        if let Some(m) = self.history.undo(&mut self.doc) {
            r.merge(self.after_move(m));
        }
        self.finish(r)
    }

    /// Edit > Repeat.
    pub fn redo(&mut self) -> Response {
        let moves = self.history.can_redo();
        let mut r = select::before_history_move(self, moves);
        r.merge(self.commit_pending());
        if let Some(m) = self.history.redo(&mut self.doc) {
            r.merge(self.after_move(m));
        }
        self.finish(r)
    }

    /// Edit > History: goes to state `node` of the history tree, on any
    /// branch, as jspaint's history window does.
    pub fn go_to(&mut self, node: crate::history::NodeId) -> Response {
        let moves = self.history.contains(node) && node != self.history.current();
        let mut r = select::before_history_move(self, moves);
        r.merge(self.commit_pending());
        if let Some(m) = self.history.go_to(&mut self.doc, node) {
            r.merge(self.after_move(m));
        }
        self.finish(r)
    }

    fn after_move(&mut self, m: crate::Moved) -> Response {
        let mut r = Response { redraw_all: true, status: true, ..Default::default() };
        if m.resized {
            r.view_changed = true;
        }
        let meta = self.history.meta(self.history.current()).clone();
        r.merge(select::restore(self, &meta.select));
        r.merge(text::restore(self, &meta.text));
        r
    }

    /// Recomputes the marks and adds what changed among them to `r`.
    fn finish(&mut self, mut r: Response) -> Response {
        let new = self.collect_marks();
        if new != self.marks {
            for m in
                self.marks.iter().filter(|m| !new.contains(m)).chain(new.iter().filter(|m| !self.marks.contains(m)))
            {
                if matches!(m, Mark::Handles { kind: HandleKind::Canvas, .. }) {
                    r.redraw_all = true;
                } else {
                    r.touch(m.bounds());
                }
            }
            self.marks = new;
        }
        r
    }

    fn collect_marks(&self) -> Vec<Mark> {
        let mut out = Vec::new();
        out.extend(self.tool_marks.iter().cloned());
        select::marks(self, &mut out);
        text::marks(self, &mut out);
        canvas::marks(self, &mut out);
        out
    }
}

#[cfg(test)]
pub(crate) mod testing {
    //! Driving an editor in tests: a view at 100% with no padding, so
    //! image and view coordinates agree, and a text renderer of fixed
    //! character cells (`text::CellText`).

    use super::*;

    pub struct Rig {
        pub ed: Editor,
        pub view: View,
        pub t: Duration,
    }

    impl Rig {
        pub fn new(w: u32, h: u32) -> Self {
            let ed = Editor::new(Document::new(w, h, 0xFFFF_FFFF), Box::new(text::CellText));
            let mut view = View::new(w as i32, h as i32, 0);
            // Exactly the image: centred with no room to spare, it sits at
            // the view's top-left corner.
            view.set_viewport(w as i32, h as i32);
            Self { ed, view, t: Duration::ZERO }
        }

        pub fn ptr(&mut self, x: i32, y: i32, mods: Mods) -> Pointer {
            self.t += Duration::from_millis(16);
            Pointer::at(&self.view, x, y, mods, self.t)
        }

        pub fn down(&mut self, x: i32, y: i32, b: Button) -> Response {
            self.down_with(x, y, b, Mods::default())
        }

        pub fn down_with(&mut self, x: i32, y: i32, b: Button, m: Mods) -> Response {
            let p = self.ptr(x, y, m);
            self.ed.pointer_down(&mut self.view, p, b)
        }

        pub fn move_to(&mut self, x: i32, y: i32) -> Response {
            self.move_with(x, y, Mods::default())
        }

        pub fn move_with(&mut self, x: i32, y: i32, m: Mods) -> Response {
            let p = self.ptr(x, y, m);
            self.ed.pointer_move(&mut self.view, p)
        }

        pub fn up(&mut self, x: i32, y: i32, b: Button) -> Response {
            self.up_with(x, y, b, Mods::default())
        }

        pub fn up_with(&mut self, x: i32, y: i32, b: Button, m: Mods) -> Response {
            let p = self.ptr(x, y, m);
            self.ed.pointer_up(&mut self.view, p, b)
        }

        /// Press at the first point, move through the rest, release.
        pub fn drag(&mut self, pts: &[(i32, i32)], b: Button) {
            let _ = self.down(pts[0].0, pts[0].1, b);
            for &(x, y) in &pts[1..] {
                let _ = self.move_to(x, y);
            }
            let last = pts[pts.len() - 1];
            let _ = self.up(last.0, last.1, b);
        }

        pub fn px(&self, x: i32, y: i32) -> u32 {
            self.ed.doc.get(x, y).expect("inside the image")
        }

        /// The image as shown, layers included.
        pub fn shown(&self, x: i32, y: i32) -> u32 {
            let mut v = [0u32];
            self.ed.compose_row(y as u32, x as u32, &mut v);
            v[0]
        }

        /// Pixels of the document differing from white, sorted.
        pub fn ink(&self) -> Vec<(i32, i32)> {
            let d = &self.ed.doc;
            let mut out = Vec::new();
            for y in 0..d.height() as i32 {
                for x in 0..d.width() as i32 {
                    if d.get(x, y) != Some(0xFFFF_FFFF) {
                        out.push((x, y));
                    }
                }
            }
            out
        }
    }
}
