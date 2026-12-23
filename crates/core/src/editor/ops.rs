//! The menu commands that act on the picture or the selection as a whole:
//! Image > Flip/Rotate, Stretch/Skew, Invert Colors, Attributes and its
//! black-and-white conversion, Clear Image; Edit > Cut and Copy; replacing
//! the document (File > New and Open) and the saved state File > Save
//! compares against.
//!
//! Ported from jspaint (MIT; see `THIRD-PARTY-NOTICES.md`):
//! `apply_image_transformation` and the Image menu's commands
//! (`src/image-manipulation.js`, `src/functions.js`).
//!
//! Flip/Rotate, Stretch/Skew and Invert Colors act on the floating
//! selection when there is one, else on the whole picture, as jspaint's
//! `apply_image_transformation` does (research/jspaint-map.md section
//! 2.1). On the selection each is a soft step named "... (Selection)",
//! the selection staying afloat about the same centre. On the picture each
//! first puts down whatever is pending (a selection, a text box, a polygon)
//! and is one step: flips, quarter turns and the plain inversion store no
//! pixels; rotation by other angles and Stretch/Skew store the images
//! before and after.

use super::resample::{self, Resampling};
use super::transform::{self, Raster};
use super::{Colors, Editor, Response, new_history, select, shapes, text};
use crate::paint::{Painter, Swatch};
use crate::{Document, ImageOp, Sink, Turn};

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
    /// transparent document, as jspaint's canvas leaves them). A whole
    /// number of quarter turns is exact; a whole turn changes nothing.
    RotateDegrees(f64),
}

/// Image > Stretch/Skew's fields: stretch in percent of the current size,
/// 1 to 5000, skew in degrees, -90 to 90 (jspaint's limits, to which
/// other values are clamped), and how the new pixels are computed, where
/// jspaint has nearest neighbour only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StretchSkew {
    pub stretch_x: u32,
    pub stretch_y: u32,
    pub skew_x: i32,
    pub skew_y: i32,
    pub method: Resampling,
}

impl Default for StretchSkew {
    fn default() -> Self {
        Self { stretch_x: 100, stretch_y: 100, skew_x: 0, skew_y: 0, method: Resampling::NearestNeighbor }
    }
}

impl StretchSkew {
    fn clamped(self) -> Self {
        Self {
            stretch_x: self.stretch_x.clamp(1, 5000),
            stretch_y: self.stretch_y.clamp(1, 5000),
            skew_x: self.skew_x.clamp(-90, 90),
            skew_y: self.skew_y.clamp(-90, 90),
            method: self.method,
        }
    }

    /// 100% and no skew, which no method changes anything by.
    fn changes_nothing(self) -> bool {
        self == Self { method: self.method, ..Self::default() }
    }

    /// jspaint's step name.
    fn name(self) -> &'static str {
        match (self.skew_x != 0 || self.skew_y != 0, self.stretch_x != 100 || self.stretch_y != 100) {
            (true, true) => "Stretch and Skew",
            (true, false) => "Skew",
            (false, _) => "Stretch",
        }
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

/// What a Flip/Rotate choice does to an image.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Change {
    FlipHorizontal,
    FlipVertical,
    Turn(Turn),
    /// By an angle that is no whole quarter turn, in degrees.
    Rotate(f64),
}

/// The step's name and the change, or `None` for a choice that changes
/// nothing (a whole turn, or an angle that is no number).
fn flip_rotate_change(op: FlipRotate) -> Option<(String, Change)> {
    // jspaint names a rotation by its angle (`rotate`'s "Rotate by angle
    // N Degrees"); the menu's quarter turns pass 90 and -90.
    let rotation = |deg: f64| format!("Rotate by angle {deg} Degrees");
    Some(match op {
        FlipRotate::FlipHorizontal => ("Flip horizontal".into(), Change::FlipHorizontal),
        FlipRotate::FlipVertical => ("Flip vertical".into(), Change::FlipVertical),
        FlipRotate::Rotate(t) => {
            let deg = match t {
                Turn::Cw90 => 90.0,
                Turn::Half => 180.0,
                Turn::Ccw90 => -90.0,
            };
            (rotation(deg), Change::Turn(t))
        }
        FlipRotate::RotateDegrees(deg) => {
            if !deg.is_finite() {
                return None;
            }
            let change = match deg.rem_euclid(360.0) {
                0.0 => return None,
                90.0 => Change::Turn(Turn::Cw90),
                180.0 => Change::Turn(Turn::Half),
                270.0 => Change::Turn(Turn::Ccw90),
                _ => Change::Rotate(deg),
            };
            (rotation(deg), change)
        }
    })
}

/// `change` applied to `src`; `None` when the result would pass
/// [`MAX_PIXELS`](super::MAX_PIXELS). `fill` is what the corners a rotation leaves take.
fn flip_rotate_raster(src: &Raster, change: Change, fill: Option<Swatch>) -> Option<Raster> {
    Some(match change {
        Change::FlipHorizontal => transform::flip_horizontal(src),
        Change::FlipVertical => transform::flip_vertical(src),
        Change::Turn(t) => transform::turn(src, t),
        Change::Rotate(deg) => transform::rotation(src.w, src.h, deg)?.apply(src, fill),
    })
}

fn flip_rotate_size(w: i32, h: i32, change: Change) -> Option<(i32, i32)> {
    match change {
        Change::FlipHorizontal | Change::FlipVertical | Change::Turn(Turn::Half) => Some((w, h)),
        Change::Turn(_) => Some((h, w)),
        Change::Rotate(deg) => transform::rotation(w, h, deg).map(|warp| (warp.w, warp.h)),
    }
}

impl Editor {
    /// Image > Flip/Rotate, on the selection or the whole picture, as one
    /// undo step. Nothing when the result would be larger than the editor
    /// takes ([`flip_rotate_size`](Self::flip_rotate_size) is `None`).
    pub fn flip_rotate(&mut self, op: FlipRotate) -> Response {
        let Some((name, change)) = flip_rotate_change(op) else { return Response::default() };
        let mut r = self.cancel_press();
        if self.flip_rotate_size(op).is_none() {
            return self.finish(r);
        }
        if let Some(src) = select::raster(self) {
            if let Some(out) = flip_rotate_raster(&src, change, self.selection_fill()) {
                select::replace(self, out, &format!("{name} (Selection)"), &mut r);
            }
            return self.finish(r);
        }
        r.merge(self.commit_pending());
        match change {
            Change::FlipHorizontal => self.apply_op(ImageOp::FlipHorizontal, &name, &mut r),
            Change::FlipVertical => self.apply_op(ImageOp::FlipVertical, &name, &mut r),
            Change::Turn(t) => self.apply_op(ImageOp::Rotate(t), &name, &mut r),
            Change::Rotate(_) => {
                let fill = Some(self.erase_swatch());
                if let Some(out) = flip_rotate_raster(&self.picture(), change, fill) {
                    self.replace_picture(out, &name, &mut r);
                }
            }
        }
        self.finish(r)
    }

    /// The size Flip/Rotate would make of the selection, or of the picture
    /// without one; `None` when that is larger than the editor takes, or
    /// for a choice that changes nothing.
    pub fn flip_rotate_size(&self, op: FlipRotate) -> Option<(u32, u32)> {
        let (_, change) = flip_rotate_change(op)?;
        let (w, h) = self.target_size();
        self.allowed(flip_rotate_size(w, h, change)?)
    }

    /// Image > Stretch/Skew, on the selection or the whole picture, as one
    /// undo step. Nothing for 100% and no skew, or when the result would
    /// be larger than the editor takes (see
    /// [`stretch_skew_size`](Self::stretch_skew_size)). In
    /// black-and-white mode always by nearest neighbour, since the other
    /// methods make greys.
    pub fn stretch_skew(&mut self, s: StretchSkew) -> Response {
        let s = s.clamped();
        if s.changes_nothing() {
            return Response::default();
        }
        let mut r = self.cancel_press();
        let (w, h) = self.target_size();
        let Some(warp) = transform::stretch_skew(w, h, s).filter(|warp| self.allowed((warp.w, warp.h)).is_some())
        else {
            return self.finish(r);
        };
        let nearest = s.method == Resampling::NearestNeighbor || self.is_monochrome();
        let make = |src: &Raster, fill: Option<Swatch>| {
            if nearest { warp.apply(src, fill) } else { resample::apply(&warp, src, fill, s.method) }
        };
        if let Some(src) = select::raster(self) {
            let out = make(&src, self.selection_fill());
            select::replace(self, out, &format!("{} (Selection)", s.name()), &mut r);
            return self.finish(r);
        }
        r.merge(self.commit_pending());
        let out = make(&self.picture(), Some(self.erase_swatch()));
        self.replace_picture(out, s.name(), &mut r);
        self.finish(r)
    }

    /// The size Stretch/Skew would make of the selection, or of the
    /// picture without one; `None` when that is larger than the editor
    /// takes (a skew near 90 degrees reaches any size).
    pub fn stretch_skew_size(&self, s: StretchSkew) -> Option<(u32, u32)> {
        let (w, h) = self.target_size();
        self.allowed(transform::stretch_skew(w, h, s.clamped()).map(|warp| (warp.w, warp.h))?)
    }

    /// Image > Invert Colors, on the selection or the whole picture: red,
    /// green and blue inverted, alpha kept, fully transparent pixels left
    /// alone. In black-and-white mode an image of at most two colours
    /// swaps them instead (jspaint's `invert_monochrome`).
    pub fn invert_colors(&mut self) -> Response {
        let mut r = self.cancel_press();
        if let Some(mut src) = select::raster(self) {
            self.invert_raster(&mut src.pixels, src.mask.as_deref());
            select::replace(self, src, "Invert Colors (Selection)", &mut r);
            return self.finish(r);
        }
        r.merge(self.commit_pending());
        let mono = if self.is_monochrome() { transform::monochrome_info(self.doc.pixels(), None) } else { None };
        if mono.is_some() {
            let mut px = self.doc.pixels().to_vec();
            self.invert_raster(&mut px, None);
            self.begin();
            self.overwrite(&px);
            self.commit("Invert Colors");
            self.picture_changed(&mut r);
        } else {
            self.apply_op(ImageOp::Invert, "Invert Colors", &mut r);
        }
        self.finish(r)
    }

    /// Image > Clear Image: the whole picture in the background colour
    /// (transparent in a transparent document), after putting down a
    /// floating selection, as jspaint's `clear` does. With a blank colour
    /// set ([`set_blank`](Self::set_blank)) an opaque picture takes that
    /// instead.
    pub fn clear_image(&mut self) -> Response {
        let mut r = self.commit_pending();
        let fill = match self.blank {
            Some(c) if !self.transparent => Swatch::Color(c),
            _ => self.erase_swatch(),
        };
        let (w, h) = (self.doc.width() as i32, self.doc.height() as i32);
        self.begin();
        let mut paint = Painter::new(&mut self.doc, fill);
        for y in 0..h {
            paint.span(y, 0, w);
        }
        self.commit("Clear Image");
        self.picture_changed(&mut r);
        self.finish(r)
    }

    /// The colour Clear Image fills an opaque picture with; `None` for the
    /// background colour, as in Paint. A black blank makes the default
    /// colours, which File > New and Open reset to, white on black; colours
    /// still at the old default change with it.
    pub fn set_blank(&mut self, color: Option<u32>) -> Response {
        let old = self.default_colors();
        self.blank = color;
        let new = self.default_colors();
        if new != old && self.colors == old && !self.is_monochrome() {
            self.set_colors(new)
        } else {
            Response::default()
        }
    }

    /// The primary and secondary colours a picture starts with: black on
    /// white, or white on black on a black blank.
    pub(crate) fn default_colors(&self) -> Colors {
        const BLACK: u32 = 0xFF00_0000;
        const WHITE: u32 = 0xFFFF_FFFF;
        if self.blank == Some(BLACK) { Colors::solid(WHITE, BLACK, None) } else { Colors::solid(BLACK, WHITE, None) }
    }

    /// Recolours a picture that is still the blank it started as: nothing
    /// done to it (its first history state, nothing floating, no text)
    /// and every pixel `from`. Then every pixel becomes `to`, with no
    /// history step, and true; otherwise nothing changes.
    pub fn recolor_blank(&mut self, from: u32, to: u32) -> (bool, Response) {
        let untouched = self.history.node_count() == 1
            && !self.history.is_open()
            && !self.has_selection()
            && !text::has_text(self)
            && self.doc.pixels().iter().all(|&p| p == from);
        if !untouched || from == to {
            return (false, Response::default());
        }
        let (w, h) = (self.doc.width(), self.doc.height());
        let budget = self.history.budget();
        self.doc = Document::new(w, h, to);
        self.doc.mark_all_dirty();
        self.history = new_history(&self.doc, budget);
        self.saved = Some(self.history.root());
        let mut r = Response::default();
        self.picture_changed(&mut r);
        (true, self.finish(r))
    }

    /// The picture's attributes as Image > Attributes shows them.
    pub fn attributes(&self) -> Attributes {
        Attributes {
            width: self.doc.width(),
            height: self.doc.height(),
            monochrome: self.is_monochrome(),
            transparent: self.transparent,
        }
    }

    /// Image > Attributes' OK, in jspaint's order (`image_attributes`):
    ///
    /// 1. Transparent or Opaque is set.
    /// 2. A change of Colors / Black and white puts down whatever is
    ///    pending and switches the palette ([`is_monochrome`]); the
    ///    picture is not changed yet.
    /// 3. A new size (at least 1, at most what the editor takes) crops or
    ///    extends the picture at the right and bottom as the step "Resize
    ///    Canvas", the new area in the background colour (transparent in a
    ///    transparent document). A floating selection stays afloat.
    /// 4. Opaque, a picture with any pixel of alpha below 253 is drawn
    ///    over the background colour as the step "Make Opaque".
    ///
    /// When black and white was just turned on, the caller then asks
    /// [`needs_monochrome_conversion`] and, if so, shows the threshold
    /// dialog, which drives [`make_monochrome`].
    ///
    /// [`is_monochrome`]: Self::is_monochrome
    /// [`needs_monochrome_conversion`]: Self::needs_monochrome_conversion
    /// [`make_monochrome`]: Self::make_monochrome
    pub fn set_attributes(&mut self, a: Attributes) -> Response {
        let mut r = self.cancel_press();
        if a.transparent != self.transparent {
            self.transparent = a.transparent;
            r.chrome = true;
        }
        if a.monochrome != self.is_monochrome() {
            // jspaint melds the selection so that the colours it counts
            // are those of the picture with the selection.
            r.merge(self.commit_pending());
            r.merge(self.set_monochrome(a.monochrome));
        }
        let (w, h) = (a.width.max(1), a.height.max(1));
        if (w, h) != (self.doc.width(), self.doc.height()) && self.may_resize(w, h) {
            self.cancel_op(&mut r);
            let fill = self.erase_color();
            self.apply_op(ImageOp::ResizeCanvas { width: w, height: h, dx: 0, dy: 0, fill }, "Resize Canvas", &mut r);
        }
        if !self.transparent && transform::has_translucency(self.doc.pixels()) {
            let mut px = self.doc.pixels().to_vec();
            transform::make_opaque(&mut px, self.doc.width() as usize, self.colors.secondary);
            self.begin();
            self.overwrite(&px);
            self.commit("Make Opaque");
            self.picture_changed(&mut r);
        }
        self.finish(r)
    }

    /// The black-and-white conversion's threshold dialog, from 0 to 1
    /// (jspaint's slider, 0.5 at first): the picture as it was when the
    /// dialog opened, opaque white where the mean of red, green and blue
    /// is above `threshold` and opaque black elsewhere. The first call
    /// makes the step "Make Monochrome"; later ones, while that step is
    /// current, change it in place, as jspaint's `make_or_update_undoable`
    /// does.
    pub fn make_monochrome(&mut self, threshold: f64) -> Response {
        let mut r = self.commit_pending();
        let current = self.history.current();
        let ongoing = match &self.colorbox.converting {
            Some((id, _)) => *id == current && self.history.children(current).is_empty(),
            None => false,
        };
        if !ongoing {
            self.colorbox.converting = Some((current, self.doc.pixels().to_vec()));
        }
        let Some((_, original)) = &self.colorbox.converting else { unreachable!("set above") };
        let mut px = original.clone();
        transform::threshold(&mut px, threshold);
        self.begin();
        self.overwrite(&px);
        let meta = self.snapshot();
        let id = if ongoing {
            self.history.amend(&mut self.doc, MAKE_MONOCHROME, meta)
        } else {
            self.history.commit(&mut self.doc, MAKE_MONOCHROME, meta)
        };
        if let Some((step, _)) = &mut self.colorbox.converting {
            *step = id;
        }
        self.picture_changed(&mut r);
        self.finish(r)
    }

    /// The threshold dialog closed: with OK the picture stays converted;
    /// with Cancel the conversion is undone, or, if the step it made is no
    /// longer current, the picture as it was goes back as the step "Cancel
    /// Make Monochrome" (jspaint's Cancel).
    pub fn end_make_monochrome(&mut self, keep: bool) -> Response {
        let Some((id, original)) = self.colorbox.converting.take() else { return Response::default() };
        if keep {
            return Response::default();
        }
        if self.history.current() == id {
            return self.undo();
        }
        let mut r = self.commit_pending();
        if original.len() == self.doc.pixels().len() {
            self.begin();
            self.overwrite(&original);
            self.commit("Cancel Make Monochrome");
            self.picture_changed(&mut r);
        }
        self.finish(r)
    }

    /// The selection's pixels as shown, for Edit > Copy and Copy To, as
    /// jspaint copies the selection's canvas: pixels outside a free-form
    /// outline, fully transparent ones, and, drawn transparent, those of
    /// the secondary colour come out as `0x00000000`: a program that
    /// ignores alpha would show whatever colour they kept. `None` without a
    /// selection.
    pub fn copy_selection(&self) -> Option<Pixels> {
        let layer = self.selection_layer()?;
        let rect = layer.rect();
        let pixels = (rect.y..rect.bottom())
            .flat_map(|y| (rect.x..rect.right()).map(move |x| layer.get(x, y).filter(|p| p >> 24 > 0).unwrap_or(0)))
            .collect();
        Some(Pixels { width: rect.w as u32, height: rect.h as u32, pixels })
    }

    /// Edit > Cut: what [`copy_selection`](Self::copy_selection) gives,
    /// then the selection gone as the step "Cut", its hole left.
    pub fn cut(&mut self) -> (Option<Pixels>, Response) {
        let mut r = self.cancel_press();
        let pixels = self.copy_selection();
        select::cut(self, &mut r);
        (pixels, self.finish(r))
    }

    /// File > New and Open: `doc` replaces the picture and the history
    /// starts again from it, as the step "New", which is the saved state.
    /// What was pending (a floating selection, a text box, a polygon or
    /// curve in progress, a press) goes without being written. The colours
    /// go back to black on white, or to the palette's base colours when
    /// black-and-white mode stays or ends (jspaint's
    /// `reset_selected_colors`); that mode stays for a picture of at most
    /// two colours and ends for any other. `transparent` sets the document's mode, as
    /// opening an image with translucent pixels does in jspaint. The
    /// history's memory budget carries over.
    pub fn replace_document(&mut self, doc: Document, transparent: bool) -> Response {
        let mut r = self.cancel_press();
        shapes::escape(self, &mut r);
        select::reset(self, &mut r);
        text::reset(self, &mut r);
        self.clear_preview(&mut r);
        let budget = self.history.budget();
        self.doc = doc;
        self.doc.mark_all_dirty();
        self.history = new_history(&self.doc, budget);
        self.saved = Some(self.history.root());
        self.transparent = transparent;
        self.colorbox.converting = None;
        r.merge(self.monochrome_for_new_document());
        self.picture_changed(&mut r);
        r.view_changed = true;
        r.chrome = true;
        if let Some(p) = self.hover {
            r.merge(self.route_hover(p));
        }
        self.finish(r)
    }

    /// Whether the picture differs from the state last marked saved (or the
    /// one it was opened or created in): any step away from it, even one
    /// that changed no pixel, as jspaint counts them, but not a step back
    /// to it. An open text box with text in it counts too, since no step
    /// holds that text yet.
    pub fn is_modified(&self) -> bool {
        self.saved != Some(self.history.current()) || text::has_text(self)
    }

    /// Whether the picture as shown (the floating selection put down)
    /// differs in its pixels from the state last marked saved: the save
    /// prompts ask by this. Unlike [`is_modified`](Self::is_modified),
    /// steps that together change no pixel do not count: a selection
    /// lifted and left or put back where it was, Clear Image, the eraser
    /// or a moved selection on a blank picture. A step that is not tile
    /// deltas (a flip, a resize) counts, as does an unfinished stroke or
    /// a saved state the history no longer holds.
    pub fn differs_from_saved(&self) -> bool {
        if !self.is_modified() {
            return false;
        }
        if text::has_text(self) || self.history.is_open() {
            return true;
        }
        let Some(saved) = self.saved.filter(|&s| self.history.contains(s)) else { return true };
        let layer = self.select.layer();
        let shown = |x: i32, y: i32| layer.over(x, y, self.doc.get(x, y).unwrap_or(0));
        // Whether tile `t` as shown differs from the saved pixels, which
        // are the document's XOR `xor` (no `xor`: the document's own).
        let tile_differs = |t: u32, xor: Option<&[u32]>| {
            let r = self.doc.tile_rect(t);
            (0..r.h).any(|dy| {
                (0..r.w).any(|dx| {
                    let (x, y) = (r.x + dx, r.y + dy);
                    let d = xor.map_or(0, |v| v[(dy * r.w + dx) as usize]);
                    shown(x, y) != self.doc.get(x, y).unwrap_or(0) ^ d
                })
            })
        };
        let mut seen = std::collections::HashSet::new();
        let mut differs = false;
        let walked = self.history.for_each_difference(&self.doc, saved, self.history.current(), |t, xor| {
            seen.insert(t);
            differs = tile_differs(t, Some(xor));
            !differs
        });
        if walked.is_none() || differs {
            return true;
        }
        // Under the floating selection, where no step changed the
        // document, the saved pixels are the document's.
        let r = layer.rect().intersect(&self.doc.bounds());
        if r.is_empty() {
            return false;
        }
        let (tile, tiles_x) = (crate::document::TILE as i32, self.doc.width().div_ceil(crate::document::TILE));
        (r.y / tile..=(r.bottom() - 1) / tile).any(|ty| {
            (r.x / tile..=(r.right() - 1) / tile).any(|tx| {
                let t = ty as u32 * tiles_x + tx as u32;
                !seen.contains(&t) && tile_differs(t, None)
            })
        })
    }

    /// File > Save succeeded: the current step is the saved state. Save
    /// puts down what is pending ([`commit_pending`](Self::commit_pending))
    /// before reading the pixels, so that this is the step they came from.
    pub fn mark_saved(&mut self) {
        self.saved = Some(self.history.current());
    }

    // ---- Helpers.

    /// The size of what the Image menu changes: the floating selection, or
    /// the picture.
    fn target_size(&self) -> (i32, i32) {
        select::size(self).unwrap_or((self.doc.width() as i32, self.doc.height() as i32))
    }

    /// `size`, where the Image menu may make it of what it changes.
    fn allowed(&self, (w, h): (i32, i32)) -> Option<(u32, u32)> {
        let (now_w, now_h) = self.target_size();
        self.may_make(w, h, i64::from(now_w) * i64::from(now_h)).then_some((w as u32, h as u32))
    }

    /// The picture's pixels as an image the transforms take.
    fn picture(&self) -> Raster {
        Raster::new(self.doc.width() as i32, self.doc.height() as i32, self.doc.pixels().to_vec(), None)
    }

    /// What a rotated or skewed selection's new corners take: the
    /// background colour, as jspaint fills its new canvas with it, or
    /// nothing in a transparent document, where they stay out of the
    /// selection.
    fn selection_fill(&self) -> Option<Swatch> {
        if self.transparent { None } else { Some(self.colors.secondary) }
    }

    /// Inverts `px` as Invert Colors does in the current mode.
    fn invert_raster(&self, px: &mut [u32], mask: Option<&[bool]>) {
        let mono = if self.is_monochrome() { transform::monochrome_info(px, mask) } else { None };
        match mono {
            Some(info) => {
                let (first, second) = self.base_colors();
                transform::invert_monochrome(px, mask, &info, first, second);
            }
            None => transform::invert_rgb(px, mask),
        }
    }

    /// A whole-picture operation as the step `name`.
    fn apply_op(&mut self, op: ImageOp, name: &str, r: &mut Response) {
        let meta = self.snapshot();
        self.history.apply(&mut self.doc, op, name, meta);
        self.picture_changed(r);
    }

    /// `img` in place of the picture as the step `name`.
    fn replace_picture(&mut self, img: Raster, name: &str, r: &mut Response) {
        let meta = self.snapshot();
        self.history.replace(&mut self.doc, img.w as u32, img.h as u32, img.pixels, name, meta);
        self.picture_changed(r);
    }

    /// Writes `px`, a whole picture's pixels, where they differ from the
    /// document's, inside an open operation: only the differing stretch of
    /// each row is written, so the step holds only the tiles it changed.
    pub(crate) fn overwrite(&mut self, px: &[u32]) {
        let w = self.doc.width() as usize;
        assert_eq!(px.len(), self.doc.pixels().len(), "a pixel for each of the picture's");
        for (y, new) in px.chunks_exact(w).enumerate() {
            let old = self.doc.row(y as u32);
            let Some(a) = (0..w).find(|&x| old[x] != new[x]) else { continue };
            let b = (a..w).rfind(|&x| old[x] != new[x]).expect("a differs") + 1;
            if let Some((_, out)) = self.doc.span_mut(y as i32, a as i32, b as i32) {
                out.copy_from_slice(&new[a..b]);
            }
        }
    }

    /// The picture's pixels or size changed: repaint it all, and follow a
    /// new size in the editor's view.
    pub(crate) fn picture_changed(&mut self, r: &mut Response) {
        r.redraw_all = true;
        r.status = true;
        let (w, h) = (self.doc.width() as i32, self.doc.height() as i32);
        if (self.view.image_w, self.view.image_h) != (w, h) {
            self.view.image_w = w;
            self.view.image_h = h;
            self.view.clamp_scroll();
            r.view_changed = true;
        }
    }
}

const MAKE_MONOCHROME: &str = "Make Monochrome";

#[cfg(test)]
mod tests {
    use super::super::testing::Rig;
    use super::super::*;
    use super::*;

    const WHITE: u32 = 0xFFFF_FFFF;
    const BLACK: u32 = 0xFF00_0000;
    const GREEN: u32 = 0xFF00_FF00;

    fn numbered(w: u32, h: u32) -> Rig {
        let mut t = Rig::new(w, h);
        let mut doc = Document::new(w, h, 0);
        for y in 0..h as i32 {
            for x in 0..w as i32 {
                doc.put(x, y, 0xFF80_0000 | (y as u32) << 8 | x as u32);
            }
        }
        t.ed = Editor::new(doc, Box::new(text::CellText));
        t
    }

    /// A picture of pseudo-random opaque pixels, which the history cannot
    /// compress: what a step stores shows in its size.
    fn noise(w: u32, h: u32) -> Rig {
        let mut t = Rig::new(w, h);
        let mut doc = Document::new(w, h, 0);
        let mut s = 0x9E37_79B9_u32;
        for y in 0..h as i32 {
            for x in 0..w as i32 {
                s ^= s << 13;
                s ^= s >> 17;
                s ^= s << 5;
                doc.put(x, y, 0xFF00_0000 | s);
            }
        }
        t.ed = Editor::new(doc, Box::new(text::CellText));
        t
    }

    fn current_bytes(t: &Rig) -> usize {
        let h = t.ed.history();
        h.node_bytes(h.current())
    }

    #[test]
    fn exact_turns_store_no_pixels_and_other_angles_do() {
        let mut t = noise(128, 96);
        let picture = 128 * 96 * 4;
        for op in [FlipRotate::FlipHorizontal, FlipRotate::FlipVertical, FlipRotate::Rotate(Turn::Cw90)] {
            let _ = t.ed.flip_rotate(op);
            assert!(current_bytes(&t) < picture / 16, "{op:?}: {} bytes", current_bytes(&t));
        }
        let _ = t.ed.invert_colors();
        assert!(current_bytes(&t) < picture / 16, "Invert Colors");
        let _ = t.ed.flip_rotate(FlipRotate::RotateDegrees(30.0));
        assert!(current_bytes(&t) >= picture, "both images");
    }

    #[test]
    fn a_new_size_reaches_the_editors_view() {
        let mut t = numbered(10, 6);
        let r = t.ed.flip_rotate(FlipRotate::Rotate(Turn::Cw90));
        assert!(r.view_changed && r.status);
        assert_eq!((t.ed.view.image_w, t.ed.view.image_h), (6, 10));
        let r = t.ed.flip_rotate(FlipRotate::FlipVertical);
        assert!(r.redraw_all && !r.view_changed, "same size");
    }

    #[test]
    fn a_resize_leaves_the_selection_afloat() {
        let mut t = numbered(20, 20);
        let _ = t.ed.select_tool(ToolId::Select);
        t.drag(&[(2, 2), (5, 5)], Button::Left);
        let a = t.ed.attributes();
        let _ = t.ed.set_attributes(Attributes { width: 30, ..a });
        assert!(t.ed.has_selection(), "jspaint resizes without melding it");
        assert_eq!(t.ed.history().name(t.ed.history().current()), "Resize Canvas");
        // Switching to black and white puts it down first.
        let _ = t.ed.set_attributes(Attributes { width: 30, monochrome: true, ..a });
        assert!(!t.ed.has_selection());
    }

    #[test]
    fn the_threshold_step_is_one_step_while_the_slider_moves() {
        let mut t = numbered(8, 8);
        let _ = t.ed.set_attributes(Attributes { monochrome: true, ..t.ed.attributes() });
        let _ = t.ed.make_monochrome(0.5);
        let id = t.ed.history().current();
        for v in [0.1, 0.9, 0.3] {
            let _ = t.ed.make_monochrome(v);
            assert_eq!(t.ed.history().current(), id);
        }
        let mut want = t.ed.colorbox.converting.as_ref().unwrap().1.clone();
        transform::threshold(&mut want, 0.3);
        assert_eq!(t.ed.doc.pixels(), &want[..]);
        // Once another step follows it, Cancel puts the picture back as a
        // step of its own.
        let _ = t.ed.undo();
        let _ = t.ed.redo();
        t.drag(&[(0, 0)], Button::Left);
        let _ = t.ed.end_make_monochrome(false);
        assert_eq!(t.ed.history().name(t.ed.history().current()), "Cancel Make Monochrome");
        assert_eq!(t.ed.doc.get(5, 5), Some(0xFF80_0505));
    }

    #[test]
    fn clear_image_paints_a_patterned_background() {
        let mut t = Rig::new(10, 10);
        let _ = t.ed.set_attributes(Attributes { monochrome: true, ..t.ed.attributes() });
        let _ = t.ed.pick_swatch(7, Button::Right, false);
        let Swatch::Pattern(p) = t.ed.colors().secondary else { panic!("a dither") };
        let _ = t.ed.clear_image();
        for (x, y) in [(0, 0), (1, 0), (3, 5), (9, 9)] {
            assert_eq!(t.px(x, y), p.at(x, y));
        }
    }

    #[test]
    fn a_one_colour_selection_inverts_to_the_other_base_colour() {
        let mut t = Rig::new(10, 10);
        let _ = t.ed.set_attributes(Attributes { monochrome: true, ..t.ed.attributes() });
        let _ = t.ed.select_tool(ToolId::Select);
        t.drag(&[(2, 2), (5, 5)], Button::Left);
        let _ = t.ed.invert_colors();
        assert_eq!(t.shown(3, 3), BLACK, "white becomes the first swatch");
        let _ = t.ed.invert_colors();
        assert_eq!(t.shown(3, 3), WHITE);
    }

    #[test]
    fn a_two_colour_picture_swaps_its_colours_in_black_and_white() {
        const RED: u32 = 0xFFFF_0000;
        let mut t = Rig::new(4, 4);
        let _ = t.ed.set_attributes(Attributes { monochrome: true, ..t.ed.attributes() });
        let _ = t.ed.clear_image();
        t.ed.colors.primary = Swatch::Color(RED);
        t.drag(&[(1, 1)], Button::Left);
        let _ = t.ed.invert_colors();
        assert_eq!((t.px(0, 0), t.px(1, 1)), (RED, WHITE), "not the RGB inverse");
        assert_eq!(t.ed.history().name(t.ed.history().current()), "Invert Colors");
        let _ = t.ed.undo();
        assert_eq!((t.px(0, 0), t.px(1, 1)), (WHITE, RED));
    }

    #[test]
    fn replacing_the_document_keeps_the_budget_and_ends_the_mode_for_colour() {
        let mut t = Rig::new(10, 10);
        t.ed.history.set_budget(1 << 20);
        let _ = t.ed.set_attributes(Attributes { monochrome: true, ..t.ed.attributes() });
        let mut two = Document::new(4, 4, WHITE);
        two.put(1, 1, BLACK);
        let _ = t.ed.replace_document(two, false);
        assert!(t.ed.is_monochrome(), "two colours keep it");
        assert_eq!(t.ed.history().budget(), 1 << 20);
        let mut three = Document::new(4, 4, WHITE);
        three.put(1, 1, GREEN);
        three.put(2, 2, BLACK);
        let r = t.ed.replace_document(three, false);
        assert!(r.chrome);
        assert!(!t.ed.is_monochrome());
        assert_eq!(t.ed.palette_colors(), DEFAULT_PALETTE.to_vec());
    }

    #[test]
    fn names_follow_jspaint() {
        let name = |op| flip_rotate_change(op).map(|(n, _)| n);
        assert_eq!(name(FlipRotate::RotateDegrees(12.5)).as_deref(), Some("Rotate by angle 12.5 Degrees"));
        assert_eq!(name(FlipRotate::RotateDegrees(270.0)).as_deref(), Some("Rotate by angle 270 Degrees"));
        assert_eq!(flip_rotate_change(FlipRotate::RotateDegrees(450.0)).unwrap().1, Change::Turn(Turn::Cw90));
        assert_eq!(name(FlipRotate::RotateDegrees(-360.0)), None);
        let s = |sx, sy, kx, ky| {
            StretchSkew { stretch_x: sx, stretch_y: sy, skew_x: kx, skew_y: ky, ..StretchSkew::default() }.name()
        };
        assert_eq!((s(150, 100, 0, 0), s(100, 100, 0, 5), s(100, 99, 0, 5)), ("Stretch", "Skew", "Stretch and Skew"));
        let c = StretchSkew { stretch_x: 0, stretch_y: 9000, skew_x: -100, skew_y: 100, ..StretchSkew::default() }
            .clamped();
        assert_eq!(c, StretchSkew { stretch_x: 1, stretch_y: 5000, skew_x: -90, skew_y: 90, ..StretchSkew::default() });
    }

    #[test]
    fn a_blank_takes_the_theme_colour_until_touched() {
        let red = 0xFFFF_0000;
        let mut t = Rig::new(10, 10);
        let _ = t.ed.set_blank(Some(BLACK));
        let _ = t.ed.clear_image();
        assert_eq!(t.ed.doc().pixels(), &[BLACK; 100][..], "Clear Image takes the blank colour");
        assert!(!t.ed.recolor_blank(BLACK, red).0, "a step was taken");
        let mut t = Rig::new(10, 10);
        assert!(!t.ed.recolor_blank(BLACK, red).0, "not all the colour it came from");
        assert!(t.ed.recolor_blank(WHITE, red).0);
        assert_eq!(t.ed.doc().pixels(), &[red; 100][..]);
        assert!(!t.ed.is_modified() && !t.ed.history().can_undo(), "no step");
        let _ = t.ed.set_blank(None);
        let _ = t.ed.clear_image();
        assert_eq!(t.ed.doc().pixels(), &[WHITE; 100][..], "without one, the background colour");
    }

    #[test]
    fn a_black_blank_draws_white_on_black() {
        let red = 0xFFFF_0000;
        let mut t = Rig::new(10, 10);
        let solid = |p, s| Colors::solid(p, s, None);
        let _ = t.ed.set_blank(Some(BLACK));
        assert_eq!(t.ed.colors(), solid(WHITE, BLACK), "the default colours swap");
        let _ = t.ed.set_blank(Some(red));
        assert_eq!(t.ed.colors(), solid(BLACK, WHITE), "and swap back on another blank");
        let _ = t.ed.set_blank(Some(BLACK));
        let _ = t.ed.set_colors(solid(red, BLACK));
        let _ = t.ed.set_blank(None);
        assert_eq!(t.ed.colors(), solid(red, BLACK), "colours the user chose stay");
        let _ = t.ed.set_blank(Some(BLACK));
        let _ = t.ed.replace_document(Document::new(4, 4, BLACK), false);
        assert_eq!(t.ed.colors(), solid(WHITE, BLACK), "File > New resets to them");
    }

    #[test]
    fn steps_that_change_no_pixel_need_no_save() {
        let mut t = Rig::new(200, 150);
        assert!(!t.ed.differs_from_saved());
        let _ = t.ed.select_tool(ToolId::FreeFormSelect);
        t.drag(&[(10, 10), (120, 20), (90, 100), (10, 10)], Button::Left);
        assert!(t.ed.is_modified() && !t.ed.differs_from_saved(), "a free-form selection, floating");
        let _ = t.ed.commit_pending();
        assert!(!t.ed.differs_from_saved(), "and put down");
        let _ = t.ed.select_tool(ToolId::Select);
        t.drag(&[(5, 5), (100, 80)], Button::Left);
        t.drag(&[(50, 40), (150, 120)], Button::Left);
        let _ = t.ed.commit_pending();
        assert!(!t.ed.differs_from_saved(), "a blank selection moved");
        let _ = t.ed.clear_image();
        let _ = t.ed.select_tool(ToolId::Eraser);
        t.drag(&[(20, 20), (180, 130)], Button::Left);
        assert!(!t.ed.differs_from_saved(), "Clear Image and the eraser on white");
        // Two steps of one repeated delta each, which cancel.
        let _ = t.ed.set_colors(Colors::solid(BLACK, BLACK, None));
        let _ = t.ed.clear_image();
        assert!(t.ed.differs_from_saved(), "cleared to black");
        let _ = t.ed.set_colors(Colors::solid(BLACK, WHITE, None));
        let _ = t.ed.clear_image();
        assert!(!t.ed.differs_from_saved(), "and back to white");
        let _ = t.ed.select_tool(ToolId::Pencil);
        t.drag(&[(30, 30), (60, 30)], Button::Left);
        assert!(t.ed.differs_from_saved(), "a pencil line");
    }

    #[test]
    fn a_selection_counts_once_moved_off_its_place() {
        let mut t = numbered(130, 70);
        let _ = t.ed.select_all();
        assert!(!t.ed.differs_from_saved(), "lifted where it was");
        let _ = t.ed.commit_pending();
        assert!(!t.ed.differs_from_saved(), "put back");
        let _ = t.ed.select_tool(ToolId::Select);
        t.drag(&[(10, 10), (40, 30)], Button::Left);
        assert!(!t.ed.differs_from_saved(), "lifted: the hole is covered");
        t.drag(&[(20, 20), (25, 20)], Button::Left);
        assert!(t.ed.differs_from_saved(), "moved");
    }

    #[test]
    fn a_paste_or_a_flip_counts() {
        let mut t = Rig::new(100, 100);
        let view = t.view;
        let _ = t.ed.paste(&view, 1, 1, vec![BLACK]);
        assert!(t.ed.differs_from_saved(), "a paste over an unchanged document");
        let mut t = Rig::new(100, 100);
        let _ = t.ed.flip_rotate(FlipRotate::FlipHorizontal);
        assert!(t.ed.differs_from_saved(), "a step that is not tile deltas");
    }
}
