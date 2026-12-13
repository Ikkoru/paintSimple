//! Software rendering of the view: what the GDI presenter shows, and the
//! definition the GPU presenter's shader (`crates/app/src/canvas.hlsl`)
//! reproduces pixel for pixel.
//!
//! Each screen pixel of the canvas view shows, in this order:
//!
//! 1. Outside the image ([`View::image_on_screen`]): the workspace colour.
//!    So does a pixel whose footprint, clipped to the image, is empty,
//!    which happens only while the view holds an outdated image size.
//! 2. Inside it: the image as the editor shows it (the document with its
//!    layers composed over it) at the pixel's footprint
//!    ([`View::footprint`]): from 100% up the image pixel under the screen
//!    pixel's centre (nearest neighbour), below 100% every image pixel
//!    whose centre lies inside the screen pixel (a box filter). Each image
//!    pixel is composed by its alpha over a checkerboard fixed to the
//!    image's top-left corner on screen, and the results are averaged. Per
//!    channel, with `n` image pixels of colour `c` and alpha `a` over
//!    checker colour `k`: `S = sum(c * a + k * (255 - a))`, shown as
//!    `(2 * S + 255 * n) / (510 * n)` in integers, which is `S / (255 * n)`
//!    rounded half up. An opaque pixel thus shows its own colour, and an
//!    opaque footprint the rounded mean of its colours.
//! 3. The pixel grid, when [`View::grid_shown`]: the first screen column
//!    and the first screen row of every image pixel's cell, one screen
//!    pixel wide at every UI scale, dotted [`GRID_DARK`] and [`GRID_LIGHT`]
//!    counted from the cell's corner along the line, dark first. The
//!    image's right and bottom edges get no line. This is jspaint's
//!    `draw_grid` pattern.
//! 4. The marks, through [`mark_pixels`]: a solid colour, or the colour
//!    under them inverted (`^ 0xFFFFFF`).
//!
//! Every pixel is opaque (alpha `0xFF`).
//!
//! The checkerboard is jspaint's classic theme behind a transparent
//! canvas (os-gui's `--checker` at `background-size: 8px`): cells of
//! [`CHECKER_CELL`] screen pixels times the UI scale, [`CHECKER_LIGHT`] in
//! the cell at the image's corner, alternating with [`CHECKER_DARK`]. An
//! opaque document never shows it.

use crate::editor::{DASH, Handle, HandleKind, Mark, MarkStyle};
use crate::{Document, Editor, Rect, View};

const OPAQUE: u32 = 0xFF00_0000;

/// The checkerboard behind transparent pixels: the light cell is the one
/// at the image's top-left corner.
pub const CHECKER_LIGHT: u32 = 0xFFFF_FFFF;
pub const CHECKER_DARK: u32 = 0xFFC0_C0C0;
/// A checkerboard cell's side, in screen pixels at a UI scale of 1.
pub const CHECKER_CELL: i32 = 4;

/// The pixel grid's dots: dark at even distances from a cell's corner,
/// light at odd ones.
pub const GRID_DARK: u32 = 0xFF80_8080;
pub const GRID_LIGHT: u32 = 0xFFC0_C0C0;

/// The theme's colours in the view: the workspace around the image, and
/// the canvas's handles, which stand on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ViewColors {
    pub workspace: u32,
    pub canvas_handles: u32,
}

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

/// An image pixel's share of a footprint: red, green and blue times alpha,
/// and alpha.
fn premultiplied(p: u32) -> [u32; 4] {
    let a = p >> 24;
    [(p >> 16 & 0xFF) * a, (p >> 8 & 0xFF) * a, (p & 0xFF) * a, a]
}

/// A screen pixel's colour from the sums of [`premultiplied`] over its
/// footprint of `n` image pixels, over checker colour `k`: see the module
/// documentation. With `n` at most 34 * 34 (at 3%) nothing overflows.
fn resolve(sum: [u32; 4], n: u32, k: u32) -> u32 {
    let clear = 255 * n - sum[3];
    let ch = |i: usize, shift: u32| {
        let s = sum[i] + (k >> shift & 0xFF) * clear;
        (2 * s + 255 * n) / (510 * n)
    };
    OPAQUE | ch(0, 16) << 16 | ch(1, 8) << 8 | ch(2, 0)
}

/// The checker colour at offset `(dx, dy)` from the image's corner on
/// screen, for cells of `cell` screen pixels.
fn checker(dx: i32, dy: i32, cell: i32) -> u32 {
    if (dx.div_euclid(cell) + dy.div_euclid(cell)) & 1 == 0 { CHECKER_LIGHT } else { CHECKER_DARK }
}

/// The grid's colour at a pixel `col` columns and `row` rows into its
/// image pixel's cell, if the grid covers it.
fn grid_dot(col: i32, row: i32) -> Option<u32> {
    (col == 0 || row == 0).then_some(if (col + row) & 1 == 0 { GRID_DARK } else { GRID_LIGHT })
}

/// Draws the part `r` (view-client pixels) of the canvas view into `out`,
/// a buffer the size of the view with `stride` pixels per row, as the
/// module documentation defines it, in the theme's `colors`.
pub fn render_region(scene: &impl Scene, view: &View, r: Rect, colors: ViewColors, out: &mut [u32], stride: usize) {
    let r = r.intersect(&Rect::new(0, 0, view.viewport_w, view.viewport_h));
    if r.is_empty() {
        return;
    }
    let bg = colors.workspace | OPAQUE;
    let (iw, ih) = scene.size();
    let img = view.image_on_screen();
    let (ox, oy) = view.origin();
    let cell = CHECKER_CELL * view.ui_scale.max(1);
    let grid = view.grid_shown();
    // A footprint clipped to the image. It is empty only while the view
    // still has an old image size (a crop or undo has just changed it):
    // the pixel then shows the workspace.
    let clip = |(a, b): (i32, i32), n: u32| {
        let (a, b) = (a.max(0), b.min(n as i32));
        (a < b).then_some((a as u32, b as u32))
    };

    // Per screen column of `r`: the image columns it shows, or None
    // outside the image.
    let cols: Vec<Option<(u32, u32)>> = (r.x..r.right())
        .map(|sx| if sx >= img.x && sx < img.right() { clip(view.footprint(sx - ox), iw) } else { None })
        .collect();
    // How far each column is into its image pixel's cell, for the grid.
    let col_in_cell: Vec<i32> = (r.x..r.right())
        .map(|sx| {
            let d = sx - ox;
            d - view.image_to_offset(view.offset_to_image(d))
        })
        .collect();
    // The image columns the region shows, composed once per image row.
    let (x0, x1) = cols
        .iter()
        .flatten()
        .fold(None, |acc: Option<(u32, u32)>, &(a, b)| Some(acc.map_or((a, b), |(x0, x1)| (x0.min(a), x1.max(b)))))
        .unwrap_or((0, 0));
    let mut composed = vec![0u32; (x1 - x0) as usize];
    // Zoomed out: per image column, the sums of `premultiplied` over the
    // image rows of the current screen row.
    let mut sums = vec![[0u32; 4]; if view.zoom_pct < 100 { composed.len() } else { 0 }];
    // Zoomed in: the image pixel each column shows in image row `src_row`.
    let mut src = vec![0u32; cols.len()];
    let mut src_row = None;
    let mut src_opaque = true;

    for sy in r.y..r.bottom() {
        let start = sy as usize * stride + r.x as usize;
        let row = &mut out[start..start + r.w as usize];
        let dy = sy - oy;
        let Some((ay, by)) = clip(view.footprint(dy), ih).filter(|_| sy >= img.y && sy < img.bottom()) else {
            row.fill(bg);
            continue;
        };
        if view.zoom_pct >= 100 {
            if src_row != Some(ay) {
                if !composed.is_empty() {
                    scene.compose_row(ay, x0, &mut composed);
                }
                src_opaque = true;
                for (s, c) in src.iter_mut().zip(&cols) {
                    if let Some((a, _)) = c {
                        *s = composed[(a - x0) as usize];
                        src_opaque &= *s >> 24 == 0xFF;
                    }
                }
                src_row = Some(ay);
            }
            for (j, (o, c)) in row.iter_mut().zip(&cols).enumerate() {
                *o = match c {
                    None => bg,
                    Some(_) if src_opaque || src[j] >> 24 == 0xFF => src[j],
                    Some(_) => resolve(premultiplied(src[j]), 1, checker(r.x + j as i32 - ox, dy, cell)),
                };
            }
        } else {
            sums.fill([0; 4]);
            for iy in ay..by {
                if composed.is_empty() {
                    break;
                }
                scene.compose_row(iy, x0, &mut composed);
                for (s, &p) in sums.iter_mut().zip(&composed) {
                    let q = premultiplied(p);
                    for (s, q) in s.iter_mut().zip(q) {
                        *s += q;
                    }
                }
            }
            for (j, (o, c)) in row.iter_mut().zip(&cols).enumerate() {
                *o = match *c {
                    None => bg,
                    Some((a, b)) => {
                        let mut sum = [0u32; 4];
                        for s in &sums[(a - x0) as usize..(b - x0) as usize] {
                            for (t, s) in sum.iter_mut().zip(s) {
                                *t += s;
                            }
                        }
                        resolve(sum, (b - a) * (by - ay), checker(r.x + j as i32 - ox, dy, cell))
                    }
                };
            }
        }
        if grid {
            let row_in_cell = dy - view.image_to_offset(ay as i32);
            for ((o, c), &col) in row.iter_mut().zip(&cols).zip(&col_in_cell) {
                if c.is_some()
                    && let Some(g) = grid_dot(col, row_in_cell)
                {
                    *o = g;
                }
            }
        }
    }
    draw_marks(scene.marks(), view, colors.canvas_handles, r, out, stride);
}

/// The screen pixels a mark changes, each with how it changes it, the
/// canvas's handles in `canvas_handles`. Shared by every presenter, so
/// they agree pixel for pixel.
pub fn mark_pixels(mark: &Mark, view: &View, canvas_handles: u32, mut f: impl FnMut(i32, i32, MarkStyle)) {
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
            let c = if *kind == HandleKind::Canvas { canvas_handles } else { HANDLE_COLOR };
            for (_, h) in handle_rects(*rect, *kind, view) {
                for y in h.y..h.bottom() {
                    for x in h.x..h.right() {
                        f(x, y, MarkStyle::Solid(c));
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

/// A selection's handles are solid squares in the Classic scheme's
/// highlight colour, as jspaint paints them (`--Hilight`); the canvas's
/// are in the theme's [`ViewColors::canvas_handles`], since they stand on
/// the workspace, which is dark in the dark themes. jspaint draws the
/// canvas's top and left handles hollow because they do not drag; here
/// all eight do.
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
pub fn draw_marks(marks: &[Mark], view: &View, canvas_handles: u32, clip: Rect, out: &mut [u32], stride: usize) {
    for m in marks {
        mark_pixels(m, view, canvas_handles, |x, y, style| {
            if x < clip.x || y < clip.y || x >= clip.right() || y >= clip.bottom() {
                return;
            }
            let p = &mut out[y as usize * stride + x as usize];
            *p = match style {
                MarkStyle::Solid(c) => c | OPAQUE,
                MarkStyle::Invert | MarkStyle::Dashed => *p ^ 0x00FF_FFFF,
            };
        });
    }
}

/// The pixels of `marks` inside `clip`, as rectangles to draw in order,
/// each with how it changes the pixels under it: what [`draw_marks`]
/// does, for a presenter that draws rectangles. Consecutive pixels of one
/// style along a row or a column are merged, and so are runs of one width
/// stacked row on row; a pixel [`mark_pixels`] reports twice stays twice.
pub fn mark_rects(marks: &[Mark], view: &View, canvas_handles: u32, clip: Rect, out: &mut Vec<(Rect, MarkStyle)>) {
    for m in marks {
        mark_pixels(m, view, canvas_handles, |x, y, style| {
            if x < clip.x || y < clip.y || x >= clip.right() || y >= clip.bottom() {
                return;
            }
            if let Some((last, s)) = out.last_mut()
                && *s == style
            {
                if last.h == 1 && last.y == y && last.right() == x {
                    last.w += 1;
                    return;
                }
                if last.w == 1 && last.x == x && last.bottom() == y {
                    last.h += 1;
                    return;
                }
            }
            // A run is complete: stack it on the one before if it has the
            // same columns and style.
            let n = out.len();
            if n >= 2 {
                let (cur, cs) = out[n - 1];
                let (prev, ps) = &mut out[n - 2];
                if *ps == cs && cur.h == 1 && prev.x == cur.x && prev.w == cur.w && prev.bottom() == cur.y {
                    prev.h += 1;
                    out.pop();
                }
            }
            out.push((Rect::new(x, y, 1, 1), style));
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
        let bg = 0xFF12_3456;
        render_region(&doc, &view, Rect::new(0, 0, 20, 12), colors(bg), &mut out, 20);
        // 12 columns of image centred in 20; 9 rows and a pad of 2 do not
        // fit in 12, so the rows start at the pad.
        assert_eq!(view.origin(), (4, 2));
        let at = |x: i32, y: i32| out[(y + 2) as usize * 20 + (x + 4) as usize];
        assert_eq!(at(-1, -1), bg, "around the image is background");
        assert_eq!(at(0, 0), 0xFFFF_FFFF, "the image starts at the origin");
        // Image pixel (1,1) covers screen 3..6 x 3..6 from the origin.
        for y in 3..6 {
            for x in 3..6 {
                assert_eq!(at(x, y), 0xFF00_0000);
            }
        }
        assert_eq!(at(6, 3), 0xFFFF_FFFF);
        assert_eq!(at(12, 3), bg, "right of the image (4 * 3 = 12)");
    }

    #[test]
    fn partial_region_leaves_the_rest() {
        let doc = Document::new(10, 10, 0xFFFF_FFFF);
        let mut view = View::new(10, 10, 0);
        view.set_viewport(10, 10);
        let mut out = vec![7u32; 100];
        render_region(&doc, &view, Rect::new(2, 2, 3, 3), colors(0), &mut out, 10);
        assert_eq!(out[2 * 10 + 2], 0xFFFF_FFFF);
        assert_eq!(out[0], 7);
        assert_eq!(out[5 * 10 + 5], 7);
    }

    const BG: u32 = 0xFF12_3456;
    const CANVAS_HANDLES: u32 = 0xFFAB_CDEF;

    fn colors(workspace: u32) -> ViewColors {
        ViewColors { workspace, canvas_handles: CANVAS_HANDLES }
    }

    fn render(doc: &Document, view: &View) -> Vec<u32> {
        let (w, h) = (view.viewport_w, view.viewport_h);
        let mut out = vec![0u32; (w * h) as usize];
        render_region(doc, view, Rect::new(0, 0, w, h), colors(BG), &mut out, w as usize);
        out
    }

    #[test]
    fn transparent_pixels_show_the_checkerboard() {
        let mut doc = Document::new(12, 2, 0);
        doc.put(9, 0, 0x80FF_0000);
        let mut view = View::new(12, 2, 0);
        view.set_viewport(12, 2);
        let out = render(&doc, &view);
        let (l, d) = (CHECKER_LIGHT, CHECKER_DARK);
        assert_eq!(out[..9], [l, l, l, l, d, d, d, d, l]);
        assert_eq!(out[12..16], [l, l, l, l], "a cell is four rows high too");
        // Half-covered red over white: red stays 255, the others are
        // 255 * 127 / 255.
        assert_eq!(out[9], 0xFFFF_7F7F);
        view.ui_scale = 2;
        let out = render(&doc, &view);
        assert_eq!(out[7], CHECKER_LIGHT, "cells are 8 pixels at UI scale 2");
        assert_eq!(out[8], CHECKER_DARK);
    }

    #[test]
    fn zoomed_out_averages_rounding_half_up() {
        let mut doc = Document::new(4, 2, 0xFFFF_FFFF);
        doc.put(0, 0, 0xFF00_0000);
        doc.put(2, 0, 0xFF00_0000);
        doc.put(3, 0, 0xFF00_0000);
        doc.put(2, 1, 0xFF00_0000);
        let mut view = View::new(4, 2, 0);
        view.set_viewport(4, 4);
        view.zoom_pct = 50;
        let out = render(&doc, &view);
        // Two screen pixels by one, centred in four by four.
        assert_eq!(view.origin(), (1, 1));
        let row = &out[4..8];
        // Screen pixel 0 shows image pixels 0..2 x 0..2: one black of
        // four, 191.25. Screen pixel 1 shows 2..4: three black, 63.75.
        assert_eq!(row[1], 0xFFBF_BFBF);
        assert_eq!(row[2], 0xFF40_4040);
        assert_eq!((row[0], row[3]), (BG, BG), "the image is two screen pixels wide");
        let mut doc = Document::new(2, 1, 0xFFFF_FFFF);
        doc.put(0, 0, 0xFF00_0000);
        let mut view = View::new(2, 1, 0);
        view.set_viewport(1, 1);
        view.zoom_pct = 50;
        let out = render(&doc, &view);
        assert_eq!(out[0], 0xFF80_8080, "127.5 rounds up");
    }

    /// After a crop the render thread can see the new document with the
    /// old view for a frame.
    #[test]
    fn a_view_larger_than_the_image_shows_workspace_past_it() {
        let doc = Document::new(4, 3, 0xFF00_0000);
        for zoom in [100, 50, 3, 800] {
            let mut view = View::new(9, 7, 0);
            view.set_viewport(80, 60);
            view.zoom_pct = zoom;
            view.grid = true;
            let out = render(&doc, &view);
            // The view centres the 9 x 7 image it holds; the document is 4 x 3.
            let (ox, oy) = view.origin();
            let at = |x: i32, y: i32| out[(oy + y) as usize * 80 + (ox + x) as usize];
            // The first screen column (row) whose footprint starts past
            // the image.
            let end = |n: i32| (0..).find(|&d| view.footprint(d).0 >= n).unwrap();
            let (w, h) = (end(4), end(3));
            assert_ne!(at(w - 1, h - 1), BG, "zoom {zoom}");
            assert_eq!(at(w, 0), BG, "zoom {zoom}");
            assert_eq!(at(0, h), BG, "zoom {zoom}");
        }
    }

    #[test]
    fn grid_dots_the_cells_first_row_and_column() {
        let doc = Document::new(3, 3, 0xFF00_0000);
        let mut view = View::new(3, 3, 0);
        view.set_viewport(20, 20);
        view.zoom_pct = 400;
        view.grid = true;
        let out = render(&doc, &view);
        // 12 x 12 of image centred in 20 x 20; `at` counts from its corner.
        assert_eq!(view.origin(), (4, 4));
        let at = |x: usize, y: usize| out[(y + 4) * 20 + x + 4];
        assert_eq!(
            (at(0, 0), at(1, 0), at(2, 0), at(3, 0), at(4, 0)),
            (GRID_DARK, GRID_LIGHT, GRID_DARK, GRID_LIGHT, GRID_DARK)
        );
        assert_eq!((at(0, 1), at(0, 2), at(4, 1), at(4, 5)), (GRID_LIGHT, GRID_DARK, GRID_LIGHT, GRID_LIGHT));
        assert_eq!((at(1, 1), at(3, 3)), (0xFF00_0000, 0xFF00_0000), "inside a cell");
        assert_eq!(at(12, 0), BG, "no line past the right edge");
        view.zoom_pct = 300;
        let (ox, oy) = view.origin();
        assert_eq!(render(&doc, &view)[(oy * 20 + ox) as usize], 0xFF00_0000, "no grid below 400%");
    }

    #[test]
    fn canvas_handles_take_the_theme_colour() {
        let mut view = View::new(10, 10, 5);
        view.set_viewport(30, 30);
        for (kind, want) in [(HandleKind::Canvas, CANVAS_HANDLES), (HandleKind::Selection, HANDLE_COLOR)] {
            let mut n = 0;
            mark_pixels(&Mark::Handles { rect: Rect::new(2, 2, 5, 5), kind }, &view, CANVAS_HANDLES, |_, _, s| {
                assert_eq!(s, MarkStyle::Solid(want), "{kind:?}");
                n += 1;
            });
            assert_eq!(n, 8 * 9, "{kind:?}: eight 3 x 3 squares");
        }
    }

    #[test]
    fn outline_marks_change_each_pixel_once() {
        let mut view = View::new(10, 10, 0);
        // Exactly the image at 200%, so it sits at the corner.
        view.set_viewport(20, 20);
        view.zoom_pct = 200;
        let mut seen = std::collections::HashMap::new();
        let m = Mark::Outline { rect: Rect::new(2, 2, 3, 2), style: MarkStyle::Invert };
        mark_pixels(&m, &view, CANVAS_HANDLES, |x, y, _| *seen.entry((x, y)).or_insert(0) += 1);
        assert!(seen.values().all(|&n| n == 1), "no pixel inverted twice");
        // The screen rectangle is 4..10 x 4..8: its ring is 2 * 6 + 2 * 2.
        assert_eq!(seen.len(), 16);
        assert!(seen.contains_key(&(4, 4)) && seen.contains_key(&(9, 7)) && !seen.contains_key(&(5, 5)));
    }

    /// The colours of a dotted outline's pixels, each given once.
    fn dotted(view: &View, rect: Rect) -> std::collections::HashMap<(i32, i32), u32> {
        let mut seen = std::collections::HashMap::new();
        mark_pixels(&Mark::DottedOutline { rect }, view, CANVAS_HANDLES, |x, y, style| {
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
        // Exactly the image and its pad, so the image sits at the pad.
        view.set_viewport(14, 14);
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

    /// Drawing the rectangles of `mark_rects` gives what `draw_marks`
    /// gives, for every kind of mark, overlapping, at several zooms.
    #[test]
    fn mark_rects_draw_what_draw_marks_draws() {
        let marks = vec![
            Mark::Outline { rect: Rect::new(1, 1, 9, 6), style: MarkStyle::Solid(0x12_3456) },
            Mark::Outline { rect: Rect::new(3, 2, 7, 7), style: MarkStyle::Invert },
            Mark::Outline { rect: Rect::new(2, 3, 11, 5), style: MarkStyle::Dashed },
            Mark::Path { points: vec![(0, 0), (9, 4), (4, 11)], closed: true, style: MarkStyle::Invert },
            Mark::Path { points: vec![(5, 5), (6, 9)], closed: false, style: MarkStyle::Solid(0xFF_00FF) },
            Mark::Path { points: vec![(7, 1)], closed: false, style: MarkStyle::Dashed },
            Mark::Handles { rect: Rect::new(2, 2, 8, 8), kind: HandleKind::Selection },
            Mark::Handles { rect: Rect::new(0, 0, 14, 12), kind: HandleKind::Canvas },
            Mark::DottedOutline { rect: Rect::new(-1, 1, 16, 9) },
        ];
        for (zoom, scale) in [(100, 1), (33, 1), (142, 2), (400, 1), (800, 2)] {
            let mut view = View::new(14, 12, 5);
            view.ui_scale = scale;
            view.zoom_pct = zoom;
            view.set_viewport(90, 70);
            let clip = Rect::new(3, 2, 80, 60);
            let base: Vec<u32> = (0..90 * 70u32).map(|i| OPAQUE | i.wrapping_mul(2_654_435_761) >> 8).collect();
            let mut want = base.clone();
            draw_marks(&marks, &view, CANVAS_HANDLES, clip, &mut want, 90);
            let mut rects = Vec::new();
            mark_rects(&marks, &view, CANVAS_HANDLES, clip, &mut rects);
            let mut got = base;
            for (r, style) in &rects {
                for y in r.y..r.bottom() {
                    for x in r.x..r.right() {
                        let p = &mut got[y as usize * 90 + x as usize];
                        *p = match style {
                            MarkStyle::Solid(c) => c | OPAQUE,
                            _ => *p ^ 0x00FF_FFFF,
                        };
                    }
                }
            }
            assert!(got == want, "zoom {zoom}, scale {scale}");
            // Runs merge into few rectangles; a dotted outline changes
            // colour every dot, so it stays a rectangle a dot and is left
            // out of this count.
            rects.clear();
            let solid: Vec<Mark> = marks.iter().filter(|m| !matches!(m, Mark::DottedOutline { .. })).cloned().collect();
            mark_rects(&solid, &view, CANVAS_HANDLES, clip, &mut rects);
            let pixels: i32 = rects.iter().map(|(r, _)| r.w * r.h).sum();
            assert!(rects.len() * 3 < pixels as usize, "zoom {zoom}: {} rectangles for {pixels} pixels", rects.len());
        }
    }
}
