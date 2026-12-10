# Start-up probes

Throwaway programs behind the start-up figures in [../languages.md](../languages.md), *Measurements on this PC*; kept because the prototype milestone in [../../PLAN.md](../../PLAN.md) starts from them and the measurement milestone reuses the scripts. The other probes (C++, C#, winit, egui, iced, Slint) were not kept; languages.md describes them.

- `rust-win32/`: raw Win32 window through `windows-sys`, GDI `BitBlt` from a DIB section, manifest embedded through `app.rc`.
- `rust-d2d/`: the same window presenting through a D3D11 + DXGI flip-model swap chain (frame-latency waitable object, maximum latency 1) with Direct2D on top; `timing.rs` reports first-frame time from the process creation time.
- `.cargo/config.toml` in each pins the MSVC v143 linker (`VCToolsVersion`); without it cargo links with v145.
- `run_probe.py <exe> <runs>`: launches a probe repeatedly and summarises the times each run reports through `PROBE_OUT`.
- `window_poll.py <exe> <image-name> <runs> [--close]`: launch-to-visible-window time for any program, Windows 11 Paint included.
- `pe_info.py`: reads an executable's linker version and imports (checks the v143 pin and the static CRT).
- `results-2.txt`: the idle-machine run quoted in languages.md.

Build with `cargo build --release` inside a probe folder. Each probe closes its own window after the first frame.
