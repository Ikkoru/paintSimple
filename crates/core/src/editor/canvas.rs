//! The canvas's eight resize handles, in the workspace around the image.

use super::{Button, Editor, Mark, Pointer, Response, View};

#[derive(Debug, Default)]
pub(crate) struct State {
    /// A handle is being dragged.
    dragging: bool,
}

/// A press on a canvas handle starts resizing; returns whether it was one.
pub(crate) fn pointer_down(
    _ed: &mut Editor,
    _view: &mut View,
    _p: Pointer,
    _button: Button,
    _r: &mut Response,
) -> bool {
    false
}

pub(crate) fn dragging(ed: &Editor) -> bool {
    ed.canvas.dragging
}

pub(crate) fn drag(_ed: &mut Editor, _view: &mut View, _p: Pointer, _r: &mut Response) {}

pub(crate) fn up(_ed: &mut Editor, _view: &mut View, _p: Pointer, _r: &mut Response) {}

pub(crate) fn cancel(_ed: &mut Editor, _r: &mut Response) {}

pub(crate) fn marks(_ed: &Editor, _out: &mut Vec<Mark>) {}
