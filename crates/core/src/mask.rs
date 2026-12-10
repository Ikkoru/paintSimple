//! Coverage: which pixels a shape, brush stamp or fill covers, kept apart
//! from colour, so one rasterisation serves the preview, the commit in any
//! colour or pattern, and the comparison against GDI.

use crate::Rect;

/// Receives covered pixels as runs `x0..x1` (end excluded) on row `y`.
/// Runs may overlap and come in any order; a sink clips them itself.
pub trait Sink {
    fn span(&mut self, y: i32, x0: i32, x1: i32);

    fn pixel(&mut self, x: i32, y: i32) {
        self.span(y, x, x + 1);
    }
}

impl<F: FnMut(i32, i32, i32)> Sink for F {
    fn span(&mut self, y: i32, x0: i32, x1: i32) {
        self(y, x0, x1);
    }
}

/// A set of pixels inside fixed bounds, one byte per pixel. Pixels sent to
/// it outside the bounds are dropped, which is how shapes are clipped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mask {
    bounds: Rect,
    cells: Vec<u8>,
}

impl Mask {
    pub fn new(bounds: Rect) -> Self {
        let n = if bounds.is_empty() { 0 } else { bounds.w as usize * bounds.h as usize };
        Self { bounds, cells: vec![0; n] }
    }

    pub fn bounds(&self) -> Rect {
        self.bounds
    }

    pub fn get(&self, x: i32, y: i32) -> bool {
        self.index(x, y).is_some_and(|i| self.cells[i] != 0)
    }

    pub fn set(&mut self, x: i32, y: i32) {
        if let Some(i) = self.index(x, y) {
            self.cells[i] = 1;
        }
    }

    pub fn count(&self) -> usize {
        self.cells.iter().filter(|&&c| c != 0).count()
    }

    pub fn is_empty(&self) -> bool {
        self.cells.iter().all(|&c| c == 0)
    }

    /// The covered pixels as maximal runs `(y, x0, x1)`, row by row, left
    /// to right.
    pub fn spans(&self) -> Vec<(i32, i32, i32)> {
        let mut out = Vec::new();
        if self.bounds.is_empty() {
            return out;
        }
        let w = self.bounds.w as usize;
        for (r, row) in self.cells.chunks_exact(w).enumerate() {
            let y = self.bounds.y + r as i32;
            let mut i = 0;
            while i < w {
                if row[i] == 0 {
                    i += 1;
                    continue;
                }
                let start = i;
                while i < w && row[i] != 0 {
                    i += 1;
                }
                out.push((y, self.bounds.x + start as i32, self.bounds.x + i as i32));
            }
        }
        out
    }

    /// The smallest rectangle holding every covered pixel; empty if none.
    pub fn extent(&self) -> Rect {
        let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
        for (y, a, b) in self.spans() {
            x0 = x0.min(a);
            x1 = x1.max(b);
            y0 = y0.min(y);
            y1 = y1.max(y + 1);
        }
        if x0 > x1 { Rect::new(0, 0, 0, 0) } else { Rect::new(x0, y0, x1 - x0, y1 - y0) }
    }

    /// The pixels covered by exactly one of the two masks, over the union
    /// of their bounds: what a differential test reports.
    pub fn diff(&self, other: &Mask) -> Vec<(i32, i32)> {
        let a = self.bounds;
        let b = other.bounds;
        let x0 = a.x.min(b.x);
        let y0 = a.y.min(b.y);
        let x1 = a.right().max(b.right());
        let y1 = a.bottom().max(b.bottom());
        let mut out = Vec::new();
        for y in y0..y1 {
            for x in x0..x1 {
                if self.get(x, y) != other.get(x, y) {
                    out.push((x, y));
                }
            }
        }
        out
    }

    fn index(&self, x: i32, y: i32) -> Option<usize> {
        let b = self.bounds;
        if x < b.x || y < b.y || x >= b.right() || y >= b.bottom() {
            None
        } else {
            Some((y - b.y) as usize * b.w as usize + (x - b.x) as usize)
        }
    }
}

impl Sink for Mask {
    fn span(&mut self, y: i32, x0: i32, x1: i32) {
        let b = self.bounds;
        if y < b.y || y >= b.bottom() {
            return;
        }
        let a = x0.max(b.x);
        let e = x1.min(b.right());
        if a >= e {
            return;
        }
        let row = (y - b.y) as usize * b.w as usize;
        self.cells[row + (a - b.x) as usize..row + (e - b.x) as usize].fill(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spans_are_clipped_and_merged() {
        let mut m = Mask::new(Rect::new(10, 20, 8, 3));
        m.span(19, 0, 100);
        m.span(20, 5, 12);
        m.span(20, 12, 14);
        m.span(22, 16, 30);
        m.pixel(13, 21);
        assert_eq!(m.spans(), vec![(20, 10, 14), (21, 13, 14), (22, 16, 18)]);
        assert_eq!(m.count(), 4 + 1 + 2);
        assert_eq!(m.extent(), Rect::new(10, 20, 8, 3));
    }

    #[test]
    fn diff_spans_both_bounds() {
        let mut a = Mask::new(Rect::new(0, 0, 4, 4));
        let mut b = Mask::new(Rect::new(2, 2, 4, 4));
        a.pixel(1, 1);
        a.pixel(3, 3);
        b.pixel(3, 3);
        b.pixel(5, 5);
        assert_eq!(a.diff(&b), vec![(1, 1), (5, 5)]);
        assert!(Mask::new(Rect::new(0, 0, 0, 0)).is_empty());
    }

    #[test]
    fn closures_are_sinks() {
        let mut seen = Vec::new();
        let mut sink = |y, a, b| seen.push((y, a, b));
        sink.pixel(4, 7);
        assert_eq!(seen, vec![(7, 4, 5)]);
    }
}
