//! Command-line options. Besides a file to open (later), they exist for
//! the measurement harness: window placement without activation, a fixed
//! presenter, and a timing log.

use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Presenter {
    /// GDI until the GPU swap chain is ready, then the swap chain.
    Auto,
    /// GDI only; no GPU device is created.
    Gdi,
    /// The swap chain only; nothing is drawn before it is ready.
    Flip,
}

#[derive(Clone, Debug)]
pub struct Args {
    pub presenter: Presenter,
    /// Flip presenter: present without waiting for vblank where the
    /// system allows tearing.
    pub tearing: bool,
    /// Flip presenter without tearing: the sync interval passed to
    /// `Present`. 0 (the default) hands DWM the newest frame at once,
    /// replacing one still queued, which shortened click-to-frame in
    /// research/measurements.md; 1 waits for vblank. Frames are drawn only
    /// on change and paced by the frame-latency waitable object, so 0
    /// never spins.
    pub interval: u32,
    /// Outer window rectangle in physical pixels: x, y, width, height.
    pub pos: Option<(i32, i32, i32, i32)>,
    pub noactivate: bool,
    /// Show the window without DWM's open animation, which hides a new
    /// window's first frames (start-up measurement needs them).
    pub no_transitions: bool,
    pub topmost: bool,
    pub zoom: f64,
    pub size: (u32, u32),
    pub exit_after_first_frame: bool,
    pub timing_log: Option<PathBuf>,
}

pub fn parse() -> Args {
    let mut a = Args {
        presenter: Presenter::Auto,
        tearing: false,
        interval: 0,
        pos: None,
        noactivate: false,
        no_transitions: false,
        topmost: false,
        zoom: 1.0,
        // jspaint's default canvas size.
        size: (683, 384),
        exit_after_first_frame: false,
        timing_log: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--presenter" => {
                a.presenter = match it.next().as_deref() {
                    Some("gdi") => Presenter::Gdi,
                    Some("flip") => Presenter::Flip,
                    _ => Presenter::Auto,
                }
            }
            "--tearing" => a.tearing = true,
            "--interval" => a.interval = it.next().and_then(|s| s.parse().ok()).unwrap_or(0).min(1),
            "--noactivate" => a.noactivate = true,
            "--no-transitions" => a.no_transitions = true,
            "--topmost" => a.topmost = true,
            "--exit-after-first-frame" => a.exit_after_first_frame = true,
            "--pos" => {
                let v: Vec<i32> =
                    it.next().unwrap_or_default().split(',').filter_map(|s| s.trim().parse().ok()).collect();
                if let [x, y, w, h] = v[..] {
                    a.pos = Some((x, y, w, h));
                }
            }
            "--zoom" => a.zoom = it.next().and_then(|s| s.parse().ok()).unwrap_or(1.0),
            "--size" => {
                let s = it.next().unwrap_or_default();
                if let Some((w, h)) = s.split_once(['x', 'X'])
                    && let (Ok(w), Ok(h)) = (w.parse(), h.parse())
                    && w > 0
                    && h > 0
                {
                    a.size = (w, h);
                }
            }
            "--timing-log" => a.timing_log = it.next().map(PathBuf::from),
            _ => {}
        }
    }
    a
}
