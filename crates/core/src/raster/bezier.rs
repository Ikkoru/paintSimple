//! Cubic Bézier flattening as GDI does it: hybrid forward differencing in
//! 28.4 fixed point, with GDI's error target of 2/3 pixel.
//!
//! Ported from the flattener in WPF's MIL (`bezier.cpp`, by way of the
//! `wpf-gpu-raster` crate's `bezier.rs`), which keeps GDI's algorithm and
//! documents GDI's own constants beside the ones WPF switched to; the
//! constants here are GDI's (see `THIRD-PARTY-NOTICES.md`). That code is:
//!
//! Copyright (c) .NET Foundation and Contributors. Licensed under the MIT
//! License: Permission is hereby granted, free of charge, to any person
//! obtaining a copy of this software and associated documentation files
//! (the "Software"), to deal in the Software without restriction,
//! including without limitation the rights to use, copy, modify, merge,
//! publish, distribute, sublicense, and/or sell copies of the Software,
//! and to permit persons to whom the Software is furnished to do so,
//! subject to the following conditions: The above copyright notice and
//! this permission notice shall be included in all copies or substantial
//! portions of the Software. THE SOFTWARE IS PROVIDED "AS IS", WITHOUT
//! WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO
//! THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
//! NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE
//! LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION
//! OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION
//! WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
//!
//! The curve is kept in the HFD basis `e0 = p0`, `e1 = p3 - p0`,
//! `e2 = 6(p1 - 2p2 + p3)`, `e3 = 6(p0 - 2p1 + p2)`, where one forward
//! step is a few additions and halving or doubling the step is a few
//! shifts; `max(|e2|, |e3|)` bounds the chord error of the current step.
//! Steps are halved while that error is above the target and doubled while
//! the parent step's error would be below it, so every emitted point lies
//! at a parameter `t = k / 2^n`. Small curves (control points within a
//! 1024-pixel box) run in 32-bit arithmetic; larger ones in 64-bit, in two
//! levels: coarse steps whose sub-curves are converted back to control
//! points (rounded to 28.4) and flattened again at the fine level. The
//! rounding at each of these stages is part of GDI's output, which is why
//! this is a port and not any flattener with the same tolerance.

use super::Fix;

/// The error target, 2/3 pixel, times 6, in the 32-bit cracker's
/// initial 18.14 format.
const TEST_MAGNITUDE_INITIAL: i32 = 6 * 0x2aa0;
/// The same in the 15.17 format of its steady state.
const TEST_MAGNITUDE_NORMAL: i32 = TEST_MAGNITUDE_INITIAL << 3;
const HFD32_INITIAL_SHIFT: i32 = 10;
const HFD32_ADDITIONAL_SHIFT: i32 = 3;
const HFD32_SHIFT: i32 = HFD32_INITIAL_SHIFT + HFD32_ADDITIONAL_SHIFT;
const HFD32_ROUND: i32 = 1 << (HFD32_SHIFT - 1);
/// Coordinates relative to the curve's box must fit in 10 integer bits
/// for the 32-bit cracker not to overflow.
const HFD32_MAX_SIZE: i64 = 0xffff_c000;

const BEZIER64_FRACTION: i32 = 28;
/// The coarse level's error target in 36.28, times 6.
const ERROR_HIGH: i64 = ((6 * (1 << 15)) >> (32 - BEZIER64_FRACTION)) << 32;
/// 2/3 pixel in 36.28, times 6.
const ERROR_LOW: i64 = 4 << 32;

/// Flattens the cubic `p` (28.4 points) and calls `emit` with every
/// vertex after `p[0]`, the last being `p[3]`.
pub fn flatten(p: [(Fix, Fix); 4], mut emit: impl FnMut(Fix, Fix)) {
    if let Some(mut b) = Bezier32::new(&p) {
        loop {
            let (x, y, more) = b.next();
            emit(x, y);
            if !more {
                return;
            }
        }
    }
    let mut b = Bezier64::new(&p);
    loop {
        let (x, y, more) = b.next();
        emit(x, y);
        if !more {
            return;
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Hfd32 {
    e0: i32,
    e1: i32,
    e2: i32,
    e3: i32,
}

impl Hfd32 {
    fn init(p1: i32, p2: i32, p3: i32, p4: i32) -> Self {
        // Change basis and convert from 28.4 to 18.14.
        Self {
            e0: p1 << HFD32_INITIAL_SHIFT,
            e1: (p4 - p1) << HFD32_INITIAL_SHIFT,
            e2: (6 * (p2 - p3 - p3 + p4)) << HFD32_INITIAL_SHIFT,
            e3: (6 * (p1 - p2 - p2 + p3)) << HFD32_INITIAL_SHIFT,
        }
    }

    fn error(&self) -> i32 {
        self.e2.abs().max(self.e3.abs())
    }

    fn parent_error_div4(&self) -> i32 {
        self.e3.abs().max((self.e2 + self.e2 - self.e3).abs())
    }

    fn value(&self) -> i32 {
        (self.e0 + HFD32_ROUND) >> HFD32_SHIFT
    }

    fn lazy_halve(&mut self, shift: i32) {
        self.e2 = (self.e2 + self.e3) >> 1;
        self.e1 = (self.e1 - (self.e2 >> shift)) >> 1;
    }

    /// From the initial 18.14 format to the steady 15.17 one, applying
    /// the shifts `lazy_halve` deferred.
    fn steady(&mut self, shift: i32) {
        self.e0 <<= HFD32_ADDITIONAL_SHIFT;
        self.e1 <<= HFD32_ADDITIONAL_SHIFT;
        let s = shift - HFD32_ADDITIONAL_SHIFT;
        if s < 0 {
            self.e2 <<= -s;
            self.e3 <<= -s;
        } else {
            self.e2 >>= s;
            self.e3 >>= s;
        }
    }

    fn halve(&mut self) {
        self.e2 = (self.e2 + self.e3) >> 3;
        self.e1 = (self.e1 - self.e2) >> 1;
        self.e3 >>= 2;
    }

    fn double(&mut self) {
        self.e1 = 2 * self.e1 + self.e2;
        self.e3 <<= 2;
        self.e2 = (self.e2 << 3) - self.e3;
    }

    fn step(&mut self) {
        self.e0 += self.e1;
        let t = self.e2;
        self.e1 += t;
        self.e2 += t - self.e3;
        self.e3 = t;
    }
}

struct Bezier32 {
    steps: i32,
    x: Hfd32,
    y: Hfd32,
    left: i32,
    top: i32,
}

impl Bezier32 {
    fn new(p: &[(Fix, Fix); 4]) -> Option<Self> {
        // Relative to the control points' own box. WPF widens this box by
        // half a pixel before the size test; GDI does not, which shows on
        // curves whose box is just under 1024 pixels.
        let left = p.iter().map(|q| q.0).min().unwrap();
        let top = p.iter().map(|q| q.1).min().unwrap();
        let mut or = 0i64;
        for q in p {
            or |= (q.0 as i64 - left as i64) | (q.1 as i64 - top as i64);
        }
        if or & HFD32_MAX_SIZE != 0 {
            return None;
        }
        let mut x = Hfd32::init(p[0].0 - left, p[1].0 - left, p[2].0 - left, p[3].0 - left);
        let mut y = Hfd32::init(p[0].1 - top, p[1].1 - top, p[2].1 - top, p[3].1 - top);
        let mut steps = 1;
        let mut shift = 0;
        while x.error() > TEST_MAGNITUDE_INITIAL << shift || y.error() > TEST_MAGNITUDE_INITIAL << shift {
            shift += 2;
            x.lazy_halve(shift);
            y.lazy_halve(shift);
            steps <<= 1;
        }
        x.steady(shift);
        y.steady(shift);
        x.step();
        y.step();
        steps -= 1;
        Some(Self { steps, x, y, left, top })
    }

    /// The next vertex, and whether more follow.
    fn next(&mut self) -> (Fix, Fix, bool) {
        let out = (self.x.value() + self.left, self.y.value() + self.top);
        if self.steps == 0 {
            return (out.0, out.1, false);
        }
        if self.x.error().max(self.y.error()) > TEST_MAGNITUDE_NORMAL {
            self.x.halve();
            self.y.halve();
            self.steps <<= 1;
        }
        while self.steps & 1 == 0
            && self.x.parent_error_div4() <= TEST_MAGNITUDE_NORMAL >> 2
            && self.y.parent_error_div4() <= TEST_MAGNITUDE_NORMAL >> 2
        {
            self.x.double();
            self.y.double();
            self.steps >>= 1;
        }
        self.steps -= 1;
        self.x.step();
        self.y.step();
        (out.0, out.1, true)
    }
}

#[derive(Clone, Copy, Default)]
struct Hfd64 {
    e0: i64,
    e1: i64,
    e2: i64,
    e3: i64,
}

impl Hfd64 {
    fn init(p1: i32, p2: i32, p3: i32, p4: i32) -> Self {
        let (p1, p2, p3, p4) = (p1 as i64, p2 as i64, p3 as i64, p4 as i64);
        // Into 36.28, with e2 and e3 times 6.
        Self {
            e0: p1 << BEZIER64_FRACTION,
            e1: (p4 - p1) << BEZIER64_FRACTION,
            e2: (3 * (p2 - p3 - p3 + p4)) << (BEZIER64_FRACTION + 1),
            e3: (3 * (p1 - p2 - p2 + p3)) << (BEZIER64_FRACTION + 1),
        }
    }

    /// Back to the four control points of the current step's sub-curve,
    /// rounded to 28.4.
    fn untransform(&self) -> [i32; 4] {
        // C's division truncates toward zero, as Rust's does.
        let e1x6 = 6 * self.e1;
        let p1 = (e1x6 - self.e2 - 2 * self.e3) / 18 + self.e0;
        let p2 = (2 * e1x6 - 2 * self.e2 - self.e3) / 18 + self.e0;
        let p3 = self.e0 + self.e1;
        let r = |v: i64| ((v + (1 << (BEZIER64_FRACTION - 1))) >> BEZIER64_FRACTION) as i32;
        [r(self.e0), r(p1), r(p2), r(p3)]
    }

    fn error(&self) -> i64 {
        self.e2.abs().max(self.e3.abs())
    }

    fn parent_error(&self) -> i64 {
        (self.e3 << 2).abs().max(((self.e2 << 3) - (self.e3 << 2)).abs())
    }

    fn value(&self) -> i32 {
        ((self.e0 + (1 << (BEZIER64_FRACTION - 1))) >> BEZIER64_FRACTION) as i32
    }

    fn halve(&mut self) {
        self.e2 = (self.e2 + self.e3) >> 3;
        self.e1 = (self.e1 - self.e2) >> 1;
        self.e3 >>= 2;
    }

    fn double(&mut self) {
        self.e1 = (self.e1 << 1) + self.e2;
        self.e3 <<= 2;
        self.e2 = (self.e2 << 3) - self.e3;
    }

    fn step(&mut self) {
        self.e0 += self.e1;
        let t = self.e2;
        self.e1 += self.e2;
        self.e2 += t - self.e3;
        self.e3 = t;
    }
}

struct Bezier64 {
    x_low: Hfd64,
    y_low: Hfd64,
    x_high: Hfd64,
    y_high: Hfd64,
    steps_high: i64,
    steps_low: i64,
}

impl Bezier64 {
    fn new(p: &[(Fix, Fix); 4]) -> Self {
        let mut b = Self {
            x_low: Hfd64::default(),
            y_low: Hfd64::default(),
            x_high: Hfd64::init(p[0].0, p[1].0, p[2].0, p[3].0),
            y_high: Hfd64::init(p[0].1, p[1].1, p[2].1, p[3].1),
            steps_high: 1,
            steps_low: 0,
        };
        while b.x_high.error() > ERROR_HIGH || b.y_high.error() > ERROR_HIGH {
            b.steps_high <<= 1;
            b.x_high.halve();
            b.y_high.halve();
        }
        b
    }

    fn next(&mut self) -> (Fix, Fix, bool) {
        if self.steps_low == 0 {
            let xs = self.x_high.untransform();
            let ys = self.y_high.untransform();
            self.x_low = Hfd64::init(xs[0], xs[1], xs[2], xs[3]);
            self.y_low = Hfd64::init(ys[0], ys[1], ys[2], ys[3]);
            self.steps_low = 1;
            while self.x_low.error() > ERROR_LOW || self.y_low.error() > ERROR_LOW {
                self.steps_low <<= 1;
                self.x_low.halve();
                self.y_low.halve();
            }
            self.steps_high -= 1;
            if self.steps_high != 0 {
                self.x_high.step();
                self.y_high.step();
                if self.x_high.error() > ERROR_HIGH || self.y_high.error() > ERROR_HIGH {
                    self.steps_high <<= 1;
                    self.x_high.halve();
                    self.y_high.halve();
                }
                while self.steps_high & 1 == 0
                    && self.x_high.parent_error() <= ERROR_HIGH
                    && self.y_high.parent_error() <= ERROR_HIGH
                {
                    self.x_high.double();
                    self.y_high.double();
                    self.steps_high >>= 1;
                }
            }
        }
        self.x_low.step();
        self.y_low.step();
        let out = (self.x_low.value(), self.y_low.value());
        self.steps_low -= 1;
        if self.steps_low == 0 && self.steps_high == 0 {
            return (out.0, out.1, false);
        }
        if self.x_low.error() > ERROR_LOW || self.y_low.error() > ERROR_LOW {
            self.steps_low <<= 1;
            self.x_low.halve();
            self.y_low.halve();
        }
        while self.steps_low & 1 == 0
            && self.x_low.parent_error() <= ERROR_LOW
            && self.y_low.parent_error() <= ERROR_LOW
        {
            self.x_low.double();
            self.y_low.double();
            self.steps_low >>= 1;
        }
        (out.0, out.1, true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pts(p: [(Fix, Fix); 4]) -> Vec<(Fix, Fix)> {
        let mut v = Vec::new();
        flatten(p, |x, y| v.push((x, y)));
        v
    }

    #[test]
    fn ends_on_the_last_control_point() {
        for p in [[(0, 0), (500, -300), (900, 800), (1600, 16)], [(7, 7), (7, 7), (7, 7), (7, 7)]] {
            assert_eq!(pts(p).last(), Some(&p[3]));
        }
    }

    #[test]
    fn a_straight_curve_stays_on_its_line() {
        let v = pts([(0, 0), (1600, 800), (3200, 1600), (4800, 2400)]);
        assert!(v.iter().all(|&(x, y)| (x - 2 * y).abs() <= 1), "{v:?}");
    }

    #[test]
    fn larger_curves_get_more_pieces() {
        let n = |s: Fix| pts([(0, 0), (0, -s), (s, -s), (s, 0)]).len();
        assert!(n(160) < n(1600) && n(1600) < n(16000));
    }
}
