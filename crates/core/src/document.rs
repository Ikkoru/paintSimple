//! The image being edited: one contiguous buffer of 32-bit pixels, with a
//! grid of `TILE`-sized tiles over it that records what changed since the
//! presenter last looked.
//!
//! Pixels are `u32` values `0xAARRGGBB`; stored little-endian they are the
//! byte order B, G, R, A that 32-bit GDI DIB sections and
//! `DXGI_FORMAT_B8G8R8A8_UNORM` both use, so the buffer is uploaded or
//! blitted without conversion.
//!
//! Every write goes through `put`, `fill_rect`, `hline`, `span_mut` or a
//! whole-image method. While [`History`](crate::history::History) has an
//! operation open, the first write to a tile copies that tile's old pixels
//! aside (copy-on-first-write): commit turns those copies into the undo
//! delta, cancel writes them back.

use crate::par;

/// Side of a dirty-tracking tile, in image pixels.
pub const TILE: u32 = 64;

/// A rectangle in image pixels; `w` and `h` may be zero (empty).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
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

    /// Whether pixel `(x, y)` is inside.
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.right() && y < self.bottom()
    }

    pub fn intersect(&self, o: &Rect) -> Rect {
        let x0 = self.x.max(o.x);
        let y0 = self.y.max(o.y);
        let x1 = self.right().min(o.right());
        let y1 = self.bottom().min(o.bottom());
        Rect::new(x0, y0, (x1 - x0).max(0), (y1 - y0).max(0))
    }
}

/// A clockwise rotation by whole quarter turns, as Image > Flip/Rotate
/// offers it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Turn {
    /// 90 degrees clockwise: the top-left corner goes to the top right.
    Cw90,
    Half,
    /// 270 degrees clockwise, i.e. 90 counter-clockwise.
    Ccw90,
}

impl Turn {
    pub fn inverse(self) -> Turn {
        match self {
            Turn::Cw90 => Turn::Ccw90,
            Turn::Half => Turn::Half,
            Turn::Ccw90 => Turn::Cw90,
        }
    }
}

/// Where the old image stays when the canvas changes size, as in a
/// resize dialog's nine-way anchor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Anchor {
    TopLeft,
    Top,
    TopRight,
    Left,
    Center,
    Right,
    BottomLeft,
    Bottom,
    BottomRight,
}

impl Anchor {
    /// Where the old image's top-left corner lands in a canvas resized from
    /// `old_w` x `old_h` to `new_w` x `new_h`: the `dx`, `dy` of
    /// [`ImageOp::ResizeCanvas`]. The centred offset rounds toward zero,
    /// so growing by an odd amount and shrinking back by it are inverses.
    pub fn offset(self, old_w: u32, old_h: u32, new_w: u32, new_h: u32) -> (i32, i32) {
        let gx = new_w as i32 - old_w as i32;
        let gy = new_h as i32 - old_h as i32;
        let (fx, fy) = match self {
            Anchor::TopLeft => (0, 0),
            Anchor::Top => (1, 0),
            Anchor::TopRight => (2, 0),
            Anchor::Left => (0, 1),
            Anchor::Center => (1, 1),
            Anchor::Right => (2, 1),
            Anchor::BottomLeft => (0, 2),
            Anchor::Bottom => (1, 2),
            Anchor::BottomRight => (2, 2),
        };
        (gx * fx / 2, gy * fy / 2)
    }
}

/// An operation on the whole image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageOp {
    /// XOR every pixel but the fully transparent with `0x00FFFFFF`:
    /// colour inverted, alpha untouched. See [`Document::invert`].
    Invert,
    /// Mirror left to right.
    FlipHorizontal,
    /// Mirror top to bottom.
    FlipVertical,
    Rotate(Turn),
    /// A `width` x `height` canvas with the old image's top-left corner at
    /// (`dx`, `dy`); area the old image does not cover gets `fill`. Covers
    /// growing, shrinking and moving the image on any side.
    ResizeCanvas {
        width: u32,
        height: u32,
        dx: i32,
        dy: i32,
        fill: u32,
    },
    /// Keep only the part of the image inside the rectangle, clipped to
    /// the image; the clipped rectangle must not be empty.
    Crop(Rect),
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
        self.mark_index(ty * self.tiles_x + tx);
    }

    fn mark_index(&mut self, i: u32) {
        let i = i as usize;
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

/// The pixels of tile `index` (row-major over the tile grid) clipped to a
/// `width` x `height` image: tiles in the last column and row are smaller.
pub(crate) fn tile_rect(width: u32, height: u32, index: u32) -> Rect {
    let tiles_x = width.div_ceil(TILE);
    let x = index % tiles_x * TILE;
    let y = index / tiles_x * TILE;
    Rect::new(x as i32, y as i32, TILE.min(width - x) as i32, TILE.min(height - y) as i32)
}

/// A tile's pixels from before the open operation first wrote to it.
#[derive(Clone, Debug)]
pub(crate) struct SavedTile {
    pub(crate) index: u32,
    pub(crate) old: OldPixels,
}

#[derive(Clone, Debug)]
pub(crate) enum OldPixels {
    /// Every pixel of the tile had this value. Saved without a copy: the
    /// tiles a fill or the first strokes on a blank canvas touch are mostly
    /// flat, and a copy is a fresh allocation whose first touch page-faults,
    /// which is what dominates copy-on-first-write on a large fill.
    Uniform(u32),
    /// Row after row, `tile_rect(index).w` pixels per row.
    Pixels(Vec<u32>),
}

/// The copy-on-first-write record of an open operation.
#[derive(Clone, Debug)]
pub(crate) struct Recording {
    /// One bit per tile: its old pixels are in `tiles`.
    saved: Vec<u64>,
    /// In the order the tiles were first written.
    pub(crate) tiles: Vec<SavedTile>,
}

impl Recording {
    fn has(&self, index: u32) -> bool {
        self.saved[index as usize / 64] & (1 << (index % 64)) != 0
    }

    fn push(&mut self, tile: SavedTile) {
        self.saved[tile.index as usize / 64] |= 1 << (tile.index % 64);
        self.tiles.push(tile);
    }
}

impl SavedTile {
    /// Tile `index` of a `width` x `height` image as it is.
    fn of(index: u32, pixels: &[u32], width: u32, height: u32) -> Self {
        let r = tile_rect(width, height, index);
        let (w, rw) = (width as usize, r.w as usize);
        let rows = || (r.y as usize..r.bottom() as usize).map(|y| &pixels[y * w + r.x as usize..][..rw]);
        let first = pixels[r.y as usize * w + r.x as usize];
        let old = if rows().all(|row| row.iter().all(|&p| p == first)) {
            OldPixels::Uniform(first)
        } else {
            let mut old = Vec::with_capacity(rw * r.h as usize);
            rows().for_each(|row| old.extend_from_slice(row));
            OldPixels::Pixels(old)
        };
        Self { index, old }
    }
}

#[derive(Clone, Debug)]
pub struct Document {
    width: u32,
    height: u32,
    pixels: Vec<u32>,
    dirty: DirtyTiles,
    /// Present while History has an operation open.
    rec: Option<Recording>,
    size_epoch: u64,
}

impl Document {
    /// A `width` x `height` image filled with `fill`, all of it dirty.
    pub fn new(width: u32, height: u32, fill: u32) -> Self {
        assert!(width > 0 && height > 0, "an image has at least one pixel");
        let mut dirty = DirtyTiles::new(width, height);
        dirty.mark_all();
        let n = width as usize * height as usize;
        Self { width, height, pixels: vec![fill; n], dirty, rec: None, size_epoch: 0 }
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
            let (tx, ty) = (x as u32 / TILE, y as u32 / TILE);
            self.save_tile(tx, ty);
            self.pixels[i] = color;
            self.dirty.mark(tx, ty);
        }
    }

    pub fn fill_rect(&mut self, r: Rect, color: u32) {
        let r = r.intersect(&self.bounds());
        if r.is_empty() {
            return;
        }
        self.save_rect(r);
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
        let r = Rect::new(a, y, b - a, 1);
        self.save_rect(r);
        self.mark_rect(r);
        let row = y as usize * self.width as usize;
        Some((a, &mut self.pixels[row + a as usize..row + b as usize]))
    }

    /// Calls `f(y, row)` with the part of each row `y` inside `r`, which
    /// lies inside the image, to write to; on a large `r` in bands of rows
    /// on several threads. All of `r` counts as changed.
    pub(crate) fn write_rows(&mut self, r: Rect, f: impl Fn(i32, &mut [u32]) + Sync) {
        if r.is_empty() {
            return;
        }
        self.save_rect(r);
        self.mark_rect(r);
        let w = self.width as usize;
        let columns = r.x as usize..r.right() as usize;
        par::rows(&mut self.pixels[r.y as usize * w..r.bottom() as usize * w], w, |first, band| {
            for (j, row) in band.chunks_exact_mut(w).enumerate() {
                f(r.y + (first + j) as i32, &mut row[columns.clone()]);
            }
        });
    }

    /// Marks `r` changed for the presenter. Only marks: the pixels can
    /// change only through the write methods, which save tiles for undo
    /// themselves.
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
    /// After a change of size they cover the new image; check
    /// [`size_epoch`](Self::size_epoch) first.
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

    /// Counts changes of width or height. Anything sized to the image
    /// (textures, scroll ranges) compares it with the value it last saw;
    /// a change of size also marks the whole new image dirty.
    pub fn size_epoch(&self) -> u64 {
        self.size_epoch
    }

    /// Whether an undoable operation is open, so writes are being recorded.
    pub fn is_recording(&self) -> bool {
        self.rec.is_some()
    }

    /// Inverts the colours: XOR with `0x00FFFFFF`, alpha untouched. A
    /// pixel of alpha 0 stays as it is, as in a browser canvas, which keeps
    /// no colour under alpha 0: transparent pixels stay `0x00000000`, the
    /// value the eraser writes and fills compare. Its own inverse, since
    /// alpha does not change.
    pub fn invert(&mut self) {
        self.save_rect(self.bounds());
        par::rows(&mut self.pixels, self.width as usize, |_, band| {
            for p in band.iter_mut().filter(|p| **p >> 24 != 0) {
                *p ^= 0x00FF_FFFF;
            }
        });
        self.dirty.mark_all();
    }

    pub fn flip_horizontal(&mut self) {
        self.save_rect(self.bounds());
        let w = self.width as usize;
        par::rows(&mut self.pixels, w, |_, band| {
            for row in band.chunks_exact_mut(w) {
                row.reverse();
            }
        });
        self.dirty.mark_all();
    }

    pub fn flip_vertical(&mut self) {
        self.save_rect(self.bounds());
        let w = self.width as usize;
        let h = self.height as usize;
        // For an odd height the middle row is the first of `bottom` and
        // stays where it is.
        let (top, bottom) = self.pixels.split_at_mut(w * (h / 2));
        for (i, a) in top.chunks_exact_mut(w).enumerate() {
            let j = h - 1 - i - h / 2;
            a.swap_with_slice(&mut bottom[j * w..(j + 1) * w]);
        }
        self.dirty.mark_all();
    }

    /// Rotates clockwise by `turn`. A quarter turn swaps width and height,
    /// so it cannot happen inside an open operation; a half turn can.
    pub fn rotate(&mut self, turn: Turn) {
        if turn == Turn::Half {
            self.save_rect(self.bounds());
            self.pixels.reverse();
            self.dirty.mark_all();
            return;
        }
        assert!(self.rec.is_none(), "a quarter turn changes the size: commit or cancel the open operation first");
        let out = rotate_quarter(&self.pixels, self.width as usize, self.height as usize, turn == Turn::Cw90);
        self.install(self.height, self.width, out);
    }

    /// A `width` x `height` canvas with the old image's top-left corner at
    /// (`dx`, `dy`) and `fill` where it does not reach. Not inside an open
    /// operation.
    pub fn resize_canvas(&mut self, width: u32, height: u32, dx: i32, dy: i32, fill: u32) {
        assert!(width > 0 && height > 0, "an image has at least one pixel");
        assert!(self.rec.is_none(), "a resize changes the size: commit or cancel the open operation first");
        let nw = width as usize;
        let mut out = vec![fill; nw * height as usize];
        let o = Rect::new(0, 0, width as i32, height as i32).intersect(&Rect::new(
            dx,
            dy,
            self.width as i32,
            self.height as i32,
        ));
        // An empty intersection can keep a height (only the columns miss).
        let rows = if o.is_empty() { 0..0 } else { o.y..o.bottom() };
        for y in rows {
            let src = &self.row((y - dy) as u32)[(o.x - dx) as usize..(o.right() - dx) as usize];
            let at = y as usize * nw + o.x as usize;
            out[at..at + src.len()].copy_from_slice(src);
        }
        self.install(width, height, out);
    }

    /// Keeps the part of the image inside `r`; `r` is clipped to the image
    /// and must keep at least one pixel. Not inside an open operation.
    pub fn crop(&mut self, r: Rect) {
        let r = r.intersect(&self.bounds());
        assert!(!r.is_empty(), "a crop keeps at least one pixel");
        self.resize_canvas(r.w as u32, r.h as u32, -r.x, -r.y, 0);
    }

    pub fn apply(&mut self, op: &ImageOp) {
        match *op {
            ImageOp::Invert => self.invert(),
            ImageOp::FlipHorizontal => self.flip_horizontal(),
            ImageOp::FlipVertical => self.flip_vertical(),
            ImageOp::Rotate(t) => self.rotate(t),
            ImageOp::ResizeCanvas { width, height, dx, dy, fill } => self.resize_canvas(width, height, dx, dy, fill),
            ImageOp::Crop(r) => self.crop(r),
        }
    }

    /// Puts a `width` x `height` image in place of this one and returns
    /// the old pixels. Not inside an open operation. Outside
    /// [`History::replace`](crate::history::History::replace) the history
    /// no longer matches the document.
    pub fn replace(&mut self, width: u32, height: u32, pixels: Vec<u32>) -> Vec<u32> {
        assert!(width > 0 && height > 0, "an image has at least one pixel");
        assert_eq!(pixels.len(), width as usize * height as usize, "pixel count does not match the size");
        assert!(self.rec.is_none(), "commit or cancel the open operation first");
        let old = std::mem::take(&mut self.pixels);
        self.install(width, height, pixels);
        old
    }

    pub(crate) fn begin_recording(&mut self) {
        assert!(self.rec.is_none(), "an operation is already open");
        let n = self.tile_count() as usize;
        self.rec = Some(Recording { saved: vec![0; n.div_ceil(64)], tiles: Vec::new() });
    }

    pub(crate) fn take_recording(&mut self) -> Option<Recording> {
        self.rec.take()
    }

    /// Writes a closed recording's tiles back: the image is again exactly
    /// what it was when the recording began.
    pub(crate) fn restore_tiles(&mut self, tiles: Vec<SavedTile>) {
        debug_assert!(self.rec.is_none());
        let w = self.width as usize;
        for t in tiles {
            let r = self.tile_rect(t.index);
            let tw = r.w as usize;
            for j in 0..r.h as usize {
                let row = &mut self.pixels[(r.y as usize + j) * w + r.x as usize..][..tw];
                match &t.old {
                    OldPixels::Uniform(v) => row.fill(*v),
                    OldPixels::Pixels(old) => row.copy_from_slice(&old[j * tw..][..tw]),
                }
            }
            self.dirty.mark_index(t.index);
        }
    }

    pub(crate) fn tile_count(&self) -> u32 {
        self.dirty.tiles_x * self.dirty.tiles_y
    }

    pub(crate) fn tile_rect(&self, index: u32) -> Rect {
        tile_rect(self.width, self.height, index)
    }

    /// XORs `delta` (`r.w` pixels per row) into `r`, which lies inside the
    /// image, and marks it dirty. Bypasses copy-on-first-write: History
    /// applies deltas only with no operation open.
    pub(crate) fn xor_rect(&mut self, r: Rect, delta: &[u32]) {
        debug_assert!(self.rec.is_none());
        let (w, rw) = (self.width as usize, r.w as usize);
        for (j, d) in delta.chunks_exact(rw).enumerate() {
            let at = (r.y as usize + j) * w + r.x as usize;
            for (p, d) in self.pixels[at..at + rw].iter_mut().zip(d) {
                *p ^= d;
            }
        }
        self.mark_rect(r);
    }

    /// XORs `v` into every pixel of `r`, as [`xor_rect`](Self::xor_rect).
    pub(crate) fn xor_rect_uniform(&mut self, r: Rect, v: u32) {
        debug_assert!(self.rec.is_none());
        let w = self.width as usize;
        for y in r.y as usize..r.bottom() as usize {
            for p in &mut self.pixels[y * w + r.x as usize..y * w + r.right() as usize] {
                *p ^= v;
            }
        }
        self.mark_rect(r);
    }

    /// The pixels of `r`, which lies inside the image, row after row.
    pub(crate) fn copy_rect(&self, r: Rect) -> Vec<u32> {
        let (w, rw) = (self.width as usize, r.w as usize);
        let mut out = vec![0; rw * r.h as usize];
        if r.is_empty() {
            return out;
        }
        par::rows(&mut out, rw, |first, band| {
            for (j, row) in band.chunks_exact_mut(rw).enumerate() {
                let at = (r.y as usize + first + j) * w + r.x as usize;
                row.copy_from_slice(&self.pixels[at..at + rw]);
            }
        });
        out
    }

    /// Saves the old pixels of tile (`tx`, `ty`) if an operation is open
    /// and this is its first write there. Called before every write.
    #[inline]
    fn save_tile(&mut self, tx: u32, ty: u32) {
        if let Some(rec) = &mut self.rec {
            let i = ty * self.dirty.tiles_x + tx;
            if !rec.has(i) {
                rec.push(SavedTile::of(i, &self.pixels, self.width, self.height));
            }
        }
    }

    /// [`save_tile`](Self::save_tile) for every tile `r` touches; `r` lies
    /// inside the image. Many tiles are copied on several threads.
    fn save_rect(&mut self, r: Rect) {
        let Some(rec) = &mut self.rec else { return };
        if r.is_empty() {
            return;
        }
        let across = r.x as u32 / TILE..=(r.right() as u32 - 1) / TILE;
        let down = r.y as u32 / TILE..=(r.bottom() as u32 - 1) / TILE;
        // Strokes and spans come here for every row they write: a row's
        // tiles are few and mostly saved, and need no list.
        if down.start() == down.end() {
            for tx in across {
                self.save_tile(tx, *down.start());
            }
            return;
        }
        let new: Vec<u32> = down
            .flat_map(|ty| across.clone().map(move |tx| (tx, ty)))
            .map(|(tx, ty)| ty * self.dirty.tiles_x + tx)
            .filter(|&i| !rec.has(i))
            .collect();
        let (pixels, width, height) = (&self.pixels, self.width, self.height);
        for tile in par::map(new, (TILE * TILE) as usize, |i| SavedTile::of(i, pixels, width, height)) {
            rec.push(tile);
        }
    }

    /// Takes `pixels` as the image, all of it dirty.
    fn install(&mut self, width: u32, height: u32, pixels: Vec<u32>) {
        debug_assert_eq!(pixels.len(), width as usize * height as usize);
        if (width, height) != (self.width, self.height) {
            self.size_epoch += 1;
        }
        self.width = width;
        self.height = height;
        self.pixels = pixels;
        self.dirty = DirtyTiles::new(width, height);
        self.dirty.mark_all();
    }

    fn index(&self, x: i32, y: i32) -> Option<usize> {
        if x < 0 || y < 0 || x as u32 >= self.width || y as u32 >= self.height {
            None
        } else {
            Some(y as usize * self.width as usize + x as usize)
        }
    }
}

/// `src` (`w` x `h`) turned a quarter clockwise or counter-clockwise, so
/// `h` x `w`. Fills the result in 64x64 blocks, so that both the row-wise
/// writes and the column-wise reads stay within a few dozen cache lines
/// (a plain row-by-row transpose of a large image misses the cache on
/// every read), in bands of rows on several threads (`par`).
fn rotate_quarter(src: &[u32], w: usize, h: usize, clockwise: bool) -> Vec<u32> {
    const B: usize = 64;
    let nw = h;
    let mut dst = vec![0u32; w * h];
    par::rows(&mut dst, nw, |first, band| {
        let rows = band.len() / nw;
        for by in (0..rows).step_by(B) {
            for bx in (0..nw).step_by(B) {
                for j in by..(by + B).min(rows) {
                    // Result row `ny` is source column `ny` read upwards
                    // (clockwise) or column `w - 1 - ny` read downwards.
                    let ny = first + j;
                    let out = &mut band[j * nw + bx..j * nw + (bx + B).min(nw)];
                    if clockwise {
                        for (k, p) in out.iter_mut().enumerate() {
                            *p = src[(h - 1 - (bx + k)) * w + ny];
                        }
                    } else {
                        for (k, p) in out.iter_mut().enumerate() {
                            *p = src[(bx + k) * w + (w - 1 - ny)];
                        }
                    }
                }
            }
        }
    });
    dst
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
    fn a_large_area_is_copied_written_and_undone_like_a_small_one() {
        // Past `par`'s threshold, so in bands on several threads.
        let (w, h) = (900, 700);
        let pixels: Vec<u32> = (0..w * h).collect();
        let mut d = Document::new(w, h, 0);
        let _ = d.replace(w, h, pixels.clone());
        let r = Rect::new(3, 5, 895, 690);
        let at = |x: i32, y: i32| y as u32 * w + x as u32;
        let copy = d.copy_rect(r);
        assert!((0..r.w * r.h).all(|i| copy[i as usize] == at(r.x + i % r.w, r.y + i / r.w)));
        d.begin_recording();
        // A tile written before the large write keeps its first pixels.
        d.put(200, 200, 1);
        d.write_rows(r, |y, row| {
            for (x, p) in (r.x..).zip(row) {
                *p = !at(x, y);
            }
        });
        let inside = |x: i32, y: i32| x >= r.x && x < r.right() && y >= r.y && y < r.bottom();
        for y in 0..h as i32 {
            for x in 0..w as i32 {
                let want = if inside(x, y) { !at(x, y) } else { at(x, y) };
                assert_eq!(d.get(x, y), Some(want), "({x}, {y})");
            }
        }
        let saved = d.take_recording().unwrap().tiles;
        assert_eq!(saved.len(), d.tile_count() as usize, "each tile once");
        d.restore_tiles(saved);
        assert!(d.pixels() == pixels);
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

    /// A `w` x `h` image whose every pixel is distinct.
    fn numbered(w: u32, h: u32) -> Document {
        let mut d = Document::new(w, h, 0);
        for y in 0..h as i32 {
            for x in 0..w as i32 {
                d.put(x, y, (y * 1000 + x) as u32);
            }
        }
        d
    }

    #[test]
    fn rotations_and_flips_move_pixels_where_expected() {
        // The last two are large enough for `par` to cut them into bands.
        for (w, h) in [(1, 1), (1, 7), (7, 1), (3, 2), (65, 130), (130, 65), (700, 520), (521, 700)] {
            let src = numbered(w, h);
            let at = |d: &Document, x: u32, y: u32| d.get(x as i32, y as i32).unwrap();
            let mut d = src.clone();
            d.rotate(Turn::Cw90);
            assert_eq!((d.width(), d.height()), (h, w));
            // Clockwise: the top-left corner goes to the top right.
            assert_eq!(at(&d, h - 1, 0), at(&src, 0, 0));
            for ny in 0..w {
                for nx in 0..h {
                    assert_eq!(at(&d, nx, ny), at(&src, ny, h - 1 - nx));
                }
            }
            d.rotate(Turn::Ccw90);
            assert_eq!(d.pixels(), src.pixels());
            d.rotate(Turn::Half);
            for y in 0..h {
                for x in 0..w {
                    assert_eq!(at(&d, x, y), at(&src, w - 1 - x, h - 1 - y));
                }
            }
            let mut f = src.clone();
            f.flip_horizontal();
            f.flip_vertical();
            assert_eq!(f.pixels(), d.pixels(), "both flips are a half turn");
            let mut v = src.clone();
            v.flip_vertical();
            for y in 0..h {
                assert_eq!(v.row(y), src.row(h - 1 - y));
            }
        }
    }

    #[test]
    fn invert_keeps_alpha() {
        let mut d = Document::new(3, 3, 0x80FF_0010);
        d.put(0, 0, 0);
        d.put(1, 0, 0x00FF_FFFF);
        d.invert();
        assert_eq!(d.get(1, 1), Some(0x8000_FFEF));
        assert_eq!((d.get(0, 0), d.get(1, 0)), (Some(0), Some(0x00FF_FFFF)), "alpha 0 stays");
        d.invert();
        assert_eq!(d.get(1, 1), Some(0x80FF_0010));

        // Large enough for `par` to cut it into bands: every row inverted
        // once, odd columns opaque, even ones transparent.
        let (w, h) = (700, 520);
        let px = |x: u32, y: u32| (y * 1000 + x) | if x % 2 == 1 { 0xFF00_0000 } else { 0 };
        let mut d = Document::new(w, h, 0);
        for y in 0..h {
            for x in 0..w {
                d.put(x as i32, y as i32, px(x, y));
            }
        }
        d.invert();
        for y in 0..h {
            for x in 0..w {
                let want = if x % 2 == 1 { px(x, y) ^ 0x00FF_FFFF } else { px(x, y) };
                assert_eq!(d.get(x as i32, y as i32), Some(want), "({x}, {y})");
            }
        }
    }

    #[test]
    fn resize_canvas_and_crop() {
        let src = numbered(5, 4);
        let mut d = src.clone();
        let epoch = d.size_epoch();
        d.take_dirty();
        let (dx, dy) = Anchor::BottomRight.offset(5, 4, 7, 5);
        assert_eq!((dx, dy), (2, 1));
        d.resize_canvas(7, 5, dx, dy, 0xAA);
        assert_eq!(d.size_epoch(), epoch + 1);
        assert_eq!(d.take_dirty(), vec![Rect::new(0, 0, 7, 5)]);
        assert_eq!(d.get(0, 0), Some(0xAA));
        assert_eq!(d.get(2, 1), src.get(0, 0));
        assert_eq!(d.get(6, 4), src.get(4, 3));
        d.crop(Rect::new(2, 1, 100, 100));
        assert_eq!((d.width(), d.height()), (5, 4));
        assert_eq!(d.pixels(), src.pixels());
        // Growing by an odd amount about the centre and shrinking back.
        let (gx, gy) = Anchor::Center.offset(5, 4, 8, 7);
        d.resize_canvas(8, 7, gx, gy, 0);
        let (sx, sy) = Anchor::Center.offset(8, 7, 5, 4);
        d.resize_canvas(5, 4, sx, sy, 0);
        assert_eq!(d.pixels(), src.pixels());
        let before = d.size_epoch();
        d.resize_canvas(5, 4, 0, 0, 0);
        assert_eq!(d.size_epoch(), before, "same size, same epoch");
    }

    #[test]
    fn recording_saves_each_tile_once_before_its_first_write() {
        let mut d = numbered(130, 70);
        let before = d.pixels().to_vec();
        d.begin_recording();
        d.put(1, 1, 5);
        d.put(2, 2, 6);
        d.fill_rect(Rect::new(60, 60, 10, 10), 7);
        d.hline(69, 120, 200, 8);
        if let Some((_, px)) = d.span_mut(3, 0, 3) {
            px.iter_mut().for_each(|p| *p += 1);
        }
        d.put(-5, 3, 9);
        let rec = d.take_recording().unwrap();
        let order: Vec<u32> = rec.tiles.iter().map(|t| t.index).collect();
        // Tile 0 first, then 1, 3 and 4 from the rectangle, then 5 from the
        // line; the repeated writes to tile 0 saved nothing more.
        assert_eq!(order, vec![0, 1, 3, 4, 5]);
        for t in &rec.tiles {
            let r = d.tile_rect(t.index);
            let OldPixels::Pixels(old) = &t.old else { panic!("tile {} has distinct pixels", t.index) };
            assert_eq!(old.len(), (r.w * r.h) as usize);
            for (j, row) in old.chunks_exact(r.w as usize).enumerate() {
                let y = r.y as usize + j;
                let start = y * 130 + r.x as usize;
                assert_eq!(row, &before[start..start + r.w as usize]);
            }
        }
        d.restore_tiles(rec.tiles);
        assert_eq!(d.pixels(), &before[..]);
    }

    #[test]
    fn whole_image_writes_inside_a_recording_save_every_tile() {
        let mut d = numbered(100, 100);
        let before = d.pixels().to_vec();
        d.begin_recording();
        d.put(0, 0, 1);
        d.invert();
        d.flip_vertical();
        d.rotate(Turn::Half);
        let rec = d.take_recording().unwrap();
        assert_eq!(rec.tiles.len(), 4);
        d.restore_tiles(rec.tiles);
        assert_eq!(d.pixels(), &before[..]);
    }

    #[test]
    fn a_flat_tile_is_saved_as_its_value() {
        let mut d = Document::new(100, 70, 0xFFFF_FFFF);
        d.put(99, 69, 5); // tile 3, the bottom-right edge tile, is not flat
        let before = d.pixels().to_vec();
        d.begin_recording();
        d.fill_rect(d.bounds(), 0);
        let rec = d.take_recording().unwrap();
        let kinds: Vec<(u32, Option<u32>)> = rec
            .tiles
            .iter()
            .map(|t| (t.index, if let OldPixels::Uniform(v) = t.old { Some(v) } else { None }))
            .collect();
        assert_eq!(kinds, vec![(0, Some(0xFFFF_FFFF)), (1, Some(0xFFFF_FFFF)), (2, Some(0xFFFF_FFFF)), (3, None)]);
        d.restore_tiles(rec.tiles);
        assert_eq!(d.pixels(), &before[..]);
    }
}
