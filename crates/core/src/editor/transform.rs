//! The Image menu's pixel work, on the picture or a floating selection:
//! flips, turns, rotation by any angle, stretch and skew, colour
//! inversion, the black-and-white threshold, making a picture opaque.
//!
//! Ported from jspaint (MIT; see `THIRD-PARTY-NOTICES.md`): `rotate`,
//! `stretch_and_skew`, `invert_rgb`, `invert_monochrome` and
//! `threshold_black_and_white` (`src/image-manipulation.js`),
//! `detect_monochrome`, `has_any_transparency` and `make_opaque`
//! (`src/functions.js`).
//!
//! jspaint rotates, stretches and skews by drawing the image through a
//! canvas transform with smoothing off. Here each pixel of the result takes
//! the source pixel under its centre mapped back through the same
//! transform, the same bounding box and the same truncated size: the
//! nearest-neighbour sampling an unsmoothed `drawImage` does. A centre
//! that maps exactly onto the edge between two source pixels takes the
//! one before the edge, as jspaint's output in Chromium does for stretches
//! and skews, whose edges land exactly (tools/jspaint-oracle; the GPU's
//! rounding decides a rotation's near-ties either way). Where the browser
//! antialiases the edges of a turned image, this keeps them hard: a pixel
//! is the image's when its centre is. Stretch/Skew's smooth methods are
//! `resample`'s.

use std::f64::consts::TAU;

use super::{MAX_PIXELS, StretchSkew};
use crate::Turn;
use crate::paint::Swatch;
use crate::par;

/// An image the Image menu changes: the picture, or a floating selection
/// with the mask of the pixels that belong to it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Raster {
    pub w: i32,
    pub h: i32,
    /// Row after row.
    pub pixels: Vec<u32>,
    /// Which pixels belong to the image; `None` for the picture, all of
    /// whose pixels do.
    pub mask: Option<Vec<bool>>,
}

impl Raster {
    pub fn new(w: i32, h: i32, pixels: Vec<u32>, mask: Option<Vec<bool>>) -> Self {
        let n = (w * h) as usize;
        assert!(pixels.len() == n && mask.as_ref().is_none_or(|m| m.len() == n), "a pixel for each of w x h");
        Self { w, h, pixels, mask }
    }

    fn covered(&self, i: usize) -> bool {
        self.mask.as_ref().is_none_or(|m| m[i])
    }
}

/// A `w` x `h` image whose pixel `(x, y)` is `src`'s pixel `from(x, y)`.
/// Where `from` gives nothing, or a pixel outside `src`'s mask, the result
/// takes `fill` at `(x, y)`, which then belongs to it; without a fill it
/// does not belong to it, or for a picture, which has no mask, is
/// `0x00000000`. Large results are made in bands of rows on several
/// threads (`par`).
fn resample(
    src: &Raster,
    w: i32,
    h: i32,
    fill: Option<Swatch>,
    from: impl Fn(i32, i32) -> Option<(i32, i32)> + Sync,
) -> Raster {
    let n = (w * h) as usize;
    let sample = |x: i32, y: i32| {
        let at = from(x, y).map(|(sx, sy)| (sy * src.w + sx) as usize).filter(|&i| src.covered(i));
        match (at, fill) {
            (Some(i), _) => (src.pixels[i], true),
            (None, Some(f)) => (f.at(x, y), true),
            (None, None) => (0, false),
        }
    };
    let mut pixels = vec![0u32; n];
    let mut mask = src.mask.as_ref().map(|_| vec![false; n]);
    let row = w as usize;
    match &mut mask {
        None => par::rows(&mut pixels, row, |first, band| {
            for (j, out) in band.chunks_exact_mut(row).enumerate() {
                let y = (first + j) as i32;
                for (x, p) in out.iter_mut().enumerate() {
                    *p = sample(x as i32, y).0;
                }
            }
        }),
        Some(mask) => par::rows2(&mut pixels, row, mask, row, |first, band, band_mask| {
            let rows = band.chunks_exact_mut(row).zip(band_mask.chunks_exact_mut(row));
            for (j, (out, out_mask)) in rows.enumerate() {
                let y = (first + j) as i32;
                for (x, (p, m)) in out.iter_mut().zip(out_mask).enumerate() {
                    (*p, *m) = sample(x as i32, y);
                }
            }
        }),
    }
    Raster { w, h, pixels, mask }
}

/// Mirrored left to right.
pub(crate) fn flip_horizontal(src: &Raster) -> Raster {
    let (w, h) = (src.w, src.h);
    resample(src, w, h, None, |x, y| Some((w - 1 - x, y)))
}

/// Mirrored top to bottom.
pub(crate) fn flip_vertical(src: &Raster) -> Raster {
    let (w, h) = (src.w, src.h);
    resample(src, w, h, None, |x, y| Some((x, h - 1 - y)))
}

/// Turned by `turn`, exactly.
pub(crate) fn turn(src: &Raster, turn: Turn) -> Raster {
    let (w, h) = (src.w, src.h);
    match turn {
        Turn::Cw90 => resample(src, h, w, None, |x, y| Some((y, h - 1 - x))),
        Turn::Half => resample(src, w, h, None, |x, y| Some((w - 1 - x, h - 1 - y))),
        Turn::Ccw90 => resample(src, h, w, None, |x, y| Some((w - 1 - y, x))),
    }
}

/// An affine map from the result's pixels back to the source's, and the
/// result's size: jspaint's canvas transform inverted.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Warp {
    pub w: i32,
    pub h: i32,
    /// The source point under the result's point `(X, Y)` is
    /// `(m[0] X + m[1] Y + m[2], m[3] X + m[4] Y + m[5])`; `None` when the
    /// transform flattens the image to a line, which then covers nothing.
    pub(super) m: Option<[f64; 6]>,
    /// How far apart the stretch alone puts the result's pixels in the
    /// source, across and down.
    pub(super) steps: (f64, f64),
    /// A stretch without skew, by these percentages: mapped in whole
    /// numbers, so that a centre landing exactly on the edge between two
    /// source pixels is seen to, where floating point could land on either
    /// side.
    pub(super) stretch: Option<(u32, u32)>,
    src_w: i32,
    src_h: i32,
}

impl Warp {
    /// The source pixel under the centre of the result's pixel `(x, y)`:
    /// the pixel `k` whose span `(k, k + 1]` holds the centre mapped back,
    /// so that an exact edge goes to the pixel before it.
    fn source(&self, x: i32, y: i32) -> Option<(i32, i32)> {
        if let Some((px, py)) = self.stretch {
            // (x + 1/2) / (pct / 100), rounded up, less one.
            let at = |i: i32, pct: u32| (((2 * i64::from(i) + 1) * 100 - 1) / (2 * i64::from(pct))) as i32;
            let (sx, sy) = (at(x, px), at(y, py));
            return (sx < self.src_w && sy < self.src_h).then_some((sx, sy));
        }
        let m = self.m?;
        let (cx, cy) = (f64::from(x) + 0.5, f64::from(y) + 0.5);
        // Rounding leaves an exact edge a few ulps either side of where it
        // is; this much below one counts as on it.
        const EDGE: f64 = 1e-9;
        let pixel = |s: f64| (s - EDGE).ceil() - 1.0;
        let sx = pixel(m[0] * cx + m[1] * cy + m[2]);
        let sy = pixel(m[3] * cx + m[4] * cy + m[5]);
        let inside = sx >= 0.0 && sy >= 0.0 && sx < f64::from(self.src_w) && sy < f64::from(self.src_h);
        inside.then_some((sx as i32, sy as i32))
    }

    pub fn apply(&self, src: &Raster, fill: Option<Swatch>) -> Raster {
        debug_assert_eq!((src.w, src.h), (self.src_w, self.src_h));
        if self.stretch.is_some() {
            // A stretch maps each axis on its own: the source column of
            // every result column, and row of every row, looked up once
            // rather than divided out per pixel.
            let xs: Vec<Option<i32>> = (0..self.w).map(|x| self.source(x, 0).map(|(sx, _)| sx)).collect();
            let ys: Vec<Option<i32>> = (0..self.h).map(|y| self.source(0, y).map(|(_, sy)| sy)).collect();
            return resample(src, self.w, self.h, fill, |x, y| Some((xs[x as usize]?, ys[y as usize]?)));
        }
        resample(src, self.w, self.h, fill, |x, y| self.source(x, y))
    }
}

/// The result's size from jspaint's bounding box of the four corners, as a
/// canvas takes a fractional size: truncated, at least one pixel. `None`
/// past [`MAX_PIXELS`].
fn bounded(min_x: f64, max_x: f64, min_y: f64, max_y: f64) -> Option<(i32, i32)> {
    let w = (max_x - min_x).max(1.0).trunc();
    let h = (max_y - min_y).max(1.0).trunc();
    (w.is_finite() && h.is_finite() && w * h <= MAX_PIXELS as f64).then_some((w as i32, h as i32))
}

/// The bounding box of the four points.
fn bbox(corners: [(f64, f64); 4]) -> (f64, f64, f64, f64) {
    corners.iter().fold((f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY), |b, &(x, y)| {
        (b.0.min(x), b.1.max(x), b.2.min(y), b.3.max(y))
    })
}

/// Inverts the 2 x 3 matrix `[a c e; b d f]` (canvas order), `None` when
/// it is singular.
fn invert(a: f64, b: f64, c: f64, d: f64, e: f64, f: f64) -> Option<[f64; 6]> {
    let det = a * d - b * c;
    if det == 0.0 || !det.is_finite() {
        return None;
    }
    Some([d / det, -c / det, (c * f - d * e) / det, -b / det, a / det, (b * e - a * f) / det])
}

/// jspaint's `rotate` by `degrees` clockwise, for angles that are not a
/// whole quarter turn: the image turned about its corner, then moved into
/// the bounding box of its turned corners.
pub(crate) fn rotation(w: i32, h: i32, degrees: f64) -> Option<Warp> {
    // The dialog's degrees in radians, by jspaint's arithmetic.
    let a = degrees / 360.0 * TAU;
    let (fw, fh) = (f64::from(w), f64::from(h));
    let corner =
        |x01: f64, y01: f64| ((-a).sin() * fh * x01 + a.cos() * fw * y01, a.sin() * fw * y01 + (-a).cos() * fh * x01);
    let (min_x, max_x, min_y, max_y) = bbox([corner(0.0, 0.0), corner(0.0, 1.0), corner(1.0, 0.0), corner(1.0, 1.0)]);
    let (nw, nh) = bounded(min_x, max_x, min_y, max_y)?;
    // translate(-min_x, -min_y), then rotate(a).
    let (s, c) = a.sin_cos();
    let m = invert(c, s, -s, c, -min_x, -min_y);
    Some(Warp { w: nw, h: nh, m, steps: (1.0, 1.0), stretch: None, src_w: w, src_h: h })
}

/// jspaint's `stretch_and_skew`: the image drawn `stretch` percent of its
/// size, then skewed by the tangents of the skew angles and moved into the
/// bounding box of its corners.
pub(crate) fn stretch_skew(w: i32, h: i32, s: StretchSkew) -> Option<Warp> {
    let x_scale = f64::from(s.stretch_x) / 100.0;
    let y_scale = f64::from(s.stretch_y) / 100.0;
    let h_skew = f64::from(s.skew_x) / 360.0 * TAU;
    let v_skew = f64::from(s.skew_y) / 360.0 * TAU;
    let sw = f64::from(w) * x_scale;
    let sh = f64::from(h) * y_scale;
    let (th, tv) = (h_skew.tan(), v_skew.tan());
    let corner = |x01: f64, y01: f64| (th * sh * x01 + sw * y01, tv * sw * y01 + sh * x01);
    let (min_x, max_x, min_y, max_y) = bbox([corner(0.0, 0.0), corner(0.0, 1.0), corner(1.0, 0.0), corner(1.0, 1.0)]);
    let (nw, nh) = bounded(min_x, max_x, min_y, max_y)?;
    // transform(1, tv, th, 1, -min_x, -min_y), then the image drawn into
    // `sw` x `sh`.
    let (kx, ky) = (sw / f64::from(w), sh / f64::from(h));
    let m = invert(kx, tv * kx, th * ky, ky, -min_x, -min_y);
    let stretch = (s.skew_x == 0 && s.skew_y == 0).then_some((s.stretch_x, s.stretch_y));
    Some(Warp { w: nw, h: nh, m, steps: (1.0 / kx, 1.0 / ky), stretch, src_w: w, src_h: h })
}

/// jspaint's `invert_rgb`: red, green and blue inverted, alpha kept. A
/// fully transparent pixel stays as it is, as a browser canvas, which
/// stores no colour under alpha 0, leaves it; so transparent pixels stay
/// `0x00000000` and fills are not stopped by colour nobody can see. Its
/// own inverse.
pub(crate) fn invert_rgb(px: &mut [u32], mask: Option<&[bool]>) {
    for (i, p) in px.iter_mut().enumerate() {
        if *p >> 24 != 0 && mask.is_none_or(|m| m[i]) {
            *p ^= 0x00FF_FFFF;
        }
    }
}

/// What jspaint's `detect_monochrome` finds: the image has at most two
/// colours among its pixels of alpha above 1.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Mono {
    /// Those colours, in the order first met.
    pub colors: Vec<u32>,
    /// Some pixel has alpha 0 or 1.
    pub transparency: bool,
}

/// `None` when the pixels (those the mask marks) hold more than two
/// colours of alpha above 1.
pub(crate) fn monochrome_info(px: &[u32], mask: Option<&[bool]>) -> Option<Mono> {
    let mut info = Mono { colors: Vec::new(), transparency: false };
    for (i, &p) in px.iter().enumerate() {
        if mask.is_some_and(|m| !m[i]) {
            continue;
        }
        if p >> 24 <= 1 {
            info.transparency = true;
        } else if !info.colors.contains(&p) {
            if info.colors.len() == 2 {
                return None;
            }
            info.colors.push(p);
        }
    }
    Some(info)
}

/// jspaint's `invert_monochrome`, for an image of at most two colours in
/// black-and-white mode: the two colours swap. An image of one colour
/// takes the palette's other base colour, `first` (the first swatch) or
/// `second` (the first of the second row), in its pixels that are not
/// fully transparent, keeping their alpha where the image has
/// transparency.
pub(crate) fn invert_monochrome(px: &mut [u32], mask: Option<&[bool]>, info: &Mono, first: u32, second: u32) {
    let ours = |i: usize| mask.is_none_or(|m| m[i]);
    match info.colors[..] {
        [] => {}
        [only] => {
            let to = if only == first { second } else { first };
            for (i, p) in px.iter_mut().enumerate() {
                if !ours(i) {
                    continue;
                }
                if !info.transparency {
                    *p = to;
                } else if *p >> 24 != 0 {
                    // Canvas "source-in": the new colour at the old alpha.
                    *p = (*p & 0xFF00_0000) | (to & 0x00FF_FFFF);
                }
            }
        }
        [a, b, ..] => {
            for (i, p) in px.iter_mut().enumerate() {
                if ours(i) {
                    if *p == a {
                        *p = b;
                    } else if *p == b {
                        *p = a;
                    }
                }
            }
        }
    }
}

/// jspaint's `threshold_black_and_white`: opaque white where the mean of
/// red, green and blue, from 0 to 1, is above `threshold`, else opaque
/// black. Alpha is not looked at: a transparent `0x00000000` turns black.
pub(crate) fn threshold(px: &mut [u32], threshold: f64) {
    for p in px {
        let sum = (*p >> 16 & 0xFF) + (*p >> 8 & 0xFF) + (*p & 0xFF);
        let white = f64::from(sum) / 3.0 / 255.0 > threshold;
        *p = if white { 0xFFFF_FFFF } else { 0xFF00_0000 };
    }
}

/// jspaint's `has_any_transparency`: some pixel's alpha is below 253 (its
/// margin for browsers that store opaque white as 254).
pub(crate) fn has_translucency(px: &[u32]) -> bool {
    px.iter().any(|&p| p >> 24 < 253)
}

/// `fg` over the opaque `bg`, opaque, each channel rounded to the nearest.
pub(crate) fn over(fg: u32, bg: u32) -> u32 {
    let a = fg >> 24;
    let mix = |shift: u32| {
        let (f, b) = ((fg >> shift) & 0xFF, (bg >> shift) & 0xFF);
        ((f * a + b * (255 - a) + 127) / 255) << shift
    };
    0xFF00_0000 | mix(16) | mix(8) | mix(0)
}

/// jspaint's `make_opaque`: every pixel of the `w`-wide `px` drawn over
/// the background swatch, itself over white in case it is translucent.
pub(crate) fn make_opaque(px: &mut [u32], w: usize, background: Swatch) {
    for (i, p) in px.iter_mut().enumerate() {
        if *p >> 24 == 0xFF {
            continue;
        }
        let (x, y) = ((i % w) as i32, (i / w) as i32);
        let bg = over(background.at(x, y), 0xFFFF_FFFF);
        *p = over(*p, bg);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A distinct opaque colour for each pixel.
    fn numbered(w: i32, h: i32) -> Raster {
        let px = (0..h).flat_map(|y| (0..w).map(move |x| 0xFF00_0000 | (y as u32) << 12 | x as u32)).collect();
        Raster::new(w, h, px, None)
    }

    fn at(r: &Raster, x: i32, y: i32) -> u32 {
        r.pixels[(y * r.w + x) as usize]
    }

    #[test]
    fn flips_and_turns_move_each_pixel() {
        let src = numbered(5, 3);
        let f = flip_horizontal(&src);
        let v = flip_vertical(&src);
        for y in 0..3 {
            for x in 0..5 {
                assert_eq!(at(&f, x, y), at(&src, 4 - x, y));
                assert_eq!(at(&v, x, y), at(&src, x, 2 - y));
            }
        }
        let cw = turn(&src, Turn::Cw90);
        assert_eq!((cw.w, cw.h), (3, 5));
        // The top-left corner goes to the top right.
        assert_eq!(at(&cw, 2, 0), at(&src, 0, 0));
        assert_eq!(turn(&cw, Turn::Ccw90), src);
        assert_eq!(turn(&turn(&src, Turn::Half), Turn::Half), src);
        assert_eq!(turn(&cw, Turn::Cw90), turn(&src, Turn::Half));
    }

    #[test]
    fn a_mask_moves_with_its_pixels() {
        let mut src = numbered(3, 2);
        src.mask = Some(vec![true, false, false, true, true, false]);
        let cw = turn(&src, Turn::Cw90);
        // Source (0, 0) lands at (1, 0); source (1, 0), outside the mask,
        // at (1, 1).
        let m = cw.mask.as_ref().unwrap();
        assert!(m[1]);
        assert!(!m[3]);
        assert_eq!(flip_horizontal(&src).mask, Some(vec![false, false, true, false, true, true]));
    }

    /// jspaint's `rotate` for 45 degrees, worked by hand: the corners of a
    /// 4 x 2 image turned 45 degrees span 4.24 x 4.24, truncated to 4 x 4,
    /// the turned image's left corner at x = 2 sin 45 = 1.41. A centre
    /// `(X, Y)` maps back to `(c (X - 1.41 + Y), c (Y - X + 1.41))` with
    /// `c = cos 45`.
    #[test]
    fn rotation_by_any_angle_grows_to_the_turned_corners() {
        let src = numbered(4, 2);
        let warp = rotation(4, 2, 45.0).unwrap();
        assert_eq!((warp.w, warp.h), (4, 4));
        let white = Swatch::Color(0xFFFF_FFFF);
        let out = warp.apply(&src, Some(white));
        // Three corners of the box are background.
        for (x, y) in [(0, 0), (3, 0), (0, 3)] {
            assert_eq!(at(&out, x, y), 0xFFFF_FFFF, "({x},{y})");
        }
        // (2.5, 1.5) maps back to (1.83, 0.29); (1.5, 2.5) to (1.83, 1.71).
        assert_eq!(at(&out, 2, 1), at(&src, 1, 0));
        assert_eq!(at(&out, 1, 2), at(&src, 1, 1));
        // 90 degrees through the general path is the exact quarter turn.
        let q = rotation(4, 2, 90.0).unwrap().apply(&src, Some(white));
        assert_eq!(q, turn(&src, Turn::Cw90));
    }

    #[test]
    fn a_transparent_fill_leaves_a_selection_uncovered() {
        let mut src = numbered(4, 4);
        src.mask = Some(vec![true; 16]);
        let out = rotation(4, 4, 30.0).unwrap().apply(&src, None);
        let m = out.mask.unwrap();
        assert!(!m[0], "the corner is outside the turned image");
        assert!(m[(out.h / 2 * out.w + out.w / 2) as usize]);
    }

    #[test]
    fn stretch_scales_by_nearest_neighbour() {
        let src = numbered(4, 3);
        let s = |sx, sy, kx, ky| StretchSkew {
            stretch_x: sx,
            stretch_y: sy,
            skew_x: kx,
            skew_y: ky,
            ..StretchSkew::default()
        };
        let warp = stretch_skew(4, 3, s(200, 100, 0, 0)).unwrap();
        assert_eq!((warp.w, warp.h), (8, 3));
        let out = warp.apply(&src, Some(Swatch::Color(0)));
        for x in 0..8 {
            assert_eq!(at(&out, x, 1), at(&src, x / 2, 1));
        }
        // 140% of 3 is 4.2, truncated to 4: the image is drawn 4.2 wide and
        // cut, so the pixels are those of the 4.2-wide drawing.
        let warp = stretch_skew(3, 1, s(140, 100, 0, 0)).unwrap();
        assert_eq!(warp.w, 4);
        let src = numbered(3, 1);
        let out = warp.apply(&src, Some(Swatch::Color(0)));
        let want: Vec<u32> = [0, 1, 1, 2].iter().map(|&x| at(&src, x, 0)).collect();
        assert_eq!(out.pixels, want);
        // At 150% the centre of pixel 1 lands on the edge at 1, and takes
        // the pixel before it, as jspaint's does.
        let out = stretch_skew(3, 1, s(150, 100, 0, 0)).unwrap().apply(&src, Some(Swatch::Color(0)));
        let want: Vec<u32> = [0, 0, 1, 2].iter().map(|&x| at(&src, x, 0)).collect();
        assert_eq!(out.pixels, want);
        // The 1% floor: never less than a pixel.
        let warp = stretch_skew(3, 1, s(1, 1, 0, 0)).unwrap();
        assert_eq!((warp.w, warp.h), (1, 1));
    }

    #[test]
    fn large_results_match_the_per_pixel_mapping() {
        // Large enough for `par` to make the result in bands, with and
        // without a mask, through the stretch's lookup tables and the
        // general mapping.
        let (w, h) = (640, 480);
        let src = numbered(w, h);
        let mut masked = src.clone();
        masked.mask = Some((0..w * h).map(|i| i % 3 != 0).collect());
        let s = |sx, sy, kx, ky| StretchSkew {
            stretch_x: sx,
            stretch_y: sy,
            skew_x: kx,
            skew_y: ky,
            ..StretchSkew::default()
        };
        for st in [s(150, 70, 0, 0), s(100, 100, 20, -10)] {
            let warp = stretch_skew(w, h, st).unwrap();
            for (img, fill) in [(&src, Some(Swatch::Color(7))), (&masked, None)] {
                let out = warp.apply(img, fill);
                for y in 0..warp.h {
                    for x in 0..warp.w {
                        let i = (y * warp.w + x) as usize;
                        let from = warp.source(x, y).map(|(sx, sy)| (sy * w + sx) as usize).filter(|&k| img.covered(k));
                        let covered = out.mask.as_ref().is_none_or(|m| m[i]);
                        match (from, fill) {
                            (Some(k), _) => assert!(out.pixels[i] == img.pixels[k] && covered, "{st:?} ({x}, {y})"),
                            (None, Some(_)) => assert!(out.pixels[i] == 7 && covered, "{st:?} ({x}, {y})"),
                            (None, None) => assert!(out.pixels[i] == 0 && !covered, "{st:?} ({x}, {y})"),
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn skew_slants_rows_and_grows_the_box() {
        let src = numbered(4, 4);
        let warp = stretch_skew(
            4,
            4,
            StretchSkew { stretch_x: 100, stretch_y: 100, skew_x: 45, skew_y: 0, ..StretchSkew::default() },
        )
        .unwrap();
        // tan 45 comes out a hair under 1, but 4 + 4 tan 45 rounds to 8.
        assert_eq!((warp.w, warp.h), (8, 4));
        let out = warp.apply(&src, Some(Swatch::Color(0)));
        // Row y is shifted right by y + 1/2 (its centre's height), so the
        // centre of the result's pixel x maps onto the edge x - y between
        // two source pixels, and takes the one before it, as jspaint does.
        for y in 0..4 {
            let first = (0..out.w).find(|&x| at(&out, x, y) != 0).unwrap();
            assert_eq!(first, y + 1, "row {y}");
            assert_eq!(at(&out, first, y), at(&src, 0, y));
        }
        // 90 degrees is a tangent past any size.
        assert!(stretch_skew(4, 4, StretchSkew { skew_y: 90, ..StretchSkew::default() }).is_none());
        // Both skews at 45 degrees all but flatten the image onto the
        // diagonal of an 8 x 8 box.
        let flat = stretch_skew(4, 4, StretchSkew { skew_x: 45, skew_y: 45, ..StretchSkew::default() }).unwrap();
        assert_eq!((flat.w, flat.h), (8, 8));
        let out = flat.apply(&src, Some(Swatch::Color(0)));
        assert!(out.pixels.iter().filter(|&&p| p != 0).count() <= 8, "a line at most");
    }

    #[test]
    fn inverting_keeps_alpha_and_transparent_pixels() {
        let mut px = vec![0xFF12_3456, 0x8000_00FF, 0x0000_0000, 0x0012_3456];
        invert_rgb(&mut px, None);
        assert_eq!(px, vec![0xFFED_CBA9, 0x80FF_FF00, 0x0000_0000, 0x0012_3456]);
        invert_rgb(&mut px, None);
        assert_eq!(px, vec![0xFF12_3456, 0x8000_00FF, 0x0000_0000, 0x0012_3456]);
        let mut px = vec![0xFF00_0000, 0xFF00_0000];
        invert_rgb(&mut px, Some(&[false, true]));
        assert_eq!(px, vec![0xFF00_0000, 0xFFFF_FFFF]);
    }

    #[test]
    fn monochrome_detection_and_inversion() {
        const B: u32 = 0xFF00_0000;
        const W: u32 = 0xFFFF_FFFF;
        const R: u32 = 0xFFFF_0000;
        assert_eq!(monochrome_info(&[B, W, B, 0], None), Some(Mono { colors: vec![B, W], transparency: true }));
        // jspaint counts a pixel of alpha 1 as transparent, not a colour.
        assert_eq!(monochrome_info(&[B, 0x01FF_0000], None), Some(Mono { colors: vec![B], transparency: true }));
        assert_eq!(monochrome_info(&[W, B, R], None), None);
        assert_eq!(monochrome_info(&[W, B, R], Some(&[true, true, false])).unwrap().colors, vec![W, B]);
        // Two colours swap.
        let mut px = vec![B, W, R, 0x0100_0000];
        let info = Mono { colors: vec![B, W], transparency: true };
        invert_monochrome(&mut px, None, &info, B, W);
        assert_eq!(px, vec![W, B, R, 0x0100_0000]);
        // One colour becomes the palette's other base colour.
        let mut px = vec![B, B];
        invert_monochrome(&mut px, None, &Mono { colors: vec![B], transparency: false }, B, W);
        assert_eq!(px, vec![W, W]);
        let mut px = vec![W, 0, 0x80FF_FFFF];
        invert_monochrome(&mut px, None, &Mono { colors: vec![W, 0x80FF_FFFF], transparency: true }, B, W);
        assert_eq!(px, vec![0x80FF_FFFF, 0, W], "two colours, one translucent");
        let mut px = vec![W, 0];
        invert_monochrome(&mut px, None, &Mono { colors: vec![W], transparency: true }, B, W);
        assert_eq!(px, vec![B, 0], "transparent pixels stay");
    }

    #[test]
    fn threshold_by_mean_lightness() {
        // Means 127/255 = 0.498 and 128/255 = 0.502 straddle 0.5.
        let mut px = vec![0xFF7F_7F7F, 0xFF80_8080, 0xFFFF_0000, 0x0000_0000, 0x00FF_FFFF];
        threshold(&mut px, 0.5);
        assert_eq!(px, vec![0xFF00_0000, 0xFFFF_FFFF, 0xFF00_0000, 0xFF00_0000, 0xFFFF_FFFF]);
        let mut px = vec![0xFFFF_0000];
        threshold(&mut px, 0.3);
        assert_eq!(px, vec![0xFFFF_FFFF], "red's mean, a third, is over 0.3");
    }

    #[test]
    fn making_opaque_blends_over_the_background() {
        assert!(!has_translucency(&[0xFFFF_FFFF, 0xFDFF_FFFF]), "jspaint's margin");
        assert!(has_translucency(&[0xFCFF_FFFF]));
        let mut px = vec![0x0000_0000, 0x80FF_0000, 0xFF00_00FF];
        make_opaque(&mut px, 3, Swatch::Color(0xFF00_FF00));
        assert_eq!(px, vec![0xFF00_FF00, 0xFF80_7F00, 0xFF00_00FF]);
    }
}
