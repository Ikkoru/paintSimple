//! Where the image sits on screen: zoom, scroll and the canvas view's
//! size, all in physical screen pixels.
//!
//! On an axis where the image and a `pad` either side fit in the viewport,
//! the image is centred, as Windows 11 Paint centres it (classic Paint keeps
//! it at the top left); centred, every canvas handle has room to be dragged
//! outwards. On an axis where they do not fit, the image's edge sits `pad`
//! pixels in from the scrolled content's edge.
//!
//! Zoom is a whole percent, so the mapping between screen and image is
//! exact integer arithmetic. A screen pixel shows the image pixel under its
//! centre, the rule nearest-neighbour sampling on a GPU follows too. At a
//! zoom that is not a whole multiple (119%, say) image pixels are drawn one
//! screen pixel wider here and there, as in IrfanView.

use crate::Rect;

pub const MIN_ZOOM: u32 = 3;
pub const MAX_ZOOM: u32 = 8000;
/// The lowest zoom at which View > Zoom > Show Grid draws the pixel grid,
/// as in MS Paint.
pub const GRID_MIN_ZOOM: u32 = 400;

/// The zooms, in percent, that a wheel notch steps through: relative steps
/// of about 1.2 that land on whole multiples wherever one is near. Above 100% the steps up to 400% keep the jump from a large image
/// at 100% small; from 400% up every entry is a whole multiple, so the
/// pixel grid stays even. The owner's IrfanView list, extended from 4000%
/// by doubling the octave below it to keep jspaint's 80x maximum.
const LADDER: [u32; 44] = [
    3, 4, 5, 6, 8, 9, 11, 13, 16, 19, 23, 28, 33, 40, 50, 58, 69, 83, 100, 119, 142, 170, 200, 245, 300, 346, 400, 500,
    600, 700, 800, 1000, 1200, 1400, 1700, 2000, 2400, 2800, 3300, 4000, 4800, 5600, 6600, 8000,
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    /// Zoom in percent, within `MIN_ZOOM..=MAX_ZOOM`.
    pub zoom_pct: u32,
    pub scroll_x: i32,
    pub scroll_y: i32,
    pub viewport_w: i32,
    pub viewport_h: i32,
    pub pad: i32,
    pub image_w: i32,
    pub image_h: i32,
    /// The app's integer UI scale: marks (outlines, handles) are this many
    /// screen pixels per pixel of their design.
    pub ui_scale: i32,
    /// View > Zoom > Show Grid (Ctrl+G). The grid shows only from
    /// [`GRID_MIN_ZOOM`]: see [`grid_shown`](Self::grid_shown).
    pub grid: bool,
}

impl View {
    pub fn new(image_w: i32, image_h: i32, pad: i32) -> Self {
        Self {
            zoom_pct: 100,
            scroll_x: 0,
            scroll_y: 0,
            viewport_w: 0,
            viewport_h: 0,
            pad,
            image_w,
            image_h,
            ui_scale: 1,
            grid: false,
        }
    }

    /// Whether the pixel grid is drawn: Show Grid is on and the zoom is at
    /// least [`GRID_MIN_ZOOM`].
    pub fn grid_shown(&self) -> bool {
        self.grid && self.zoom_pct >= GRID_MIN_ZOOM
    }

    pub fn legal_zoom(pct: u32) -> u32 {
        pct.clamp(MIN_ZOOM, MAX_ZOOM)
    }

    /// Screen offset from the image's left (or top) edge of the first
    /// screen pixel whose centre lies at or past image coordinate `i`:
    /// ceil(i * zoom - 1/2).
    pub fn image_to_offset(&self, i: i32) -> i32 {
        let num = 2 * i as i64 * self.zoom_pct as i64 - 100;
        (num + 199).div_euclid(200) as i32
    }

    /// The image coordinate under the centre of the screen pixel at offset
    /// `d` from the image's edge: floor((d + 1/2) / zoom).
    pub fn offset_to_image(&self, d: i32) -> i32 {
        ((2 * d as i64 + 1) * 50).div_euclid(self.zoom_pct as i64) as i32
    }

    /// The image pixels the screen pixel at offset `d` from the image's
    /// left (or top) edge shows, as a range `a..b` of image columns (or
    /// rows), not clipped to the image. From 100% up it is the one pixel
    /// under the screen pixel's centre. Below 100% it is every pixel whose
    /// centre lies inside the screen pixel, `d <= (i + 1/2) * zoom < d + 1`:
    /// image pixels are then less than a screen pixel apart, so there is
    /// at least one.
    pub fn footprint(&self, d: i32) -> (i32, i32) {
        let z = self.zoom_pct as i64;
        if z >= 100 {
            let i = self.offset_to_image(d);
            return (i, i + 1);
        }
        // The first i with (2i + 1) * zoom >= 200 * d, for d and d + 1.
        let first = |d: i64| (200 * d + z - 1).div_euclid(2 * z) as i32;
        (first(d as i64), first(d as i64 + 1))
    }

    pub fn image_screen_w(&self) -> i32 {
        self.image_to_offset(self.image_w).max(1)
    }

    pub fn image_screen_h(&self) -> i32 {
        self.image_to_offset(self.image_h).max(1)
    }

    pub fn content_w(&self) -> i32 {
        self.image_screen_w() + 2 * self.pad
    }

    pub fn content_h(&self) -> i32 {
        self.image_screen_h() + 2 * self.pad
    }

    pub fn max_scroll_x(&self) -> i32 {
        (self.content_w() - self.viewport_w).max(0)
    }

    pub fn max_scroll_y(&self) -> i32 {
        (self.content_h() - self.viewport_h).max(0)
    }

    pub fn clamp_scroll(&mut self) {
        self.scroll_x = self.scroll_x.clamp(0, self.max_scroll_x());
        self.scroll_y = self.scroll_y.clamp(0, self.max_scroll_y());
    }

    pub fn set_viewport(&mut self, w: i32, h: i32) {
        self.viewport_w = w.max(0);
        self.viewport_h = h.max(0);
        self.clamp_scroll();
    }

    pub fn set_pad(&mut self, pad: i32) {
        self.pad = pad;
        self.clamp_scroll();
    }

    pub fn scroll_by(&mut self, dx: i32, dy: i32) {
        self.scroll_x += dx;
        self.scroll_y += dy;
        self.clamp_scroll();
    }

    /// Screen position, in view-client pixels, of the image's top-left:
    /// centred on an axis where the image and its pad fit (rounded towards
    /// the top left), scrolled on one where they do not. The two agree
    /// where the content just fits.
    pub fn origin(&self) -> (i32, i32) {
        let axis = |viewport: i32, image: i32, scroll: i32| {
            if image + 2 * self.pad <= viewport { (viewport - image).div_euclid(2) } else { self.pad - scroll }
        };
        (
            axis(self.viewport_w, self.image_screen_w(), self.scroll_x),
            axis(self.viewport_h, self.image_screen_h(), self.scroll_y),
        )
    }

    /// The image pixel under a view-client point; outside the image the
    /// result is outside `0..image_w` / `0..image_h`.
    pub fn screen_to_image(&self, sx: i32, sy: i32) -> (i32, i32) {
        let (ox, oy) = self.origin();
        (self.offset_to_image(sx - ox), self.offset_to_image(sy - oy))
    }

    /// The first screen column and row covered by an image pixel. Below
    /// 100% some pixels cover none: theirs is the next pixel's.
    pub fn image_to_screen(&self, ix: i32, iy: i32) -> (i32, i32) {
        let (ox, oy) = self.origin();
        (ox + self.image_to_offset(ix), oy + self.image_to_offset(iy))
    }

    /// The screen rectangle covering an image rectangle (for invalidation),
    /// clipped to the viewport.
    pub fn image_rect_to_screen(&self, r: Rect) -> Rect {
        self.image_rect_on_screen(r).intersect(&Rect::new(0, 0, self.viewport_w, self.viewport_h))
    }

    /// The screen rectangle covering an image rectangle, not clipped.
    pub fn image_rect_on_screen(&self, r: Rect) -> Rect {
        let (x0, y0) = self.image_to_screen(r.x, r.y);
        let (x1, y1) = self.image_to_screen(r.right(), r.bottom());
        Rect::new(x0, y0, x1 - x0, y1 - y0)
    }

    /// Where the image itself is on screen, clipped to the viewport.
    pub fn image_on_screen(&self) -> Rect {
        let (ox, oy) = self.origin();
        Rect::new(ox, oy, self.image_screen_w(), self.image_screen_h()).intersect(&Rect::new(
            0,
            0,
            self.viewport_w,
            self.viewport_h,
        ))
    }

    /// Zooms so the image point under the centre of the view-client pixel
    /// `(ax, ay)` stays under it.
    pub fn zoom_at(&mut self, new_pct: u32, ax: i32, ay: i32) {
        let new_pct = Self::legal_zoom(new_pct);
        let (ox, oy) = self.origin();
        let old = self.zoom_pct as f64;
        let new = new_pct as f64;
        // Image coordinate under the anchor pixel's centre, then the
        // origin that puts it back under that centre at the new zoom.
        let ix = (ax - ox) as f64 + 0.5;
        let iy = (ay - oy) as f64 + 0.5;
        self.zoom_pct = new_pct;
        self.scroll_x = (self.pad as f64 + ix * new / old - ax as f64 - 0.5).round() as i32;
        self.scroll_y = (self.pad as f64 + iy * new / old - ay as f64 - 0.5).round() as i32;
        self.clamp_scroll();
    }

    /// The zoom `steps` ladder entries away from `pct` (positive zooms
    /// in). From a zoom between entries, the first step lands on the next
    /// entry in that direction.
    pub fn ladder_step(pct: u32, steps: i32) -> u32 {
        let mut z = pct;
        for _ in 0..steps.unsigned_abs() {
            z = if steps > 0 {
                LADDER.iter().copied().find(|&l| l > z).unwrap_or(MAX_ZOOM)
            } else {
                LADDER.iter().rev().copied().find(|&l| l < z).unwrap_or(MIN_ZOOM)
            };
        }
        Self::legal_zoom(z)
    }

    /// View > Zoom > Zoom To Window: the largest whole percent at which the
    /// whole image fits in the viewport.
    pub fn fit_zoom(&self) -> u32 {
        let aw = (self.viewport_w - 2 * self.pad).max(1);
        let ah = (self.viewport_h - 2 * self.pad).max(1);
        // Largest p with image_to_offset(image_w) <= aw, i.e.
        // ceil(w * p / 100 - 1/2) <= aw, i.e. w * p <= 100 * aw + 50.
        let fit = |avail: i32, size: i32| ((100 * avail as i64 + 50) / size.max(1) as i64) as u32;
        Self::legal_zoom(fit(aw, self.image_w).min(fit(ah, self.image_h)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view() -> View {
        let mut v = View::new(683, 384, 4);
        v.set_viewport(800, 600);
        v
    }

    #[test]
    fn mapping_round_trips_at_whole_multiples() {
        let mut v = view();
        for z in [100, 200, 300, 800, 8000] {
            v.zoom_pct = z;
            v.scroll_x = 37;
            v.scroll_y = 5;
            for ix in [0, 1, 7, 682] {
                let (sx, sy) = v.image_to_screen(ix, ix % 384);
                assert_eq!(v.screen_to_image(sx, sy), (ix, ix % 384));
                // The last screen column of the pixel maps back to it too.
                let last = sx + z as i32 / 100 - 1;
                assert_eq!(v.screen_to_image(last, sy).0, ix);
                assert_eq!(v.screen_to_image(last + 1, sy).0, ix + 1);
            }
        }
    }

    /// At every zoom, the screen columns showing image pixel `ix` are
    /// exactly `image_to_screen(ix) .. image_to_screen(ix + 1)`, and each
    /// shows the pixel under its centre.
    #[test]
    fn columns_partition_the_image_at_every_zoom() {
        let mut v = View::new(300, 10, 0);
        for z in [MIN_ZOOM, 7, 33, 58, 99, 100, 119, 142, 245, 346, 333, 1700] {
            v.zoom_pct = z;
            let mut covered = 0;
            for ix in 0..300 {
                let a = v.image_to_screen(ix, 0).0;
                let b = v.image_to_screen(ix + 1, 0).0;
                assert!(b >= a);
                for sx in a..b {
                    assert_eq!(v.screen_to_image(sx, 0).0, ix, "zoom {z}, column {sx}");
                    let centre = (sx as f64 + 0.5) * 100.0 / z as f64;
                    assert_eq!(centre.floor() as i32, ix, "zoom {z}, column {sx}");
                }
                covered += b - a;
            }
            assert_eq!(covered, v.image_screen_w(), "zoom {z}");
        }
    }

    /// Below 100% the footprints of consecutive screen pixels tile the
    /// image, each holds the pixels whose centres lie in it, and every
    /// screen pixel that shows the image shows at least one of its pixels.
    #[test]
    fn footprints_tile_the_image_below_100() {
        for z in [MIN_ZOOM, 4, 7, 33, 50, 58, 83, 99] {
            for w in [1, 2, 3, 5, 17, 300, 683] {
                let mut v = View::new(w, 10, 0);
                v.zoom_pct = z;
                let mut next = 0;
                for d in 0..v.image_screen_w() + 3 {
                    let (a, b) = v.footprint(d);
                    assert_eq!(a, next, "zoom {z}, width {w}, offset {d}");
                    assert!(b > a, "zoom {z}, width {w}, offset {d}: empty");
                    for i in a..b {
                        assert_eq!(((2 * i + 1) * z as i32).div_euclid(200), d, "zoom {z}: pixel {i} in {d}");
                    }
                    if d < v.image_screen_w() {
                        assert!(a < w, "zoom {z}, width {w}, offset {d}: shows nothing of the image");
                    }
                    next = b;
                }
            }
        }
        let mut v = View::new(10, 10, 0);
        for z in [100, 119, 400] {
            v.zoom_pct = z;
            for d in 0..30 {
                assert_eq!(v.footprint(d), (v.offset_to_image(d), v.offset_to_image(d) + 1), "zoom {z}");
            }
        }
    }

    #[test]
    fn grid_from_400() {
        let mut v = View::new(10, 10, 0);
        v.zoom_pct = 800;
        assert!(!v.grid_shown(), "off until asked for");
        v.grid = true;
        assert!(v.grid_shown());
        v.zoom_pct = GRID_MIN_ZOOM - 1;
        assert!(!v.grid_shown());
    }

    #[test]
    fn uneven_pixels_differ_by_at_most_one() {
        let mut v = View::new(100, 10, 0);
        for z in [119, 142, 170, 245, 346] {
            v.zoom_pct = z;
            let widths: Vec<i32> =
                (0..100).map(|i| v.image_to_screen(i + 1, 0).0 - v.image_to_screen(i, 0).0).collect();
            let lo = z as i32 / 100;
            assert!(widths.iter().all(|&w| w == lo || w == lo + 1), "zoom {z}: {widths:?}");
        }
    }

    #[test]
    fn zoom_at_keeps_the_anchor_pixel() {
        for (a, b) in [(100, 800), (100, 119), (119, 245), (100, 33), (346, 8000)] {
            let mut v = view();
            v.zoom_pct = a;
            let anchor = (300, 200);
            let before = v.screen_to_image(anchor.0, anchor.1);
            v.zoom_at(b, anchor.0, anchor.1);
            if v.scroll_x > 0 && v.scroll_x < v.max_scroll_x() && v.scroll_y > 0 && v.scroll_y < v.max_scroll_y() {
                assert_eq!(v.screen_to_image(anchor.0, anchor.1), before, "{a}% -> {b}%");
            }
            v.zoom_at(a, anchor.0, anchor.1);
            assert_eq!(v.screen_to_image(anchor.0, anchor.1), before, "{a}% -> {b}% -> {a}%");
        }
    }

    #[test]
    fn a_fitting_axis_is_centred_and_meets_the_scrolled_one_at_the_edge() {
        let mut v = View::new(100, 50, 4);
        v.set_viewport(301, 60);
        // 301 - 100 = 201 spare columns: 100 left of the image, 101 right.
        assert_eq!(v.origin(), (100, 5));
        assert_eq!(v.screen_to_image(100, 5), (0, 0));
        assert_eq!(v.screen_to_image(99, 4), (-1, -1));
        // The content exactly fits: centred and scrolled agree.
        v.set_viewport(108, 58);
        assert_eq!(v.origin(), (4, 4));
        // One pixel short: scrolled, pad in from the content's edge.
        v.set_viewport(107, 57);
        v.scroll_by(1, 1);
        assert_eq!(v.origin(), (3, 3));
        // Zoomed past the viewport on one axis only.
        let mut v = View::new(100, 10, 4);
        v.set_viewport(300, 200);
        v.zoom_pct = 400;
        v.scroll_by(50, 50);
        assert_eq!(v.origin(), (4 - 50, (200 - 40) / 2));
    }

    #[test]
    fn scroll_is_clamped() {
        let mut v = view();
        v.scroll_by(1000, 1000);
        assert_eq!((v.scroll_x, v.scroll_y), (0, 0), "image fits at 100%");
        v.zoom_pct = 400;
        v.scroll_by(100_000, -5);
        assert_eq!(v.scroll_x, 683 * 4 + 8 - 800);
        assert_eq!(v.scroll_y, 0);
    }

    #[test]
    fn ladder_steps() {
        assert!(LADDER.windows(2).all(|w| w[0] < w[1]));
        assert_eq!((LADDER[0], LADDER[LADDER.len() - 1]), (MIN_ZOOM, MAX_ZOOM));
        assert_eq!(View::ladder_step(100, 1), 119);
        assert_eq!(View::ladder_step(100, 4), 200);
        assert_eq!(View::ladder_step(100, -1), 83);
        assert_eq!(View::ladder_step(150, 1), 170);
        assert_eq!(View::ladder_step(150, -1), 142);
        assert_eq!(View::ladder_step(6600, 5), MAX_ZOOM);
        assert_eq!(View::ladder_step(MIN_ZOOM, -3), MIN_ZOOM);
        assert!(LADDER.iter().filter(|&&z| z >= 400).all(|z| z % 100 == 0));
    }

    #[test]
    fn fit_zoom() {
        let mut v = View::new(100, 50, 4);
        v.set_viewport(808, 1000);
        assert_eq!(v.fit_zoom(), 800);
        // 800 px of room for 683: 117.1%, and at 117% the image fits.
        let mut v = View::new(683, 384, 4);
        v.set_viewport(808, 1000);
        assert_eq!(v.fit_zoom(), 117);
        v.zoom_pct = v.fit_zoom();
        assert!(v.content_w() <= 808);
        v.zoom_pct += 1;
        assert!(v.content_w() > 808);
        let mut v = View::new(4000, 3000, 4);
        v.set_viewport(808, 1000);
        assert_eq!(v.fit_zoom(), 20);
    }
}
