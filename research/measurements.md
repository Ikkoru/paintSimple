# Measurements on this PC

Results from [psh](../tools/harness/README.md), the harness in `tools/harness`; its README explains what each figure runs from and to, and the limits that bound them. These are records of what was measured, on the build named with each table; rerun the commands before relying on a figure for a later build.

## The machine

i9-12900KF, NVIDIA GeForce RTX 3080 (driver 32.0.16.2124), Windows 11 build 26300.10075, Balanced power plan, Windows animation effects on (every start-up figure below was taken with the program's own open animation turned off, see the harness README's limits). Refresh rates from `QueryDisplayConfig`, measured with `psh monitors --measure` in brackets.

| Monitor | Desktop rectangle | Scale | Rotation | Refresh | HDR |
|---|---|---|---|---|---|
| DISPLAY2 (primary) | (0,0)-(1920,1080) | 100% | identity | 60.000 Hz [60.001] | no |
| DISPLAY3 | (-1920,0)-(0,1080) | 100% | identity | 60.000 Hz [60.001] | no |
| DISPLAY1 | (1920,-1187)-(4480,2653), 2560x3840 | 200% | 270° | 59.984 Hz [59.984] | yes, SDR white 280 nits |

DWM composes all three on one 16.6709 ms clock (59.985 Hz), so on the two 60.000 Hz monitors click-to-frame latency drifts through one refresh period about once a minute; every latency session below covers that cycle (900 runs). `psh selfcheck` passed on all three monitors.

## Harness validation

Start-up (ms; median, p95, min-max):

| Program | Monitor | Runs | launch → window | launch → first frame | window → first frame |
|---|---|---|---|---|---|
| rust-win32 probe, hook / poll detection | DISPLAY2 | 20 + 20, twice | 23.0 and 22.1 / 27.4 and 26.4 | | |
| `psh target --no-transitions` | DISPLAY2 | 12 | 21.3, 25.8, 20.5-25.8 | 51.5, 60.4, 42.4-60.4 | 30.0, 37.1, 21.8-37.1 |
| `psh target --no-transitions` | DISPLAY1 | 12 | 22.3, 25.6, 19.9-25.6 | 55.5, 57.9, 42.2-57.9 | 32.3, 37.1, 22.3-37.1 |
| `psh target`, animation on | DISPLAY2 | 2 | 24.0, 24.3 | 184.0, 181.8 | 157.6-160.0 |
| Windows 11 Paint 11.2609.441.0 | DISPLAY2 | 6 warm | 372.9, 396.8, 356.7-396.8 | | |

Paint's first launch took 641 ms, and it took focus every time despite `SW_SHOWNOACTIVATE`. Its 373 ms is below the 426 ms in [languages.md](languages.md) because of the method: the Python poller used there, run again right after, gave 412 ms on the same Paint. The probe closes itself inside DWM's open animation, so its first frame never reaches the screen with animations on.

The WinEvent hook is the harness's default detection: polling `EnumWindows` loads the program being measured and costs it about 4 ms.

## paintSimple start-up

Build `0029730`; window at (100,100), 1000x700 on DISPLAY2, topmost, not activated; the probe is the grey workspace (808080) at view point (750,100), a colour only the program's own drawing produces. 30 runs after 3 warm-up runs, ms:

| Presenter | launch → window | launch → first frame | window → first frame |
|---|---|---|---|
| `gdi` | 25.9, 30.7, 23.5-31.7 | 55.4, 62.4, 47.3-65.4 | 28.6, 36.0, 21.7-36.2 |
| `auto` (GDI, then the swap chain) | 28.8, 32.3, 25.2-43.6 | 57.1, 66.1, 46.5-77.3 | 27.4, 36.8, 21.4-37.3 |
| `flip` (swap chain only) | 28.2, 30.5, 25.1-30.5 | 185.0, 199.2, 174.7-199.9 | 156.2, 170.7, 146.8-171.1 |

The program's own `--timing-log` marks agree: process creation to the first GDI paint about 35 ms, to `D3D11CreateDevice` returning 164-212 ms. Two variants changed nothing measurable, in runs alternated with the committed build: delay-loading `d3d11`, `d2d1`, `dwmapi` and `oleaut32` (the render thread loads them at once anyway, while the UI thread creates its windows), and starting the device only after the first GDI paint (the GDI paint came about 3 ms sooner, the composed frame landed on the same refresh, and the swap chain took over about 35 ms later).

Milestone 4 (tools, selections, text, the canvas shader, the self-drawn tool box) against milestone 3 (`88e5802`), on build `b45c7c1`: same window, the probe at view point (2,2), workspace grey above-left of the centred image. Three rounds of 15 runs after 2 warm-up runs per build, the builds alternated in one session; launch → first frame medians, ms:

| Presenter | `88e5802` | `b45c7c1` |
|---|---|---|
| `gdi` | 60.4, 61.1, 57.2 | 60.6, 58.8, 59.4 |
| `flip` | 219.6, 214.5, 216.1 | 219.7, 215.7, 220.9 |

No change between the builds. Both are slower than the `0029730` table above, taken on another day: the machine's state, not the program, moved.

## paintSimple click-to-photon

Zoom 1, posted clicks (`psh latency`, which skips the input stack: real clicks take longer by the same amount for every presenter). Windows topmost and not activated: 1000x700 at (100,100) on DISPLAY2, 1600x1200 at (2100,200) on DISPLAY1. 900 runs per session, one composition-clock cycle; `tools/harness/latency-matrix.ps1` runs the whole set. DISPLAY2 measured on build `0029730`, DISPLAY1 on `de22ce1` (same presenters; only the default sync interval differs, and every session names its own). ms:

| Presenter | Monitor | median | p95 | min | max | median in refreshes |
|---|---|---|---|---|---|---|
| `gdi` | DISPLAY2 | 19.37 | 30.49 | 2.07 | 34.90 | 1.16 |
| `flip`, `Present(1)` | DISPLAY2 | 12.63 | 22.39 | 2.03 | 30.29 | 0.76 |
| `flip`, `Present(0)` | DISPLAY2 | 11.31 | 18.57 | 1.93 | 21.34 | 0.68 |
| `flip`, tearing allowed | DISPLAY2 | 10.79 | 18.50 | 1.81 | 20.83 | 0.65 |
| `psh target` (bare GDI reference) | DISPLAY2 | 17.72 | 30.47 | 2.73 | 35.86 | 1.06 |
| `gdi` | DISPLAY1 | 17.56 | 29.55 | 2.68 | 35.70 | 1.05 |
| `flip`, `Present(1)` | DISPLAY1 | 12.77 | 22.37 | 2.01 | 27.38 | 0.77 |
| `flip`, `Present(0)` | DISPLAY1 | 10.04 | 18.23 | 1.75 | 19.96 | 0.60 |
| `flip`, tearing allowed | DISPLAY1 | 10.24 | 18.13 | 1.65 | 19.99 | 0.61 |
| `psh target` (bare GDI reference) | DISPLAY1 | 18.95 | 30.15 | 1.77 | 35.67 | 1.14 |

No misses in any session.

**How the flip frames reached the screen.** These sessions ran composed: Desktop Duplication makes DWM compose every window, and on DISPLAY1 DWM composes the swap chain even without it (next section). The sessions' timing logs marked independent flip from the first frame, on DISPLAY2 switching to composed at about 1.7 s after launch, when the harness began duplicating; that first mark is DXGI's start-up report, which PresentMon contradicts (next section), so it is not evidence.

**What it shows.** The flip-model swap chain with `Present(0)` shows a click sooner than GDI on both monitors: by 8.1 ms (DISPLAY2) and 7.5 ms (DISPLAY1) at the median, by 11.9 and 11.3 ms at p95. `Present(0)` against `Present(1)` takes 1.3 and 2.7 ms off the median, 3.8 and 4.1 ms off p95; allowing tearing on top changes less than 0.6 ms. paintSimple's GDI figures sit within 1.7 ms of the bare GDI reference window (above it on DISPLAY2, below on DISPLAY1), so the gap between the presenters comes from how DWM presents GDI drawing, not from paintSimple's own drawing. With `Present(0)` the program used no CPU time while idle (3 s, measured).

## paintSimple present mode (PresentMon)

`py -3 tools/appdrive/present_mode.py` (its docstring has the method), build `fafed56`, PresentMon 2.6.1 with `--v1_metrics` and display tracking on, appdrive's window on each monitor, flip presenter. Each run draws strokes for 6 s with one posted pointer move per 1/60 s, then idles 1 s; 373 presents per run. Present to the frame reaching the screen (`msUntilDisplayed`) over the displayed frames, ms:

| Variant | Monitor | Present mode (PresentMon) | median | p95 | min | max |
|---|---|---|---|---|---|---|
| `Present(0)` | DISPLAY2 | overlay plane after 2 composed frames | 16.51 | 16.58 | 2.74 | 35.61 |
| `Present(1)` | DISPLAY2 | overlay plane after 2 composed frames | 16.50 | 16.62 | 0.78 | 28.67 |
| `Present(0)` | DISPLAY1 | composed, every frame | 24.14 | 31.16 | 14.90 | 33.39 |
| `Present(1)` | DISPLAY1 | composed, every frame | 26.75 | 27.62 | 18.15 | 33.46 |

A second run (build `92ca2bd`, the same presenter code; HDR switched off on DISPLAY1 by the owner) added the flip presenter with tearing allowed (`--tearing`):

| Variant | Monitor | Present mode (PresentMon) | median | p95 | min | max |
|---|---|---|---|---|---|---|
| `Present(0)` | DISPLAY2 | overlay plane after 2 composed frames | 16.52 | 16.62 | 2.22 | 21.28 |
| `Present(1)` | DISPLAY2 | overlay plane after 2 composed frames | 16.53 | 16.61 | 1.15 | 20.67 |
| tearing allowed | DISPLAY2 | independent flip after 2 composed frames and 1 on the overlay plane | 0.96 | 3.76 | 0.22 | 27.28 |
| `Present(0)` | DISPLAY1 | composed, every frame | 24.84 | 32.12 | 15.49 | 33.64 |
| `Present(1)` | DISPLAY1 | composed, every frame | 33.19 | 33.26 | 18.58 | 33.70 |
| tearing allowed | DISPLAY1 | composed, every frame | 24.67 | 32.84 | 9.27 | 34.14 |

PresentMon names the overlay plane `Hardware Composed: Independent Flip`, independent flip `Hardware: Independent Flip` and composition `Composed: Flip`; only the tearing variant ran in independent flip. On this build (26300) it wrote its CSVs with display tracking on, unlike the report in PresentMon's issue #748 ([performance.md](performance.md), section 8.1).

**Why one refresh on the overlay.** The render thread waits on the swap chain's frame-latency object, then reads the picture, draws and presents. While input keeps arriving at the refresh rate, the previous frame is still queued when the next input comes, so the wait ends at the vblank that shows it, the next frame is presented just after that vblank, and it reaches the screen at the following one. `Present(0)` and `Present(1)` give the same figure there. An input during continuous drawing therefore waits for the next vblank (0 to 1 refresh) and then takes this refresh; an isolated click finds the queue empty and is presented at once, as in the click-to-photon sessions.

**Tearing.** With tearing allowed the frame is flipped as soon as it is presented, mid-scan: the rows below the scan position show it in that refresh, the rows above it in the next, and a seam between the old and the new picture shows for that one refresh. On DISPLAY2 that takes the refresh of waiting off, for the rows below the scan position. Composed (DISPLAY1), tearing changes nothing, as in the click-to-photon sessions; PresentMon reports no frame there as torn (`AllowsTearing` 0), even with `--tearing`.

**Low-Latency Drawing.** A third run (build `fb8dd33`) measured the default, which tears a frame only when the view has not moved since the last one: on DISPLAY2, 371 of the 373 drawing frames were torn (all but the two composed at the start) and none of the 176 frames of the scroll that followed, Present to screen 0.71 ms at the median for the torn frames and 10.31 ms for the scroll's, on the overlay plane. The other variants repeated the second run's figures within 2 ms at the median.

**Its CPU cost.** A torn frame is not held to the refresh rate, so with pointer moves arriving faster than the refresh the app draws a frame per move. Pointer moves posted at 1000 per second for 5 s (a 1000 Hz mouse's rate), flip presenter on DISPLAY2, three alternated runs each, CPU time of the process over the drawing: 18.1% of one core at the median with `--no-tearing` (12.2-26.2%), 36.2% with the default (33.7-41.2%). The method is a scratch probe: `GetProcessTimes` before and after the moves.

**DISPLAY1 is composed.** It is rotated 270°; with its HDR switched off DWM still composed every frame, so HDR is not the cause. The rotation is the likely one, not tested apart from the other differences (200%, DisplayPort), and left so ([performance.md](performance.md) section 9).

**DXGI's own report.** The app's timing log marks the mode `GetFrameStatisticsMedia` reports. In every run here it reported independent flip for the first presents, then the overlay plane (DISPLAY2, at about 0.86 s) or composition (DISPLAY1, between 0.96 and 1.28 s), while PresentMon saw the frames on the overlay plane or composed from the start; with tearing on DISPLAY2 it reported the overlay plane where PresentMon saw independent flip. The first mark of a run is not evidence.

## Against Windows 11 Paint and jspaint

paintSimple build `5dc9a86`, Windows 11 Paint 11.2609.441.0, jspaint `53be67ab` served from localhost in an Edge 158.0.4370.61 app window with a fresh profile. Each program's window was 720x700 at (20,100) on DISPLAY2, topmost; the 200% row used 1400x1200 at (2100,200) on DISPLAY1. Every input was real (`SendInput`), every time is from the QPC read just before the input to the first composed frame showing the result (save: to the file written and released). Animations were on: Windows 11 Paint and Edge show DWM's open animation, which paintSimple turns off for its own window. [tools/bench](../tools/bench/README.md) has every command, probe and picture.

Median, with p95 in brackets, ms:

| Row | Runs | paintSimple | Windows 11 Paint | jspaint in Edge |
|---|---|---|---|---|
| Launch → window | 30 (jspaint 10) | 31.4 (52.6) | 370.4 (396.0) | 233.2 (252.8) |
| Launch → first frame | 30 (jspaint 10) | 60.4 (82.9) | 543.8 (571.4) | 515.0 (536.8) |
| Launch with a 10000x10000 PNG → picture shown | 10 (jspaint 5) | 201.0 (222.0) | 752.8 (1034.2) | 3078.2 (3133.1) |
| Click → pencil dot, DISPLAY2 | 900 | 12.3 (24.5) | 40.9 (48.3) | 30.3 (44.9) |
| Click → pencil dot, DISPLAY1 (200%) | 900 | 12.9 (25.1) | 41.1 (47.4) | |
| Fill 10000x10000 | 10 | 291.0 (379.7) | 1815.6 (1964.5) | 3281.8 (5032.6) |
| Invert Colors, 10000x10000 | 10 | 239.8 (264.7) | 1064.3 (1332.2) | 2100.5 (2383.2) |
| Undo or redo of that fill | 10 | 206.8 (249.6) | 398.1 (582.6) | 398.5 (549.3) |
| Rotate 90°, 10000x10000 | 10 | 370.0 (388.0) | 1665.3 (1681.6) | 2009.7 (2384.7) |
| Stretch 4000x4000 to 50% | 10 | 46.6 (59.7) | 361.8 (388.1) | 111.1 (114.6) |
| Stretch 4000x4000 to 200% | 10 | 357.2 (371.6) | 737.6 (750.1) | 832.9 (935.2) |
| Zoom step, 4000x4000 | 20 | 14.8 (16.1) | 120.9 (132.5) | 14.9 (31.3) |
| Save 10000x10000 as PNG | 5 | 235.2 (240.8) | 1928.1 (2037.3) | |
| Private bytes after 20 fills (peak), MB | | 1149 (1725) | 4765 (6298) | |

What differs between the programs, beyond speed:

- **Stretch**: Windows 11 Paint resamples smoothly; paintSimple and jspaint pick the nearest pixel, as Paint 98 did. The 200% row also creates a 64-megapixel picture.
- **Zoom step**: paintSimple and jspaint go from 100% to 400% and back (Ctrl+PgDn, Ctrl+PgUp); Windows 11 Paint goes one step of its own zoom.
- **jspaint's start-up** includes Edge's own; the picture row is its `#load:` URL. Saving goes through the browser's download and its memory is in Edge's renderer process, so those rows are empty.
- **Windows 11 Paint on the 200% monitor** shows a picture at 100% with two physical pixels per pixel; paintSimple shows one, by decision.

**What it shows.** paintSimple is below Windows 11 Paint on every row, which is milestone 7's condition, and below jspaint on every row but the zoom step, where the medians tie and jspaint's p95 is higher. The rows where paintSimple's own time is largest are the full-picture operations on 100 megapixels (fill, invert, rotate, undo) and the stretch to 200%.

## The optimisation pass

paintSimple before the pass (`9fa23b0`, whose code is milestone 7's `e44f78e`) against after it (`051a68c`): whole-picture passes split across threads, an undo step's tile deltas computed in parallel, the history's compression moved to a worker ([PLAN.md](../PLAN.md), Threads). The paintSimple rows of the comparison above, with its window, pictures and commands, run by [rows.py](../tools/bench/rows.py) ([tools/bench](../tools/bench/README.md)): the two builds alternated in one session, each running every row on a fresh window per round, two rounds. Fill, Invert Colors and the undo row on `white10k`, Rotate on `half10k`, the stretches on `grad4k`; the undo row follows the fill row in the same window.

Median of each round, p95 of each in brackets, ms:

| Row | Runs a round | `9fa23b0` | `051a68c` |
|---|---|---|---|
| Fill 10000x10000 | 10 | 265.0, 265.3 (298.4, 298.2) | 181.9, 184.5 (198.1, 199.6) |
| Invert Colors, 10000x10000 | 10 | 198.5, 198.2 (215.0, 215.1) | 115.7, 115.6 (132.1, 148.9) |
| Undo or redo of that fill | 10 | 199.1, 197.7 (199.9, 214.7) | 116.3, 115.4 (132.5, 116.6) |
| Rotate 90°, 10000x10000 | 10 | 336.8, 353.6 (367.4, 395.7) | 194.9, 202.1 (203.4, 205.2) |
| Stretch 4000x4000 to 50% | 10 | 44.0, 42.2 (56.4, 59.5) | 42.4, 41.6 (47.5, 43.5) |
| Stretch 4000x4000 to 200% | 10 | 321.2, 322.7 (367.9, 357.3) | 158.2, 170.3 (211.0, 206.3) |
| Private bytes after 20 fills (peak), MB | 20 | 1230, 1230 (1468, 1468) | 1233, 1231 (1234, 1234) |

**What it shows.** Every row that does a whole-picture pass on the UI thread is faster: by about a third for the fill, about two fifths for Invert Colors, undo, redo and the quarter turn, and about half for the stretch to 200%. The stretch to 50% is unchanged: its result is a quarter of the picture, and the row is mostly the dialog closing and the frame. The memory after 20 fills is the same; its peak during them is lower.

## Menus

A click on a menu title to the menu on screen, `psh action` with real clicks and Esc after each run ([tools/bench](../tools/bench/README.md), the menu row), each window topmost, 720x700 at (20,100) on DISPLAY2. paintSimple's File menu on a new picture, `051a68c` against `41410a6`, 120 runs each in one session; the native menu was a window with a Win32 menu bar, 120 runs in another session, in which `051a68c` gave 43.6. Median (p95), ms:

| Program | Click → menu |
|---|---|
| paintSimple `051a68c`, popup painted on `WM_PAINT` | 43.7 (46.2) |
| paintSimple `41410a6`, layered popup | 27.2 (29.6) |
| Native Win32 menu bar | 27.0 (29.1) |

`051a68c` with `--presenter gdi` and with `--presenter flip` gave 43.6 each: the canvas's swap chain plays no part.

The cause, in [menu_ref.py](../tools/bench/menu_ref.py)'s bare window: a click at its client (60,60) opens a 200x300 popup, timed at the popup's client (150,200), 60 runs per variant in one session; the docstring describes each. Median (p95), ms:

| Variant | Click → popup |
|---|---|
| `create`: made on the click, painted on `WM_PAINT` | 43.4 (45.4) |
| `create-anim`: the same, DWM's transitions on | 43.7 (46.1) |
| `shadow`: the same, `CS_DROPSHADOW` | 42.5 (46.1) |
| `reuse`: one hidden popup shown again | 44.1 (46.7) |
| `layered`: made on the click, its picture set with `UpdateLayeredWindow` before it shows | 27.5 (29.5) |
| `alpha`: kept shown at alpha 0, made opaque | 27.8 (30.3) |
| `offscreen`: kept shown off-screen, moved in | 27.2 (29.6) |
| `native`: `TrackPopupMenu` | 26.9 (29.7) |

**What it shows.** A window that has just been shown and paints on `WM_PAINT` reaches the screen one refresh later than a window whose picture DWM already holds: a layered window given its picture before it shows, or a window that is already shown. Making the window anew or reusing a hidden one, a drop shadow and DWM's transitions change nothing. paintSimple's menus are layered windows (`create_popup` in [menu.rs](../crates/app/src/menu.rs)), which open with a native menu's timing.
