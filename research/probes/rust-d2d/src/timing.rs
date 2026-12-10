//! Shared by the probes: milliseconds since this process was created, and
//! appending a result line to the file named by PROBE_OUT.
use std::io::Write;
use std::mem::zeroed;
use windows_sys::Win32::Foundation::FILETIME;
use windows_sys::Win32::Graphics::Dwm::DwmFlush;
use windows_sys::Win32::System::SystemInformation::GetSystemTimePreciseAsFileTime;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

fn ft(f: FILETIME) -> u64 {
    ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64
}

pub fn elapsed_ms() -> f64 {
    unsafe {
        let (mut c, mut e, mut k, mut u): (FILETIME, FILETIME, FILETIME, FILETIME) =
            (zeroed(), zeroed(), zeroed(), zeroed());
        GetProcessTimes(GetCurrentProcess(), &mut c, &mut e, &mut k, &mut u);
        let mut now: FILETIME = zeroed();
        GetSystemTimePreciseAsFileTime(&mut now);
        (ft(now) - ft(c)) as f64 / 10_000.0
    }
}

/// Records the first-frame time, waits for the next DWM composition and
/// records again.
pub fn report_first_frame(label: &str, extra: &str) {
    let t1 = elapsed_ms();
    unsafe { DwmFlush() };
    let t2 = elapsed_ms();
    if let Ok(p) = std::env::var("PROBE_OUT") {
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(p).unwrap();
        writeln!(f, "{label} {t1:.2} {t2:.2} {extra}").unwrap();
    }
}
