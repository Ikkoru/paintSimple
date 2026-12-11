//! Flood fill and colour replacement: which pixels Fill With Color reaches.
//!
//! The region of a click is the pixels 4-connected to the clicked one
//! whose value equals it exactly, all four channels, and nothing else: no
//! tolerance, no antialiasing (PLAN.md; research/performance.md section 6).
//! jspaint accepts a difference of 1 per channel, a workaround for one
//! browser's canvas noise that a native document does not have. Filling a
//! region with the colour it already has changes nothing.
//!
//! The fill is a span (scanline) seed fill after Heckbert's ("A Seed Fill
//! Algorithm", Graphics Gems, 1990): a stack of runs already taken, each
//! with the direction of the row still to examine next to it. A run found
//! on that row is extended both ways, taken, and pushed to continue in the
//! same direction; the parts of it that reach past the run it was found
//! from are pushed back towards the row it came from, which is how the
//! fill turns around corners. Each run is written with one call.
//!
//! The fill runs on the UI thread (PLAN.md, Threads); the ignored
//! `fill_timings` test measures how long it takes on a whole 10000 x 10000
//! image and on a maze of 1-pixel corridors as large.
//!
//! [`flood_fill`] writes the colour as it goes: filled pixels stop
//! matching, so no record of visited pixels is needed. [`flood_region`]
//! and [`flood_mask`] leave the document alone and report the region, for
//! fills with a pattern and for previews, keeping one bit per pixel to
//! know what they have taken.

use crate::{Document, Mask, Rect, Sink};

/// Fills the region at `(x, y)` with `color` and returns the smallest
/// rectangle holding every pixel it changed: empty when it changed none,
/// because the point is outside the image or the region already has that
/// colour.
pub fn flood_fill(doc: &mut Document, x: i32, y: i32, color: u32) -> Rect {
    let Some(seed) = doc.get(x, y) else {
        return Rect::new(0, 0, 0, 0);
    };
    // Load-bearing: the fill finds what is left to fill by the seed colour,
    // so with `color == seed` taken runs would be found and taken again.
    if seed == color {
        return Rect::new(0, 0, 0, 0);
    }
    span_fill(&mut Direct { doc, seed, color }, x, y)
}

/// Reports the region at `(x, y)` to `sink` as runs, each pixel once, and
/// returns its extent; empty when the point is outside the image. The
/// document is not changed.
pub fn flood_region<S: Sink + ?Sized>(doc: &Document, x: i32, y: i32, sink: &mut S) -> Rect {
    let Some(seed) = doc.get(x, y) else {
        return Rect::new(0, 0, 0, 0);
    };
    let w = doc.width() as usize;
    let taken = vec![0u64; (w * doc.height() as usize).div_ceil(64)];
    span_fill(&mut Visited { doc, seed, w, taken, sink }, x, y)
}

/// The region at `(x, y)` as a mask with the document's bounds.
pub fn flood_mask(doc: &Document, x: i32, y: i32) -> Mask {
    let mut mask = Mask::new(doc.bounds());
    flood_region(doc, x, y, &mut mask);
    mask
}

/// Shift+Fill: every pixel equal to `from`, anywhere in the image, becomes
/// `to`. Returns the extent of the pixels changed; empty when `from == to`
/// or no pixel has that colour.
pub fn replace_color(doc: &mut Document, from: u32, to: u32) -> Rect {
    let mut ext = Extent::new();
    if from == to {
        return ext.rect();
    }
    for y in 0..doc.height() as i32 {
        // One write per row, from its first match to its last, so rows
        // without the colour stay untouched and many short runs cost no
        // more than one long one.
        let row = doc.row(y as u32);
        let Some(a) = row.iter().position(|&p| p == from) else {
            continue;
        };
        let b = row.iter().rposition(|&p| p == from).unwrap_or(a) + 1;
        if let Some((_, px)) = doc.span_mut(y, a as i32, b as i32) {
            for p in px.iter_mut().filter(|p| **p == from) {
                *p = to;
            }
        }
        ext.add(y, a as i32, b as i32);
    }
    ext.rect()
}

/// Reports every pixel equal to `color` to `sink` as runs, and returns
/// their extent: Shift+Fill's region, for a fill with a pattern.
pub fn color_region<S: Sink + ?Sized>(doc: &Document, color: u32, sink: &mut S) -> Rect {
    let mut ext = Extent::new();
    for y in 0..doc.height() as i32 {
        let row = doc.row(y as u32);
        let mut x = 0;
        while let Some((a, b)) = next_run_of(row, x, color) {
            sink.span(y, a as i32, b as i32);
            ext.add(y, a as i32, b as i32);
            x = b;
        }
    }
    ext.rect()
}

/// The first maximal run of `color` in `row` at or after `from`.
fn next_run_of(row: &[u32], from: usize, color: u32) -> Option<(usize, usize)> {
    let a = from + row[from..].iter().position(|&p| p == color)?;
    let b = a + row[a..].iter().position(|&p| p != color).unwrap_or(row.len() - a);
    Some((a, b))
}

/// What the span fill reads and takes. A pixel is open while it belongs to
/// the region and has not been taken.
trait Region {
    fn width(&self) -> i32;
    fn height(&self) -> i32;
    fn open(&self, x: i32, y: i32) -> bool;
    /// Marks `x0..x1` of row `y` taken; every pixel of it is open.
    fn take(&mut self, y: i32, x0: i32, x1: i32);

    /// The end (excluded) of the open run that starts at or covers `x`.
    fn run_end(&self, y: i32, x: i32) -> i32 {
        let mut e = x;
        while e < self.width() && self.open(e, y) {
            e += 1;
        }
        e
    }

    /// The start of the open run that ends at or covers `x`.
    fn run_start(&self, y: i32, x: i32) -> i32 {
        let mut s = x;
        while s > 0 && self.open(s - 1, y) {
            s -= 1;
        }
        s
    }

    /// The first open pixel of `x..end` on row `y`, or `end`.
    fn next_open(&self, y: i32, x: i32, end: i32) -> i32 {
        (x..end).find(|&i| self.open(i, y)).unwrap_or(end)
    }
}

/// Heckbert's span fill from the open pixel `(x, y)`; returns the extent of
/// what it took.
fn span_fill<R: Region>(r: &mut R, x: i32, y: i32) -> Rect {
    let mut ext = Extent::new();
    let (l, e) = (r.run_start(y, x), r.run_end(y, x));
    r.take(y, l, e);
    ext.add(y, l, e);
    // (row, x0, x1, dy): x0..x1 of `row` was taken; row + dy is to examine.
    let mut stack = vec![(y, l, e, 1), (y, l, e, -1)];
    let h = r.height();
    while let Some((py, pl, pr, dy)) = stack.pop() {
        let y = py + dy;
        if y < 0 || y >= h {
            continue;
        }
        let mut x = r.next_open(y, pl, pr);
        while x < pr {
            // Only the run at `pl` can reach left of it: any later one
            // starts after a pixel that is not open.
            let start = if x == pl { r.run_start(y, x) } else { x };
            let end = r.run_end(y, x);
            r.take(y, start, end);
            ext.add(y, start, end);
            stack.push((y, start, end, dy));
            if start < pl {
                stack.push((y, start, pl, -dy));
            }
            if end > pr {
                stack.push((y, pr, end, -dy));
            }
            x = r.next_open(y, end + 1, pr);
        }
    }
    ext.rect()
}

/// Fills as it goes: open means equal to the seed colour.
struct Direct<'a> {
    doc: &'a mut Document,
    seed: u32,
    color: u32,
}

impl Region for Direct<'_> {
    fn width(&self) -> i32 {
        self.doc.width() as i32
    }

    fn height(&self) -> i32 {
        self.doc.height() as i32
    }

    fn open(&self, x: i32, y: i32) -> bool {
        self.doc.row(y as u32)[x as usize] == self.seed
    }

    fn take(&mut self, y: i32, x0: i32, x1: i32) {
        self.doc.hline(y, x0, x1, self.color);
    }

    fn run_end(&self, y: i32, x: i32) -> i32 {
        let row = &self.doc.row(y as u32)[x as usize..];
        x + row.iter().position(|&p| p != self.seed).unwrap_or(row.len()) as i32
    }

    fn run_start(&self, y: i32, x: i32) -> i32 {
        let row = &self.doc.row(y as u32)[..=x as usize];
        row.iter().rposition(|&p| p != self.seed).map_or(0, |i| i as i32 + 1)
    }

    fn next_open(&self, y: i32, x: i32, end: i32) -> i32 {
        if x >= end {
            return end;
        }
        let row = &self.doc.row(y as u32)[x as usize..end as usize];
        row.iter().position(|&p| p == self.seed).map_or(end, |i| x + i as i32)
    }
}

/// Leaves the document alone: open means equal to the seed colour and not
/// yet taken, one bit per pixel; taken runs go to the sink.
struct Visited<'a, S: ?Sized> {
    doc: &'a Document,
    seed: u32,
    w: usize,
    taken: Vec<u64>,
    sink: &'a mut S,
}

impl<S: Sink + ?Sized> Region for Visited<'_, S> {
    fn width(&self) -> i32 {
        self.w as i32
    }

    fn height(&self) -> i32 {
        self.doc.height() as i32
    }

    fn open(&self, x: i32, y: i32) -> bool {
        let i = y as usize * self.w + x as usize;
        self.taken[i / 64] & (1 << (i % 64)) == 0 && self.doc.row(y as u32)[x as usize] == self.seed
    }

    fn take(&mut self, y: i32, x0: i32, x1: i32) {
        let row = y as usize * self.w;
        for i in row + x0 as usize..row + x1 as usize {
            self.taken[i / 64] |= 1 << (i % 64);
        }
        self.sink.span(y, x0, x1);
    }
}

/// The bounding box of runs, grown one run at a time.
struct Extent {
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
}

impl Extent {
    fn new() -> Self {
        Self { x0: i32::MAX, y0: i32::MAX, x1: i32::MIN, y1: i32::MIN }
    }

    fn add(&mut self, y: i32, x0: i32, x1: i32) {
        self.x0 = self.x0.min(x0);
        self.x1 = self.x1.max(x1);
        self.y0 = self.y0.min(y);
        self.y1 = self.y1.max(y + 1);
    }

    fn rect(&self) -> Rect {
        if self.x0 > self.x1 {
            Rect::new(0, 0, 0, 0)
        } else {
            Rect::new(self.x0, self.y0, self.x1 - self.x0, self.y1 - self.y0)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;
    use crate::brush::Rng;

    /// A random image of a few colours, some differing only in alpha and
    /// some fully transparent with different colour bytes, so regions have
    /// every shape and the four-channel comparison is exercised.
    fn random_doc(rng: &mut Rng) -> Document {
        let (w, h) = (rng.range(1, 25) as u32, rng.range(1, 25) as u32);
        let base = rng.next_u64() as u32 | 0xFF00_0000;
        let palette = [base, base & 0x00FF_FFFF | 0x8000_0000, 0x0000_0000, 0x00FF_FFFF, rng.next_u64() as u32];
        let colours = rng.range(2, 6) as usize;
        // Mostly one colour now and then, for large winding regions.
        let bias = rng.range(0, 3);
        let mut doc = Document::new(w, h, palette[0]);
        for y in 0..h as i32 {
            for x in 0..w as i32 {
                let c = if bias > 0 && rng.range(0, 10) < 6 { 0 } else { rng.range(0, colours as i32) as usize };
                doc.put(x, y, palette[c]);
            }
        }
        doc
    }

    /// Per-pixel 4-connected fill from `(x, y)`: the reference.
    fn naive_region(doc: &Document, x: i32, y: i32) -> Mask {
        let mut m = Mask::new(doc.bounds());
        let Some(seed) = doc.get(x, y) else { return m };
        let mut todo = vec![(x, y)];
        while let Some((x, y)) = todo.pop() {
            if doc.get(x, y) != Some(seed) || m.get(x, y) {
                continue;
            }
            m.pixel(x, y);
            todo.extend([(x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)]);
        }
        m
    }

    #[test]
    fn span_fill_matches_per_pixel_fill() {
        let mut rng = Rng::new(11);
        for _ in 0..3000 {
            let doc = random_doc(&mut rng);
            let (x, y) = (rng.range(0, doc.width() as i32), rng.range(0, doc.height() as i32));
            let want = naive_region(&doc, x, y);

            let mut runs = 0;
            let mut got = Mask::new(doc.bounds());
            let ext = flood_region(&doc, x, y, &mut |yy, a, b| {
                runs += b - a;
                got.span(yy, a, b);
            });
            assert_eq!(got.diff(&want), [], "flood_region at {x},{y}");
            assert_eq!(runs as usize, want.count(), "each pixel reported once");
            assert_eq!(ext, want.extent());
            assert_eq!(flood_mask(&doc, x, y), want);

            let seed = doc.get(x, y).unwrap();
            let color = if rng.range(0, 2) == 0 { rng.next_u64() as u32 } else { doc.get(0, 0).unwrap() };
            let mut filled = doc.clone();
            let r = flood_fill(&mut filled, x, y, color);
            let mut expected = doc.clone();
            if color != seed {
                for (yy, a, b) in want.spans() {
                    expected.hline(yy, a, b, color);
                }
                assert_eq!(r, want.extent());
            } else {
                assert!(r.is_empty());
            }
            assert_eq!(filled.pixels(), expected.pixels(), "flood_fill at {x},{y} with {color:08X}");
        }
    }

    #[test]
    fn filling_with_the_seed_colour_changes_nothing() {
        let mut uniform = Document::new(40, 30, 0xFF11_2233);
        uniform.take_dirty();
        assert!(flood_fill(&mut uniform, 5, 5, 0xFF11_2233).is_empty());
        assert!(uniform.take_dirty().is_empty());
        assert!(uniform.pixels().iter().all(|&p| p == 0xFF11_2233));

        let mut rng = Rng::new(12);
        let mut doc = random_doc(&mut rng);
        let before = doc.clone();
        doc.take_dirty();
        let seed = doc.get(0, 0).unwrap();
        assert!(flood_fill(&mut doc, 0, 0, seed).is_empty());
        assert!(doc.take_dirty().is_empty());
        assert_eq!(doc.pixels(), before.pixels());
    }

    #[test]
    fn outside_the_image_fills_nothing() {
        let mut doc = Document::new(8, 8, 0);
        for (x, y) in [(-1, 0), (0, -1), (8, 0), (0, 8)] {
            assert!(flood_fill(&mut doc, x, y, 5).is_empty());
            assert!(flood_mask(&doc, x, y).is_empty());
        }
        assert!(doc.pixels().iter().all(|&p| p == 0));
    }

    #[test]
    fn all_four_channels_count() {
        // Left half opaque red, right half the same red at alpha 0x80;
        // below them, transparent pixels with different colour bytes.
        let mut doc = Document::new(4, 2, 0xFFFF_0000);
        doc.fill_rect(Rect::new(2, 0, 2, 1), 0x80FF_0000);
        doc.fill_rect(Rect::new(0, 1, 2, 1), 0x0000_0000);
        doc.fill_rect(Rect::new(2, 1, 2, 1), 0x00FF_FFFF);
        assert_eq!(flood_fill(&mut doc, 0, 0, 0xFF00_FF00), Rect::new(0, 0, 2, 1));
        assert_eq!(flood_fill(&mut doc, 0, 1, 0xFF00_00FF), Rect::new(0, 1, 2, 1));
        assert_eq!(
            doc.pixels(),
            &[0xFF00_FF00, 0xFF00_FF00, 0x80FF_0000, 0x80FF_0000, 0xFF00_00FF, 0xFF00_00FF, 0x00FF_FFFF, 0x00FF_FFFF]
        );
    }

    #[test]
    fn replace_color_matches_per_pixel() {
        let mut rng = Rng::new(13);
        for _ in 0..500 {
            let doc = random_doc(&mut rng);
            let from = doc.get(rng.range(0, doc.width() as i32), 0).unwrap();
            let to = rng.next_u64() as u32;

            let mut want = Mask::new(doc.bounds());
            for y in 0..doc.height() as i32 {
                for x in 0..doc.width() as i32 {
                    if doc.get(x, y) == Some(from) {
                        want.pixel(x, y);
                    }
                }
            }
            let mut got = Mask::new(doc.bounds());
            assert_eq!(color_region(&doc, from, &mut got), want.extent());
            assert_eq!(got, want);

            let mut replaced = doc.clone();
            assert_eq!(replace_color(&mut replaced, from, to), want.extent());
            for (i, (&a, &b)) in doc.pixels().iter().zip(replaced.pixels()).enumerate() {
                assert_eq!(b, if a == from { to } else { a }, "pixel {i}");
            }
            let mut same = doc.clone();
            same.take_dirty();
            assert!(replace_color(&mut same, from, from).is_empty());
            assert!(same.take_dirty().is_empty());
        }
    }

    /// A perfect maze of 1-pixel corridors (`n` cells a side, walls
    /// between): each cell opens north or east at random, the binary-tree
    /// construction, so every corridor is reachable from every other.
    fn maze(n: u32, seed: u64) -> Document {
        let side = 2 * n + 1;
        let (wall, floor) = (0xFF00_0000, 0xFFFF_FFFF);
        let mut doc = Document::new(side, side, wall);
        let mut rng = Rng::new(seed);
        for j in 0..n as i32 {
            for i in 0..n as i32 {
                let (x, y) = (2 * i + 1, 2 * j + 1);
                doc.put(x, y, floor);
                let north = if j == 0 {
                    false
                } else if i == n as i32 - 1 {
                    true
                } else {
                    rng.range(0, 2) == 0
                };
                if north {
                    doc.put(x, y - 1, floor);
                } else if i < n as i32 - 1 {
                    doc.put(x + 1, y, floor);
                }
            }
        }
        doc
    }

    /// Run with `cargo test --release -p paint-core fill_timings -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn fill_timings() {
        let time = |name: &str, doc: &mut Document, x: i32, y: i32| {
            let t = Instant::now();
            let mask = flood_mask(doc, x, y);
            let t_mask = t.elapsed();
            let t = Instant::now();
            let r = flood_fill(doc, x, y, 0xFF12_3456);
            let t_fill = t.elapsed();
            let t = Instant::now();
            replace_color(doc, 0xFF12_3456, 0xFF65_4321);
            let t_replace = t.elapsed();
            println!(
                "{name}: {} px filled in {r:?}; flood_fill {:.1} ms, flood_mask {:.1} ms, replace_color {:.1} ms",
                mask.count(),
                t_fill.as_secs_f64() * 1e3,
                t_mask.as_secs_f64() * 1e3,
                t_replace.as_secs_f64() * 1e3
            );
        };
        let mut uniform = Document::new(10_000, 10_000, 0xFFFF_FFFF);
        time("uniform 10000x10000", &mut uniform, 5000, 5000);
        drop(uniform);
        let mut m = maze(4999, 1);
        time("maze 9999x9999", &mut m, 1, 1);
    }
}
