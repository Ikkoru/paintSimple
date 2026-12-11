//! The menu commands that act on the picture or the selection as a whole:
//! Image > Flip/Rotate, Stretch/Skew, Invert Colors, Attributes, Clear
//! Image; Edit > Cut and Copy; the palette (Colors > Edit, Get and Save
//! Colors); replacing the document (File > New and Open) and the saved
//! state File > Save compares against.
//!
//! Each acts on the floating selection when there is one, else on the
//! whole picture, as jspaint's `image_flip_and_rotate`,
//! `image_stretch_and_skew` and `image_invert_colors` do
//! (research/jspaint-map.md section 2.1).

use crate::{Document, Response, Turn};

use super::Editor;

/// jspaint's default palette (`color-data.js`), two rows of 14.
pub const DEFAULT_PALETTE: [u32; 28] = [
    0xFF000000, 0xFF808080, 0xFF800000, 0xFF808000, 0xFF008000, 0xFF008080, 0xFF000080, 0xFF800080, 0xFF808040,
    0xFF004040, 0xFF0080FF, 0xFF004080, 0xFF4000FF, 0xFF804000, //
    0xFFFFFFFF, 0xFFC0C0C0, 0xFFFF0000, 0xFFFFFF00, 0xFF00FF00, 0xFF00FFFF, 0xFF0000FF, 0xFFFF00FF, 0xFFFFFF80,
    0xFF00FF80, 0xFF80FFFF, 0xFF8080FF, 0xFFFF0080, 0xFFFF8040,
];

/// Image > Flip/Rotate's choices.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FlipRotate {
    FlipHorizontal,
    FlipVertical,
    /// A quarter, half or three-quarter turn, exact.
    Rotate(Turn),
    /// Any angle in degrees, clockwise, nearest-neighbour: the picture or
    /// selection grows to hold the turned image, the corners it leaves
    /// uncovered taking the background colour (transparent in a
    /// transparent document, as jspaint's canvas leaves them).
    RotateDegrees(f64),
}

/// Image > Stretch/Skew's fields: stretch in percent of the current size,
/// skew in degrees.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StretchSkew {
    pub stretch_x: u32,
    pub stretch_y: u32,
    pub skew_x: i32,
    pub skew_y: i32,
}

impl Default for StretchSkew {
    fn default() -> Self {
        Self { stretch_x: 100, stretch_y: 100, skew_x: 0, skew_y: 0 }
    }
}

/// Image > Attributes: the picture's size and its colour mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Attributes {
    pub width: u32,
    pub height: u32,
    /// Black and white rather than Colors.
    pub monochrome: bool,
    /// Transparent rather than Opaque (jspaint's addition).
    pub transparent: bool,
}

/// A rectangle of pixels for the clipboard or a file: `0xAARRGGBB`, rows
/// top to bottom.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u32>,
}

impl Editor {
    /// Image > Flip/Rotate, on the selection or the whole picture, as one
    /// undo step.
    pub fn flip_rotate(&mut self, op: FlipRotate) -> Response {
        let _ = op;
        Response::default()
    }

    /// Image > Stretch/Skew, on the selection or the whole picture.
    pub fn stretch_skew(&mut self, s: StretchSkew) -> Response {
        let _ = s;
        Response::default()
    }

    /// Image > Invert Colors, on the selection or the whole picture.
    pub fn invert_colors(&mut self) -> Response {
        Response::default()
    }

    /// Image > Clear Image: the whole picture in the background colour
    /// (transparent in a transparent document).
    pub fn clear_image(&mut self) -> Response {
        Response::default()
    }

    /// The picture's attributes as Image > Attributes shows them.
    pub fn attributes(&self) -> Attributes {
        Attributes {
            width: self.doc.width(),
            height: self.doc.height(),
            monochrome: false,
            transparent: self.transparent,
        }
    }

    /// Image > Attributes' OK: a new size crops or extends the picture at
    /// the right and bottom, the new area in the background colour.
    pub fn set_attributes(&mut self, a: Attributes) -> Response {
        let _ = a;
        Response::default()
    }

    /// The selection's pixels, for Edit > Copy and Copy To; `None` without
    /// a selection.
    pub fn copy_selection(&self) -> Option<Pixels> {
        None
    }

    /// Edit > Cut: what [`copy_selection`](Self::copy_selection) gives,
    /// then the selection cleared.
    pub fn cut(&mut self) -> (Option<Pixels>, Response) {
        (None, Response::default())
    }

    /// The colour box's swatches, two rows of 14.
    pub fn palette(&self) -> &[u32] {
        &self.palette
    }

    /// Colors > Get Colors, or Edit Colors changing one swatch.
    pub fn set_palette(&mut self, palette: Vec<u32>) -> Response {
        self.palette = palette;
        Response { chrome: true, ..Default::default() }
    }

    /// File > New and Open: `doc` replaces the picture and the history
    /// starts again from it; `transparent` sets the document's mode, as
    /// opening an image with translucent pixels does in jspaint.
    pub fn replace_document(&mut self, doc: Document, transparent: bool) -> Response {
        let _ = (doc, transparent);
        Response::default()
    }

    /// Whether the picture differs from the state last marked saved (or
    /// the one it was opened or created in).
    pub fn is_modified(&self) -> bool {
        false
    }

    /// File > Save succeeded: the current state is the saved one.
    pub fn mark_saved(&mut self) {}
}
