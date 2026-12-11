//! The Text tool: a box dragged out on the image, typed into, and written
//! into the document when put down. The glyphs come from the app through
//! [`TextRenderer`] (GDI), so this module holds only the box's state.

use super::{Button, Editor, Key, Layer, Mark, Mods, Pointer, Press, Response, View};

/// A font as the Fonts toolbar sets it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Font {
    pub family: String,
    /// Size in points; the renderer converts at 96 pixels per inch, the
    /// image's own resolution.
    pub size_pt: u32,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
}

impl Default for Font {
    fn default() -> Self {
        Self { family: "Arial".into(), size_pt: 12, bold: false, italic: false, underline: false }
    }
}

/// Text drawn by a [`TextRenderer`]: per-pixel coverage, 0 to 255, of a
/// `w` x `h` box, row after row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextImage {
    pub w: u32,
    pub h: u32,
    pub coverage: Vec<u8>,
}

/// Draws text for the text tool; the app's implementation uses GDI.
pub trait TextRenderer: Send {
    /// `text` in `font` laid out in a `w` x `h` box, lines broken at the
    /// box's width when `wrap`.
    fn render(&mut self, text: &str, font: &Font, w: u32, h: u32, wrap: bool) -> TextImage;
}

pub(crate) struct State {
    #[allow(dead_code)]
    renderer: Box<dyn TextRenderer>,
    layer: Layer,
}

impl std::fmt::Debug for State {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("State").field("layer", &self.layer).finish_non_exhaustive()
    }
}

impl State {
    pub(crate) fn new(renderer: Box<dyn TextRenderer>) -> Self {
        Self { renderer, layer: Layer::default() }
    }

    /// The text box's contents as shown over the document.
    pub(crate) fn layer(&self) -> &Layer {
        &self.layer
    }
}

/// What an undo step remembers of the text box.
#[derive(Clone, Debug, Default)]
pub(crate) struct Snapshot {}

pub(crate) fn down(_ed: &mut Editor, _view: &mut View, _p: Pointer, _button: Button, _r: &mut Response) {}

pub(crate) fn drag(_ed: &mut Editor, _view: &mut View, _p: Pointer, _press: Press, _r: &mut Response) {}

pub(crate) fn up(_ed: &mut Editor, _view: &mut View, _p: Pointer, _press: Press, _r: &mut Response) {}

pub(crate) fn cancel(_ed: &mut Editor, _r: &mut Response) {}

pub(crate) fn hover(ed: &mut Editor, _p: Option<Pointer>, r: &mut Response) {
    ed.clear_preview(r);
    ed.tool_marks.clear();
}

/// A press on the text box's frame or handles: starts moving or resizing
/// it and returns true.
pub(crate) fn grab(_ed: &mut Editor, _view: &mut View, _p: Pointer, _button: Button, _r: &mut Response) -> bool {
    false
}

/// Writes the text box into the document and closes it.
pub(crate) fn finish(_ed: &mut Editor) -> Response {
    Response::default()
}

/// The colours, Draw Opaque or the font changed.
pub(crate) fn options_changed(_ed: &mut Editor) -> Response {
    Response::default()
}

/// Keys for the text box while one is open; returns whether it used it.
pub(crate) fn key(_ed: &mut Editor, _view: &mut View, _key: Key, _mods: Mods, _r: &mut Response) -> bool {
    false
}

pub(crate) fn input(_ed: &mut Editor, _s: &str, _r: &mut Response) {}

pub(crate) fn marks(_ed: &Editor, _out: &mut Vec<Mark>) {}

pub(crate) fn snapshot(_ed: &Editor) -> Snapshot {
    Snapshot {}
}

pub(crate) fn restore(_ed: &mut Editor, _s: &Snapshot) -> Response {
    Response::default()
}
