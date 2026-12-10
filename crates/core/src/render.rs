//! Software rendering of the view: what the GDI presenter shows, and the
//! reference the GPU presenter's output is checked against.

use crate::{Document, Rect, View};

/// Draws the part `r` (view-client pixels) of the canvas view into `out`,
/// a buffer the size of the view with `stride` pixels per row: image
/// pixels by nearest neighbour, `bg` outside the image.
pub fn render_region(doc: &Document, view: &View, r: Rect, bg: u32, out: &mut [u32], stride: usize) {
    let r = r.intersect(&Rect::new(0, 0, view.viewport_w, view.viewport_h));
    if r.is_empty() {
        return;
    }
    let img = view.image_on_screen();
    let w = doc.width() as usize;
    let px = doc.pixels();

    // Image column for each screen column of `r`, or None outside it.
    let cols: Vec<Option<usize>> = (r.x..r.right())
        .map(|sx| {
            let ix = view.screen_to_image(sx, 0).0;
            (sx >= img.x && sx < img.right() && ix >= 0 && (ix as u32) < doc.width()).then_some(ix as usize)
        })
        .collect();

    let mut prev: Option<(usize, usize)> = None; // (image row, out row start)
    for sy in r.y..r.bottom() {
        let start = sy as usize * stride + r.x as usize;
        let row = &mut out[start..start + r.w as usize];
        let iy = view.screen_to_image(0, sy).1;
        if sy < img.y || sy >= img.bottom() || iy < 0 || iy as u32 >= doc.height() {
            row.fill(bg);
            prev = None;
            continue;
        }
        let iy = iy as usize;
        if let Some((piy, pstart)) = prev
            && piy == iy
        {
            // Zoomed in: this screen row shows the same image row again.
            out.copy_within(pstart..pstart + r.w as usize, start);
            continue;
        }
        let src = &px[iy * w..(iy + 1) * w];
        for (o, c) in row.iter_mut().zip(&cols) {
            *o = match c {
                Some(ix) => src[*ix],
                None => bg,
            };
        }
        prev = Some((iy, start));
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
}
