//! Median, 95th percentile (nearest rank), minimum, maximum and mean.

pub struct Summary {
    pub n: usize,
    pub median: f64,
    pub p95: f64,
    pub min: f64,
    pub max: f64,
    pub mean: f64,
}

pub fn summarize(xs: &[f64]) -> Option<Summary> {
    if xs.is_empty() {
        return None;
    }
    let mut v = xs.to_vec();
    v.sort_by(f64::total_cmp);
    let n = v.len();
    let median = if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2.0 };
    let rank = ((0.95 * n as f64).ceil() as usize).clamp(1, n);
    Some(Summary { n, median, p95: v[rank - 1], min: v[0], max: v[n - 1], mean: v.iter().sum::<f64>() / n as f64 })
}

impl Summary {
    pub fn line(&self) -> String {
        format!(
            "median {:7.2}  p95 {:7.2}  min {:7.2}  max {:7.2}  mean {:7.2} ms  (n={})",
            self.median, self.p95, self.min, self.max, self.mean, self.n
        )
    }
}

/// The summary line, or a note that nothing was measured.
pub fn line(xs: &[f64]) -> String {
    summarize(xs).map_or_else(|| "no successful runs".to_string(), |s| s.line())
}
