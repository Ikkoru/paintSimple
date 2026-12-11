//! `psh action`: a key chord or a click, injected with `SendInput`, to the
//! first composed frame in which a probe pixel has changed, or to the end
//! of the file write it starts. It times what a program takes for one
//! command (Invert Colors, a fill, Undo, a zoom step, Save) the same way
//! for every program, from outside, as `latency` does for a pencil click.
//!
//! Per run: the probe's colour is read from the latest frame, QPC is read,
//! the input is injected, and frames are read until the probe differs
//! from that colour by more than the tolerance; the time is that frame's
//! `LastPresentTime` minus the QPC read. With `--file`, the run ends
//! instead when the file's last-write time has changed and the file can
//! be opened with no sharing, which fails while its writer still holds it.

use crate::args::{Args, parse_pair};
use crate::clock;
use crate::dup::{self, Acquired, Duplicator};
use crate::latency::{drain, move_pointer};
use crate::win::{self, Hwnd};
use crate::{Res, display, stats};
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use std::time::SystemTime;

/// Virtual keys by name, with the extended-key flag where the key has a
/// number-pad twin.
fn key(name: &str) -> Res<(u16, bool)> {
    let n = name.to_ascii_lowercase();
    let k = match n.as_str() {
        "ctrl" => (0x11, false),
        "shift" => (0x10, false),
        "alt" => (0x12, false),
        "pgup" => (0x21, true),
        "pgdn" => (0x22, true),
        "end" => (0x23, true),
        "home" => (0x24, true),
        "left" => (0x25, true),
        "up" => (0x26, true),
        "right" => (0x27, true),
        "down" => (0x28, true),
        "ins" => (0x2D, true),
        "del" => (0x2E, true),
        "enter" => (0x0D, false),
        "esc" => (0x1B, false),
        "space" => (0x20, false),
        "tab" => (0x09, false),
        "comma" => (0xBC, false),
        "period" => (0xBE, false),
        "plus" => (0xBB, false),
        "minus" => (0xBD, false),
        _ if n.len() == 1 && n.as_bytes()[0].is_ascii_alphanumeric() => {
            (u16::from(n.as_bytes()[0].to_ascii_uppercase()), false)
        }
        _ if n.starts_with('f') && n[1..].parse::<u16>().is_ok_and(|f| (1..=12).contains(&f)) => {
            (0x6F + n[1..].parse::<u16>().unwrap_or(1), false)
        }
        _ => return Err(format!("unknown key '{name}'")),
    };
    Ok(k)
}

fn chord(s: &str) -> Res<Vec<(u16, bool)>> {
    s.split('+').map(key).collect()
}

enum Input {
    Keys(Vec<Vec<(u16, bool)>>),
    Click { at: (i32, i32), right: Vec<bool> },
}

/// The file's last-write time, if it exists.
fn modified(p: &Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

/// True when the file can be opened with no sharing at all: no other
/// process holds a handle to it.
fn released(p: &Path) -> bool {
    std::fs::OpenOptions::new().read(true).share_mode(0).open(p).is_ok()
}

pub fn run(argv: &[String]) -> Res<()> {
    let mut a = Args::new(argv);
    let class = a.value("--class")?.ok_or("--class is required")?;
    let keys = a.value("--keys")?;
    let click = a.value("--click")?.map(|s| parse_pair("--click", &s)).transpose()?;
    let buttons = a.value("--buttons")?.unwrap_or_else(|| "left".into());
    let probe = a.value("--probe")?.map(|s| parse_pair("--probe", &s)).transpose()?;
    let file = a.value("--file")?;
    let activate = a.value("--activate")?.map(|s| parse_pair("--activate", &s)).transpose()?;
    let runs: usize = a.num("--runs", 10)?;
    let settle_ms: f64 = a.num("--settle-ms", 500.0)?;
    let timeout_ms: f64 = a.num("--timeout-ms", 30000.0)?;
    let tol: u8 = a.num("--tol", 8)?;
    let memory = a.flag("--memory");
    let verbose = a.flag("--verbose");
    a.finish()?;

    let input = match (keys, click) {
        (Some(k), None) => Input::Keys(k.split(';').map(chord).collect::<Res<_>>()?),
        (None, Some(at)) => Input::Click {
            at,
            right: buttons
                .split(',')
                .map(|b| match b.trim() {
                    "left" => Ok(false),
                    "right" => Ok(true),
                    o => Err(format!("--buttons: unknown button '{o}'")),
                })
                .collect::<Res<_>>()?,
        },
        _ => return Err("give exactly one of --keys and --click".into()),
    };
    let file = file.map(std::path::PathBuf::from);
    if probe.is_none() && file.is_none() {
        return Err("give --probe X,Y or --file <path> to say when the command has finished".into());
    }

    let w: Hwnd = win::find_by_class(&class).ok_or_else(|| format!("no window of class {class}"))?;
    let screen = |(cx, cy): (i32, i32)| win::client_to_screen(w, cx, cy).ok_or("the window has gone");
    let outputs = dup::list_outputs()?;
    let probe_screen = probe.map(screen).transpose()?;
    let mut dupl = match probe_screen {
        Some((px, py)) => {
            let oi = dup::output_at(&outputs, px, py).ok_or("the probe is on no monitor")?;
            let mut d = Duplicator::new(&outputs[oi], 1)?;
            let deadline = clock::now() + clock::from_ms(3000.0);
            while !d.has_image() && clock::now() < deadline {
                d.acquire(500, 0)?;
            }
            if !d.has_image() {
                return Err(format!("no frame from Desktop Duplication of {} within 3 s", outputs[oi].name));
            }
            Some(d)
        }
        None => None,
    };
    println!(
        "psh action: window {w:#x} class {} (pid {}), {}; end: {}",
        win::class_name(w),
        win::window_pid(w),
        match &input {
            Input::Keys(k) => format!("keys {} chord(s) in turn", k.len()),
            Input::Click { at, right } => format!("click at client {at:?}, buttons in turn {right:?} (true = right)"),
        },
        match (&file, probe) {
            (Some(f), _) => format!("file {} written and released", f.display()),
            (None, Some(p)) => format!("probe at client {p:?} changes by more than {tol}"),
            _ => unreachable!(),
        }
    );
    if let (Some(d), Some(p)) = (&dupl, probe_screen) {
        let hz = display::refresh_hz(&d.out.name);
        println!("  probe {p:?} on {}, refresh {}", d.out.name, hz.map_or("unknown".into(), |h| format!("{h:.3} Hz")));
    }

    let restore = win::cursor_pos();
    let target = win::root(w);
    let result: Res<Vec<f64>> = (|| {
        if let Some(at) = activate {
            let (x, y) = screen(at)?;
            move_pointer(w, x, y)?;
            win::send_mouse(x, y, win::LEFT_DOWN)?;
            win::send_mouse(x, y, win::LEFT_UP)?;
            let deadline = clock::now() + clock::from_ms(2000.0);
            while win::root(win::foreground()) != target {
                if clock::now() > deadline {
                    return Err("the window did not come to the foreground after the activating click".into());
                }
                win::pump_messages(5);
            }
            clock::sleep_ms(settle_ms);
        }
        let mut times = Vec::new();
        for run in 0..runs {
            let before = match (&mut dupl, probe_screen) {
                (Some(d), Some((px, py))) => {
                    drain(d)?;
                    Some(d.pixel(0, px, py)?)
                }
                _ => None,
            };
            let before_file = file.as_deref().and_then(modified);
            let t0;
            match &input {
                Input::Keys(k) => {
                    if win::root(win::foreground()) != target {
                        return Err("the measured window is not in the foreground; stopped before typing".into());
                    }
                    t0 = clock::now();
                    win::send_chord(&k[run % k.len()])?;
                }
                Input::Click { at, right } => {
                    let (x, y) = screen(*at)?;
                    move_pointer(w, x, y)?;
                    let r = right[run % right.len()];
                    t0 = clock::now();
                    win::send_mouse(x, y, if r { win::RIGHT_DOWN } else { win::LEFT_DOWN })?;
                    win::send_mouse(x, y, if r { win::RIGHT_UP } else { win::LEFT_UP })?;
                }
            }
            let deadline = t0 + clock::from_ms(timeout_ms);
            let end = if let Some(f) = &file {
                let mut end = None;
                while clock::now() < deadline {
                    if modified(f) != before_file && released(f) {
                        end = Some(clock::now());
                        break;
                    }
                    clock::sleep_ms(1.0);
                }
                end
            } else {
                let (d, (px, py), before) = (dupl.as_mut().unwrap(), probe_screen.unwrap(), before.unwrap());
                let mut end = None;
                loop {
                    let left = clock::to_ms(deadline - clock::now());
                    if left <= 0.0 {
                        break;
                    }
                    if let Acquired::Frame(fr) = d.acquire(left.ceil().min(100.0) as u32, 0)? {
                        let now = d.pixel(0, px, py)?;
                        if !dup::color_close(now, before, tol) {
                            if fr.present > t0 {
                                end = Some(fr.present);
                                if verbose {
                                    println!("run {:3}: {before:06X} -> {now:06X}", run + 1);
                                }
                            } else {
                                println!(
                                    "run {:3}: ERROR probe changed in a frame presented before the input",
                                    run + 1
                                );
                            }
                            break;
                        }
                    }
                }
                end
            };
            match end {
                Some(t) => {
                    let ms = clock::to_ms(t - t0);
                    println!("run {:3}: {ms:9.3} ms", run + 1);
                    times.push(ms);
                }
                None => println!("run {:3}: no change within {timeout_ms} ms", run + 1),
            }
            clock::sleep_ms(settle_ms);
        }
        Ok(times)
    })();
    if let Some((x, y)) = restore {
        win::set_cursor_pos(x, y);
    }
    let times = result?;
    println!();
    println!("input -> end : {}", stats::line(&times));
    println!("  completed {} / {runs}", times.len());
    if memory {
        match win::process_memory(win::window_pid(w)) {
            Some((now, peak)) => {
                println!("  private bytes {:.1} MB, peak {:.1} MB", now as f64 / 1048576.0, peak as f64 / 1048576.0)
            }
            None => println!("  process memory unavailable"),
        }
    }
    Ok(())
}
