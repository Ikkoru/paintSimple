//! Colour reduction for the indexed saves (BMP at 1, 4 and 8 bits, GIF),
//! and the exact palette of a PNG saved with at most 256 colours.
//!
//! An image with no more distinct colours than the palette holds keeps
//! every colour exactly. Otherwise the colours are reduced as jspaint
//! reduces them for its BMP saves, by UPNG.js's `UPNG.quantize`: a k-d tree
//! whose leaf with the largest spread is split, again and again, by the
//! plane through the leaf's mean across its principal axis (found by
//! power iteration on the leaf's scatter matrix), until there are as many
//! leaves as palette entries. Each leaf's mean colour is a palette entry
//! and each pixel takes the nearest leaf. Colours are points in RGBA space
//! with every channel scaled to 0..1, so alpha counts as much as a colour
//! channel.
//!
//! Ported from UPNG.js (jspaint's `lib/UPNG.js`, by Photopea, MIT): see
//! THIRD-PARTY-NOTICES.md. One change: UPNG starts each power iteration
//! from a random vector, which makes its palettes differ between runs;
//! here the start is fixed, so the same image always gives the same file.
//! `tools/jspaint-oracle/quantize.js` runs UPNG.js with that start vector
//! in place of `Math.random`, and the tests pin its output.

use std::collections::HashMap;

/// A palette and one index into it per pixel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Quantized {
    /// `0xAARRGGBB`, the most used first. Never empty for a non-empty
    /// image, never longer than the `max_colors` asked for.
    pub palette: Vec<u32>,
    /// One per pixel, in the pixels' order.
    pub indices: Vec<u8>,
}

/// Reduces `pixels` (`0xAARRGGBB`) to at most `max_colors` colours, 1 to
/// 256: exactly when they hold that few, else through UPNG's k-d tree.
pub fn quantize(pixels: &[u32], max_colors: usize) -> Quantized {
    assert!((1..=256).contains(&max_colors), "a palette holds 1 to 256 colours, not {max_colors}");
    exact(pixels, max_colors).unwrap_or_else(|| upng(pixels, max_colors))
}

/// The image's own colours as a palette, the most used first (ties in
/// order of first appearance), or `None` when it has more than
/// `max_colors`.
pub fn exact(pixels: &[u32], max_colors: usize) -> Option<Quantized> {
    // Colour -> (count, first index); `last` skips the lookup inside runs,
    // which drawings are mostly made of.
    let mut seen: HashMap<u32, (usize, usize)> = HashMap::new();
    let mut last: Option<(u32, usize)> = None;
    let mut run = 0usize;
    let flush = |seen: &mut HashMap<u32, (usize, usize)>, last: Option<(u32, usize)>, run: usize| {
        if let Some((c, first)) = last {
            seen.entry(c).or_insert((0, first)).0 += run;
        }
    };
    for (i, &p) in pixels.iter().enumerate() {
        if last.is_some_and(|(c, _)| c == p) {
            run += 1;
            continue;
        }
        flush(&mut seen, last, run);
        if seen.len() > max_colors {
            return None;
        }
        last = Some((p, i));
        run = 1;
    }
    flush(&mut seen, last, run);
    if seen.len() > max_colors {
        return None;
    }
    let mut colours: Vec<(u32, usize, usize)> = seen.into_iter().map(|(c, (n, first))| (c, n, first)).collect();
    colours.sort_by(|a, b| b.1.cmp(&a.1).then(a.2.cmp(&b.2)));
    let palette: Vec<u32> = colours.iter().map(|c| c.0).collect();
    let index: HashMap<u32, u8> = palette.iter().enumerate().map(|(i, &c)| (c, i as u8)).collect();
    let mut indices = Vec::with_capacity(pixels.len());
    let mut cache = (0u32, 0u8);
    for (i, &p) in pixels.iter().enumerate() {
        if i == 0 || p != cache.0 {
            cache = (p, index[&p]);
        }
        indices.push(cache.1);
    }
    Some(Quantized { palette, indices })
}

/// UPNG's start vector for the power iteration, fixed in place of
/// `Math.random()`. Positive in every channel, so never orthogonal to the
/// usual principal axis of colour data (brightness).
const START: [f64; 4] = [0.5, 0.6, 0.7, 0.8];

/// UPNG.quantize's stopping spread: a leaf whose principal-axis spread is
/// below this is never split.
const MIN_SPREAD: f64 = 0.0001;

/// Above this many bytes of RGBA, UPNG maps each pixel by walking down
/// the tree's planes instead of the exact nearest-leaf search.
const PRECISE_BELOW_BYTES: usize = 20_000_000;

/// Sums over a leaf's pixels: `r` the 4x4 second moments, `m` the first
/// moments, `n` the pixel count.
#[derive(Clone, Copy)]
struct Stats {
    r: [f64; 16],
    m: [f64; 4],
    n: usize,
}

/// What a leaf's stats imply: mean `q`, principal axis `e`, spread `l`
/// along it, and the splitting plane's offset (`emq` for 0..1 channels,
/// `emq255` for 0..255 ones).
#[derive(Clone, Copy)]
struct Est {
    q: [f64; 4],
    e: [f64; 4],
    l: f64,
    emq255: f64,
    emq: f64,
}

struct Node {
    /// The leaf's pixels are `nimg[i0..i1]`.
    i0: usize,
    i1: usize,
    bst: Stats,
    est: Est,
    children: Option<(usize, usize)>,
    ind: usize,
}

fn channels(p: u32) -> [u8; 4] {
    [(p >> 16) as u8, (p >> 8) as u8, p as u8, (p >> 24) as u8]
}

fn unit(c: [u8; 4]) -> [f64; 4] {
    // UPNG multiplies by the reciprocal rather than dividing; the last
    // bits differ, and the tree's splits depend on them.
    let k = 1.0 / 255.0;
    [f64::from(c[0]) * k, f64::from(c[1]) * k, f64::from(c[2]) * k, f64::from(c[3]) * k]
}

fn stats(nimg: &[[u8; 4]], i0: usize, i1: usize) -> Stats {
    let mut r = [0.0; 16];
    let mut m = [0.0; 4];
    for &px in &nimg[i0..i1] {
        let [cr, cg, cb, ca] = unit(px);
        m[0] += cr;
        m[1] += cg;
        m[2] += cb;
        m[3] += ca;
        r[0] += cr * cr;
        r[1] += cr * cg;
        r[2] += cr * cb;
        r[3] += cr * ca;
        r[5] += cg * cg;
        r[6] += cg * cb;
        r[7] += cg * ca;
        r[10] += cb * cb;
        r[11] += cb * ca;
        r[15] += ca * ca;
    }
    r[4] = r[1];
    r[8] = r[2];
    r[9] = r[6];
    r[12] = r[3];
    r[13] = r[7];
    r[14] = r[11];
    Stats { r, m, n: i1 - i0 }
}

fn mult_vec(m: &[f64; 16], v: [f64; 4]) -> [f64; 4] {
    [
        m[0] * v[0] + m[1] * v[1] + m[2] * v[2] + m[3] * v[3],
        m[4] * v[0] + m[5] * v[1] + m[6] * v[2] + m[7] * v[3],
        m[8] * v[0] + m[9] * v[1] + m[10] * v[2] + m[11] * v[3],
        m[12] * v[0] + m[13] * v[1] + m[14] * v[2] + m[15] * v[3],
    ]
}

fn dot(x: [f64; 4], y: [f64; 4]) -> f64 {
    x[0] * y[0] + x[1] * y[1] + x[2] * y[2] + x[3] * y[3]
}

fn scale(a: f64, y: [f64; 4]) -> [f64; 4] {
    [a * y[0], a * y[1], a * y[2], a * y[3]]
}

fn estats(s: &Stats) -> Est {
    let (r, m) = (&s.r, &s.m);
    let i_n = if s.n == 0 { 0.0 } else { 1.0 / s.n as f64 };
    let mut a = [0.0; 16];
    for i in 0..4 {
        for j in 0..4 {
            a[i * 4 + j] = r[i * 4 + j] - m[i] * m[j] * i_n;
        }
    }
    let mut b = START;
    let (mut mi, mut tmi);
    mi = 0.0;
    if s.n != 0 {
        for i in 0..16 {
            b = mult_vec(&a, b);
            tmi = dot(b, b).sqrt();
            b = scale(1.0 / tmi, b);
            if i != 0 && (tmi - mi).abs() < 1e-9 {
                break;
            }
            mi = tmi;
        }
    }
    let q = [m[0] * i_n, m[1] * i_n, m[2] * i_n, m[3] * i_n];
    Est { q, e: b, l: mi, emq255: dot(scale(255.0, q), b), emq: dot(b, q) }
}

/// Partitions `nimg[i0..i1]` by the plane `e . c = emq` (channels 0..255)
/// and returns where the second part starts. A faithful port of UPNG's
/// `splitPixels`, scans past the range included: where it reads outside
/// the array, JavaScript reads `undefined` and every comparison is false,
/// which `side` reproduces with `None`.
fn split_pixels(nimg: &mut [[u8; 4]], i0: usize, i1: usize, e: [f64; 4], emq: f64) -> i64 {
    let side = |nimg: &[[u8; 4]], i: i64| -> Option<f64> {
        let p = nimg.get(usize::try_from(i).ok()?)?;
        Some(f64::from(p[0]) * e[0] + f64::from(p[1]) * e[1] + f64::from(p[2]) * e[2] + f64::from(p[3]) * e[3])
    };
    let mut i0 = i0 as i64;
    let mut i1 = i1 as i64 - 1;
    while i0 < i1 {
        while side(nimg, i0).is_some_and(|d| d <= emq) {
            i0 += 1;
        }
        while side(nimg, i1).is_some_and(|d| d > emq) {
            i1 -= 1;
        }
        if i0 >= i1 {
            break;
        }
        nimg.swap(i0 as usize, i1 as usize);
        i0 += 1;
        i1 -= 1;
    }
    while side(nimg, i0).is_some_and(|d| d > emq) {
        i0 -= 1;
    }
    i0 + 1
}

fn node(i0: usize, i1: usize, bst: Stats) -> Node {
    Node { i0, i1, bst, est: estats(&bst), children: None, ind: 0 }
}

/// The tree's nodes (root first) and its leaves, most pixels first.
fn kd_tree(nimg: &mut [[u8; 4]], ps: usize) -> (Vec<Node>, Vec<usize>) {
    let mut nodes = vec![node(0, nimg.len(), stats(nimg, 0, nimg.len()))];
    let mut leafs = vec![0usize];
    while leafs.len() < ps {
        let (mut max_l, mut mi) = (0.0, 0);
        for (i, &leaf) in leafs.iter().enumerate() {
            if nodes[leaf].est.l > max_l {
                max_l = nodes[leaf].est.l;
                mi = i;
            }
        }
        if max_l < MIN_SPREAD {
            break;
        }
        let at = leafs[mi];
        let (i0, i1) = (nodes[at].i0, nodes[at].i1);
        let s0 = split_pixels(nimg, i0, i1, nodes[at].est.e, nodes[at].est.emq255);
        if i0 as i64 >= s0 || i1 as i64 <= s0 {
            nodes[at].est.l = 0.0;
            continue;
        }
        let s0 = s0 as usize;
        let lb = stats(nimg, i0, s0);
        let pb = nodes[at].bst;
        let mut rb = Stats { r: [0.0; 16], m: [0.0; 4], n: pb.n - lb.n };
        for i in 0..16 {
            rb.r[i] = pb.r[i] - lb.r[i];
        }
        for i in 0..4 {
            rb.m[i] = pb.m[i] - lb.m[i];
        }
        let (ln, rn) = (nodes.len(), nodes.len() + 1);
        nodes.push(node(i0, s0, lb));
        nodes.push(node(s0, i1, rb));
        nodes[at].children = Some((ln, rn));
        leafs[mi] = ln;
        leafs.push(rn);
    }
    // A stable sort, as JavaScript's is.
    leafs.sort_by(|&a, &b| nodes[b].bst.n.cmp(&nodes[a].bst.n));
    for (i, &leaf) in leafs.iter().enumerate() {
        nodes[leaf].ind = i;
    }
    (nodes, leafs)
}

fn plane_dst(est: &Est, c: [f64; 4]) -> f64 {
    let e = est.e;
    e[0] * c[0] + e[1] * c[1] + e[2] * c[2] + e[3] * c[3] - est.emq
}

fn dist(q: [f64; 4], c: [f64; 4]) -> f64 {
    let d = [c[0] - q[0], c[1] - q[1], c[2] - q[2], c[3] - q[3]];
    d[0] * d[0] + d[1] * d[1] + d[2] * d[2] + d[3] * d[3]
}

/// The leaf nearest `c` and its squared distance: descends to the side of
/// each plane `c` is on, and visits the other side only when the plane is
/// nearer than the best leaf found.
fn nearest(nodes: &[Node], at: usize, c: [f64; 4]) -> (usize, f64) {
    let nd = &nodes[at];
    let Some((left, right)) = nd.children else {
        return (at, dist(nd.est.q, c));
    };
    let pd = plane_dst(&nd.est, c);
    let (first, second) = if pd > 0.0 { (right, left) } else { (left, right) };
    let ln = nearest(nodes, first, c);
    if ln.1 <= pd * pd {
        return ln;
    }
    let rn = nearest(nodes, second, c);
    if rn.1 < ln.1 { rn } else { ln }
}

fn upng(pixels: &[u32], ps: usize) -> Quantized {
    let mut nimg: Vec<[u8; 4]> = pixels.iter().map(|&p| channels(p)).collect();
    let (nodes, leafs) = kd_tree(&mut nimg, ps);
    let precise = pixels.len() * 4 < PRECISE_BELOW_BYTES;
    let mut indices = Vec::with_capacity(pixels.len());
    let mut cache: Option<(u32, u8)> = None;
    for &p in pixels {
        if let Some((cp, ci)) = cache
            && cp == p
        {
            indices.push(ci);
            continue;
        }
        let c = unit(channels(p));
        let leaf = if precise {
            nearest(&nodes, 0, c).0
        } else {
            let mut at = 0;
            while let Some((left, right)) = nodes[at].children {
                at = if plane_dst(&nodes[at].est, c) <= 0.0 { left } else { right };
            }
            at
        };
        let ind = nodes[leaf].ind as u8;
        cache = Some((p, ind));
        indices.push(ind);
    }
    let palette = leafs
        .iter()
        .map(|&leaf| {
            let q = nodes[leaf].est.q;
            let ch = |v: f64| (255.0 * v).round() as u32;
            (ch(q[3]) << 24) | (ch(q[0]) << 16) | (ch(q[1]) << 8) | ch(q[2])
        })
        .collect();
    Quantized { palette, indices }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A smooth field with thousands of colours, translucent in a band, so
    /// the k-d tree path runs.
    fn field(w: u32, h: u32) -> Vec<u32> {
        let mut out = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let r = x * 255 / (w - 1);
                let g = y * 255 / (h - 1);
                let b = (x * 7 + y * 13) % 256;
                let a = if (y / 8) % 4 == 3 { 128 + (x % 64) } else { 255 };
                out.push((a << 24) | (r << 16) | (g << 8) | b);
            }
        }
        out
    }

    /// FNV-1a over the palette's and the indices' bytes, the digest
    /// `tools/jspaint-oracle/quantize.js` prints.
    fn digest(q: &Quantized) -> u32 {
        let mut h: u32 = 0x811c_9dc5;
        let mut eat = |b: u8| {
            h ^= u32::from(b);
            h = h.wrapping_mul(0x0100_0193);
        };
        for &c in &q.palette {
            // UPNG's RGBA byte order.
            for b in [(c >> 16) as u8, (c >> 8) as u8, c as u8, (c >> 24) as u8] {
                eat(b);
            }
        }
        for &i in &q.indices {
            eat(i);
        }
        h
    }

    #[test]
    fn few_colours_are_kept_exactly() {
        let px = [0xFFFF_0000, 0xFF00_FF00, 0xFFFF_0000, 0x0000_0000, 0xFFFF_0000, 0xFF00_FF00];
        let q = quantize(&px, 4);
        assert_eq!(q.palette, vec![0xFFFF_0000, 0xFF00_FF00, 0x0000_0000]);
        assert_eq!(q.indices, vec![0, 1, 0, 2, 0, 1]);
        // Colours one step apart, which UPNG's tree would merge.
        let px = [0xFF00_0000, 0xFF00_0001];
        let q = quantize(&px, 2);
        assert_eq!(q.palette, vec![0xFF00_0000, 0xFF00_0001]);
        assert!(exact(&field(40, 40), 256).is_none());
    }

    #[test]
    fn many_colours_reduce_to_the_palette_size_and_map_to_the_nearest_leaf() {
        let px = field(97, 61);
        for ps in [2, 16, 256] {
            let q = quantize(&px, ps);
            assert_eq!(q.palette.len(), ps);
            assert_eq!(q.indices.len(), px.len());
            // Each pixel's entry is the nearest one (palette entries are
            // the leaves' means rounded to bytes, hence the slack).
            let unit_of = |c: u32| unit(channels(c));
            for (&p, &i) in px.iter().zip(&q.indices) {
                let c = unit_of(p);
                let chosen = dist(unit_of(q.palette[i as usize]), c);
                let best = q.palette.iter().map(|&e| dist(unit_of(e), c)).fold(f64::MAX, f64::min);
                assert!(chosen.sqrt() <= best.sqrt() + 2.0 / 255.0, "pixel {p:08x}: {chosen} > {best}");
            }
        }
    }

    #[test]
    fn same_image_same_result() {
        let px = field(50, 50);
        assert_eq!(quantize(&px, 16), quantize(&px, 16));
    }

    /// UPNG.js's own output for the same images and start vector, from
    /// `tools/jspaint-oracle/quantize.js`.
    #[test]
    fn matches_upng_js() {
        for (w, h, ps, want) in [
            (97, 61, 2, 0x9bcb_48ca_u32),
            (97, 61, 16, 0xec70_ac14),
            (97, 61, 256, 0x4b88_1d21),
            (300, 200, 256, 0xd950_c637),
        ] {
            let q = upng(&field(w, h), ps);
            assert_eq!(
                digest(&q),
                want,
                "{w}x{h} to {ps} colours: palette {:08x?}",
                &q.palette[..q.palette.len().min(8)]
            );
        }
    }
}
