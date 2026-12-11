//! `psh latency`: a click on the drawing window to the first composed
//! frame that shows its result.
//!
//! Per run: a fresh image pixel is chosen and checked white in the latest
//! frame, QPC is read, `WM_LBUTTONDOWN` is posted (or, with
//! `--sendinput`, a real click is injected), and Desktop Duplication
//! frames are read until the pixel is black; the latency is that frame's
//! `LastPresentTime` minus the QPC read before the click.

use crate::args::{Args, parse_pair};
use crate::clock::{self, Rng};
use crate::dup::{self, Acquired, Duplicator};
use crate::win::{self, Hwnd};
use crate::{Res, display, stats};
use windows::Win32::System::SystemServices::MK_LBUTTON;
use windows::Win32::UI::WindowsAndMessaging::{WM_LBUTTONDOWN, WM_LBUTTONUP};

const WHITE: u32 = 0xFF_FFFF;
const BLACK: u32 = 0;

/// Reads every frame already waiting, so slot 0 holds the latest image.
pub fn drain(d: &mut Duplicator) -> Res<()> {
    for _ in 0..16 {
        if let Acquired::Timeout = d.acquire(0, 0)? {
            return Ok(());
        }
    }
    Ok(())
}

fn make_lparam(x: i32, y: i32) -> isize {
    (((y as u16 as u32) << 16) | x as u16 as u32) as isize
}

/// Moves the real pointer to (x, y) and waits until Windows reports it
/// there, so the click that follows cannot land elsewhere.
pub fn move_pointer(w: Hwnd, x: i32, y: i32) -> Res<()> {
    move_pointer_onto(x, y, |h| win::root(h) == win::root(w))
}

/// Moves the real pointer to (x, y) if the window there passes `accept`,
/// waits until it has arrived, and checks the window there again.
pub fn move_pointer_onto(x: i32, y: i32, accept: impl Fn(Hwnd) -> bool) -> Res<()> {
    let on_target = || accept(win::window_from_point(x, y));
    if !on_target() {
        return Err(format!("({x},{y}) is not on the measured window (covered?); stopped before clicking"));
    }
    win::send_mouse(x, y, win::NO_BUTTON)?;
    let deadline = clock::now() + clock::from_ms(100.0);
    while win::cursor_pos() != Some((x, y)) {
        if clock::now() > deadline {
            return Err(format!(
                "pointer did not arrive at ({x},{y}) (it is at {:?}); stopped before clicking",
                win::cursor_pos()
            ));
        }
        std::thread::yield_now();
    }
    if !on_target() {
        return Err(format!("({x},{y}) is no longer on the measured window; stopped before clicking"));
    }
    Ok(())
}

pub fn run(argv: &[String]) -> Res<()> {
    let mut a = Args::new(argv);
    let class = a.value("--class")?;
    let hwnd = a.value("--hwnd")?;
    let runs: usize = a.num("--runs", 200)?;
    let origin = a.value("--origin")?;
    let image = a.value("--image")?.map(|s| parse_pair("--image", &s)).transpose()?.unwrap_or((683, 384));
    let zoom: i32 = a.num("--zoom", 1)?;
    let area = a.value("--area")?.map(|s| parse_pair("--area", &s)).transpose()?.unwrap_or((200, 100));
    let settle_ms: f64 = a.num("--settle-ms", 50.0)?;
    let timeout_ms: f64 = a.num("--timeout-ms", 1000.0)?;
    let tol: u8 = a.num("--tol", 0)?;
    let verbose = a.flag("--verbose");
    let sendinput = a.flag("--sendinput");
    a.finish()?;
    if zoom < 1 {
        return Err("--zoom must be at least 1".into());
    }

    let w = win::resolve(hwnd.as_deref(), class.as_deref())?;
    if !win::is_visible(w) {
        return Err(format!("the window {w:#x} ({}) is not visible", win::class_name(w)));
    }
    let dpi = win::dpi_for_window(w);
    let s = ((dpi as f64 / 96.0).round() as i32).max(1);
    let (cw, ch) = win::client_size(w).ok_or("cannot read the window's client size")?;
    let pad = 4 * s;
    let (ox, oy) = match origin.as_deref() {
        // psh target keeps its image at the pad.
        None | Some("auto") if win::class_name(w) == crate::target::CLASS => (pad, pad),
        // paintSimple's `View::origin`, unscrolled: centred on an axis
        // where the image and the pad either side fit, else the pad in.
        None | Some("auto") => {
            let axis = |client: i32, image: i32| {
                if image + 2 * pad <= client { (client - image).div_euclid(2) } else { pad }
            };
            (axis(cw, image.0 * zoom), axis(ch, image.1 * zoom))
        }
        Some(o) => parse_pair("--origin", o)?,
    };
    let (aw, ah) = (area.0.min((cw - ox) / zoom), area.1.min((ch - oy) / zoom));
    if aw < 1 || ah < 1 {
        return Err(format!("no image pixels fit in the {cw}x{ch} client area from origin ({ox},{oy})"));
    }
    // Every second pixel in each direction, row by row: no pixel is
    // clicked twice and each black block stands apart from the others.
    let grid: Vec<(i32, i32)> = (0..ah).step_by(2).flat_map(|iy| (0..aw).step_by(2).map(move |ix| (ix, iy))).collect();
    let centre = |ix: i32, iy: i32| (ox + ix * zoom + zoom / 2, oy + iy * zoom + zoom / 2);
    let screen = |(cx, cy): (i32, i32)| win::client_to_screen(w, cx, cy).ok_or("the window has gone");
    let (x0, y0) = screen(centre(0, 0))?;
    let (x1, y1) = screen(centre(aw - 1, ah - 1))?;
    let outputs = dup::list_outputs()?;
    let oi = dup::output_at(&outputs, x0, y0)
        .filter(|&i| outputs[i].rect.contains(x1, y1))
        .ok_or("the measured area does not lie inside one monitor")?;
    let out = outputs[oi].clone();
    let hz = display::refresh_hz(&out.name);
    let period_ms = hz.map(|h| 1000.0 / h);
    let mut d = Duplicator::new(&out, 1)?;
    let first_deadline = clock::now() + clock::from_ms(3000.0);
    while !d.has_image() && clock::now() < first_deadline {
        d.acquire(500, 0)?;
    }
    if !d.has_image() {
        return Err(format!("no frame from Desktop Duplication of {} within 3 s", out.name));
    }

    println!(
        "psh latency: window {w:#x} class {} (pid {}), dpi {dpi} -> ui scale {s}, origin ({ox},{oy}), zoom {zoom}, area {aw}x{ah}{} ({} fresh pixels)",
        win::class_name(w),
        win::window_pid(w),
        if (aw, ah) != area {
            format!(" (asked {}x{}, clipped to the client area)", area.0, area.1)
        } else {
            String::new()
        },
        grid.len()
    );
    println!(
        "  monitor {} {} rotation {}, refresh {}",
        out.name,
        out.rect,
        out.rotation.name(),
        match (hz, period_ms) {
            (Some(h), Some(p)) => format!("{h:.3} Hz (period {p:.3} ms)"),
            _ => "unknown".to_string(),
        }
    );
    println!(
        "  input: {}; detection: first Desktop Duplication frame with {BLACK:06X} (tolerance {tol}) at the pixel; settle {settle_ms} ms + up to one refresh period",
        if sendinput {
            "SendInput absolute move, then left button down/up (real pointer)"
        } else {
            "PostMessageW WM_LBUTTONDOWN / WM_LBUTTONUP"
        }
    );
    if grid.len() < runs {
        println!("  note: only {} fresh pixels for {runs} runs; stopping when they run out", grid.len());
    }

    let restore = if sendinput { win::cursor_pos() } else { None };
    let session_start = clock::now();
    let mut rng = Rng::seeded();
    let mut lat: Vec<f64> = Vec::new();
    let mut misses: Vec<(usize, u32)> = Vec::new();
    let mut merged = 0;
    let mut early = 0;
    let mut skipped: Vec<((i32, i32), u32)> = Vec::new();
    let mut already_black = 0;
    let mut grid_iter = grid.into_iter();
    let mut done = 0;
    let result: Res<()> = (|| {
        while done < runs {
            let Some((ix, iy)) = grid_iter.next() else {
                println!("  ran out of fresh pixels after {done} runs");
                break;
            };
            let (cx, cy) = centre(ix, iy);
            let (px, py) = screen((cx, cy))?;
            drain(&mut d)?;
            let before = d.pixel(0, px, py)?;
            if dup::color_close(before, BLACK, tol) {
                // Clicked by an earlier session on the same window.
                already_black += 1;
                continue;
            }
            if !dup::color_close(before, WHITE, tol) {
                skipped.push(((px, py), before));
                if skipped.len() > 20 + runs / 2 {
                    return Err(format!(
                        "{} chosen pixels were not white (last {before:06X} at ({px},{py})): is the window covered, or its image not white?",
                        skipped.len()
                    ));
                }
                continue;
            }
            if sendinput {
                move_pointer(w, px, py)?;
            }
            let t0 = clock::now();
            if sendinput {
                win::send_mouse(px, py, win::LEFT_DOWN)?;
            } else if !win::post(w, WM_LBUTTONDOWN, MK_LBUTTON.0 as usize, make_lparam(cx, cy)) {
                return Err("PostMessageW failed: the window has gone".into());
            }
            let deadline = t0 + clock::from_ms(timeout_ms);
            let mut hit = None;
            let mut last = before;
            loop {
                let left = clock::to_ms(deadline - clock::now());
                if left <= 0.0 {
                    break;
                }
                if let Acquired::Frame(f) = d.acquire(left.ceil().min(100.0) as u32, 0)? {
                    last = d.pixel(0, px, py)?;
                    if dup::color_close(last, BLACK, tol) {
                        hit = Some(f);
                        break;
                    }
                }
            }
            if sendinput {
                win::send_mouse(px, py, win::LEFT_UP)?;
            } else {
                win::post(w, WM_LBUTTONUP, 0, make_lparam(cx, cy));
            }
            done += 1;
            match hit {
                Some(f) if f.present > t0 => {
                    let ms = clock::to_ms(f.present - t0);
                    if f.accumulated > 1 {
                        merged += 1;
                    }
                    if verbose {
                        // Click and present times since the session began,
                        // for looking at how the latency drifts with time.
                        println!(
                            "run {done:3}: {ms:7.3} ms  pixel ({px},{py})  click at {:.3} ms  present at {:.3} ms{}",
                            clock::to_ms(t0 - session_start),
                            clock::to_ms(f.present - session_start),
                            if f.accumulated > 1 {
                                format!("  merged {} frames", f.accumulated)
                            } else {
                                String::new()
                            }
                        );
                    }
                    lat.push(ms);
                }
                Some(f) => {
                    early += 1;
                    println!(
                        "run {done:3}: ERROR black in a frame presented {:.3} ms BEFORE the click at ({px},{py})",
                        clock::to_ms(t0 - f.present)
                    );
                }
                None => {
                    misses.push((done, last));
                    println!("run {done:3}: miss, ({px},{py}) still {last:06X} after {timeout_ms} ms");
                }
            }
            clock::sleep_ms(settle_ms + rng.unit() * period_ms.unwrap_or(1000.0 / 60.0));
        }
        Ok(())
    })();
    if let Some((x, y)) = restore {
        win::set_cursor_pos(x, y);
    }
    result?;

    println!();
    println!("click -> frame : {}", stats::line(&lat));
    if let (Some(p), Some(s)) = (period_ms, stats::summarize(&lat)) {
        println!(
            "  in refresh periods: median {:.2}  p95 {:.2}  min {:.2}  max {:.2}",
            s.median / p,
            s.p95 / p,
            s.min / p,
            s.max / p
        );
    }
    println!(
        "  misses {} / {done}; black before the click {early}; hits from merged frames {merged}; skipped pixels: {already_black} already black, {} neither white nor black; duplication lost {}",
        misses.len(),
        skipped.len(),
        d.access_lost
    );
    if let Some(((x, y), c)) = skipped.first() {
        println!("  first skipped pixel ({x},{y}) was {c:06X}");
    }
    beat_warning(clock::to_ms(clock::now() - session_start) / 1000.0, done);
    Ok(())
}

/// DWM composes on one clock for every monitor. With monitors at
/// different refresh rates the click-to-frame latency drifts through one
/// refresh period and back at the beat frequency of the two rates, on
/// every monitor, so a session shorter than the beat period measures only
/// part of that cycle.
fn beat_warning(session_s: f64, runs: usize) {
    let rates: Vec<f64> = display::monitors().iter().filter_map(|m| m.refresh_hz).collect();
    let (Some(lo), Some(hi)) = (rates.iter().copied().reduce(f64::min), rates.iter().copied().reduce(f64::max)) else {
        return;
    };
    if hi - lo < 1e-4 {
        return;
    }
    let beat_s = 1.0 / (hi - lo);
    let per_s = runs as f64 / session_s.max(1e-3);
    println!(
        "  monitors run at {lo:.3} to {hi:.3} Hz: latency drifts over one refresh period in a cycle of {beat_s:.0} s; this session lasted {session_s:.0} s{}",
        if session_s < beat_s {
            format!(
                ", so it saw part of the cycle only: --runs {} covers one cycle at this pace",
                (beat_s * per_s * 1.1).ceil()
            )
        } else {
            String::new()
        }
    );
}
