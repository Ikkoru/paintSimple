//! Writing coverage into the document in a colour: how every tool commits.
//!
//! Partly ported from jspaint (MIT; see `THIRD-PARTY-NOTICES.md`): the
//! dither pattern of black-and-white mode (`make_monochrome_pattern` in
//! `src/functions.js`).
//!
//! # Transparency
//!
//! - **Every tool writes its colour as-is, alpha included, unless Colors >
//!   Blend Transparency is on.** A colour with alpha 128 drawn over an
//!   opaque pixel leaves that exact value, not a mix. jspaint does the same
//!   in effect: a stroke first clears its coverage (`destination-out`) and
//!   then draws the colour into the cleared pixels, which replaces them;
//!   its fill and colour replacement write the colour's bytes directly.
//! - **With Blend Transparency the drawing tools lay their colour over the
//!   pixel with its alpha** ([`blend`], [`Painter::blending`]): pencil,
//!   brush, airbrush, fill, the shapes and text. Each pixel of a pencil or
//!   brush stroke is blended once, however many of the tip's stamps cover
//!   it ([`Painter::blending_once`]); the airbrush's dots build up, as an
//!   airbrush does. The erasers and Clear Image still write the background
//!   colour as-is: they put back, they do not draw.
//! - **The eraser writes the background colour (or its pattern), or
//!   `0x00000000` in a transparent document** ([`erase_swatch`], and
//!   [`erase_color`] where one colour is needed). jspaint's eraser in a
//!   transparent document only clears with `destination-out`, which leaves
//!   alpha 0 and, since the browser canvas stores premultiplied colour,
//!   zero colour bytes too. Its colour eraser (the right button) clears the
//!   same way, so the pixels it replaces also become `0x00000000` there.
//! - **Fill compares all four channels** (`fill`): pixels differing only in
//!   alpha, or fully transparent pixels differing in their colour bytes,
//!   are different colours.
//! - **Opaque documents keep alpha 255 while every colour drawn into them
//!   is opaque**: the palette's colours are opaque and the eraser writes
//!   the background colour. Nothing here forces alpha: a colour the colour
//!   box's opacity sliders made translucent ([`Swatch::with_alpha`]) is
//!   written as-is into any document, as jspaint writes an `rgba` colour.
//!
//! # Patterns
//!
//! A [`Swatch`] is a colour or an 8 x 8 [`Pattern`] tiled from the image's
//! origin, so a dithered grey lines up across strokes and fills wherever
//! they start (jspaint colours its masks with the pattern translated by the
//! mask's offset for the same reason).

use crate::{Document, Mask, Rect, Sink, fill};

/// What a tool paints with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Swatch {
    Color(u32),
    Pattern(Pattern),
}

impl Swatch {
    /// The swatch's pixel at image pixel `(x, y)`.
    pub fn at(&self, x: i32, y: i32) -> u32 {
        match self {
            Swatch::Color(c) => *c,
            Swatch::Pattern(p) => p.at(x, y),
        }
    }

    /// The one colour that stands for the swatch where a single colour is
    /// needed (the colour eraser's match, the colour a transparent
    /// selection leaves out): a pattern's pixel at the origin, which is
    /// what jspaint's `get_rgba_from_color` reads from a pattern.
    pub fn color(&self) -> u32 {
        self.at(0, 0)
    }

    /// The swatch's opacity: the alpha of [`color`](Self::color).
    pub fn alpha(&self) -> u8 {
        (self.color() >> 24) as u8
    }

    /// The swatch with alpha `a` in every colour it has, its colour bytes
    /// kept: what the colour box's opacity sliders set.
    pub fn with_alpha(self, a: u8) -> Self {
        let set = |c: u32| (c & 0x00FF_FFFF) | u32::from(a) << 24;
        match self {
            Swatch::Color(c) => Swatch::Color(set(c)),
            Swatch::Pattern(p) => {
                Swatch::Pattern(Pattern { dark_color: set(p.dark_color), light_color: set(p.light_color), ..p })
            }
        }
    }
}

impl From<u32> for Swatch {
    fn from(c: u32) -> Self {
        Swatch::Color(c)
    }
}

impl Default for Swatch {
    /// Transparent, `0x00000000`.
    fn default() -> Self {
        Swatch::Color(0)
    }
}

/// An 8 x 8 tile of two colours repeated from the image's origin: the
/// dithered greys of black-and-white mode. Bit `8 y + x` of `light` set
/// means cell `(x, y)` of the tile is the light colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pattern {
    light: u64,
    dark_color: u32,
    light_color: u32,
}

impl Pattern {
    pub fn new(light: u64, dark_color: u32, light_color: u32) -> Self {
        Self { light, dark_color, light_color }
    }

    /// jspaint's `make_monochrome_pattern`: an ordered dither of `dark` and
    /// `light` showing `lightness` (0 all dark, 1 all light) through an
    /// 8 x 8 threshold map.
    pub fn dither(lightness: f64, dark: u32, light: u32) -> Self {
        let mut bits = 0;
        for p in 0..64 {
            // The threshold map is indexed by `x + 8 y`; its bits interleave
            // those of x and of `x ^ y`, as a Bayer matrix does.
            let q = p ^ (p >> 3);
            let level =
                ((p & 4) >> 2) | ((q & 4) >> 1) | ((p & 2) << 1) | ((q & 2) << 2) | ((p & 1) << 4) | ((q & 1) << 5);
            if lightness > f64::from(level) / 64.0 {
                bits |= 1 << p;
            }
        }
        Self::new(bits, dark, light)
    }

    /// The pattern's pixel at image pixel `(x, y)`.
    pub fn at(&self, x: i32, y: i32) -> u32 {
        if self.light >> (y.rem_euclid(8) * 8 + x.rem_euclid(8)) & 1 != 0 { self.light_color } else { self.dark_color }
    }
}

/// `src` laid over `dst` with `src`'s alpha, both straight (not
/// premultiplied) `0xAARRGGBB`: Porter-Duff source-over. An opaque `src`
/// gives `src`, a transparent one `dst`.
pub fn blend(src: u32, dst: u32) -> u32 {
    let sa = src >> 24;
    let da = dst >> 24;
    // Alpha and colour scaled by 255 * 255, so each is rounded once.
    let den = sa * 255 + da * (255 - sa);
    if den == 0 {
        return 0;
    }
    let ch = |shift: u32| {
        let s = (src >> shift) & 0xFF;
        let d = (dst >> shift) & 0xFF;
        (s * sa * 255 + d * da * (255 - sa) + den / 2) / den
    };
    (den.div_ceil(255) << 24) | (ch(16) << 16) | (ch(8) << 8) | ch(0)
}

/// How a [`Painter`] puts its swatch on a pixel.
enum Mode<'a> {
    Replace,
    Blend,
    /// Blends a pixel the first time only, marking it here.
    BlendOnce(&'a mut Mask),
}

/// Writes a swatch over every run it receives, clipped to the image.
pub struct Painter<'a> {
    doc: &'a mut Document,
    swatch: Swatch,
    mode: Mode<'a>,
}

impl<'a> Painter<'a> {
    /// Writes the swatch as-is.
    pub fn new(doc: &'a mut Document, swatch: Swatch) -> Self {
        Self { doc, swatch, mode: Mode::Replace }
    }

    /// Lays the swatch over each pixel with its alpha ([`blend`]), every
    /// time a run covers it.
    pub fn blending(doc: &'a mut Document, swatch: Swatch) -> Self {
        Self { doc, swatch, mode: Mode::Blend }
    }

    /// [`Painter::blending`], but a pixel already in `done` is left as it
    /// is, and each pixel blended joins it: one stroke darkens a pixel
    /// once, however many of its runs overlap there.
    pub fn blending_once(doc: &'a mut Document, swatch: Swatch, done: &'a mut Mask) -> Self {
        Self { doc, swatch, mode: Mode::BlendOnce(done) }
    }

    /// [`Painter::new`] or [`Painter::blending`] as `blend` says.
    pub fn with(doc: &'a mut Document, swatch: Swatch, blend: bool) -> Self {
        if blend { Self::blending(doc, swatch) } else { Self::new(doc, swatch) }
    }
}

impl Sink for Painter<'_> {
    fn span(&mut self, y: i32, x0: i32, x1: i32) {
        match (&mut self.mode, &self.swatch) {
            (Mode::Replace, Swatch::Color(c)) => self.doc.hline(y, x0, x1, *c),
            (Mode::Replace, sw) => {
                if let Some((a, px)) = self.doc.span_mut(y, x0, x1) {
                    for (x, v) in (a..).zip(px.iter_mut()) {
                        *v = sw.at(x, y);
                    }
                }
            }
            (Mode::Blend, sw) => {
                if let Some((a, px)) = self.doc.span_mut(y, x0, x1) {
                    for (x, v) in (a..).zip(px.iter_mut()) {
                        *v = blend(sw.at(x, y), *v);
                    }
                }
            }
            (Mode::BlendOnce(done), sw) => {
                if let Some((a, px)) = self.doc.span_mut(y, x0, x1) {
                    for (x, v) in (a..).zip(px.iter_mut()) {
                        if !done.get(x, y) {
                            done.set(x, y);
                            *v = blend(sw.at(x, y), *v);
                        }
                    }
                }
            }
        }
    }
}

/// Turns the pixels equal to `from` into `to` within every run it
/// receives: the colour eraser, with `from` the primary colour and `to`
/// what the eraser writes ([`erase_color`]), so the secondary colour, or
/// `0x00000000` in a transparent document.
pub struct Replacer<'a> {
    doc: &'a mut Document,
    from: u32,
    to: u32,
}

impl<'a> Replacer<'a> {
    pub fn new(doc: &'a mut Document, from: u32, to: u32) -> Self {
        Self { doc, from, to }
    }
}

impl Sink for Replacer<'_> {
    fn span(&mut self, y: i32, x0: i32, x1: i32) {
        if self.from == self.to || y < 0 || y >= self.doc.height() as i32 {
            return;
        }
        let a = x0.max(0);
        let b = x1.min(self.doc.width() as i32);
        if a >= b {
            return;
        }
        // Only the stretch between the first and the last match is written,
        // so a run that matches nothing leaves the document untouched (no
        // dirty tile, nothing for undo to copy).
        let row = &self.doc.row(y as u32)[a as usize..b as usize];
        let Some(first) = row.iter().position(|&p| p == self.from) else {
            return;
        };
        let last = row.iter().rposition(|&p| p == self.from).unwrap_or(first);
        if let Some((_, px)) = self.doc.span_mut(y, a + first as i32, a + last as i32 + 1) {
            for v in px.iter_mut().filter(|v| **v == self.from) {
                *v = self.to;
            }
        }
    }
}

/// The colour the eraser writes: the background colour, or fully
/// transparent `0x00000000` in a transparent document.
pub fn erase_color(background: u32, transparent: bool) -> u32 {
    if transparent { 0 } else { background }
}

/// [`erase_color`] for a swatch: a patterned background erases to its
/// pattern, as jspaint's eraser fills with the background pattern.
pub fn erase_swatch(background: Swatch, transparent: bool) -> Swatch {
    if transparent { Swatch::Color(0) } else { background }
}

/// Writes `swatch` over every pixel of `mask`, blended when `blend`.
pub fn paint_mask(doc: &mut Document, mask: &Mask, swatch: Swatch, blend: bool) {
    let mut p = Painter::with(doc, swatch, blend);
    for (y, a, b) in mask.spans() {
        p.span(y, a, b);
    }
}

/// Fill With Color: the region at `(x, y)` (`fill::flood_fill`) painted
/// with `swatch`, blended when `blend`. Returns the extent painted, empty
/// when nothing was.
pub fn flood(doc: &mut Document, x: i32, y: i32, swatch: Swatch, blend: bool) -> Rect {
    match swatch {
        Swatch::Color(c) if !blend => fill::flood_fill(doc, x, y, c),
        // A pattern can hold the seed colour, and a blend makes colours
        // the region search would meet, so the region is found first and
        // painted after.
        _ => {
            let mut mask = Mask::new(doc.bounds());
            let r = fill::flood_region(doc, x, y, &mut mask);
            paint_mask(doc, &mask, swatch, blend);
            r
        }
    }
}

/// Shift+Fill: every pixel equal to `from` painted with `swatch`, blended
/// when `blend`. Returns the extent painted, empty when nothing was.
pub fn replace(doc: &mut Document, from: u32, swatch: Swatch, blend: bool) -> Rect {
    match swatch {
        Swatch::Color(c) if !blend => fill::replace_color(doc, from, c),
        _ => {
            let mut mask = Mask::new(doc.bounds());
            let r = fill::color_region(doc, from, &mut mask);
            paint_mask(doc, &mask, swatch, blend);
            r
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::brush::{Airbrush, Brush, Eraser, Rng, Shape};

    const RED: u32 = 0xFFFF_0000;
    const WHITE: u32 = 0xFFFF_FFFF;
    const HALF_BLUE: u32 = 0x8000_00FF;

    /// A transparent document's kind of content: every alpha, colour bytes
    /// under alpha 0 included.
    fn mixed_doc() -> Document {
        let mut doc = Document::new(16, 16, 0);
        let mut rng = Rng::new(21);
        for y in 0..16 {
            for x in 0..16 {
                doc.put(x, y, rng.next_u64() as u32);
            }
        }
        doc
    }

    #[test]
    fn blend_is_source_over_in_straight_alpha() {
        assert_eq!(blend(HALF_BLUE, RED), 0xFF7F_0080, "half blue over red");
        assert_eq!(blend(HALF_BLUE, 0), HALF_BLUE, "over nothing, the colour as it is");
        assert_eq!(blend(HALF_BLUE, 0x8000_FF00), 0xC000_55AA, "over half green: 3/4 opaque, 2/3 blue");
        let doc = mixed_doc();
        for &d in doc.pixels() {
            assert_eq!(blend(RED, d), RED, "opaque over {d:08x}");
            assert_eq!(blend(0x0012_3456, d), if d >> 24 == 0 { 0 } else { d }, "transparent over {d:08x}");
        }
    }

    #[test]
    fn blending_once_leaves_a_pixel_already_blended() {
        let mut doc = Document::new(8, 1, WHITE);
        let mut done = Mask::new(doc.bounds());
        {
            let mut p = Painter::blending_once(&mut doc, Swatch::Color(0x8000_0000), &mut done);
            p.span(0, 0, 4);
            p.span(0, 2, 6);
        }
        assert_eq!(&doc.pixels()[..6], &[0xFF7F_7F7F; 6], "the overlap blended once");
        assert_eq!(doc.get(6, 0), Some(WHITE));
        let mut p = Painter::blending(&mut doc, Swatch::Color(0x8000_0000));
        p.span(0, 0, 1);
        p.span(0, 0, 1);
        assert_eq!(doc.get(0, 0), Some(0xFF1F_1F1F), "blending builds up: three times half black");
    }

    #[test]
    fn colours_are_written_as_is() {
        let mut doc = mixed_doc();
        let before = doc.clone();
        let mut p = Painter::new(&mut doc, Swatch::Color(HALF_BLUE));
        p.span(3, -5, 4);
        p.span(20, 0, 16);
        p.pixel(15, 15);
        for y in 0..16 {
            for x in 0..16 {
                let painted = (y == 3 && x < 4) || (x, y) == (15, 15);
                let want = if painted { HALF_BLUE } else { before.get(x, y).unwrap() };
                assert_eq!(doc.get(x, y), Some(want), "{x},{y}");
            }
        }
    }

    #[test]
    fn the_eraser_writes_the_background_or_clears() {
        assert_eq!(erase_color(WHITE, false), WHITE);
        assert_eq!(erase_color(WHITE, true), 0x0000_0000);
        let mut doc = mixed_doc();
        let e = Eraser::new(4);
        e.segment((2, 2), (12, 6), &mut Painter::new(&mut doc, Swatch::Color(erase_color(WHITE, true))));
        let mut covered = Mask::new(doc.bounds());
        e.segment((2, 2), (12, 6), &mut covered);
        for (y, a, b) in covered.spans() {
            assert!(doc.row(y as u32)[a as usize..b as usize].iter().all(|&p| p == 0));
        }
    }

    #[test]
    fn the_colour_eraser_replaces_only_the_primary() {
        let primary = RED;
        let near = 0xFEFF_0000; // differs in alpha by one
        // The three interleaved on every row, so matches and near misses
        // share runs.
        let mut doc = Document::new(20, 20, primary);
        for y in 0..20 {
            for x in 0..20 {
                doc.put(x, y, [primary, near, HALF_BLUE][((x + 2 * y) % 3) as usize]);
            }
        }
        let before = doc.clone();
        let e = Eraser::new(6);
        let mut covered = Mask::new(doc.bounds());
        e.segment((1, 1), (18, 17), &mut covered);
        e.segment((1, 1), (18, 17), &mut Replacer::new(&mut doc, primary, WHITE));
        for y in 0..20 {
            for x in 0..20 {
                let old = before.get(x, y).unwrap();
                let want = if covered.get(x, y) && old == primary { WHITE } else { old };
                assert_eq!(doc.get(x, y), Some(want), "{x},{y}");
            }
        }

        // A run with nothing to replace leaves the document untouched.
        let mut doc = Document::new(200, 10, WHITE);
        doc.take_dirty();
        Replacer::new(&mut doc, primary, HALF_BLUE).span(5, 0, 200);
        assert!(doc.take_dirty().is_empty());
    }

    #[test]
    fn opaque_documents_stay_opaque() {
        let colours = [RED, WHITE, 0xFF00_0000, 0xFF12_3456];
        let mut doc = Document::new(64, 48, WHITE);
        let dither = Swatch::Pattern(Pattern::dither(0.4, 0xFF00_0000, WHITE));
        Brush::new(Shape::Circle, 7).segment((3, 3), (60, 40), &mut Painter::new(&mut doc, Swatch::Color(colours[0])));
        Brush::new(Shape::ForwardDiagonal, 8).segment((60, 3), (3, 40), &mut Painter::new(&mut doc, dither));
        Brush::pencil(1).segment((0, 47), (63, 0), &mut Painter::new(&mut doc, Swatch::Color(colours[2])));
        let mut air = Airbrush::new(24, 1);
        air.spray(30, 20, Duration::from_millis(200), &mut Painter::new(&mut doc, Swatch::Color(colours[3])));
        Eraser::new(10).segment(
            (10, 40),
            (50, 10),
            &mut Painter::new(&mut doc, Swatch::Color(erase_color(WHITE, false))),
        );
        Eraser::new(8).segment((5, 5), (55, 45), &mut Replacer::new(&mut doc, RED, colours[3]));
        flood(&mut doc, 0, 0, Swatch::Color(colours[1]), false);
        flood(&mut doc, 63, 47, dither, false);
        replace(&mut doc, WHITE, Swatch::Color(colours[3]), false);
        assert!(doc.pixels().iter().all(|&p| p >> 24 == 0xFF));
    }

    /// One light cell in the tile, at (3, 5), so any misalignment shows.
    fn one_cell() -> Pattern {
        Pattern::new(1 << (5 * 8 + 3), 0xFF00_0000, RED)
    }

    #[test]
    fn patterns_align_to_the_image_origin() {
        let p = one_cell();
        let mut doc = Document::new(40, 30, WHITE);
        // Strokes and a fill starting at different offsets.
        Brush::new(Shape::Square, 5).segment((3, 4), (30, 11), &mut Painter::new(&mut doc, Swatch::Pattern(p)));
        Brush::new(Shape::Circle, 4).stamp(21, 23, &mut Painter::new(&mut doc, Swatch::Pattern(p)));
        flood(&mut doc, 39, 29, Swatch::Pattern(p), false);
        for y in 0..30 {
            for x in 0..40 {
                let v = doc.get(x, y).unwrap();
                assert_eq!(v, p.at(x, y), "{x},{y}");
                assert_eq!(v == RED, (x % 8, y % 8) == (3, 5), "{x},{y}");
            }
        }
    }

    #[test]
    fn pattern_fills_paint_the_whole_region() {
        // The pattern holds the region's own colour: the region is found
        // before painting, so the fill neither stops early nor runs on.
        let p = Pattern::dither(0.5, 0xFF00_0000, WHITE);
        let mut doc = Document::new(30, 20, WHITE);
        doc.fill_rect(Rect::new(10, 0, 1, 20), RED);
        let r = flood(&mut doc, 0, 0, Swatch::Pattern(p), false);
        assert_eq!(r, Rect::new(0, 0, 10, 20));
        for y in 0..20 {
            for x in 0..30 {
                let want = match x {
                    0..10 => p.at(x, y),
                    10 => RED,
                    _ => WHITE,
                };
                assert_eq!(doc.get(x, y), Some(want), "{x},{y}");
            }
        }
        let r = replace(&mut doc, WHITE, Swatch::Pattern(one_cell()), false);
        assert_eq!(r, Rect::new(0, 0, 30, 20));
        assert_eq!(doc.get(27, 13), Some(RED));
        assert_eq!(doc.get(28, 13), Some(0xFF00_0000));
        assert_eq!(doc.get(10, 5), Some(RED));
    }

    #[test]
    fn dither_shows_its_lightness() {
        let lights = |l: f64| {
            let p = Pattern::dither(l, 0xFF00_0000, WHITE);
            (0..8).flat_map(|y| (0..8).map(move |x| (x, y))).filter(|&(x, y)| p.at(x, y) == WHITE).count()
        };
        assert_eq!(lights(0.0), 0);
        assert_eq!(lights(1.0), 64);
        // The thresholds are 0/64 .. 63/64, each once: lightness k/64 lights
        // the k cells below it.
        for k in 0..=64 {
            assert_eq!(lights(k as f64 / 64.0 + 1e-9), (k + 1).min(64), "{k}");
        }
        // Half lit is a checkerboard, as an ordered dither's should be.
        let half = Pattern::dither(0.5, 0xFF00_0000, WHITE);
        for y in 0..8 {
            for x in 0..8 {
                assert_ne!(half.at(x, y), half.at(x + 1, y), "{x},{y}");
            }
        }
    }

    #[test]
    fn paint_mask_writes_exactly_the_mask() {
        let mut doc = mixed_doc();
        let before = doc.clone();
        // One stamp inside the image, its top row the mask's first run, and
        // one reaching past the image's left edge.
        let mut m = Mask::new(Rect::new(-4, -4, 16, 16));
        Brush::new(Shape::Circle, 7).stamp(6, 3, &mut m);
        Brush::new(Shape::Circle, 7).stamp(-2, 8, &mut m);
        paint_mask(&mut doc, &m, Swatch::Color(HALF_BLUE), false);
        for y in 0..16 {
            for x in 0..16 {
                let want = if m.get(x, y) { HALF_BLUE } else { before.get(x, y).unwrap() };
                assert_eq!(doc.get(x, y), Some(want), "{x},{y}");
            }
        }
    }
}
