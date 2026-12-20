# paintSimple

A native, Windows-only replacement for Microsoft Paint: Windows 98-style, self-drawn UI, Rust on raw Win32 through Microsoft's `windows` crate, no GUI framework.

- [PLAN.md](PLAN.md) holds the decisions, architecture, scope and milestones. Read it before any work; a change to a decision goes there, with its reason.
- [research/](research/) holds the evidence behind the plan, one topic per file; [research/jspaint-map.md](research/jspaint-map.md) maps jspaint's code with `file:line` references.
- `..\jspaint` is the behaviour spec (MIT, mapped at commit `53be67ab`): read it, never edit it. A source file holding ported code says so at its top and points to [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md), which carries the licence of every project code is ported from.
- ReactOS Paint is LGPL: read it for classic Paint's behaviour, never copy or translate its code.

## Layout

- `crates/core` (`paint-core`): document, view geometry, coverage masks, rasterisers, fills, brushes, undo history, software rendering. `#![forbid(unsafe_code)]`; everything in it runs under `cargo test`.
- `crates/gdi-oracle`: test-only; draws through GDI into a DIB section and compares paint-core's rasterisers with it, pixel for pixel and path vertex for vertex. The million-case runs: `cargo test --release -p gdi-oracle --tests -- --ignored --nocapture`. [research/gdi-raster.md](research/gdi-raster.md) records the GDI rules and Paint's pen choices.
- `crates/app` (`paintsimple`, builds `paintSimple.exe`): the Win32 shell. Every `unsafe` block carries a `// SAFETY:` comment; clippy enforces it.
- `tools/harness` (`psh`): start-up, click-to-photon and command timing, for paintSimple or any program. A cargo project of its own, built from its folder; its README has the commands.
- `tools/bench`: the comparison with Windows 11 Paint and jspaint that [research/measurements.md](research/measurements.md) records: its pictures, opening each program in place, the set-up clicks and keys. Its README is the recipe. All of it is real input (`SendInput`), so it runs only when nobody is using the PC.
- `tools/art`: paintSimple's own art, every bitmap the app embeds ([crates/app/assets/MANIFEST.md](crates/app/assets/MANIFEST.md)). `sprites.py` draws it as code (grids and shapes, [pixels.py](tools/art/pixels.py)). `py -3 tools/art/page.py` writes a draft of the PNGs and `tools/art/out/icons.html`, which shows each bitmap and glyph beside the jspaint bitmap it replaced, on the colour the app draws it on, per theme (`icons.html#dark,4` picks theme and zoom); a drawing reaches the app only once the owner approves it, through `py -3 tools/art/sprites.py` and `crates/app/assets/convert.py`.
- `research/probes/`: the planning phase's start-up probes, kept as the evidence behind [languages.md](research/languages.md).

## Build and check

```powershell
cargo build --release
```

```powershell
cargo fmt --all -- --check; cargo clippy --workspace --all-targets -- -D warnings; cargo test --workspace
```

Build traps on this PC: `.cargo/config.toml` pins `VCToolsVersion = "14.44.35207"` (otherwise cargo links with v145) and the static CRT, and the manifest goes in through `crates/app/app.rc`. `py -3 research/probes/pe_info.py target/release/paintSimple.exe` shows the linker version and imports: expect 14.44 and no `VCRUNTIME140.dll`.

An executable for other people comes from `py -3 tools/release.py`, never from a plain `cargo build --release`, which leaves crate source paths holding the Windows user name in it. The script maps them away, builds into `target/dist` and fails if the executable still holds a local path.

To prove a new test fails, `py -3 tools/break_check.py <file> <old> <new> -- <cargo test arguments>` breaks the line it guards, runs it and restores the file byte for byte. After a change to a `Cargo.toml` or `Cargo.lock`, `py -3 tools/notices_check.py` fails when [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) misses a crate linked in, and `py -3 tools/licences.py` writes the crates' licence texts, which the About box shows, to [THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt); `tools/release.py` refuses to build when either is out of date. `py -3 tools/descriptions.py list` writes every status-bar description to `descriptions.md` for rewording, and `apply` writes the reworded column back into the source.

## Running it in tests

The options for tests and measurement are in [crates/app/src/args.rs](crates/app/src/args.rs) (`--presenter`, `--pos`, `--noactivate`, `--exit-after-first-frame`, `--timing-log` and others). Open test windows with `--noactivate` at a `--pos` on a chosen monitor; drive them by posting mouse messages to the `paintSimple.View` window, which leaves the real cursor alone. [tools/appdrive/appdrive.py](tools/appdrive/appdrive.py) does this (open, pick a colour, drag an opacity slider, draw a stroke, Ctrl+wheel) and captures the window with `PrintWindow`, which stays right while other windows cover it, as a screen grab does not. Its `key` gives a key Ctrl, Shift or Alt through the app's own input state, leaving the real keyboard and focus alone. It starts the app `--unattended` with a `--data-dir` of its own, so no message box or file dialog shows (a message box is logged to `messages.log` and answered from a queue; a file dialog takes a queued path, Cancel when none is queued) and the owner's settings and crash recovery stay untouched; its `command`, `file`, `answer` and `drop` drive the File menu's flows, and `command` also opens the dialogs and tool windows and sets the theme. [tools/appdrive/compare.py](tools/appdrive/compare.py) runs a scenario covering every overlay in both presenters and fails when their pixels differ or a window-only behaviour (keys, the colour swap) is wrong: run it after a change to rendering, marks or input. [tools/appdrive/menus.py](tools/appdrive/menus.py) runs every menu item by mouse and by keyboard (Cut, Copy and the Explorer entries only highlighted, since they change the clipboard or the machine), the menu loop, the scroll bars and the recent files, checks each effect a capture or the window's geometry shows, and captures every menu open in all three themes: run it after a change to the menus, the chrome, the layout or a command. [tools/appdrive/dialogs.py](tools/appdrive/dialogs.py) captures the frame, every dialog, a message box and the tool windows in all three themes and checks the frame's hit test (`HTMAXBUTTON` over the maximise button is what offers snap layouts): run it after a change to the frame, a dialog or `panel.rs`, with [tools/appdrive/effects.py](tools/appdrive/effects.py), which checks what the dialogs, the tool windows, the caption buttons, fullscreen and panning do to the picture and the window. A dialog's own messages (a value out of range) show even `--unattended`: a test that opens the dialog closes them. `SendInput` moves the user's mouse: ask before using it. appdrive's one use of it, a move of zero pixels that wakes displays Windows has turned off, the owner has agreed to; a test on the DisplayPort monitor (the 200% one, `--monitor 2`) fails while that monitor is switched off at its own button, since it then leaves the desktop. [tools/appdrive/present_mode.py](tools/appdrive/present_mode.py) measures the swap chain's present mode and present-to-screen time with PresentMon, which needs administrator rights: it asks for them with a UAC prompt, so it runs only with the owner at the PC.
