//! psh: the paintSimple measurement harness.
//!
//! Every coordinate is in physical pixels (the manifest declares
//! per-monitor-v2 awareness) and every time comes from
//! `QueryPerformanceCounter`, the clock Desktop Duplication stamps its
//! frames with. README.md describes what each subcommand measures.

mod action;
mod args;
mod clock;
mod display;
mod dup;
mod latency;
mod selfcheck;
mod startup;
mod stats;
mod target;
mod win;

use std::process::ExitCode;

pub type Res<T> = Result<T, String>;

/// Adds what was being attempted to a Windows error.
pub trait Ctx<T> {
    fn ctx(self, what: &str) -> Res<T>;
}

impl<T> Ctx<T> for windows::core::Result<T> {
    fn ctx(self, what: &str) -> Res<T> {
        self.map_err(|e| format!("{what}: {e}"))
    }
}

const USAGE: &str = "\
psh: paintSimple measurement harness (physical pixels, QPC clock)

  psh startup --exe <path> [--args \"<string>\"] [--runs N] [--warmup K]
              [--image-name <exe name>] [--class <top-level class>]
              [--probe-child <child class>] [--probe X,Y --expect RRGGBB [--tol T]]
              [--startpos X,Y] [--detect hook|poll] [--hold-ms M] [--pause-ms M]
              [--timeout-s S] [--frame-timeout-s S] [--verbose]
      Launch to first visible, uncloaked top-level window and, with a probe,
      launch to the first composed frame showing the expected colour.
      --verbose lists every frame compared with the probe.

  psh latency (--class <class of the drawing window> | --hwnd H) [--runs N]
              [--origin auto|X,Y] [--zoom Z] [--area W,H] [--settle-ms M]
              [--timeout-ms M] [--tol T] [--verbose] [--sendinput]
      Posted WM_LBUTTONDOWN to the first composed frame showing the pixel
      black. --sendinput moves and clicks the real mouse instead.

  psh action (--class <class> | --hwnd H) (--keys \"ctrl+i;ctrl+z\" |
             --click X,Y [--buttons left,right]) (--probe X,Y | --file <path>)
             [--expect RRGGBB[;RRGGBB]] [--prep \"ctrl+w 5 0 @X,Y\"]
             [--after \"ctrl+z\"] [--gap-ms M]
             [--activate X,Y] [--runs N] [--settle-ms M] [--timeout-ms M]
             [--tol T] [--memory] [--verbose]
      A key chord or click through SendInput (the real keyboard and
      mouse; one chord or button per run, in turn) to the first composed
      frame where the probe's colour changed, or to the file being written
      and released. Client coordinates of the window. --prep steps (chords,
      or @X,Y left clicks; ';' gives a list per run) open a dialog before
      the timed input, --after steps undo it; --expect ends a run when the
      probe shows that colour (one per run, in turn) rather than at its
      first change; --memory prints the process's private bytes and peak.

  psh target [--pos X,Y,W,H] [--zoom Z] [--seconds S] [--no-topmost]
             [--no-transitions]
  psh target --close
      A minimal GDI window (class psh.Target) that paints a black block on
      WM_LBUTTONDOWN; --close closes every psh.Target window.
      --no-transitions turns off DWM's open animation for it.

  psh monitors [--measure]
      Monitors: desktop rectangle, DPI, rotation, refresh rate, HDR.
      --measure times each output's vblank and DWM's composition clock.

  psh selfcheck [--dump <dir>]
      Compares Desktop Duplication's image of every monitor with a GDI
      screen copy, for each of the four rotation mappings.
";

fn main() -> ExitCode {
    win::init_process();
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let Some((cmd, rest)) = argv.split_first() else {
        eprint!("{USAGE}");
        return ExitCode::from(2);
    };
    let result = match cmd.as_str() {
        "startup" => startup::run(rest),
        "latency" => latency::run(rest),
        "action" => action::run(rest),
        "target" => target::run(rest),
        "monitors" => display::run(rest),
        "selfcheck" => selfcheck::run(rest),
        "help" | "--help" | "-h" => {
            print!("{USAGE}");
            Ok(())
        }
        other => Err(format!("unknown subcommand '{other}'\n\n{USAGE}")),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("psh: {e}");
            ExitCode::FAILURE
        }
    }
}
