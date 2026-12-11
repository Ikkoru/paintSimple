//! Software rendering of the view: what the GDI presenter shows, and the
//! reference the GPU presenter's output is checked against.
//!
//! A frame is the image as the editor shows it (the document with its
//! layers composed over it), zoomed, with the marks drawn over it at
//! screen resolution.

use crate::editor::{DASH, Handle, HandleKind, Mark, MarkStyle};
use crate::{Document, Editor, Rect, View};

/// What a frame shows: an image, possibly with layers over it, and marks.
pub trait Scene {
    fn size(&self) -> (u32, u32);

    /// Image row `y`, columns `x0..x0 + out.len()`, as shown.
    fn compose_row(&self, y: u32, x0: u32, out: &mut [u32]);

    fn marks(&self) -> &[Mark] {
        &[]
    }
}

impl Scene for Document {
    fn size(&self) -> (u32, u32) {
        (self.width(), self.height())
    }

    fn compose_row(&self, y: u32, x0: u32, out: &mut [u32]) {
        out.copy_from_slice(&self.row(y)[x0 as usize..x0 as usize + out.len()]);
    }
}

impl Scene for Editor {
    fn size(&self) -> (u32, u32) {
        (self.doc().width(), self.doc().height())
    }

    fn compose_row(&self, y: u32, x0: u32, out: &mut [u32]) {
        Editor::compose_row(self, y, x0, out);
    }

    fn marks(&self) -> &[Mark] {
        Editor::marks(self)
    }
}

/// Draws the part `r` (view-client pixels) of the canvas view into `out`,
/// a buffer the size of the view with `stride` pixels per row: image
/// pixels by nearest neighbour, `bg` outside the image, then the marks.
pub fn render_region(scene: &impl Scene, view: &View, r: Rect, bg: u32, out: &mut [u32], stride: usize) {
    let r = r.intersect(&Rect::new(0, 0, view.viewport_w, view.viewport_h));
    if r.is_empty() {
        return;
    }
    let (iw, ih) = scene.size();
    let img = view.image_on_screen();

    // Image column for each screen column of `r`, or None outside it.
    let cols: Vec<Option<u32>> = (r.x..r.right())
        .map(|sx| {
            let ix = view.screen_to_image(sx, 0).0;
            (sx >= img.x && sx < img.right() && ix >= 0 && (ix as u32) < iw).then_some(ix as u32)
        })
        .collect();
    // The image columns the region shows, composed once per image row.
    let span = cols.iter().flatten().fold(None, |acc: Option<(u32, u32)>, &c| match acc {
        None => Some((c, c + 1)),
        Some((a, b)) => Some((a.min(c), b.max(c + 1))),
    });
    let mut composed = vec![0u32; span.map_or(0, |(a, b)| (b - a) as usize)];

    let mut prev: Option<(u32, usize)> = None; // (image row, out row start)
    for sy in r.y..r.bottom() {
        let start = sy as usize * stride + r.x as usize;
        let row = &mut out[start..start + r.w as usize];
        let iy = view.screen_to_image(0, sy).1;
        if sy < img.y || sy >= img.bottom() || iy < 0 || iy as u32 >= ih {
            row.fill(bg);
            prev = None;
            continue;
        }
        let iy = iy as u32;
        if let Some((piy, pstart)) = prev
            && piy == iy
        {
            // Zoomed in: this screen row shows the same image row again.
            out.copy_within(pstart..pstart + r.w as usize, start);
            continue;
        }
        let x0 = span.map_or(0, |(a, _)| a);
        if !composed.is_empty() {
            scene.compose_row(iy, x0, &mut composed);
        }
        for (o, c) in row.iter_mut().zip(&cols) {
            *o = match c {
                Some(ix) => composed[(ix - x0) as usize],
                None => bg,
            };
        }
        prev = Some((iy, start));
    }
    draw_marks(scene.marks(), view, r, out, stride);
}

/// The screen pixels a mark changes, each with how it changes it. Shared
/// by every presenter, so they agree pixel for pixel.
pub fn mark_pixels(mark: &Mark, view: &View, mut f: impl FnMut(i32, i32, MarkStyle)) {
    let s = view.ui_scale.max(1);
    match mark {
        Mark::Outline { rect, style } => {
            let sr = view.image_rect_on_screen(*rect);
            if sr.is_empty() {
                return;
            }
            // Dashed borders are one image pixel thick (jspaint draws them
            // in image space); the others one screen pixel times the scale.
            let (t, b, l, rt) = if *style == MarkStyle::Dashed {
                let (_, y1) = view.image_to_screen(rect.x + 1, rect.y + 1);
                let (x1, _) = view.image_to_screen(rect.x + 1, rect.y);
                let (xr, yb) = view.image_to_screen(rect.right() - 1, rect.bottom() - 1);
                ((y1 - sr.y).max(1), (sr.bottom() - yb).max(1), (x1 - sr.x).max(1), (sr.right() - xr).max(1))
            } else {
                (s, s, s, s)
            };
            let (t, b) = (t.min(sr.h), b.min((sr.h - t).max(0)));
            let (l, rt) = (l.min(sr.w), rt.min((sr.w - l).max(0)));
            let (ox, oy) = view.origin();
            let d = DASH * s;
            // Bands that do not overlap, so an inverting style changes
            // each pixel once.
            let horizontal = [Rect::new(sr.x, sr.y, sr.w, t), Rect::new(sr.x, sr.bottom() - b, sr.w, b)];
            let vertical =
                [Rect::new(sr.x, sr.y + t, l, sr.h - t - b), Rect::new(sr.right() - rt, sr.y + t, rt, sr.h - t - b)];
            for band in horizontal {
                for y in band.y..band.bottom() {
                    for x in band.x..band.right() {
                        // jspaint's dash pattern is anchored at the image's
                        // origin, one screen pixel in.
                        if *style != MarkStyle::Dashed || (x - ox - 1).rem_euclid(2 * d) >= d {
                            f(x, y, *style);
                        }
                    }
                }
            }
            for band in vertical {
                for y in band.y..band.bottom() {
                    for x in band.x..band.right() {
                        if *style != MarkStyle::Dashed || (y - oy - 1).rem_euclid(2 * d) >= d {
                            f(x, y, *style);
                        }
                    }
                }
            }
        }
        Mark::Path { points, closed, style } => {
            let centre = |(x, y): (i32, i32)| {
                let (x0, y0) = view.image_to_screen(x, y);
                let (x1, y1) = view.image_to_screen(x + 1, y + 1);
                ((x0 + x1 - 1).div_euclid(2), (y0 + y1 - 1).div_euclid(2))
            };
            let mut px = Vec::new();
            let n = points.len();
            let segs = if *closed { n } else { n.saturating_sub(1) };
            if n == 1 {
                px.push(centre(points[0]));
            }
            for i in 0..segs {
                let a = centre(points[i]);
                let b = centre(points[(i + 1) % n]);
                crate::raster::line(a.0, a.1, b.0, b.1, |x, y| px.push((x, y)));
            }
            // Thickened by the UI scale down and to the right; points one
            // apart then overlap, so the set is taken after thickening.
            let mut thick: Vec<(i32, i32)> = px
                .iter()
                .flat_map(|&(x, y)| (0..s).flat_map(move |dy| (0..s).map(move |dx| (x + dx, y + dy))))
                .collect();
            thick.sort_unstable();
            thick.dedup();
            for (x, y) in thick {
                f(x, y, *style);
            }
        }
        Mark::Handles { rect, kind } => {
            for (_, h) in handle_rects(*rect, *kind, view) {
                for y in h.y..h.bottom() {
                    for x in h.x..h.right() {
                        f(x, y, MarkStyle::Solid(HANDLE_COLOR));
                    }
                }
            }
        }
        Mark::DottedOutline { rect } => {
            let sr = view.image_rect_on_screen(*rect);
            if sr.is_empty() {
                return;
            }
            let (t, l) = (s.min(sr.h), s.min(sr.w));
            let (b, rt) = (s.min(sr.h - t), s.min(sr.w - l));
            // Bands that do not overlap, so each pixel is given once.
            let bands = [
                Rect::new(sr.x, sr.y, sr.w, t),
                Rect::new(sr.x, sr.bottom() - b, sr.w, b),
                Rect::new(sr.x, sr.y + t, l, sr.h - t - b),
                Rect::new(sr.right() - rt, sr.y + t, rt, sr.h - t - b),
            ];
            for (i, band) in bands.into_iter().enumerate() {
                for y in band.y..band.bottom() {
                    for x in band.x..band.right() {
                        // Dots of the UI scale's size, a checkerboard
                        // anchored at the outline's corner, so they also
                        // alternate round the corners. Each band reads it
                        // at its own first row or column, so a dot fills
                        // the band's thickness.
                        let (cx, cy) = if i < 2 { (x, band.y) } else { (band.x, y) };
                        let n = (cx - sr.x).div_euclid(s) + (cy - sr.y).div_euclid(s);
                        f(x, y, MarkStyle::Solid(if n % 2 == 0 { 0xFF00_0000 } else { 0xFFFF_FFFF }));
                    }
                }
            }
        }
    }
}

/// The side of a handle's square, in screen pixels at a UI scale of 1:
/// jspaint's 3 x 3 handles, as Paint draws them.
pub const HANDLE_SIZE: i32 = 3;

/// Every handle is a solid square in the Classic scheme's highlight colour,
/// as jspaint paints them (`--Hilight`). jspaint draws the canvas's top
/// and left handles hollow because they do not drag; here all eight do.
const HANDLE_COLOR: u32 = 0xFF00_0080;

/// Where the eight handles around image rectangle `rect` are on screen
/// (view-client pixels). Drawing and hit tests both use this, so a handle
/// is grabbed where it shows.
pub fn handle_rects(rect: Rect, kind: HandleKind, view: &View) -> [(Handle, Rect); 8] {
    let sr = view.image_rect_on_screen(rect);
    let hs = HANDLE_SIZE * view.ui_scale.max(1);
    let mid = |a: i32, len: i32, hi: i32| {
        // A canvas handle sits at the middle of the part of its edge that
        // is on screen.
        let (a0, a1) = if kind == HandleKind::Canvas { (a.max(0), (a + len).min(hi)) } else { (a, a + len) };
        if a1 > a0 { (a0 + a1 - hs) / 2 } else { a + (len - hs) / 2 }
    };
    let xs = [sr.x - hs, mid(sr.x, sr.w, view.viewport_w), sr.right()];
    let ys = [sr.y - hs, mid(sr.y, sr.h, view.viewport_h), sr.bottom()];
    Handle::ALL.map(|h| {
        let (i, j) = h.grid();
        (h, Rect::new(xs[i], ys[j], hs, hs))
    })
}

/// Draws `marks` over the view-sized buffer `out`, within `clip`.
pub fn draw_marks(marks: &[Mark], view: &View, clip: Rect, out: &mut [u32], stride: usize) {
    for m in marks {
        mark_pixels(m, view, |x, y, style| {
            if x < clip.x || y < clip.y || x >= clip.right() || y >= clip.bottom() {
                return;
            }
            let p = &mut out[y as usize * stride + x as usize];
            *p = match style {
                MarkStyle::Solid(c) => c | 0xFF00_0000,
                MarkStyle::Invert | MarkStyle::Dashed => *p ^ 0x00FF_FFFF,
            };
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoomed_pixels_and_background() {
        let mut doc = Document::new(4, 3, 0xFFFF_FFFF);
        doc.put(1, 1, 0xFF00_0000);
        let mut view = View::new(4, 3, 2);
        view.set_viewport(20, 12);
        view.zoom_pct = 300;
        let mut out = vec![0u32; 20 * 12];
        render_region(&doc, &view, Rect::new(0, 0, 20, 12), 0x1234, &mut out, 20);
        let at = |x: usize, y: usize| out[y * 20 + x];
        assert_eq!(at(0, 0), 0x1234, "padding is background");
        assert_eq!(at(2, 2), 0xFFFF_FFFF, "image starts at the pad");
        // Image pixel (1,1) covers screen 5..8 x 5..8.
        for y in 5..8 {
            for x in 5..8 {
                assert_eq!(at(x, y), 0xFF00_0000);
            }
        }
        assert_eq!(at(8, 5), 0xFFFF_FFFF);
        assert_eq!(at(14, 5), 0x1234, "right of the image (2 + 4*3 = 14)");
    }

    #[test]
    fn partial_region_leaves_the_rest() {
        let doc = Document::new(10, 10, 0xFFFF_FFFF);
        let mut view = View::new(10, 10, 0);
        view.set_viewport(10, 10);
        let mut out = vec![7u32; 100];
        render_region(&doc, &view, Rect::new(2, 2, 3, 3), 0, &mut out, 10);
        assert_eq!(out[2 * 10 + 2], 0xFFFF_FFFF);
        assert_eq!(out[0], 7);
        assert_eq!(out[5 * 10 + 5], 7);
    }

    #[test]
    fn outline_marks_change_each_pixel_once() {
        let mut view = View::new(10, 10, 0);
        view.set_viewport(30, 30);
        view.zoom_pct = 200;
        let mut seen = std::collections::HashMap::new();
        let m = Mark::Outline { rect: Rect::new(2, 2, 3, 2), style: MarkStyle::Invert };
        mark_pixels(&m, &view, |x, y, _| *seen.entry((x, y)).or_insert(0) += 1);
        assert!(seen.values().all(|&n| n == 1), "no pixel inverted twice");
        // The screen rectangle is 4..10 x 4..8: its ring is 2 * 6 + 2 * 2.
        assert_eq!(seen.len(), 16);
        assert!(seen.contains_key(&(4, 4)) && seen.contains_key(&(9, 7)) && !seen.contains_key(&(5, 5)));
    }

    /// The colours of a dotted outline's pixels, each given once.
    fn dotted(view: &View, rect: Rect) -> std::collections::HashMap<(i32, i32), u32> {
        let mut seen = std::collections::HashMap::new();
        mark_pixels(&Mark::DottedOutline { rect }, view, |x, y, style| {
            let MarkStyle::Solid(c) = style else { panic!("{style:?}") };
            assert!(seen.insert((x, y), c).is_none(), "({x},{y}) given twice");
        });
        seen
    }

    #[test]
    fn dotted_outline_alternates_black_and_white() {
        const B: u32 = 0xFF00_0000;
        const W: u32 = 0xFFFF_FFFF;
        let mut view = View::new(10, 10, 2);
        view.set_viewport(40, 40);
        // Outside the image too: a canvas growing to the left and up.
        let seen = dotted(&view, Rect::new(-1, -1, 5, 4));
        // On screen 1..6 x 1..5: a ring of 2 * 5 + 2 * 2 pixels.
        assert_eq!(seen.len(), 14);
        let top: Vec<u32> = (1..6).map(|x| seen[&(x, 1)]).collect();
        assert_eq!(top, [B, W, B, W, B]);
        let left: Vec<u32> = (1..5).map(|y| seen[&(1, y)]).collect();
        assert_eq!(left, [B, W, B, W]);
        // Neighbours round the ring differ.
        assert_eq!((seen[&(5, 1)], seen[&(5, 2)]), (B, W));
        assert_eq!((seen[&(1, 4)], seen[&(2, 4)]), (W, B));

        // At a UI scale of 2: two pixels thick, dots of 2 x 2, whatever
        // the outline's size.
        view.ui_scale = 2;
        let seen = dotted(&view, Rect::new(0, 0, 9, 7));
        let top: Vec<u32> = (2..11).map(|x| seen[&(x, 3)]).collect();
        assert_eq!(top, [B, B, W, W, B, B, W, W, B]);
        // A dot fills the band's thickness: the pixel beside it across the
        // band is the same colour.
        for (x, y) in [(2, 2), (4, 2), (2, 7), (2, 5), (9, 5)] {
            let across = if (4..7).contains(&y) { (x + 1, y) } else { (x, y + 1) };
            assert_eq!(seen[&(x, y)], seen[&across], "({x},{y})");
        }
        assert_eq!((seen[&(2, 4)], seen[&(2, 5)], seen[&(2, 6)]), (W, W, B), "dots run down the left band");
        // The bottom band is the two rows 7 and 8, the right the columns 9
        // and 10.
        assert!(seen.contains_key(&(5, 7)) && seen.contains_key(&(5, 8)) && !seen.contains_key(&(5, 6)));
        assert!(seen.contains_key(&(9, 5)) && seen.contains_key(&(10, 5)) && !seen.contains_key(&(8, 5)));
    }
}
