//! `psh startup`: launch to first window, and to first composed frame.
//!
//! Per run: QPC, `CreateProcessW`, then the first new, unowned top-level
//! window of the launched process (or of any process with `--image-name`)
//! that is visible and not cloaked. With a probe, one duplication thread
//! per monitor records every composed frame from the launch on; once the
//! window appears the probe point is known and the frames since the
//! launch are searched, in order, for the expected colour there.

use crate::args::{Args, parse_pair, parse_rgb};
use crate::dup::{self, Acquired, Duplicator, Frame, OutputRef};
use crate::win::{self, Filter, Found, Hwnd, Process, WinEventHook};
use crate::{Res, clock, display, stats};
use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use windows::Win32::UI::WindowsAndMessaging::WM_CLOSE;

/// Frame copies each duplication thread keeps while the probe point is
/// still unknown. The point is known within a millisecond or so of the
/// window appearing, so a few frames suffice; frames before the window
/// appeared are the ones that fall out.
const SLOTS: usize = 8;

#[derive(Clone, Copy, PartialEq)]
enum Detect {
    Hook,
    Poll,
}

struct Probe {
    child: Option<String>,
    x: i32,
    y: i32,
    expect: u32,
    tol: u8,
}

struct Cfg {
    exe: String,
    args: String,
    image: Option<String>,
    class: Option<String>,
    probe: Option<Probe>,
    startpos: Option<(i32, i32)>,
    detect: Detect,
    hold_ms: f64,
    timeout_ms: f64,
    frame_timeout_ms: f64,
    /// Print every frame compared with the probe.
    verbose: bool,
}

#[derive(Clone, Copy)]
struct Target {
    output: usize,
    x: i32,
    y: i32,
    expect: u32,
    tol: u8,
}

#[derive(Clone, Copy)]
struct Hit {
    frame: Frame,
}

#[derive(Default)]
struct RunState {
    epoch: u64,
    /// Keep frames presented after this QPC time.
    armed_after: Option<i64>,
    /// When the window was seen; frames evicted after it count as lost.
    shown_at: Option<i64>,
    target: Option<Target>,
    hit: Option<Hit>,
    /// Frames compared with the probe without a match.
    misses: u32,
    last_color: Option<u32>,
    /// Every frame compared with the probe: present time and colour.
    trace: Vec<(i64, u32)>,
    /// Frames presented after the window appeared that fell out of a
    /// full slot queue before the probe point was known.
    lost: u32,
    ready: usize,
    errors: Vec<String>,
}

struct Shared {
    st: Mutex<RunState>,
    stop: AtomicBool,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, RunState> {
        self.st.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// One duplication thread: keeps frames presented since the launch until
/// the probe point is known, then compares them in order.
fn worker(idx: usize, out: OutputRef, sh: Arc<Shared>) {
    let mut d = match Duplicator::new(&out, SLOTS) {
        Ok(d) => d,
        Err(e) => {
            sh.lock().errors.push(e);
            return;
        }
    };
    sh.lock().ready += 1;
    let mut free: Vec<usize> = (0..SLOTS).collect();
    let mut pending: VecDeque<(usize, Frame)> = VecDeque::new();
    let mut epoch = 0;
    let mut evicted: Vec<Frame> = Vec::new();
    while !sh.stop.load(Ordering::Relaxed) {
        let slot = match free.pop() {
            Some(s) => s,
            None => {
                let (s, f) = pending.pop_front().expect("slots are either free or pending");
                evicted.push(f);
                s
            }
        };
        let got = d.acquire(10, slot);
        let mut st = sh.lock();
        if st.epoch != epoch {
            epoch = st.epoch;
            free.extend(pending.drain(..).map(|(s, _)| s));
            evicted.clear();
        }
        if let Some(shown) = st.shown_at {
            st.lost += evicted.iter().filter(|f| f.present > shown).count() as u32;
        }
        evicted.clear();
        match got {
            Ok(Acquired::Frame(f)) if st.hit.is_none() && st.armed_after.is_some_and(|a| f.present > a) => {
                pending.push_back((slot, f));
            }
            Ok(_) => free.push(slot),
            Err(e) => {
                free.push(slot);
                st.errors.push(e);
                drop(st);
                clock::sleep_ms(50.0);
                continue;
            }
        }
        match st.target {
            Some(t) if t.output == idx && st.hit.is_none() => {
                while let Some((s, f)) = pending.pop_front() {
                    free.push(s);
                    match d.pixel(s, t.x, t.y) {
                        Ok(c) => {
                            st.trace.push((f.present, c));
                            if dup::color_close(c, t.expect, t.tol) {
                                st.hit = Some(Hit { frame: f });
                                break;
                            }
                            st.misses += 1;
                            st.last_color = Some(c);
                        }
                        Err(e) => st.errors.push(e),
                    }
                }
                free.extend(pending.drain(..).map(|(s, _)| s));
            }
            Some(_) => free.extend(pending.drain(..).map(|(s, _)| s)),
            None => {}
        }
    }
}

struct RunResult {
    window_ms: Option<f64>,
    frame_ms: Option<f64>,
    line: String,
    failure: Option<String>,
}

pub fn run(argv: &[String]) -> Res<()> {
    let mut a = Args::new(argv);
    let exe = a.value("--exe")?.ok_or("--exe is required")?;
    let extra = a.value("--args")?.unwrap_or_default();
    let runs: usize = a.num("--runs", 10)?;
    let warmup: usize = a.num("--warmup", 0)?;
    let image = a.value("--image-name")?.map(|s| s.to_ascii_lowercase());
    let class = a.value("--class")?;
    let child = a.value("--probe-child")?;
    let probe_pt = a.value("--probe")?.map(|s| parse_pair("--probe", &s)).transpose()?;
    let expect = a.value("--expect")?.map(|s| parse_rgb("--expect", &s)).transpose()?;
    let tol: u8 = a.num("--tol", 0)?;
    let startpos = a.value("--startpos")?.map(|s| parse_pair("--startpos", &s)).transpose()?;
    let detect = match a.value("--detect")?.as_deref() {
        None | Some("hook") => Detect::Hook,
        Some("poll") => Detect::Poll,
        Some(o) => return Err(format!("--detect: expected hook or poll, got '{o}'")),
    };
    let hold_ms: f64 = a.num("--hold-ms", 300.0)?;
    let pause_ms: f64 = a.num("--pause-ms", 500.0)?;
    let timeout_s: f64 = a.num("--timeout-s", 20.0)?;
    let frame_timeout_s: f64 = a.num("--frame-timeout-s", 5.0)?;
    let verbose = a.flag("--verbose");
    a.finish()?;
    let probe = match (probe_pt, expect) {
        (Some((x, y)), Some(expect)) => Some(Probe { child, x, y, expect, tol }),
        (None, None) if child.is_none() => None,
        _ => return Err("--probe and --expect go together (and --probe-child needs them)".into()),
    };
    let cfg = Cfg {
        exe,
        args: extra,
        image,
        class,
        probe,
        startpos,
        detect,
        hold_ms,
        timeout_ms: timeout_s * 1000.0,
        frame_timeout_ms: frame_timeout_s * 1000.0,
        verbose,
    };

    let outputs = if cfg.probe.is_some() { dup::list_outputs()? } else { Vec::new() };
    let shared = Arc::new(Shared { st: Mutex::new(RunState::default()), stop: AtomicBool::new(false) });
    let workers: Vec<JoinHandle<()>> = outputs
        .iter()
        .enumerate()
        .map(|(i, o)| {
            let (o, sh) = (o.clone(), shared.clone());
            std::thread::spawn(move || worker(i, o, sh))
        })
        .collect();
    let result = (|| {
        if !outputs.is_empty() {
            let deadline = clock::now() + clock::from_ms(10_000.0);
            loop {
                let st = shared.lock();
                if st.ready + st.errors.len() >= outputs.len() {
                    if !st.errors.is_empty() {
                        return Err(format!("Desktop Duplication: {}", st.errors.join("; ")));
                    }
                    break;
                }
                drop(st);
                if clock::now() > deadline {
                    return Err("Desktop Duplication threads did not start".into());
                }
                clock::sleep_ms(5.0);
            }
        }
        print_header(&cfg, &outputs);
        let mut measured = Vec::new();
        for i in 0..warmup + runs {
            let r = one_run(&cfg, &shared, &outputs);
            let label = if i < warmup { format!("warm-up {:2}", i + 1) } else { format!("run {:2}", i - warmup + 1) };
            println!("{label}: {}", r.line);
            if i >= warmup {
                measured.push(r);
            }
            clock::sleep_ms(pause_ms);
        }
        print_summary(&cfg, &measured, warmup);
        Ok(())
    })();
    shared.stop.store(true, Ordering::Relaxed);
    for w in workers {
        let _ = w.join();
    }
    result
}

fn print_header(cfg: &Cfg, outputs: &[OutputRef]) {
    let line = if cfg.args.is_empty() { cfg.exe.clone() } else { format!("{} {}", cfg.exe, cfg.args) };
    println!("psh startup: {line}");
    println!(
        "  window: first new unowned top-level window of the launched process{}{}, visible and not cloaked; detected by {}",
        cfg.image.as_ref().map_or(String::new(), |n| format!(" or of any {n} process")),
        cfg.class.as_ref().map_or(String::new(), |c| format!(", class {c}")),
        match cfg.detect {
            Detect::Hook => "EVENT_OBJECT_SHOW/UNCLOAKED WinEvents",
            Detect::Poll => "an EnumWindows poll every 250 us",
        }
    );
    if let Some(p) = &cfg.probe {
        println!(
            "  first frame: first composed frame (Desktop Duplication, LastPresentTime) with {:06X} (tolerance {}) at client ({},{}) of {}; {} monitor(s) duplicated",
            p.expect,
            p.tol,
            p.x,
            p.y,
            p.child.as_deref().map_or("the window".to_string(), |c| format!("child {c}")),
            outputs.len()
        );
        if win::window_animations_on() {
            println!(
                "  WARNING: window animations are on: DWM's open animation delays the first frame until the animation ends, unless the program sets DWMWA_TRANSITIONS_FORCEDISABLED on its own window before showing it"
            );
        }
    }
}

fn one_run(cfg: &Cfg, sh: &Shared, outputs: &[OutputRef]) -> RunResult {
    let mut notes: Vec<String> = Vec::new();
    let fail =
        |line: String, why: &str| RunResult { window_ms: None, frame_ms: None, line, failure: Some(why.to_string()) };
    let before: HashSet<Hwnd> = win::top_level_windows().into_iter().collect();
    let launched_ft = win::filetime_now();
    let hook = match cfg.detect {
        Detect::Hook => match WinEventHook::install() {
            Ok(h) => Some(h),
            Err(e) => return fail(e, "hook"),
        },
        Detect::Poll => None,
    };
    {
        let mut st = sh.lock();
        st.epoch += 1;
        st.target = None;
        st.hit = None;
        st.shown_at = None;
        st.misses = 0;
        st.last_color = None;
        st.trace.clear();
        st.lost = 0;
        st.errors.clear();
        st.armed_after = Some(clock::now());
    }
    let t0 = clock::now();
    let proc = match win::launch(&cfg.exe, &cfg.args, cfg.startpos) {
        Ok(p) => p,
        Err(e) => return fail(e, "launch failed"),
    };
    let filter = Filter::new(before, proc.pid, cfg.image.clone(), cfg.class.clone());
    let deadline = t0 + clock::from_ms(cfg.timeout_ms);
    let found: Option<Found> = match &hook {
        Some(h) => h.wait_for_window(&filter, deadline),
        None => win::poll_for_window(&filter, deadline),
    };
    drop(hook);
    let Some(found) = found else {
        let exited = close_and_reap(&proc, None, launched_ft, &mut notes);
        return fail(format!("no window within {:.0} s{exited}", cfg.timeout_ms / 1000.0), "no window");
    };
    let window_ms = clock::to_ms(found.t - t0);
    sh.lock().shown_at = Some(found.t);
    if found.late {
        notes.push("window found by the fallback scan (time late by up to 20 ms)".into());
    }
    if win::foreground() == found.hwnd {
        notes.push("took focus".into());
    }
    let wpid = win::window_pid(found.hwnd);
    let rect = win::window_rect(found.hwnd).map_or(String::new(), |(l, t, r, b)| format!(" ({l},{t})-({r},{b})"));
    let who = format!(
        "[{}{}{}]",
        win::class_name(found.hwnd),
        rect,
        if wpid == proc.pid { String::new() } else { format!(" pid {wpid}, not the launched {}", proc.pid) }
    );

    let mut frame_ms = None;
    let mut trace = String::new();
    let mut failure = None;
    if let Some(p) = &cfg.probe {
        match watch_probe(p, &found, cfg.frame_timeout_ms, sh, outputs, &mut notes) {
            Ok(Some(f)) => {
                let ms = clock::to_ms(f.present - t0);
                if f.present < found.t - clock::from_ms(2.0) {
                    notes.push(format!(
                        "SUSPECT: colour matched {:.2} ms before the window was seen (something else there had that colour?)",
                        clock::to_ms(found.t - f.present)
                    ));
                }
                if f.accumulated > 1 {
                    notes.push(format!("frame merged {} compositions", f.accumulated));
                }
                frame_ms = Some(ms);
            }
            Ok(None) => failure = Some("no first frame".to_string()),
            Err(e) => {
                notes.push(e);
                failure = Some("probe error".to_string());
            }
        }
        let st = sh.lock();
        if cfg.verbose {
            for &(present, c) in &st.trace {
                trace += &format!("\n        frame presented at {:8.2} ms: {c:06X}", clock::to_ms(present - t0));
            }
        }
        if st.lost > 0 {
            notes.push(format!("{} frame(s) after the window appeared were dropped unexamined", st.lost));
        }
        if !st.errors.is_empty() {
            notes.push(format!("duplication: {}", st.errors.join("; ")));
        }
    }

    // Hold, then close the window and reap the processes.
    clock::wait_until(found.t + clock::from_ms(cfg.hold_ms));
    if win::is_window(found.hwnd) && win::foreground() == found.hwnd && !notes.iter().any(|n| n == "took focus") {
        notes.push("took focus later".into());
    }
    let exited = close_and_reap(&proc, Some(found.hwnd), launched_ft, &mut notes);

    let mut line = format!("window {window_ms:8.2} ms");
    match (frame_ms, &failure) {
        (Some(ms), _) => line += &format!("   first frame {ms:8.2} ms"),
        (None, Some(f)) if cfg.probe.is_some() => line += &format!("   first frame: {f}"),
        _ => {}
    }
    line += &format!("   {who}{exited}");
    if !notes.is_empty() {
        line += &format!("   ({})", notes.join("; "));
    }
    line += &trace;
    RunResult { window_ms: Some(window_ms), frame_ms, line, failure }
}

/// Finds the probe point once the window is up, hands it to the
/// duplication threads and waits for their verdict.
fn watch_probe(
    p: &Probe,
    found: &Found,
    timeout_ms: f64,
    sh: &Shared,
    outputs: &[OutputRef],
    notes: &mut Vec<String>,
) -> Res<Option<Frame>> {
    let deadline = clock::now() + clock::from_ms(timeout_ms);
    let container = loop {
        let c = match &p.child {
            None => Some(found.hwnd),
            Some(class) => win::find_descendant_by_class(found.hwnd, class),
        };
        if let Some(c) = c {
            break c;
        }
        if !win::is_window(found.hwnd) {
            return Err("window closed before the probe child appeared".into());
        }
        if clock::now() > deadline {
            return Err(format!("no child of class {} appeared", p.child.as_deref().unwrap_or("?")));
        }
        std::thread::yield_now();
    };
    let locate = || -> Option<Target> {
        let (x, y) = win::client_to_screen(container, p.x, p.y)?;
        let output = dup::output_at(outputs, x, y)?;
        Some(Target { output, x, y, expect: p.expect, tol: p.tol })
    };
    let Some(mut target) = locate() else {
        return Err("probe point is not on any monitor (or the window closed)".into());
    };
    if clock::to_ms(clock::now() - found.t) > 5.0 {
        notes.push(format!("probe point known {:.1} ms after the window", clock::to_ms(clock::now() - found.t)));
    }
    sh.lock().target = Some(target);
    let mut moved = 0;
    loop {
        {
            let st = sh.lock();
            if let Some(h) = st.hit {
                if moved > 0 {
                    notes.push(format!("probe point moved {moved} time(s) while waiting"));
                }
                return Ok(Some(h.frame));
            }
        }
        if clock::now() > deadline {
            let st = sh.lock();
            let seen = st.last_color.map_or("nothing".to_string(), |c| format!("{c:06X}"));
            let out = &outputs[target.output];
            notes.push(format!(
                "at ({},{}) on {} {} frame(s) since launch compared, last {seen}",
                target.x, target.y, out.name, st.misses
            ));
            return Ok(None);
        }
        if win::is_window(container)
            && let Some(t) = locate()
            && (t.x, t.y, t.output) != (target.x, target.y, target.output)
        {
            target = t;
            moved += 1;
            sh.lock().target = Some(target);
        }
        clock::sleep_ms(1.0);
    }
}

/// Posts WM_CLOSE to the window (if given and still there) and waits up
/// to 5 s for the launched process and the window's process to exit,
/// killing those still running. The window's process is killed only if
/// it started after the launch; an older one (an instance the user had
/// open) is never touched beyond the window this run created.
fn close_and_reap(proc: &Process, window: Option<Hwnd>, launched_ft: u64, notes: &mut Vec<String>) -> String {
    let t_close = clock::now();
    let mut others: Vec<(Process, bool)> = Vec::new();
    if let Some(w) = window {
        let pid = win::window_pid(w);
        if pid != 0
            && pid != proc.pid
            && let Some(p) = Process::open(pid)
        {
            let ours = p.creation_time().is_some_and(|c| c >= launched_ft);
            others.push((p, ours));
        }
        if win::is_window(w) {
            win::post(w, WM_CLOSE, 0, 0);
        }
    }
    let mut exited_ms = None;
    if proc.wait(5000) {
        exited_ms = Some(clock::to_ms(clock::now() - t_close));
    } else if proc.kill() {
        notes.push("launched process killed after 5 s".into());
    } else {
        notes.push("launched process still running and could not be killed".into());
    }
    for (p, ours) in &others {
        if p.wait(5000) {
            exited_ms = Some(clock::to_ms(clock::now() - t_close));
        } else if *ours && p.kill() {
            notes.push(format!("window process {} killed after 5 s", p.pid));
        } else {
            notes.push(format!("window process {} left running (older than the launch)", p.pid));
        }
    }
    exited_ms.map_or(String::new(), |ms| format!(" exit {ms:.0} ms after close"))
}

fn print_summary(cfg: &Cfg, runs: &[RunResult], warmup: usize) {
    let windows: Vec<f64> = runs.iter().filter_map(|r| r.window_ms).collect();
    let frames: Vec<f64> = runs.iter().filter_map(|r| r.frame_ms).collect();
    println!();
    println!(
        "summary over {} run(s){}:",
        runs.len(),
        if warmup > 0 { format!(" (after {warmup} warm-up run(s), not counted)") } else { String::new() }
    );
    println!("  launch -> window      : {}", stats::line(&windows));
    if cfg.probe.is_some() {
        println!("  launch -> first frame : {}", stats::line(&frames));
        let gaps: Vec<f64> = runs.iter().filter_map(|r| Some(r.frame_ms? - r.window_ms?)).collect();
        println!("  window -> first frame : {}", stats::line(&gaps));
    }
    let failures: Vec<&str> = runs.iter().filter_map(|r| r.failure.as_deref()).collect();
    if failures.is_empty() {
        println!("  failures: none");
    } else {
        let mut kinds: Vec<(&str, usize)> = Vec::new();
        for f in failures {
            match kinds.iter_mut().find(|(k, _)| *k == f) {
                Some((_, n)) => *n += 1,
                None => kinds.push((f, 1)),
            }
        }
        let list: Vec<String> = kinds.iter().map(|(k, n)| format!("{n} x {k}")).collect();
        println!("  failures: {} (listed above, not in the statistics)", list.join(", "));
    }
    if cfg.probe.is_some() {
        for m in display::monitors() {
            println!(
                "  monitor {} {} refresh {}",
                m.name,
                m.rect,
                m.refresh_hz.map_or("?".to_string(), |h| format!("{h:.3} Hz"))
            );
        }
    }
}
