//! Stretch/Skew's smooth resampling methods. Nearest neighbour, the
//! pixel-exact default, is `transform`'s.
//!
//! Each pixel of the result is a weighted sum of the source pixels around
//! its centre mapped back, the weights a filter kernel's, made to add up
//! to 1:
//!
//! - **Shrinking widens the kernel** by the factor the image shrinks by,
//!   so every source pixel counts; left at its own width it would skip
//!   some, and fine lines would break up.
//! - **Colours are weighted by their alpha** (premultiplied), so the
//!   colour bytes of a transparent pixel, which nobody sees, do not bleed
//!   into its neighbours.
//! - **Sums stay in floating point**, outside 0 to 255 where a kernel's
//!   negative lobes take them, and are limited and rounded once, at the
//!   end: limiting between the two axes of a stretch changes the result.
//! - **The colour values are used as stored** (sRGB). Summed as linear
//!   light, dark strokes on white thin out when enlarged.
//! - **At the image's edges the kernel is cut** and its weights made to
//!   add up to 1 again, so nothing from outside the image mixes in.
//! - **An axis the operation leaves alone is copied**, since Mitchell
//!   softens even at 100%.
//!
//! A stretch maps the whole source onto the whole result, whose size is
//! truncated to whole pixels, one axis after the other. A skew takes both
//! axes in one step, its slanted edges mixed with the background colour by
//! how much of each pixel the image covers.

use std::collections::VecDeque;
use std::f64::consts::PI;

use super::transform::{Raster, Warp};
use crate::paint::Swatch;
use crate::par;

/// How Stretch/Skew computes the pixels of the result.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Resampling {
    /// The source pixel under each result pixel's centre, unchanged.
    #[default]
    NearestNeighbor,
    Lanczos3,
    CatmullRom,
    Mitchell,
    Triangle,
    /// The mean of the source area under each result pixel, partly covered
    /// source pixels counting by the part.
    Box,
}

impl Resampling {
    /// In the order the dialog lists them.
    pub const ALL: [Self; 6] =
        [Self::NearestNeighbor, Self::Lanczos3, Self::CatmullRom, Self::Mitchell, Self::Triangle, Self::Box];

    pub fn name(self) -> &'static str {
        match self {
            Self::NearestNeighbor => "Nearest Neighbor",
            Self::Lanczos3 => "Lanczos3",
            Self::CatmullRom => "Bicubic (Catmull-Rom)",
            Self::Mitchell => "Bicubic (Mitchell-Netravali)",
            Self::Triangle => "Bilinear (Triangle)",
            Self::Box => "Area Averaging (Box)",
        }
    }

    /// How far from its centre the kernel reaches, in source pixels.
    fn radius(self) -> f64 {
        match self {
            Self::Lanczos3 => 3.0,
            Self::CatmullRom | Self::Mitchell => 2.0,
            Self::Triangle => 1.0,
            Self::Box | Self::NearestNeighbor => 0.5,
        }
    }

    /// The kernel at `x` source pixels from its centre. [`taps`] weighs
    /// Box by area instead.
    fn weight(self, x: f64) -> f64 {
        let x = x.abs();
        match self {
            Self::Lanczos3 if x < 1e-9 => 1.0,
            Self::Lanczos3 if x < 3.0 => {
                // sinc(x) sinc(x / 3), the first sine from the second's:
                // sin 3t = 3 sin t - 4 sin^3 t.
                let s = (PI * x / 3.0).sin();
                3.0 * (3.0 * s - 4.0 * s.powi(3)) * s / (PI * x).powi(2)
            }
            Self::Lanczos3 => 0.0,
            Self::CatmullRom => cubic(0.0, 0.5, x),
            Self::Mitchell => cubic(1.0 / 3.0, 1.0 / 3.0, x),
            Self::Triangle => (1.0 - x).max(0.0),
            Self::Box | Self::NearestNeighbor => f64::from(x <= 0.5),
        }
    }
}

/// Mitchell and Netravali's family of cubic kernels, at `x >= 0`.
fn cubic(b: f64, c: f64, x: f64) -> f64 {
    let v = if x < 1.0 {
        (12.0 - 9.0 * b - 6.0 * c) * x.powi(3) + (-18.0 + 12.0 * b + 6.0 * c) * x * x + 6.0 - 2.0 * b
    } else if x < 2.0 {
        (-b - 6.0 * c) * x.powi(3) + (6.0 * b + 30.0 * c) * x * x + (-12.0 * b - 48.0 * c) * x + 8.0 * b + 24.0 * c
    } else {
        0.0
    };
    v / 6.0
}

/// The weights of the source pixels along one axis, `n` long, for a result
/// pixel centred at source position `center` whose neighbours are `step`
/// source pixels apart. They replace `out`, add up to 1, and begin at the
/// source pixel returned.
fn taps(method: Resampling, center: f64, step: f64, n: i32, out: &mut Vec<f32>) -> usize {
    out.clear();
    let center = center.clamp(0.0, f64::from(n));
    let reach = if method == Resampling::Box { step / 2.0 } else { method.radius() * step.max(1.0) };
    let last = f64::from(n - 1);
    let first = (center - reach).floor().clamp(0.0, last) as i32;
    let end = ((center + reach).ceil() - 1.0).clamp(f64::from(first), last) as i32;
    let weight = |k: i32| {
        let left = f64::from(k);
        if method == Resampling::Box {
            ((center + reach).min(left + 1.0) - (center - reach).max(left)).max(0.0)
        } else {
            method.weight((left + 0.5 - center) / step.max(1.0))
        }
    };
    let mut sum = 0.0;
    out.extend((first..=end).map(|k| {
        let w = weight(k);
        sum += w;
        w as f32
    }));
    if sum <= 1e-9 {
        out.clear();
        out.push(1.0);
        return center.floor().min(last) as usize;
    }
    out.iter_mut().for_each(|w| *w = (f64::from(*w) / sum) as f32);
    first as usize
}

/// [`taps`] for every result pixel of a stretch along one axis.
struct Axis {
    /// The first source pixel, and where its weights start in `weights`;
    /// one entry more than there are pixels ends the last one's.
    spans: Vec<(usize, usize)>,
    weights: Vec<f32>,
}

impl Axis {
    fn new(method: Resampling, old: i32, new: i32) -> Self {
        // Area averaging of an unchanged axis copies it.
        let method = if old == new { Resampling::Box } else { method };
        let step = f64::from(old) / f64::from(new);
        let (mut spans, mut weights, mut one) = (Vec::with_capacity(new as usize + 1), Vec::new(), Vec::new());
        for i in 0..new {
            let first = taps(method, center(i, step), step, old, &mut one);
            spans.push((first, weights.len()));
            weights.extend_from_slice(&one);
        }
        spans.push((old as usize, weights.len()));
        Self { spans, weights }
    }

    /// Result pixel `i`'s first source pixel and the weights from it on.
    fn at(&self, i: usize) -> (usize, &[f32]) {
        let (first, start) = self.spans[i];
        (first, &self.weights[start..self.spans[i + 1].1])
    }
}

/// Where the centre of result pixel `i` lies in the source.
fn center(i: i32, step: f64) -> f64 {
    (f64::from(i) + 0.5) * step
}

/// The source pixel holding position `at` on an axis `n` long.
fn under(at: f64, n: i32) -> usize {
    at.floor().clamp(0.0, f64::from(n - 1)) as usize
}

/// A pixel's red, green and blue times its alpha, and the alpha, each 0 to
/// 255; with `N` of 5 also 1 for a pixel inside the mask. A pixel outside
/// it is all zeros.
type Sum<const N: usize> = [f32; N];

fn load<const N: usize>(src: &Raster, i: usize) -> Sum<N> {
    let mut v = [0.0; N];
    if N == 5 {
        if src.mask.as_ref().is_some_and(|m| !m[i]) {
            return v;
        }
        v[4] = 1.0;
    }
    let p = src.pixels[i];
    let a = (p >> 24) as f32;
    for (c, shift) in [16, 8, 0].into_iter().enumerate() {
        v[c] = (p >> shift & 0xFF) as f32 * a / 255.0;
    }
    v[3] = a;
    v
}

fn add<const N: usize>(sum: &mut Sum<N>, v: &Sum<N>, weight: f32) {
    for (s, c) in sum.iter_mut().zip(v) {
        *s += c * weight;
    }
}

/// The sum as a pixel, limited and rounded. Under a mask the sum counts
/// only the pixels inside, so it is scaled up by how much of the kernel
/// they were; where that is too little to tell, `nearest` stands.
fn store<const N: usize>(mut v: Sum<N>, nearest: u32) -> u32 {
    if N == 5 {
        let inside = v[4];
        if inside < 0.25 {
            return nearest;
        }
        v.iter_mut().for_each(|c| *c /= inside);
    }
    let a = v[3].clamp(0.0, 255.0);
    let alpha = (a + 0.5) as u32;
    if alpha == 0 {
        return 0;
    }
    let c = |k: usize| (v[k].clamp(0.0, a) * 255.0 / a + 0.5) as u32;
    alpha << 24 | c(0) << 16 | c(1) << 8 | c(2)
}

/// `cover` of 0 to 1 of `over`, the rest `under`.
fn mix(over: u32, under: u32, cover: f32) -> u32 {
    let one = |p| load::<4>(&Raster::new(1, 1, vec![p], None), 0);
    let mut sum = [0.0; 4];
    add(&mut sum, &one(over), cover);
    add(&mut sum, &one(under), 1.0 - cover);
    store(sum, 0)
}

/// `src` through `warp`, as [`Warp::apply`] but by a smooth `method`.
pub(crate) fn apply(warp: &Warp, src: &Raster, fill: Option<Swatch>, method: Resampling) -> Raster {
    debug_assert_ne!(method, Resampling::NearestNeighbor);
    let masked = src.mask.as_ref().is_some_and(|m| m.contains(&false));
    match (warp.stretch.is_some(), masked) {
        (true, false) => stretch::<4>(src, warp.w, warp.h, fill, method),
        (true, true) => stretch::<5>(src, warp.w, warp.h, fill, method),
        (false, false) => skew::<4>(warp, src, fill, method),
        (false, true) => skew::<5>(warp, src, fill, method),
    }
}

fn stretch<const N: usize>(src: &Raster, w: i32, h: i32, fill: Option<Swatch>, method: Resampling) -> Raster {
    let (xs, ys) = (Axis::new(method, src.w, w), Axis::new(method, src.h, h));
    let (step_x, step_y) = (f64::from(src.w) / f64::from(w), f64::from(src.h) / f64::from(h));
    let (old_w, new_w) = (src.w as usize, w as usize);
    let under_x: Vec<usize> = (0..w).map(|x| under(center(x, step_x), src.w)).collect();
    let under_y = |y: usize| under(center(y as i32, step_y), src.h) * old_w;
    let mut pixels = vec![0u32; new_w * h as usize];
    par::rows_costing(&mut pixels, new_w, src.pixels.len(), |first, band| {
        // The source rows the current row of the result needs, stretched
        // across; from one row to the next most stay.
        let mut rows: VecDeque<Vec<Sum<N>>> = VecDeque::new();
        let mut rows_at = 0;
        let mut spare: Vec<Vec<Sum<N>>> = Vec::new();
        let mut line: Vec<Sum<N>> = Vec::with_capacity(old_w);
        let mut sums = vec![[0.0; N]; new_w];
        for (j, out) in band.chunks_exact_mut(new_w).enumerate() {
            let (from, weights) = ys.at(first + j);
            while rows_at < from {
                spare.extend(rows.pop_front());
                rows_at += 1;
            }
            while rows.len() < weights.len() {
                let start = (rows_at + rows.len()) * old_w;
                line.clear();
                line.extend((start..start + old_w).map(|i| load::<N>(src, i)));
                let mut row = spare.pop().unwrap_or_else(|| vec![[0.0; N]; new_w]);
                for (x, sum) in row.iter_mut().enumerate() {
                    let (a, weights) = xs.at(x);
                    *sum = [0.0; N];
                    for (v, &k) in line[a..].iter().zip(weights) {
                        add(sum, v, k);
                    }
                }
                rows.push_back(row);
            }
            sums.fill([0.0; N]);
            for (row, &k) in rows.iter().zip(weights) {
                for (sum, v) in sums.iter_mut().zip(row) {
                    add(sum, v, k);
                }
            }
            let nearest = under_y(first + j);
            for ((p, &sum), &x) in out.iter_mut().zip(&sums).zip(&under_x) {
                *p = store(sum, src.pixels[nearest + x]);
            }
        }
    });
    // A pixel belongs to the result when the source pixel under its centre
    // belongs to the source, so a free-form outline stays hard.
    let mask = src.mask.as_ref().map(|m| {
        let mut out = vec![true; pixels.len()];
        if N == 5 {
            for (y, (row, row_mask)) in pixels.chunks_exact_mut(new_w).zip(out.chunks_exact_mut(new_w)).enumerate() {
                let nearest = under_y(y);
                for (x, (p, inside)) in row.iter_mut().zip(row_mask).enumerate() {
                    if !m[nearest + under_x[x]] {
                        *p = fill.map_or(0, |f| f.at(x as i32, y as i32));
                        *inside = fill.is_some();
                    }
                }
            }
        }
        out
    });
    Raster { w, h, pixels, mask }
}

fn skew<const N: usize>(warp: &Warp, src: &Raster, fill: Option<Swatch>, method: Resampling) -> Raster {
    let (w, h) = (warp.w, warp.h);
    let n = (w * h) as usize;
    let outside = |x: i32, y: i32| fill.map_or((0, false), |f| (f.at(x, y), true));
    let Some(m) = warp.m else {
        let all = (0..n as i32).map(|i| outside(i % w, i / w));
        let (pixels, mask) = all.unzip();
        return Raster { w, h, pixels, mask: src.mask.is_some().then_some(mask) };
    };
    // One source axis: its part of the map back, how long it is, and what
    // the stretch alone makes of the distance between result pixels.
    struct Along {
        by_x: f64,
        by_y: f64,
        from: f64,
        n: i32,
        step: f64,
        method: Resampling,
    }
    let along = |k: usize, n: i32, stretched: f64, own: f64, other: f64| {
        let (by_x, by_y, from) = (m[k], m[k + 1], m[k + 2]);
        // Two skews at once also squeeze the image; the limit bounds the
        // work where they all but flatten it.
        let squeezed = m[1] != 0.0 && m[3] != 0.0;
        let step = if squeezed { by_x.hypot(by_y).clamp(stretched, 2.0 * stretched) } else { stretched };
        let untouched = (own - 1.0).abs() < 1e-9 && other == 0.0 && from.abs() < 1e-9;
        Along { by_x, by_y, from, n, step, method: if untouched { Resampling::Box } else { method } }
    };
    let ax = along(0, src.w, warp.steps.0, m[0], m[1]);
    let ay = along(3, src.h, warp.steps.1, m[4], m[3]);
    impl Along {
        fn at(&self, x: i32, y: i32) -> f64 {
            self.by_x * (f64::from(x) + 0.5) + self.by_y * (f64::from(y) + 0.5) + self.from
        }

        /// How much of a result pixel centred at source position `at`
        /// lies between the two edges of the image this axis crosses, by
        /// the distance to them.
        fn cover(&self, at: f64) -> f64 {
            let unit = self.by_x.hypot(self.by_y);
            let past = |edge: f64| ((at - edge) / unit + 0.5).clamp(0.0, 1.0);
            past(0.0) - past(f64::from(self.n))
        }
    }
    let sample = |x: i32, y: i32, wx: &mut Vec<f32>, wy: &mut Vec<f32>| {
        let (sx, sy) = (ax.at(x, y), ay.at(x, y));
        let cover = ax.cover(sx) * ay.cover(sy);
        // Less than half a step of a colour channel.
        const LEAST: f64 = 1.0 / 512.0;
        let nearest = under(sy, src.h) * src.w as usize + under(sx, src.w);
        // Without a background to mix with, the edge is hard.
        let inside = if fill.is_some() {
            cover > LEAST
        } else {
            (0.0..f64::from(src.w)).contains(&sx) && (0.0..f64::from(src.h)).contains(&sy)
        };
        if !inside || src.mask.as_ref().is_some_and(|m| !m[nearest]) {
            return outside(x, y);
        }
        let x0 = taps(ax.method, sx, ax.step, src.w, wx);
        let y0 = taps(ay.method, sy, ay.step, src.h, wy);
        let mut sum = [0.0; N];
        for (j, &ky) in wy.iter().enumerate() {
            let start = (y0 + j) * src.w as usize + x0;
            for (i, &kx) in wx.iter().enumerate() {
                add(&mut sum, &load::<N>(src, start + i), kx * ky);
            }
        }
        let p = store(sum, src.pixels[nearest]);
        match fill {
            Some(f) if cover < 1.0 - LEAST => (mix(p, f.at(x, y), cover as f32), true),
            _ => (p, true),
        }
    };
    let row = w as usize;
    let mut pixels = vec![0u32; n];
    let mut mask = vec![false; n];
    par::rows2_costing(&mut pixels, row, &mut mask, row, src.pixels.len(), |first, band, band_mask| {
        let (mut wx, mut wy) = (Vec::new(), Vec::new());
        let rows = band.chunks_exact_mut(row).zip(band_mask.chunks_exact_mut(row));
        for (j, (out, out_mask)) in rows.enumerate() {
            let y = (first + j) as i32;
            for (x, (p, m)) in out.iter_mut().zip(out_mask).enumerate() {
                (*p, *m) = sample(x as i32, y, &mut wx, &mut wy);
            }
        }
    });
    Raster { w, h, pixels, mask: src.mask.is_some().then_some(mask) }
}

#[cfg(test)]
mod tests {
    use super::super::StretchSkew;
    use super::super::transform::stretch_skew;
    use super::*;

    const SMOOTH: [Resampling; 5] =
        [Resampling::Lanczos3, Resampling::CatmullRom, Resampling::Mitchell, Resampling::Triangle, Resampling::Box];
    const WHITE: u32 = 0xFFFF_FFFF;
    const BLACK: u32 = 0xFF00_0000;

    fn grey(v: u32) -> u32 {
        BLACK | v << 16 | v << 8 | v
    }

    fn picture(w: i32, h: i32, f: impl Fn(i32, i32) -> u32) -> Raster {
        Raster::new(w, h, (0..w * h).map(|i| f(i % w, i / w)).collect(), None)
    }

    fn run(src: &Raster, (sx, sy): (u32, u32), (kx, ky): (i32, i32), fill: Option<u32>, m: Resampling) -> Raster {
        let s = StretchSkew { stretch_x: sx, stretch_y: sy, skew_x: kx, skew_y: ky, method: m };
        apply(&stretch_skew(src.w, src.h, s).unwrap(), src, fill.map(Swatch::Color), m)
    }

    #[test]
    fn kernels_have_their_published_values() {
        let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-9, "{a} for {b}");
        for m in SMOOTH {
            // The samples at any offset add up to 1 (Lanczos only nearly,
            // which is why the weights are normalised).
            for i in 0..10 {
                let sum: f64 = (-4..=4).map(|k| m.weight(f64::from(k) + f64::from(i) / 10.0 + 0.013)).sum();
                assert!((sum - 1.0).abs() < 0.02, "{m:?} at {i}: {sum}");
            }
        }
        near(Resampling::Mitchell.weight(0.0), 8.0 / 9.0);
        near(Resampling::Mitchell.weight(1.0), 1.0 / 18.0);
        near(Resampling::CatmullRom.weight(0.5), 0.5625);
        near(Resampling::CatmullRom.weight(1.5), -0.0625);
        near(Resampling::Triangle.weight(0.25), 0.75);
        // sinc(1/2) sinc(1/6) = (2 / pi) (3 / pi).
        near(Resampling::Lanczos3.weight(0.5), 6.0 / (PI * PI));
        for m in [Resampling::Lanczos3, Resampling::CatmullRom, Resampling::Triangle] {
            near(m.weight(0.0), 1.0);
            near(m.weight(1.0), 0.0);
            near(m.weight(2.0), 0.0);
        }
    }

    #[test]
    fn a_flat_colour_stays_itself() {
        // Translucent too: neither the alpha nor the colour drifts.
        for color in [0xFF12_3456, 0x8040_C0FF, WHITE] {
            let src = picture(23, 17, |_, _| color);
            for m in SMOOTH {
                for stretch in [(300, 300), (37, 250), (1, 1), (100, 40)] {
                    let out = run(&src, stretch, (0, 0), Some(0), m);
                    assert!(out.pixels.iter().all(|&p| p == color), "{m:?} {stretch:?} {color:08X}");
                }
                // Against its own colour a skew's edge does not show.
                let out = run(&src, (130, 60), (20, -10), Some(color), m);
                assert!(out.pixels.iter().all(|&p| p == color), "{m:?} skewed {color:08X}");
            }
        }
    }

    #[test]
    fn every_source_pixel_counts_when_shrinking() {
        // One black column in each ten, at every place within the ten: at
        // 10% each must darken the one pixel it falls in, or with a wider
        // kernel the pixels around.
        for m in SMOOTH {
            for at in 0..10 {
                let src = picture(100, 10, |x, _| if x == 50 + at { BLACK } else { WHITE });
                let out = run(&src, (10, 10), (0, 0), Some(0), m);
                let lost: i32 = out.pixels.iter().map(|&p| 255 - (p & 0xFF) as i32).sum();
                assert!(lost >= 18, "{m:?}, column {at}: {lost}");
            }
        }
        // Area averaging is the exact mean.
        let src = picture(4, 2, |x, y| grey([10, 20, 60, 200, 30, 40, 80, 100][(y * 4 + x) as usize]));
        assert_eq!(run(&src, (50, 50), (0, 0), Some(0), Resampling::Box).pixels, [grey(25), grey(110)]);
    }

    #[test]
    fn fractional_areas_count_by_their_part() {
        // 3 to 2: each result pixel is one source pixel and half the
        // middle one.
        let src = picture(3, 1, |x, _| grey([30, 90, 240][x as usize]));
        assert_eq!(run(&src, (67, 100), (0, 0), Some(0), Resampling::Box).pixels, [grey(50), grey(190)]);
        // Whole factors enlarge as nearest neighbour does.
        let out = run(&src, (200, 100), (0, 0), Some(0), Resampling::Box);
        assert_eq!(out.pixels, [30, 30, 90, 90, 240, 240].map(grey));
    }

    #[test]
    fn enlarging_is_symmetric_and_centred() {
        // Bilinear at 200%: quarter steps between the pixel centres, the
        // outer halves of the end pixels flat.
        let src = picture(2, 1, |x, _| grey(x as u32 * 200));
        assert_eq!(run(&src, (200, 100), (0, 0), Some(0), Resampling::Triangle).pixels, [0, 50, 150, 200].map(grey));
        let src = picture(9, 9, |x, y| grey(((x - 4).abs() * 20 + (y - 4).abs() * 9) as u32));
        for m in SMOOTH {
            let out = run(&src, (330, 330), (0, 0), Some(0), m);
            let mut turned = out.pixels.clone();
            turned.reverse();
            let off = out.pixels.iter().zip(&turned).map(|(a, b)| (a & 0xFF).abs_diff(b & 0xFF)).max().unwrap();
            assert!(off <= 1, "{m:?}: {off}");
        }
    }

    #[test]
    fn an_axis_left_at_100_percent_is_copied() {
        let src = picture(8, 8, |x, y| grey((x * 31 + y * y * 3) as u32 & 0xFF));
        for m in SMOOTH {
            let wide = run(&src, (200, 100), (0, 0), Some(0), m);
            for y in 0..8 {
                // Each row as if it were the whole picture.
                let alone = picture(8, 1, |x, _| src.pixels[(y * 8 + x) as usize]);
                let row = run(&alone, (200, 100), (0, 0), Some(0), m);
                assert_eq!(wide.pixels[y as usize * 16..][..16], row.pixels, "{m:?} row {y}");
            }
        }
    }

    #[test]
    fn hidden_colours_do_not_bleed() {
        // Red beside a fully transparent green.
        let src = picture(8, 4, |x, _| if x < 4 { 0xFFFF_0000 } else { 0x0000_FF00 });
        for m in SMOOTH {
            for (stretch, skew) in [((300, 300), (0, 0)), ((70, 70), (0, 0)), ((150, 100), (15, 0))] {
                let out = run(&src, stretch, skew, Some(0), m);
                assert!(out.pixels.iter().all(|&p| p == 0 || p & 0x00FF_FFFF == 0x00FF_0000), "{m:?} {stretch:?}");
                assert!(out.pixels.contains(&0xFFFF_0000) && out.pixels.contains(&0), "{m:?} {stretch:?}");
            }
        }
    }

    #[test]
    fn pixels_outside_a_selections_outline_stay_out() {
        let mut src = picture(12, 12, |x, y| if x + y < 12 { 0xFF20_60A0 } else { WHITE });
        src.mask = Some((0..144).map(|i| i % 12 + i / 12 < 12).collect());
        for m in SMOOTH {
            for (stretch, skew) in [((250, 250), (0, 0)), ((60, 60), (0, 0)), ((100, 100), (30, 0))] {
                let out = run(&src, stretch, skew, None, m);
                let mask = out.mask.as_ref().unwrap();
                assert!(mask.contains(&true) && mask.contains(&false));
                for (&p, &inside) in out.pixels.iter().zip(mask) {
                    assert_eq!(p, if inside { 0xFF20_60A0 } else { 0 }, "{m:?} {stretch:?} {skew:?}");
                }
                // In an opaque picture the corners take the background.
                let out = run(&src, stretch, (0, 0), Some(BLACK), m);
                assert!(out.mask.unwrap().iter().all(|&m| m));
                assert!(out.pixels.iter().all(|&p| p == 0xFF20_60A0 || p == BLACK), "{m:?} {stretch:?}");
            }
        }
    }

    #[test]
    fn a_skew_moves_rows_without_mixing_them() {
        // Each row one colour: slanting sideways keeps it, and only the
        // two slanted ends mix with the background.
        let src = picture(20, 10, |_, y| grey(40 + 20 * y as u32));
        for m in SMOOTH {
            let out = run(&src, (100, 100), (30, 0), Some(BLACK), m);
            let mixed = out.pixels.iter().filter(|&&p| p != BLACK && !src.pixels.contains(&p)).count();
            assert!((10..=40).contains(&mixed), "{m:?}: {mixed} pixels at the edges");
            for y in 0..10 {
                let row = &out.pixels[(y * out.w) as usize..][..out.w as usize];
                let own = grey(40 + 20 * y as u32);
                assert!(row.iter().filter(|&&p| p == own).count() >= 18, "{m:?} row {y}");
                assert!(row.iter().all(|&p| p & 0xFF <= own & 0xFF), "{m:?} row {y}");
                // What the row covers in all is what it did, 20 pixels,
                // less what the truncated width cuts off.
                let cut = (20.0 + (f64::from(y) + 0.5) * (PI / 6.0).tan() - f64::from(out.w)).max(0.0);
                let want = ((20.0 - cut) * f64::from(own & 0xFF)) as u32;
                let area: u32 = row.iter().map(|&p| p & 0xFF).sum();
                assert!(area.abs_diff(want) <= (own & 0xFF) / 4, "{m:?} row {y}: {area}");
            }
        }
    }

    #[test]
    fn bands_make_no_difference() {
        // Large enough for `par` to use threads, which each start with no
        // rows at hand, against a strip of it computed alone.
        let noise = |x: i32, y: i32| BLACK | ((x * 7919 + y * 104_729) as u32).wrapping_mul(2_654_435_761) >> 8;
        let src = picture(700, 600, noise);
        for m in SMOOTH {
            for scale in [50, 150] {
                let out = run(&src, (scale, scale), (0, 0), Some(0), m);
                let (xs, ys) = (Axis::new(m, src.w, out.w), Axis::new(m, src.h, out.h));
                for (x, y) in [(0, 0), (17, 74), (200, 75), (201, 149), (340, 150), (349, 299)] {
                    let (x0, wx) = xs.at(x);
                    let (y0, wy) = ys.at(y);
                    let mut sum = [0.0f64; 3];
                    for (j, &ky) in wy.iter().enumerate() {
                        for (i, &kx) in wx.iter().enumerate() {
                            let p = src.pixels[(y0 + j) * 700 + x0 + i];
                            for (s, shift) in sum.iter_mut().zip([16, 8, 0]) {
                                *s += f64::from(p >> shift & 0xFF) * f64::from(kx) * f64::from(ky);
                            }
                        }
                    }
                    let got = out.pixels[y * out.w as usize + x];
                    for (s, shift) in sum.into_iter().zip([16, 8, 0]) {
                        let want = s.clamp(0.0, 255.0);
                        assert!((want - f64::from(got >> shift & 0xFF)).abs() < 0.51, "{m:?} {scale}% ({x}, {y})");
                    }
                }
            }
        }
    }

    /// How long the largest pictures take:
    /// `cargo test --release -p paint-core measure_resampling -- --ignored --nocapture`.
    #[test]
    #[ignore = "a measurement"]
    fn measure_resampling() {
        let noise = |x: i32, y: i32| BLACK | ((x * 7919 + y * 104_729) as u32).wrapping_mul(2_654_435_761) >> 8;
        let (small, large) = (picture(4096, 4096, noise), picture(8192, 8192, noise));
        for m in SMOOTH {
            for (src, stretch, skew) in [
                (&small, (200, 200), (0, 0)),
                (&large, (50, 50), (0, 0)),
                (&large, (5, 5), (0, 0)),
                (&large, (100, 1), (0, 0)),
                (&small, (150, 150), (20, 0)),
                (&large, (5, 5), (20, 0)),
                (&small, (100, 100), (44, 44)),
            ] {
                let t = std::time::Instant::now();
                let out = run(src, stretch, skew, Some(WHITE), m);
                println!("{m:?} {} {stretch:?} {skew:?} -> {}x{}: {:?}", src.w, out.w, out.h, t.elapsed());
            }
        }
    }
}
