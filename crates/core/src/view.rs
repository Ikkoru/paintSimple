//! Where the image sits on screen: zoom, scroll and the canvas view's
//! size, all in physical screen pixels.
//!
//! The image's top-left corner sits `pad` pixels in from the content's
//! top-left; when the content is smaller than the viewport it stays at the
//! top left, as in classic Paint. Above 100% zoom is always a whole number,
//! so every image pixel is the same number of screen pixels wide; below
//! 100% the presenter smooths, so fractions are fine there.

use crate::Rect;

pub const MIN_ZOOM: f64 = 1.0 / 16.0;
pub const MAX_ZOOM: f64 = 80.0;

/// The zoom levels a wheel notch steps through.
const LADDER: [f64; 23] = [
    1.0 / 16.0,
    1.0 / 8.0,
    1.0 / 6.0,
    1.0 / 4.0,
    1.0 / 3.0,
    1.0 / 2.0,
    2.0 / 3.0,
    1.0,
    2.0,
    3.0,
    4.0,
    5.0,
    6.0,
    8.0,
    10.0,
    12.0,
    16.0,
    20.0,
    24.0,
    32.0,
    40.0,
    48.0,
    64.0,
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub zoom: f64,
    pub scroll_x: i32,
    pub scroll_y: i32,
    pub viewport_w: i32,
    pub viewport_h: i32,
    pub pad: i32,
    pub image_w: i32,
    pub image_h: i32,
}

impl View {
    pub fn new(image_w: i32, image_h: i32, pad: i32) -> Self {
        Self { zoom: 1.0, scroll_x: 0, scroll_y: 0, viewport_w: 0, viewport_h: 0, pad, image_w, image_h }
    }

    /// Normalises a requested zoom: clamped, and whole above 100%.
    pub fn legal_zoom(z: f64) -> f64 {
        let z = z.clamp(MIN_ZOOM, MAX_ZOOM);
        if z >= 1.0 { z.floor() } else { z }
    }

    pub fn image_screen_w(&self) -> i32 {
        ((self.image_w as f64 * self.zoom).ceil() as i32).max(1)
    }

    pub fn image_screen_h(&self) -> i32 {
        ((self.image_h as f64 * self.zoom).ceil() as i32).max(1)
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

    /// Screen position, in view-client pixels, of the image's top-left.
    pub fn origin(&self) -> (i32, i32) {
        (self.pad - self.scroll_x, self.pad - self.scroll_y)
    }

    /// The image pixel under a view-client point; outside the image the
    /// result is outside `0..image_w` / `0..image_h`.
    pub fn screen_to_image(&self, sx: i32, sy: i32) -> (i32, i32) {
        let (ox, oy) = self.origin();
        (((sx - ox) as f64 / self.zoom).floor() as i32, ((sy - oy) as f64 / self.zoom).floor() as i32)
    }

    /// The first screen column and row covered by an image pixel.
    pub fn image_to_screen(&self, ix: i32, iy: i32) -> (i32, i32) {
        let (ox, oy) = self.origin();
        (ox + (ix as f64 * self.zoom).ceil() as i32, oy + (iy as f64 * self.zoom).ceil() as i32)
    }

    /// The screen rectangle covering an image rectangle (for invalidation),
    /// clipped to the viewport.
    pub fn image_rect_to_screen(&self, r: Rect) -> Rect {
        let (x0, y0) = self.image_to_screen(r.x, r.y);
        let (x1, y1) = self.image_to_screen(r.right(), r.bottom());
        Rect::new(x0, y0, x1 - x0, y1 - y0).intersect(&Rect::new(0, 0, self.viewport_w, self.viewport_h))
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

    /// Zooms so the image point under the view-client point `(ax, ay)`
    /// stays under it.
    pub fn zoom_at(&mut self, new_zoom: f64, ax: i32, ay: i32) {
        let new_zoom = Self::legal_zoom(new_zoom);
        let (ox, oy) = self.origin();
        let ix = (ax - ox) as f64 / self.zoom;
        let iy = (ay - oy) as f64 / self.zoom;
        self.zoom = new_zoom;
        self.scroll_x = (self.pad as f64 + ix * new_zoom - ax as f64).round() as i32;
        self.scroll_y = (self.pad as f64 + iy * new_zoom - ay as f64).round() as i32;
        self.clamp_scroll();
    }

    /// The zoom `steps` ladder entries away from `zoom` (positive zooms
    /// in). From a zoom between entries, the first step lands on the next
    /// entry in that direction.
    pub fn ladder_step(zoom: f64, steps: i32) -> f64 {
        let mut z = zoom;
        for _ in 0..steps.unsigned_abs() {
            z = if steps > 0 {
                LADDER.iter().copied().find(|&l| l > z * (1.0 + 1e-9)).unwrap_or(MAX_ZOOM)
            } else {
                LADDER.iter().rev().copied().find(|&l| l < z * (1.0 - 1e-9)).unwrap_or(MIN_ZOOM)
            };
        }
        Self::legal_zoom(z)
    }

    /// View > Zoom > Zoom To Window: the largest zoom at which the whole
    /// image fits in the viewport, whole above 100% and a whole percent
    /// below it.
    pub fn fit_zoom(&self) -> f64 {
        let aw = (self.viewport_w - 2 * self.pad).max(1) as f64;
        let ah = (self.viewport_h - 2 * self.pad).max(1) as f64;
        let z = (aw / self.image_w as f64).min(ah / self.image_h as f64);
        if z >= 1.0 { Self::legal_zoom(z) } else { Self::legal_zoom((z * 100.0).floor() / 100.0) }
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
    fn mapping_round_trips_at_whole_zooms() {
        let mut v = view();
        for z in [1.0, 2.0, 3.0, 8.0, 80.0] {
            v.zoom = z;
            v.scroll_x = 37;
            v.scroll_y = 5;
            for ix in [0, 1, 7, 682] {
                let (sx, sy) = v.image_to_screen(ix, ix % 384);
                assert_eq!(v.screen_to_image(sx, sy), (ix, ix % 384));
                // The last screen column of the pixel maps back to it too.
                let last = sx + z as i32 - 1;
                assert_eq!(v.screen_to_image(last, sy).0, ix);
            }
        }
    }

    #[test]
    fn zoom_at_keeps_the_anchor_pixel() {
        let mut v = view();
        let anchor = (300, 200);
        let before = v.screen_to_image(anchor.0, anchor.1);
        v.zoom_at(8.0, anchor.0, anchor.1);
        assert_eq!(v.screen_to_image(anchor.0, anchor.1), before);
        v.zoom_at(1.0, anchor.0, anchor.1);
        assert_eq!(v.screen_to_image(anchor.0, anchor.1), before);
    }

    #[test]
    fn scroll_is_clamped() {
        let mut v = view();
        v.scroll_by(1000, 1000);
        assert_eq!((v.scroll_x, v.scroll_y), (0, 0), "image fits at 100%");
        v.zoom = 4.0;
        v.scroll_by(100_000, -5);
        assert_eq!(v.scroll_x, 683 * 4 + 8 - 800);
        assert_eq!(v.scroll_y, 0);
    }

    #[test]
    fn ladder_steps_and_whole_zoom_above_one() {
        assert_eq!(View::ladder_step(1.0, 1), 2.0);
        assert_eq!(View::ladder_step(1.0, -1), 2.0 / 3.0);
        assert_eq!(View::ladder_step(2.5, 1), 3.0);
        assert_eq!(View::ladder_step(2.5, -1), 2.0);
        assert_eq!(View::ladder_step(64.0, 5), MAX_ZOOM);
        assert_eq!(View::ladder_step(MIN_ZOOM, -3), MIN_ZOOM);
        assert_eq!(View::legal_zoom(3.7), 3.0);
    }

    #[test]
    fn fit_zoom() {
        let mut v = View::new(100, 50, 4);
        v.set_viewport(808, 1000);
        assert_eq!(v.fit_zoom(), 8.0);
        let mut v = View::new(4000, 3000, 4);
        v.set_viewport(808, 1000);
        assert_eq!(v.fit_zoom(), 0.2);
    }
}
