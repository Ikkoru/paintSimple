<!-- audience: claude -->
# psh: paintSimple measurement harness

`psh` times paintSimple, or any other program, from outside its process: launch to the first window and to the first composed frame (`startup`), a click to the first composed frame that shows its result (`latency`), and a key chord or click to a command's result on screen or on disk (`action`). It turns the method of [research/performance.md](../../research/performance.md) section 8 and the scripts in [research/probes/](../../research/probes/) into one tool. All times are `QueryPerformanceCounter` readings in the harness's process; the screen is read through Desktop Duplication, whose frames carry the QPC time DWM presented them (`LastPresentTime`). Coordinates are physical pixels: the program is per-monitor-v2 DPI aware.

## Build

```powershell
cd "C:\Users\Ikkoru\Desktop\Coding\Claude Code\paint\tools\harness"
cargo build --release
$psh = "C:\Users\Ikkoru\Desktop\Coding\Claude Code\paint\tools\harness\target\release\psh.exe"
& $psh help
```

It is a cargo project of its own (an empty `[workspace]` table; the root workspace excludes the folder), built against the `windows` crate 0.62. Cargo reads the root `.cargo/config.toml` (v143 linker, static CRT) and `rustfmt.toml` from the parent folders. The DPI-awareness manifest is embedded through `app.rc` by `embed-resource`.

## startup

`psh startup --exe <path> [--args "<string>"] [--runs N] [--warmup K] [--image-name <exe>] [--class <class>] [--probe-child <class>] [--probe X,Y --expect RRGGBB [--tol T]] [--startpos X,Y] [--detect hook|poll] [--hold-ms M] [--pause-ms M] [--timeout-s S] [--frame-timeout-s S] [--verbose]`

Each run records the existing top-level windows, reads QPC (t0) and calls `CreateProcessW` with `SW_SHOWNOACTIVATE` and `STARTF_FORCEOFFFEEDBACK` (no app-starting cursor), plus `STARTF_USEPOSITION` with `--startpos`, which only a program that places its first window at `CW_USEDEFAULT` honours. The working folder is the executable's folder.

**launch → window** ends when the harness receives `EVENT_OBJECT_SHOW` or `EVENT_OBJECT_UNCLOAKED` for the first window that did not exist before, is top-level and unowned, belongs to the launched process (or, with `--image-name`, to any process with that image name, which a launcher such as Paint's `mspaint.exe` alias needs), has class `--class` if given, and is visible and not cloaked.

**launch → first frame** (with `--probe`) ends at the `LastPresentTime` of the first duplicated frame, presented after t0, whose pixel at client point X,Y of the window (or of its descendant of class `--probe-child`) has colour `--expect`, within `--tol` per channel (default 0). Every monitor is duplicated from before the launch, one worker thread per output holding up to 8 frames, so frames composed before the window is found are still checked once its position is known. The point is located again every millisecond in case the window moves. A match more than 2 ms before the window was seen is marked SUSPECT: the colour was there already. `--verbose` lists every compared frame with its present time and colour. **window → first frame** is the difference.

A run fails when no window appears within `--timeout-s` (20) or no matching frame within `--frame-timeout-s` (5) of the window. After `--hold-ms` (300) from the window, the harness posts `WM_CLOSE`, waits 5 s for the process to exit, then terminates it; it only ever terminates a process created after the launch. A run notes whether the window took focus. Runs are `--pause-ms` (500) apart; `--warmup` runs are printed but left out of the statistics. The summary gives median, nearest-rank p95, min, max and mean, and lists every failed run with its reason; nothing is dropped silently.

**Why a WinEvent hook and not a poll.** The default detection is an out-of-context WinEvent hook; `--detect poll` is the alternative, an `EnumWindows` pass every 250 µs. The event is raised by the show itself, so the recorded time can only be later than the show, by the time the harness's thread takes to wake; and waiting costs nothing, while a poll keeps a core busy and calls into win32k without pause, slowing the program it measures. On the rust-win32 probe, two alternated pairs of 20 runs gave medians of 23.0 and 22.1 ms with the hook against 27.4 and 26.4 ms with the poll. A scan every 20 ms catches a window whose event never arrived; such a run is marked late.

## latency

`psh latency (--class <class> | --hwnd H) [--runs N] [--origin auto|X,Y] [--image W,H] [--zoom Z] [--area W,H] [--settle-ms M] [--timeout-ms M] [--tol T] [--verbose] [--sendinput]`

It finds the window of class `--class` (top-level or a descendant), or takes the window `--hwnd` names (decimal or `0x` hex), which a browser needs: every Edge or Chrome window has the same class, lays a grid over its client area, and per run takes the next grid pixel, checks it is white in the latest frame, reads QPC (t0), posts `WM_LBUTTONDOWN` at the pixel's centre, and reads frames until the pixel is black. **click → frame** is that frame's `LastPresentTime` minus t0. Then it posts `WM_LBUTTONUP` and waits `--settle-ms` (50) plus a random part of one refresh period, so clicks fall at random phase to composition.

The grid: image pixel (0,0) is at `--origin`. `auto` is where paintSimple puts an image of `--image` pixels (683,384 by default, its own default) at 100%, unscrolled: centred on each axis where the image and a pad of 4s either side fit in the client area, else 4s in, with s = max(1, round(dpi/96)); for a `psh.Target` window it is (4s, 4s); an image pixel is `--zoom` physical pixels square; every second image pixel of `--area` (200,100 by default, 5000 fresh pixels) is used, clipped to the client area. The area must lie on one monitor.

A pixel not black within `--timeout-ms` (1000) is a miss. A pixel already black before its click (left by an earlier session) is skipped and counted; a pixel neither white nor black is skipped too, and more than 20 + runs/2 of those stops the session, since the window is covered. A black pixel in a frame presented before the click is counted as an error. The summary gives the statistics in ms and in refresh periods, misses, errors, hits from merged frames (see limits), skipped pixels, re-created duplications, the monitor's refresh rate, and the composition-clock cycle described under limits. `--verbose` prints each run with its click and present times since the session began.

`--sendinput` moves the real pointer with `SendInput` and clicks, after checking that the point lies on the measured window and that the pointer arrived there, and puts the pointer back at the end. It drives the person's own mouse: run it only when nobody is using the PC. It is how other programs are measured, since posted messages reach only programs that read them as paintSimple does (Windows 11 Paint's canvas ignores them); real clicks also pass through the input stack, so they take longer than posted ones on the same program.

## action

`psh action (--class <class> | --hwnd H) (--keys "<chord>[;<chord>...]" | --click X,Y [--buttons left,right]) (--probe X,Y [--expect RRGGBB[;RRGGBB...]] | --file <path>) [--prep "<steps>[;<steps>...]"] [--after "<steps>[;...]"] [--gap-ms M] [--activate X,Y] [--runs N] [--settle-ms M] [--timeout-ms M] [--tol T] [--memory] [--verbose]`

It times one command the way `latency` times a pencil click. Per run it reads the probe's colour from the latest duplicated frame, reads QPC, sends the chord or the click with `SendInput`, and ends at the `LastPresentTime` of the first frame whose probe differs from that colour by more than `--tol` (8), or with `--expect`, matches that colour. With `--file` the run ends instead when the file's last-write time has changed and it opens with no sharing, so its writer has let go. Lists separated by `;` are taken one per run, in turn: `ctrl+z;ctrl+y` undoes and redoes, `left,right` fills with the two colours.

A command behind a dialog is timed from the key or click that confirms it. `--prep` sends untimed steps before each run (chords, and `@X,Y` left clicks), `--gap-ms` (250) apart, to open and fill the dialog; `--after` sends steps after each run, such as `ctrl+z` to put the picture back. Keys go only while a window of the measured process is in front, and clicks only onto one, since a dialog or a menu is a window of its own. `--activate X,Y` clicks once before the first run to bring the program forward. `--memory` prints the process's private bytes and their peak at the end. Coordinates are client points of the window.

The probe must lie outside any dialog: closing a dialog changes the pixels under it before the command has done anything. A program that dims or animates the picture around a dialog needs `--expect`. [tools/bench](../bench/README.md) has the whole comparison with Windows 11 Paint and jspaint.

## target, monitors, selfcheck

`psh target [--pos X,Y,W,H] [--zoom Z] [--seconds S] [--no-topmost] [--no-transitions]` opens a white GDI window of class `psh.Target`, shown with `SW_SHOWNOACTIVATE` and topmost unless `--no-topmost`, that paints a black Z×Z block with `GetDC` and `PatBlt` on each `WM_LBUTTONDOWN`, at the same grid `latency` uses. It is the reference for `latency`: the cheapest possible GDI response. `--seconds` closes it after S seconds; `--no-transitions` sets `DWMWA_TRANSITIONS_FORCEDISABLED` before showing it; `psh target --close` closes every `psh.Target` window.

`psh monitors [--measure]` lists each monitor's desktop rectangle, DPI, rotation, refresh rate from `QueryDisplayConfig` (exact rational), and HDR state with its SDR white level. `--measure` times each output's vblanks with `WaitForVBlank` for 4 s and prints DWM's composition clock from `DwmGetCompositionTimingInfo`.

`psh selfcheck [--dump <dir>]` compares each monitor's Desktop Duplication image with a GDI screen copy under each of the four rotation mappings and fails unless the mapping for the monitor's rotation matches. Run it after a display change.

## Reading the screen

Each output gets its own D3D11 device on its adapter. Duplication asks for FP16 first and 8-bit BGRA second. An HDR output must be read in FP16: its 8-bit duplication is the SDR content brightened by the SDR white level and clipped (C0C0C0 reads as FFFFFF on the portrait monitor here). FP16 values are divided by SDR white / 80 nits and encoded to sRGB, which gives back the exact GDI colours. A frame is copied to a GPU slot, released, and a single pixel is then copied to a 1×1 staging texture and read. A point on a rotated output is mapped to the texture as follows (w×h is the output in desktop pixels): identity (x, y); 90° (y, w−1−x); 180° (w−1−x, h−1−y); 270° (h−1−y, x). Pointer-only frames (`LastPresentTime` 0) are skipped; a lost duplication is re-created and counted.

## Limits

- **DWM's open animation.** With "Animation effects" on, DWM scales and fades a new window in, and its content does not show in its own colours until the animation ends: `psh target` launched normally showed its first exact frame 182 and 184 ms after launch, and 42-60 ms after launch with `--no-transitions`. Only the window's own process can turn the animation off: `DwmSetWindowAttribute(DWMWA_TRANSITIONS_FORCEDISABLED)` called from the harness on another process's window returned S_OK and changed nothing. So the first-frame time of paintSimple means something only if paintSimple sets that attribute before showing its window, or if animation effects are off in Settings. `startup` prints a warning when window animations are on.
- **One composition clock for all monitors.** DWM here composes on a 59.985 Hz clock, matching the portrait monitor, while two monitors scan out at 60.000 Hz; present times stayed in step with the 59.985 Hz clock on both monitors checked (DISPLAY2 and DISPLAY1). Click-to-frame latency drifts through one refresh period in a sawtooth once per beat of the two rates, about every 60 s, on every monitor, the portrait one included: in the 900-run sessions the median per 5 s ranged from 12 to 27 ms. A session shorter than the cycle measures one part of it, which is why the 200-run sessions below disagree. `latency` prints the cycle length and the `--runs` that covers one cycle; compare presenters with sessions that each cover whole cycles, or with all monitors at the same refresh rate.
- **Composed frame, not light.** `LastPresentTime` is when DWM presented the composed frame. Light leaves the panel later: scan-out reaches the pixel's row within one refresh, plus the panel's response time.
- **Posted messages skip the input stack.** `WM_LBUTTONDOWN` goes straight into the window's queue: no USB polling, raw input, input queue, coalescing or low-level hooks. Real clicks are slower by those stages.
- **Merged frames.** When Desktop Duplication merges several presents into one frame (`AccumulatedFrames` > 1) the pixel may have changed in an earlier present that was never delivered; such hits overestimate and are counted.
- **Duplication may change presentation.** While a duplication runs, DWM may compose a flip-model window it would otherwise present by independent flip or an overlay plane. Not tested here; keep it in mind when comparing flip and GDI presenters.
- **psh.Target is topmost**, so nothing covers it; paintSimple's window can be covered, which `latency` detects through the skip limit.
- **The SDR white level** is read when the duplication starts; changing it during a run gives wrong colours on an HDR monitor.
- The rust-win32 probe closes itself after one `DwmFlush`, about 40 ms after launch, inside DWM's open animation, so its first frame never reaches the screen with animations on: all 12 probe runs here ended "no first frame", correctly. Its window time is still valid.

## Results

The figures this harness produced on this PC, for the harness itself and for paintSimple, are in [research/measurements.md](../../research/measurements.md). The commands that validated the harness, in PowerShell:

```powershell
& $psh monitors --measure
& $psh selfcheck

$probe = "C:\Users\Ikkoru\Desktop\Coding\Claude Code\paint\research\probes\rust-win32\target\release\probe-rust-win32.exe"
& $psh startup --exe $probe --runs 12 --warmup 2 --class ProbeWin32 --probe '4,4' --expect C0C0C0
& $psh startup --exe $probe --runs 20 --warmup 2 --class ProbeWin32 --detect hook
& $psh startup --exe $probe --runs 20 --warmup 2 --class ProbeWin32 --detect poll
& $psh startup --exe $psh --args "target --pos 300,300,640,480 --seconds 30 --no-transitions" --class psh.Target --probe '4,4' --expect FFFFFF --runs 12 --warmup 2
& $psh startup --exe $psh --args "target --pos 2100,200,1280,960 --seconds 30 --no-transitions" --class psh.Target --probe '8,8' --expect FFFFFF --runs 12 --warmup 2
& $psh startup --exe mspaint.exe --image-name mspaint.exe --runs 6 --warmup 1 --pause-ms 1500

# latency: open the target in the background, then measure it
Start-Process $psh -ArgumentList 'target --pos -1800,100,640,480 --seconds 120' -NoNewWindow
Start-Sleep 1
& $psh latency --class psh.Target --runs 200
& $psh target --close
# the same with --pos 1200,500,640,480 (DISPLAY2) and --pos 2100,200,1280,960 (DISPLAY1), --runs 200 and --runs 900
```

## Measuring paintSimple

paintSimple's drawing window has class `paintSimple.View`; its measurement options are listed in [crates/app/src/args.rs](../../crates/app/src/args.rs). It turns off DWM's open animation for its own window unless started with `--transitions`; `--topmost` keeps other windows from covering it during a latency session; `--timing-log <file>` records, among its own start-up marks, every change of the swap chain's present mode (composed, overlay, independent flip). Its release build is `target\release\paintSimple.exe` under the repository root.

Pass `--data-dir` an empty folder of the measurement's own, so the owner's saved settings (a theme, a window place, a palette) do not change what is measured, and `--unattended` where the session draws, so the close afterwards discards the strokes instead of waiting on "Save changes?".

```powershell
$app = "C:\Users\Ikkoru\Desktop\Coding\Claude Code\paint\target\release\paintSimple.exe"
$data = (New-Item -ItemType Directory -Force "$env:TEMP\paintSimple-measure").FullName

# start-up to window and to the first frame showing the grey workspace above and left of the centred image
& $psh startup --exe $app --args "--noactivate --topmost --pos 100,100,1000,700 --presenter gdi --data-dir `"$data`"" --class paintSimple.Main --runs 30 --warmup 3 --probe-child paintSimple.View --probe '2,2' --expect 808080

# click to frame: start paintSimple, measure, close it
$p = Start-Process $app -ArgumentList "--noactivate --topmost --pos 100,100,1000,700 --presenter flip --unattended --data-dir `"$data`"" -PassThru
Start-Sleep 1.5
& $psh latency --class paintSimple.View --runs 900
$p.CloseMainWindow()
```

`latency-matrix.ps1` in this folder runs the full comparison: every presenter configuration and the `psh.Target` reference, 900 runs each, on the 100% and the 200% monitor, with each session's present-mode changes from the timing log; its header gives the parameters.

Pick a probe point and the colour the program draws there that nothing else would: a white canvas point can match a window's blank first frame. Measure a portrait or 200% monitor by placing the window there with `--pos`. Read the limits first: latency sessions need to cover a whole composition-clock cycle (`--runs 900` does at the default settle on this PC).
