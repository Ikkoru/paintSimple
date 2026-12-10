//! Rasterisers that cover the same pixels as GDI. Each reports pixels to a
//! [`Sink`](crate::Sink) (or a per-pixel callback) and knows nothing about
//! colours or the document. `research/gdi-raster.md` records the GDI rules
//! they follow and the evidence for each.

pub mod bezier;
pub mod line;
pub mod polygon;
pub mod shapes;
pub mod wide;

/// A coordinate in 28.4 fixed point (sixteenths of a pixel), the
/// precision GDI keeps device coordinates in.
pub type Fix = i32;

/// The line from `(x0, y0)` to `(x1, y1)` with both ends, one pixel wide,
/// pixel by pixel from the start: GDI's `LineTo` (which leaves out the
/// end) followed by the end pixel, as Paint's pencil and Line tool draw.
pub fn line(x0: i32, y0: i32, x1: i32, y1: i32, mut plot: impl FnMut(i32, i32)) {
    let mut sink = |y: i32, a: i32, b: i32| (a..b).for_each(|x| plot(x, y));
    line::line_spans(x0, y0, x1, y1, &mut sink);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pts(x0: i32, y0: i32, x1: i32, y1: i32) -> Vec<(i32, i32)> {
        let mut v = Vec::new();
        line(x0, y0, x1, y1, |x, y| v.push((x, y)));
        v
    }

    #[test]
    fn single_point() {
        assert_eq!(pts(3, 4, 3, 4), vec![(3, 4)]);
    }

    #[test]
    fn includes_both_ends_and_is_8_connected() {
        for &(x0, y0, x1, y1) in &[(0, 0, 10, 3), (5, 5, -7, 2), (0, 0, 0, -9), (2, 1, 9, 9), (4, 0, -4, 8)] {
            let p = pts(x0, y0, x1, y1);
            assert_eq!(p.first(), Some(&(x0, y0)));
            assert_eq!(p.last(), Some(&(x1, y1)));
            let n = (x1 - x0).abs().max((y1 - y0).abs()) as usize + 1;
            assert_eq!(p.len(), n, "one pixel per step along the major axis");
            for w in p.windows(2) {
                assert!((w[0].0 - w[1].0).abs() <= 1 && (w[0].1 - w[1].1).abs() <= 1);
            }
        }
    }

    #[test]
    fn halfway_points_go_to_the_upper_or_left_pixel() {
        // Where the line crosses a pixel column exactly between two
        // centres GDI lights the upper pixel, in either direction (a
        // Bresenham walk from the left lights the lower one).
        assert_eq!(pts(0, 0, 2, 1), vec![(0, 0), (1, 0), (2, 1)]);
        assert_eq!(pts(2, 1, 0, 0), vec![(2, 1), (1, 0), (0, 0)]);
        // A taller line: the left pixel.
        assert_eq!(pts(0, 0, 1, 2), vec![(0, 0), (0, 1), (1, 2)]);
    }
}
