//! QueryPerformanceCounter time. Desktop Duplication's
//! `LastPresentTime` is a QPC value, so frame times and our own
//! timestamps subtract directly.

use std::sync::OnceLock;
use std::time::Duration;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

pub fn now() -> i64 {
    let mut t = 0i64;
    // SAFETY: writes one i64 into a valid local; QPC cannot fail on any
    // Windows this program runs on.
    let _ = unsafe { QueryPerformanceCounter(&mut t) };
    t
}

pub fn freq() -> i64 {
    static F: OnceLock<i64> = OnceLock::new();
    *F.get_or_init(|| {
        let mut f = 0i64;
        // SAFETY: writes one i64 into a valid local.
        let _ = unsafe { QueryPerformanceFrequency(&mut f) };
        f.max(1)
    })
}

pub fn to_ms(ticks: i64) -> f64 {
    ticks as f64 * 1000.0 / freq() as f64
}

pub fn from_ms(ms: f64) -> i64 {
    (ms * freq() as f64 / 1000.0) as i64
}

/// Waits until the QPC value `deadline`: sleeps while more than 2 ms
/// remain (the process runs with a 1 ms timer period), then spins.
pub fn wait_until(deadline: i64) {
    loop {
        let left = to_ms(deadline - now());
        if left <= 0.0 {
            return;
        }
        if left > 2.0 {
            std::thread::sleep(Duration::from_secs_f64((left - 1.5) / 1000.0));
        } else {
            std::hint::spin_loop();
        }
    }
}

pub fn sleep_ms(ms: f64) {
    wait_until(now() + from_ms(ms));
}

/// xorshift64*: enough randomness to spread runs over the refresh phase.
pub struct Rng(u64);

impl Rng {
    pub fn seeded() -> Self {
        Self((now() as u64) | 1)
    }

    /// Uniform in [0, 1).
    pub fn unit(&mut self) -> f64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        let x = self.0.wrapping_mul(0x2545_F491_4F6C_DD1D);
        (x >> 11) as f64 / (1u64 << 53) as f64
    }
}
