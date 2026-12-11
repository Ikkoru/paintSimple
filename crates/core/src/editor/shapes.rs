//! Line, Curve, Rectangle, Polygon, Ellipse and Rounded Rectangle: shapes
//! previewed in the editor's preview layer while dragged and written into
//! the document when finished, through the GDI-exact rasterisers of
//! `raster::shapes`.

use super::{Button, Editor, Pointer, Press, Response, View};

#[derive(Debug, Default)]
pub(crate) struct State {
    /// The points of a polygon or curve in progress.
    points: Vec<(i32, i32)>,
}

pub(crate) fn down(_ed: &mut Editor, _view: &mut View, _p: Pointer, _button: Button, _r: &mut Response) {}

pub(crate) fn drag(_ed: &mut Editor, _view: &mut View, _p: Pointer, _press: Press, _r: &mut Response) {}

pub(crate) fn up(_ed: &mut Editor, _view: &mut View, _p: Pointer, _press: Press, _r: &mut Response) {}

pub(crate) fn cancel(_ed: &mut Editor, _r: &mut Response) {}

pub(crate) fn hover(ed: &mut Editor, _p: Option<Pointer>, r: &mut Response) {
    ed.clear_preview(r);
    ed.tool_marks.clear();
}

/// Finishes a polygon or curve in progress, as choosing another tool does.
pub(crate) fn end(_ed: &mut Editor, _r: &mut Response) {}

/// Esc with no button held: abandons a polygon or curve in progress.
/// Returns whether there was one.
pub(crate) fn escape(_ed: &mut Editor, _r: &mut Response) -> bool {
    false
}

/// Whether a press off the image continues a shape (a polygon or curve
/// takes points anywhere once started).
pub(crate) fn takes_points_off_image(ed: &Editor) -> bool {
    !ed.shapes.points.is_empty()
}

/// The size of the shape being dragged, for the status bar.
pub(crate) fn status_size(_ed: &Editor) -> Option<(i32, i32)> {
    None
}
