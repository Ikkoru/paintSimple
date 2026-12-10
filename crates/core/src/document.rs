//! The image being edited: one contiguous buffer of 32-bit pixels, with a
//! grid of `TILE`-sized tiles over it that records what changed since the
//! presenter last looked.
//!
//! Pixels are `u32` values `0xAARRGGBB`; stored little-endian they are the
//! byte order B, G, R, A that 32-bit GDI DIB sections and
//! `DXGI_FORMAT_B8G8R8A8_UNORM` both use, so the buffer is uploaded or
//! blitted without conversion.

/// Side of a dirty-tracking tile, in image pixels.
pub const TILE: u32 = 64;

/// A rectangle in image pixels; `w` and `h` may be zero (empty).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    pub fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }

    pub fn right(&self) -> i32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> i32 {
        self.y + self.h
    }

    pub fn intersect(&self, o: &Rect) -> Rect {
        let x0 = self.x.max(o.x);
        let y0 = self.y.max(o.y);
        let x1 = self.right().min(o.right());
        let y1 = self.bottom().min(o.bottom());
        Rect::new(x0, y0, (x1 - x0).max(0), (y1 - y0).max(0))
    }
}

/// One bit per tile: set when any pixel in the tile changed.
#[derive(Clone, Debug)]
struct DirtyTiles {
    tiles_x: u32,
    tiles_y: u32,
    bits: Vec<u64>,
    any: bool,
}

impl DirtyTiles {
    fn new(width: u32, height: u32) -> Self {
        let tiles_x = width.div_ceil(TILE);
        let tiles_y = height.div_ceil(TILE);
        let n = (tiles_x * tiles_y) as usize;
        Self { tiles_x, tiles_y, bits: vec![0; n.div_ceil(64)], any: false }
    }

    fn mark(&mut self, tx: u32, ty: u32) {
        let i = (ty * self.tiles_x + tx) as usize;
        self.bits[i / 64] |= 1 << (i % 64);
        self.any = true;
    }

    fn get(&self, tx: u32, ty: u32) -> bool {
        let i = (ty * self.tiles_x + tx) as usize;
        self.bits[i / 64] & (1 << (i % 64)) != 0
    }

    fn mark_all(&mut self) {
        for ty in 0..self.tiles_y {
            for tx in 0..self.tiles_x {
                self.mark(tx, ty);
            }
        }
    }

    fn clear(&mut self) {
        self.bits.fill(0);
        self.any = false;
    }
}

#[derive(Clone, Debug)]
pub struct Document {
    width: u32,
    height: u32,
    pixels: Vec<u32>,
    dirty: DirtyTiles,
}

impl Document {
    /// A `width` x `height` image filled with `fill`, all of it dirty.
    pub fn new(width: u32, height: u32, fill: u32) -> Self {
        assert!(width > 0 && height > 0, "an image has at least one pixel");
        let mut dirty = DirtyTiles::new(width, height);
        dirty.mark_all();
        Self { width, height, pixels: vec![fill; (width * height) as usize], dirty }
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn bounds(&self) -> Rect {
        Rect::new(0, 0, self.width as i32, self.height as i32)
    }

    /// All pixels, row after row, `width()` pixels per row.
    pub fn pixels(&self) -> &[u32] {
        &self.pixels
    }

    pub fn get(&self, x: i32, y: i32) -> Option<u32> {
        self.index(x, y).map(|i| self.pixels[i])
    }

    /// Sets one pixel; points outside the image are ignored, which is how
    /// a stroke leaving the canvas gets clipped.
    pub fn put(&mut self, x: i32, y: i32, color: u32) {
        if let Some(i) = self.index(x, y) {
            self.pixels[i] = color;
            self.dirty.mark(x as u32 / TILE, y as u32 / TILE);
        }
    }

    pub fn fill_rect(&mut self, r: Rect, color: u32) {
        let r = r.intersect(&self.bounds());
        if r.is_empty() {
            return;
        }
        for y in r.y..r.bottom() {
            let row = y as usize * self.width as usize;
            self.pixels[row + r.x as usize..row + r.right() as usize].fill(color);
        }
        self.mark_rect(r);
    }

    /// Row `y` of the image; `y` must be inside it.
    pub fn row(&self, y: u32) -> &[u32] {
        let w = self.width as usize;
        &self.pixels[y as usize * w..(y as usize + 1) * w]
    }

    /// Sets pixels `x0..x1` of row `y` to `color`, clipped to the image.
    pub fn hline(&mut self, y: i32, x0: i32, x1: i32, color: u32) {
        if let Some((_, px)) = self.span_mut(y, x0, x1) {
            px.fill(color);
        }
    }

    /// Pixels `x0..x1` of row `y` clipped to the image, for
    /// read-modify-write, with the x of the first one; `None` when nothing
    /// of the run is inside. The run counts as changed.
    pub fn span_mut(&mut self, y: i32, x0: i32, x1: i32) -> Option<(i32, &mut [u32])> {
        if y < 0 || y as u32 >= self.height {
            return None;
        }
        let a = x0.max(0);
        let b = x1.min(self.width as i32);
        if a >= b {
            return None;
        }
        self.mark_rect(Rect::new(a, y, b - a, 1));
        let row = y as usize * self.width as usize;
        Some((a, &mut self.pixels[row + a as usize..row + b as usize]))
    }

    pub fn mark_rect(&mut self, r: Rect) {
        let r = r.intersect(&self.bounds());
        if r.is_empty() {
            return;
        }
        for ty in r.y as u32 / TILE..=(r.bottom() as u32 - 1) / TILE {
            for tx in r.x as u32 / TILE..=(r.right() as u32 - 1) / TILE {
                self.dirty.mark(tx, ty);
            }
        }
    }

    pub fn mark_all_dirty(&mut self) {
        self.dirty.mark_all();
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty.any
    }

    /// The changed areas since the last call, as rectangles clipped to the
    /// image: each run of adjacent dirty tiles in a tile row becomes one
    /// rectangle, so an upload makes one call per run instead of per tile.
    pub fn take_dirty(&mut self) -> Vec<Rect> {
        let mut out = Vec::new();
        if !self.dirty.any {
            return out;
        }
        let t = TILE as i32;
        for ty in 0..self.dirty.tiles_y {
            let mut tx = 0;
            while tx < self.dirty.tiles_x {
                if !self.dirty.get(tx, ty) {
                    tx += 1;
                    continue;
                }
                let start = tx;
                while tx < self.dirty.tiles_x && self.dirty.get(tx, ty) {
                    tx += 1;
                }
                let r = Rect::new(start as i32 * t, ty as i32 * t, (tx - start) as i32 * t, t);
                out.push(r.intersect(&self.bounds()));
            }
        }
        self.dirty.clear();
        out
    }

    fn index(&self, x: i32, y: i32) -> Option<usize> {
        if x < 0 || y < 0 || x as u32 >= self.width || y as u32 >= self.height {
            None
        } else {
            Some(y as usize * self.width as usize + x as usize)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_document_is_all_dirty_once() {
        let mut d = Document::new(130, 70, 0xFFFF_FFFF);
        let rects = d.take_dirty();
        // 3 tile columns (64+64+2) in each of 2 tile rows, merged per row.
        assert_eq!(rects, vec![Rect::new(0, 0, 130, 64), Rect::new(0, 64, 130, 6)]);
        assert!(d.take_dirty().is_empty());
    }

    #[test]
    fn put_marks_only_its_tile_and_clips() {
        let mut d = Document::new(200, 200, 0);
        d.take_dirty();
        d.put(70, 5, 0xFF00_0000);
        d.put(-1, 5, 1);
        d.put(5, 200, 1);
        assert_eq!(d.get(70, 5), Some(0xFF00_0000));
        assert_eq!(d.take_dirty(), vec![Rect::new(64, 0, 64, 64)]);
    }

    #[test]
    fn fill_rect_clips_and_marks() {
        let mut d = Document::new(100, 100, 0);
        d.take_dirty();
        d.fill_rect(Rect::new(90, 90, 50, 50), 7);
        assert_eq!(d.get(99, 99), Some(7));
        assert_eq!(d.get(89, 99), Some(0));
        assert_eq!(d.take_dirty(), vec![Rect::new(64, 64, 36, 36)]);
    }

    #[test]
    fn spans_clip_and_mark() {
        let mut d = Document::new(100, 10, 0);
        d.take_dirty();
        d.hline(3, -5, 70, 9);
        assert_eq!(&d.row(3)[..3], &[9, 9, 9]);
        assert_eq!(d.row(3)[69], 9);
        assert_eq!(d.row(3)[70], 0);
        assert_eq!(d.take_dirty(), vec![Rect::new(0, 0, 100, 10)]);
        assert!(d.span_mut(10, 0, 5).is_none());
        assert!(d.span_mut(0, 100, 200).is_none());
        let (x, px) = d.span_mut(0, 98, 200).unwrap();
        assert_eq!((x, px.len()), (98, 2));
        assert_eq!(d.take_dirty(), vec![Rect::new(64, 0, 36, 10)]);
    }
}
