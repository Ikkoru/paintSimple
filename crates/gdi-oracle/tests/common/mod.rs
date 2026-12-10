//! Helpers shared by the differential tests.

use gdi_oracle::{Rng, Vertex};

/// Runs `n` seeded cases, each returning a description of how it differs
/// from GDI or `None`. Prints the tally (seen with `--nocapture`) and
/// fails listing the first few differences.
pub fn cases(name: &str, seed: u64, n: usize, mut case: impl FnMut(&mut Rng) -> Option<String>) {
    let mut rng = Rng::new(seed);
    let mut shown = Vec::new();
    let mut bad = 0usize;
    for _ in 0..n {
        if let Some(s) = case(&mut rng) {
            bad += 1;
            if shown.len() < 5 {
                shown.push(s);
            }
        }
    }
    println!("{name}: {bad} of {n} cases differ from GDI");
    assert!(bad == 0, "{name}: {bad} of {n} cases differ from GDI, for example\n{}", shown.join("\n"));
}

/// The case count: `quick` normally, a million under `--ignored`.
pub const MILLION: usize = 1_000_000;

/// The figures of a path read back from GDI, as point lists with repeated
/// points and a closing point equal to the first dropped.
#[allow(dead_code)]
pub fn figures(v: &[Vertex]) -> Vec<Vec<(i32, i32)>> {
    let mut out: Vec<Vec<(i32, i32)>> = Vec::new();
    for q in v {
        match *q {
            Vertex::MoveTo(x, y) => out.push(vec![(x, y)]),
            Vertex::LineTo(x, y) | Vertex::LineToClose(x, y) => {
                if let Some(f) = out.last_mut() {
                    f.push((x, y));
                }
            }
            Vertex::BezierTo(..) | Vertex::BezierToClose(..) => panic!("curve in a flattened path"),
        }
    }
    out.iter().map(|f| tidy(f)).collect()
}

/// `points` without consecutive repeats or a last point back on the first.
#[allow(dead_code)]
pub fn tidy(points: &[(i32, i32)]) -> Vec<(i32, i32)> {
    let mut v: Vec<(i32, i32)> = Vec::new();
    for &p in points {
        if v.last() != Some(&p) {
            v.push(p);
        }
    }
    while v.len() > 1 && v.last() == v.first() {
        v.pop();
    }
    v
}
