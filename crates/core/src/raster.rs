//! Rasterisers. Each calls `plot` for every pixel it covers and knows
//! nothing about colours or the document.

/// Bresenham line from `(x0, y0)` to `(x1, y1)`, both ends included, as
/// jspaint's pencil draws (`bresenham_line`). Classic Paint draws through
/// GDI, whose cosmetic-line rule differs from this on some half-way
/// pixels; matching it exactly belongs to the rasteriser tests against GDI.
pub fn line(x0: i32, y0: i32, x1: i32, y1: i32, mut plot: impl FnMut(i32, i32)) {
    let dx = (x1 - x0).abs();
    let dy = -(y1 - y0).abs();
    let sx = if x0 < x1 { 1 } else { -1 };
    let sy = if y0 < y1 { 1 } else { -1 };
    let mut err = dx + dy;
    let (mut x, mut y) = (x0, y0);
    loop {
        plot(x, y);
        if x == x1 && y == y1 {
            break;
        }
        let e2 = 2 * err;
        if e2 >= dy {
            err += dy;
            x += sx;
        }
        if e2 <= dx {
            err += dx;
            y += sy;
        }
    }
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
        for &(x0, y0, x1, y1) in &[(0, 0, 10, 3), (5, 5, -7, 2), (0, 0, 0, -9), (2, 1, 9, 9)] {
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
}
