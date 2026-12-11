//! Select and Free-Form Select, and the floating selection they make.

use super::{Button, Editor, Key, Layer, Mark, Mods, Pointer, Press, Response, View};

#[derive(Debug, Default)]
pub(crate) struct State {
    layer: Layer,
}

impl State {
    /// The floating selection as shown over the document.
    pub(crate) fn layer(&self) -> &Layer {
        &self.layer
    }
}

/// What an undo step remembers of the floating selection.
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

/// A press on the floating selection or its handles, whatever the tool:
/// starts moving or resizing it and returns true.
pub(crate) fn grab(_ed: &mut Editor, _view: &mut View, _p: Pointer, _button: Button, _r: &mut Response) -> bool {
    false
}

/// Puts the floating selection down into the document.
pub(crate) fn finish(_ed: &mut Editor) -> Response {
    Response::default()
}

/// The colours or Draw Opaque changed: a transparent selection shows
/// through a different background colour.
pub(crate) fn options_changed(_ed: &mut Editor) -> Response {
    Response::default()
}

pub(crate) fn key(_ed: &mut Editor, _view: &mut View, _key: Key, _mods: Mods, _r: &mut Response) -> bool {
    false
}

pub(crate) fn marks(_ed: &Editor, _out: &mut Vec<Mark>) {}

pub(crate) fn snapshot(_ed: &Editor) -> Snapshot {
    Snapshot {}
}

/// Undo or redo arrived at a step: shows the selection as it was there.
pub(crate) fn restore(_ed: &mut Editor, _s: &Snapshot) -> Response {
    Response::default()
}

/// The selection's size, for the status bar.
pub(crate) fn status_size(_ed: &Editor) -> Option<(i32, i32)> {
    None
}
