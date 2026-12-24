//! What the editor shows over the document without writing it: layers of
//! image pixels (a shape being dragged, a floating selection, a text box,
//! a tool's hover preview) and marks drawn at screen resolution (outlines,
//! selection borders, handles).

use std::sync::Arc;

use crate::paint::{self, Swatch};
use crate::{Document, Rect, Sink};

/// Image pixels shown over the document: a rectangle of pixels, each
/// covering the document's pixel or not. A covered pixel replaces the
/// document's, alpha included, as a tool's write would, or, in a layer
/// [`Layer::blended`], is laid over it by its alpha: layers show what
/// committing them will write.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Layer {
    rect: Rect,
    /// Shared with the floating selection a layer shows, whose pixels a
    /// large selection could not afford twice; a write copies them first.
    pixels: Arc<Vec<u32>>,
    cover: Vec<bool>,
    blend: bool,
}

impl Layer {
    /// An empty layer over `rect` (image pixels): nothing covered yet.
    pub fn new(rect: Rect) -> Self {
        let n = (rect.w.max(0) * rect.h.max(0)) as usize;
        Self { rect, pixels: Arc::new(vec![0; n]), cover: vec![false; n], blend: false }
    }

    /// A layer of `rect` covering every pixel with `pixels`, row after row.
    pub fn opaque(rect: Rect, pixels: Vec<u32>) -> Self {
        assert_eq!(pixels.len(), (rect.w.max(0) * rect.h.max(0)) as usize);
        let n = pixels.len();
        Self { rect, pixels: Arc::new(pixels), cover: vec![true; n], blend: false }
    }

    /// A layer of `rect` from its pixels and which of them cover, both row
    /// after row.
    pub fn from_parts(rect: Rect, pixels: impl Into<Arc<Vec<u32>>>, cover: Vec<bool>) -> Self {
        let pixels = pixels.into();
        let n = (rect.w.max(0) * rect.h.max(0)) as usize;
        assert!(pixels.len() == n && cover.len() == n, "a pixel and a cover flag for each pixel of the rectangle");
        Self { rect, pixels, cover, blend: false }
    }

    /// The layer with its pixels laid over the document's by their alpha
    /// (`paint::blend`) where `on`, instead of replacing them.
    pub fn blended(mut self, on: bool) -> Self {
        self.blend = on;
        self
    }

    /// Whether the layer is laid over the document ([`Layer::blended`]).
    pub fn blends(&self) -> bool {
        self.blend
    }

    /// The pixel shown at `(x, y)` over the document's pixel `under`.
    pub fn over(&self, x: i32, y: i32, under: u32) -> u32 {
        match self.get(x, y) {
            Some(p) if self.blend => paint::blend(p, under),
            Some(p) => p,
            None => under,
        }
    }

    /// The area the layer can cover; nothing outside it is shown.
    pub fn rect(&self) -> Rect {
        self.rect
    }

    /// Puts the layer's top-left corner at `(x, y)`, pixels unchanged: a
    /// floating selection being dragged moves without a copy.
    pub fn move_to(&mut self, x: i32, y: i32) {
        self.rect.x = x;
        self.rect.y = y;
    }

    pub fn is_empty(&self) -> bool {
        self.rect.is_empty() || !self.cover.iter().any(|&c| c)
    }

    fn index(&self, x: i32, y: i32) -> Option<usize> {
        let r = self.rect;
        (x >= r.x && y >= r.y && x < r.right() && y < r.bottom()).then(|| ((y - r.y) * r.w + (x - r.x)) as usize)
    }

    /// The layer's pixel at `(x, y)` if it covers that pixel.
    pub fn get(&self, x: i32, y: i32) -> Option<u32> {
        self.index(x, y).filter(|&i| self.cover[i]).map(|i| self.pixels[i])
    }

    /// Covers `(x, y)` with `color`; ignored outside the layer's rectangle.
    pub fn put(&mut self, x: i32, y: i32, color: u32) {
        if let Some(i) = self.index(x, y) {
            Arc::make_mut(&mut self.pixels)[i] = color;
            self.cover[i] = true;
        }
    }

    /// Stops covering `(x, y)`.
    pub fn uncover(&mut self, x: i32, y: i32) {
        if let Some(i) = self.index(x, y) {
            self.cover[i] = false;
        }
    }

    /// A sink writing `swatch` over the runs it receives, clipped to the
    /// layer; a pattern lines up with the image's origin as it does when
    /// the same runs are written to the document.
    /// Lays each covered pixel over the document's pixel under it with
    /// its alpha (`paint::blend`): Blend Transparency for a layer built
    /// as-is, such as a shape before it is committed.
    pub fn blend_over(&mut self, doc: &Document) {
        let r = self.rect;
        for (i, (px, &cover)) in Arc::make_mut(&mut self.pixels).iter_mut().zip(&self.cover).enumerate() {
            let (x, y) = (r.x + i as i32 % r.w, r.y + i as i32 / r.w);
            if cover && let Some(under) = doc.get(x, y) {
                *px = paint::blend(*px, under);
            }
        }
    }

    pub fn painter(&mut self, swatch: Swatch) -> LayerPainter<'_> {
        LayerPainter { layer: self, swatch }
    }

    /// Overwrites `out`, the composed pixels `x0..x0 + out.len()` of image
    /// row `y`, where the layer covers them, or lays its pixels over them
    /// in a blended layer.
    pub fn compose_row(&self, y: i32, x0: i32, out: &mut [u32]) {
        let r = self.rect;
        if y < r.y || y >= r.bottom() {
            return;
        }
        let a = x0.max(r.x);
        let b = (x0 + out.len() as i32).min(r.right());
        if a >= b {
            return;
        }
        let row = ((y - r.y) * r.w) as usize;
        for x in a..b {
            let i = row + (x - r.x) as usize;
            if self.cover[i] {
                let o = &mut out[(x - x0) as usize];
                *o = if self.blend { paint::blend(self.pixels[i], *o) } else { self.pixels[i] };
            }
        }
    }

    /// The covered pixels as runs `(y, x0, x1)`, `x1` excluded, with their
    /// colours: what committing the layer writes.
    pub fn runs(&self) -> impl Iterator<Item = (i32, i32, &[u32])> + '_ {
        let r = self.rect;
        (0..r.h.max(0)).flat_map(move |dy| {
            let row = (dy * r.w) as usize;
            let cover = &self.cover[row..row + r.w as usize];
            let px = &self.pixels[row..row + r.w as usize];
            let mut x = 0usize;
            std::iter::from_fn(move || {
                while x < cover.len() && !cover[x] {
                    x += 1;
                }
                if x >= cover.len() {
                    return None;
                }
                let a = x;
                while x < cover.len() && cover[x] {
                    x += 1;
                }
                Some((r.y + dy, r.x + a as i32, &px[a..x]))
            })
        })
    }
}

/// Writes a swatch into a layer: see [`Layer::painter`].
pub struct LayerPainter<'a> {
    layer: &'a mut Layer,
    swatch: Swatch,
}

impl Sink for LayerPainter<'_> {
    fn span(&mut self, y: i32, x0: i32, x1: i32) {
        let r = self.layer.rect;
        if y < r.y || y >= r.bottom() {
            return;
        }
        let a = x0.max(r.x);
        let b = x1.min(r.right());
        let pixels = Arc::make_mut(&mut self.layer.pixels);
        for x in a..b {
            let c = match &self.swatch {
                Swatch::Color(c) => *c,
                Swatch::Pattern(p) => p.at(x, y),
            };
            let i = ((y - r.y) * r.w + (x - r.x)) as usize;
            pixels[i] = c;
            self.layer.cover[i] = true;
        }
    }
}

/// How a mark's pixels are drawn over what is already on screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkStyle {
    /// This colour (`0xAARRGGBB`, alpha ignored).
    Solid(u32),
    /// The colour under it inverted (`^ 0xFFFFFF`), so it shows on any
    /// background: the magnifier's frame, the free-form selection's trail.
    Invert,
    /// Inverted in dashes of [`DASH`] screen pixels with gaps of the same
    /// length, counted along the outline: selection borders.
    Dashed,
}

/// The length of a dash, and of the gap after it, in screen pixels at a UI
/// scale of 1.
pub const DASH: i32 = 4;

/// Which of the eight handles around a rectangle can be dragged, and how
/// they look.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HandleKind {
    /// A floating selection's or text box's handles: all eight drag.
    Selection,
    /// The canvas's handles, outside the image in the workspace. A middle
    /// handle sits at the middle of the part of its edge that is on
    /// screen, which the renderer works out from the view.
    Canvas,
}

/// One of the eight handles around a rectangle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Handle {
    TopLeft,
    Top,
    TopRight,
    Left,
    Right,
    BottomLeft,
    Bottom,
    BottomRight,
}

impl Handle {
    /// Row by row, left to right.
    pub const ALL: [Handle; 8] = [
        Handle::TopLeft,
        Handle::Top,
        Handle::TopRight,
        Handle::Left,
        Handle::Right,
        Handle::BottomLeft,
        Handle::Bottom,
        Handle::BottomRight,
    ];

    /// The handle's column and row in the 3 x 3 grid around the
    /// rectangle: 0 before it, 1 along it, 2 after it.
    pub fn grid(self) -> (usize, usize) {
        match self {
            Handle::TopLeft => (0, 0),
            Handle::Top => (1, 0),
            Handle::TopRight => (2, 0),
            Handle::Left => (0, 1),
            Handle::Right => (2, 1),
            Handle::BottomLeft => (0, 2),
            Handle::Bottom => (1, 2),
            Handle::BottomRight => (2, 2),
        }
    }
}

/// Something drawn at screen resolution over the zoomed image, anchored to
/// image coordinates so it follows zoom and scroll.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mark {
    /// A line one screen pixel wide (times the UI scale) along the inside
    /// edge of `rect`'s area on screen.
    Outline { rect: Rect, style: MarkStyle },
    /// A path through the centres of image pixels, one screen pixel wide.
    Path { points: Vec<(i32, i32)>, closed: bool, style: MarkStyle },
    /// The eight handles around `rect`.
    Handles { rect: Rect, kind: HandleKind },
    /// A dotted line one screen pixel wide (times the UI scale) along the
    /// inside edge of `rect`'s area on screen, its dots alternately black
    /// and white so it shows over the image and the grey workspace alike
    /// (inverting would leave it invisible over the workspace): the
    /// canvas a resize handle's drag would give.
    DottedOutline { rect: Rect },
}

impl Mark {
    /// The image area the mark is anchored to: its screen pixels lie within
    /// this area's screen rectangle grown by [`MARK_MARGIN`] screen pixels
    /// (times the UI scale) on every side.
    pub fn bounds(&self) -> Rect {
        match self {
            Mark::Outline { rect, .. } | Mark::Handles { rect, .. } => *rect,
            Mark::Path { points, .. } => {
                let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
                for &(x, y) in points {
                    x0 = x0.min(x);
                    y0 = y0.min(y);
                    x1 = x1.max(x + 1);
                    y1 = y1.max(y + 1);
                }
                if points.is_empty() { Rect::new(0, 0, 0, 0) } else { Rect::new(x0, y0, x1 - x0, y1 - y0) }
            }
            Mark::DottedOutline { rect } => *rect,
        }
    }
}

/// How far, in screen pixels at a UI scale of 1, a mark may reach outside
/// its [`bounds`](Mark::bounds): the handles sit outside the rectangle
/// they belong to.
pub const MARK_MARGIN: i32 = 8;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn painter_covers_and_compose_replaces() {
        let mut l = Layer::new(Rect::new(2, 1, 4, 3));
        l.painter(Swatch::Color(7)).span(2, 0, 4);
        assert_eq!(l.get(1, 2), None, "outside the rectangle");
        assert_eq!(l.get(2, 2), Some(7));
        assert_eq!(l.get(4, 2), None, "past the run");
        let mut row = [1u32; 6];
        l.compose_row(2, 0, &mut row);
        assert_eq!(row, [1, 1, 7, 7, 1, 1]);
        let runs: Vec<_> = l.runs().map(|(y, x, px)| (y, x, px.to_vec())).collect();
        assert_eq!(runs, vec![(2, 2, vec![7, 7])]);
    }

    #[test]
    fn from_parts_and_move_to() {
        let mut l = Layer::from_parts(Rect::new(0, 0, 2, 2), vec![1, 2, 3, 4], vec![true, false, false, true]);
        assert_eq!((l.get(0, 0), l.get(1, 0), l.get(1, 1)), (Some(1), None, Some(4)));
        l.move_to(-1, 5);
        assert_eq!(l.rect(), Rect::new(-1, 5, 2, 2));
        assert_eq!((l.get(-1, 5), l.get(0, 6), l.get(0, 0)), (Some(1), Some(4), None));
        let mut row = [9u32; 3];
        l.compose_row(6, -1, &mut row);
        assert_eq!(row, [9, 4, 9]);
    }

    #[test]
    fn transparent_colours_still_cover() {
        let mut l = Layer::new(Rect::new(0, 0, 2, 1));
        l.put(1, 0, 0);
        let mut row = [5u32; 2];
        l.compose_row(0, 0, &mut row);
        assert_eq!(row, [5, 0]);
        assert!(!l.is_empty());
    }
}
