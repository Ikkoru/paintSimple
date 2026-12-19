//! Whole-image passes split into bands of rows, one band per thread.
//!
//! A pass over a large picture (a quarter turn, a stretch, Invert Colors)
//! is bound by memory bandwidth, which one core does not reach: on the
//! largest pictures the editor takes, a few threads finish it several
//! times sooner. Each band is a disjoint `&mut` slice of the output, so
//! the split needs no `unsafe`.

use std::num::NonZeroUsize;
use std::thread;

/// Below this many elements a pass runs on the calling thread: starting
/// threads costs more than they save on a small image.
const MIN_PARALLEL: usize = 1 << 18;

/// At most this many threads: past it the passes here gain nothing, as
/// memory bandwidth is spent.
const MAX_THREADS: usize = 8;

/// How many bands to cut `rows` rows of `elems` elements into.
fn bands(elems: usize, rows: usize) -> usize {
    if elems < MIN_PARALLEL {
        return 1;
    }
    thread::available_parallelism().map_or(1, NonZeroUsize::get).clamp(1, MAX_THREADS).min(rows.max(1))
}

/// Calls `f(first_row, band)` for consecutive bands of whole rows of
/// `out`, rows of `row_len` elements; on a large `out` the bands run in
/// parallel. Returns when every band is done.
pub(crate) fn rows<T: Send>(out: &mut [T], row_len: usize, f: impl Fn(usize, &mut [T]) + Sync) {
    rows_costing(out, row_len, 0, f);
}

/// [`rows`] for a pass that reads `reads` elements, which counts where
/// they are more than it writes: shrinking a large picture pays for
/// threads however small the result.
pub(crate) fn rows_costing<T: Send>(out: &mut [T], row_len: usize, reads: usize, f: impl Fn(usize, &mut [T]) + Sync) {
    assert!(row_len > 0 && out.len().is_multiple_of(row_len), "whole rows");
    let rows = out.len() / row_len;
    let n = bands(out.len().max(reads), rows);
    if n <= 1 {
        f(0, out);
        return;
    }
    let band = rows.div_ceil(n);
    thread::scope(|s| {
        let f = &f;
        for (i, chunk) in out.chunks_mut(band * row_len).enumerate() {
            s.spawn(move || f(i * band, chunk));
        }
    });
}

/// [`rows`] over two outputs with the same rows, `a` with `a_len` and `b`
/// with `b_len` elements a row, cut at the same rows.
pub(crate) fn rows2<A: Send, B: Send>(
    a: &mut [A],
    a_len: usize,
    b: &mut [B],
    b_len: usize,
    f: impl Fn(usize, &mut [A], &mut [B]) + Sync,
) {
    rows2_costing(a, a_len, b, b_len, 0, f);
}

/// [`rows2`] for a pass that reads `reads` elements, as [`rows_costing`].
pub(crate) fn rows2_costing<A: Send, B: Send>(
    a: &mut [A],
    a_len: usize,
    b: &mut [B],
    b_len: usize,
    reads: usize,
    f: impl Fn(usize, &mut [A], &mut [B]) + Sync,
) {
    assert!(a_len > 0 && b_len > 0 && a.len().is_multiple_of(a_len), "whole rows");
    let rows = a.len() / a_len;
    assert_eq!(b.len(), rows * b_len, "the same rows");
    let n = bands(a.len().max(reads), rows);
    if n <= 1 {
        f(0, a, b);
        return;
    }
    let band = rows.div_ceil(n);
    thread::scope(|s| {
        let f = &f;
        for (i, (ca, cb)) in a.chunks_mut(band * a_len).zip(b.chunks_mut(band * b_len)).enumerate() {
            s.spawn(move || f(i * band, ca, cb));
        }
    });
}

/// `items` mapped through `f`, in order. `item_elems` is about how many
/// elements one item reads, which decides whether threads pay; the items
/// are cut into consecutive runs, one per thread.
pub(crate) fn map<T: Send, U: Send>(items: Vec<T>, item_elems: usize, f: impl Fn(T) -> U + Sync) -> Vec<U> {
    let n = bands(items.len().saturating_mul(item_elems), items.len());
    if n <= 1 {
        return items.into_iter().map(f).collect();
    }
    let per = items.len().div_ceil(n);
    let mut runs = Vec::with_capacity(n);
    let mut items = items.into_iter();
    loop {
        let run: Vec<T> = items.by_ref().take(per).collect();
        if run.is_empty() {
            break;
        }
        runs.push(run);
    }
    thread::scope(|s| {
        let f = &f;
        let handles: Vec<_> =
            runs.into_iter().map(|run| s.spawn(move || run.into_iter().map(f).collect::<Vec<U>>())).collect();
        // A panic in `f` goes on in the caller, as it would without threads.
        handles.into_iter().flat_map(|h| h.join().unwrap_or_else(|e| std::panic::resume_unwind(e))).collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_row_is_visited_once_with_its_index() {
        for (w, h) in [(3, 5), (1000, 1000), (1, MIN_PARALLEL + 7), (MIN_PARALLEL, 1)] {
            let mut out = vec![u32::MAX; w * h];
            rows(&mut out, w, |first, band| {
                for (j, row) in band.chunks_exact_mut(w).enumerate() {
                    row.fill((first + j) as u32);
                }
            });
            assert!(out.chunks_exact(w).enumerate().all(|(y, row)| row.iter().all(|&v| v == y as u32)), "{w}x{h}");

            let (mut a, mut b) = (vec![u32::MAX; w * h], vec![u8::MAX; 2 * h]);
            rows2(&mut a, w, &mut b, 2, |first, ra, rb| {
                for (j, (row, m)) in ra.chunks_exact_mut(w).zip(rb.as_chunks_mut::<2>().0).enumerate() {
                    row.fill((first + j) as u32);
                    m.fill(((first + j) % 251) as u8);
                }
            });
            assert!(a.chunks_exact(w).enumerate().all(|(y, row)| row.iter().all(|&v| v == y as u32)));
            assert!(b.as_chunks::<2>().0.iter().enumerate().all(|(y, m)| m.iter().all(|&v| v == (y % 251) as u8)));
        }
    }

    #[test]
    fn map_keeps_the_order() {
        for (n, elems) in [(5, 1), (1000, MIN_PARALLEL), (7, MIN_PARALLEL), (3 * MAX_THREADS + 1, MIN_PARALLEL)] {
            let got = map((0..n).collect(), elems, |i: usize| i * 3);
            assert_eq!(got, (0..n).map(|i| i * 3).collect::<Vec<_>>(), "{n} items");
        }
    }
}
