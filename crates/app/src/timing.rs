//! Start-up milestones in milliseconds since this process was created,
//! appended as one line to the `--timing-log` file when the program
//! exits.

use std::io::Write;
use std::path::Path;
use std::sync::Mutex;

use windows::Win32::Foundation::FILETIME;
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::System::SystemInformation::GetSystemTimePreciseAsFileTime;
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

static MARKS: Mutex<Vec<(&'static str, f64)>> = Mutex::new(Vec::new());

fn ticks(f: FILETIME) -> u64 {
    ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64
}

/// Milliseconds since process creation (100 ns resolution).
pub fn elapsed_ms() -> f64 {
    let (mut c, mut e, mut k, mut u) = Default::default();
    // SAFETY: the pseudo-handle is always valid and the out-pointers are
    // live locals.
    let now = unsafe {
        let _ = GetProcessTimes(GetCurrentProcess(), &mut c, &mut e, &mut k, &mut u);
        GetSystemTimePreciseAsFileTime()
    };
    ticks(now).saturating_sub(ticks(c)) as f64 / 10_000.0
}

pub fn mark(name: &'static str) {
    let t = elapsed_ms();
    MARKS.lock().unwrap().push((name, t));
}

/// Waits for the next DWM composition, then marks `name`. Blocks the
/// calling thread for up to a refresh period, so only timing runs call it.
pub fn mark_after_composition(name: &'static str) {
    // SAFETY: no arguments; returns after the next composition.
    let _ = unsafe { DwmFlush() };
    mark(name);
}

/// Appends every mark to `log` as one line of `name=ms` pairs.
pub fn write_log(log: &Path, presenter: &str) {
    let marks = MARKS.lock().unwrap();
    let line = marks.iter().map(|(n, t)| format!("{n}={t:.2}")).collect::<Vec<_>>().join(" ");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(log) {
        let _ = writeln!(f, "presenter={presenter} {line}");
    }
}
