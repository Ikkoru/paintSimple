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

Build `06580e5` plus `--no-transitions`; window at (100,100), 1000x700 on DISPLAY2, topmost, not activated; the probe is the grey workspace (808080) at view point (750,100), a colour only the program's own drawing produces. 30 runs after 3 warm-up runs, ms:

| Presenter | launch → window | launch → first frame | window → first frame |
|---|---|---|---|
| `gdi` | 25.9, 30.7, 23.5-31.7 | 55.4, 62.4, 47.3-65.4 | 28.6, 36.0, 21.7-36.2 |
| `auto` (GDI, then the swap chain) | 28.8, 32.3, 25.2-43.6 | 57.1, 66.1, 46.5-77.3 | 27.4, 36.8, 21.4-37.3 |
| `flip` (swap chain only) | 28.2, 30.5, 25.1-30.5 | 185.0, 199.2, 174.7-199.9 | 156.2, 170.7, 146.8-171.1 |

The program's own `--timing-log` marks agree: process creation to the first GDI paint about 35 ms, to `D3D11CreateDevice` returning about 165-200 ms. Two variants changed nothing measurable, in runs alternated with the committed build: delay-loading `d3d11`, `d2d1`, `dwmapi` and `oleaut32` (the render thread loads them at once anyway, while the UI thread creates its windows), and starting the device only after the first GDI paint (the GDI paint came about 3 ms sooner, the composed frame landed on the same refresh, and the swap chain took over about 35 ms later).
