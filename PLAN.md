# Plan: a native classic Paint for Windows

Status: milestones 1 to 4 done; milestone 5 (Win98 chrome and themes) is next. The evidence behind each decision is in [research/](research/): [foundations.md](research/foundations.md) (what to start from), [jspaint-map.md](research/jspaint-map.md) (jspaint's code and features, with `file:line` references), [languages.md](research/languages.md) (language and GUI stack, start-up measured on this PC) and [performance.md](research/performance.md) (input, drawing, presentation, measurement).

## Goal

A native, Windows-only replacement for Microsoft Paint, for personal use and possibly published on GitHub later: a minimal Windows 95/98-style interface with MS Paint's tools and behaviour, at or above MS Paint's speed and responsiveness, plus improvements. jspaint (MIT, cloned at `..\jspaint`) is the behaviour spec and the source of the algorithms ported.

## Decisions

| Topic | Decision | Why | Source |
| --- | --- | --- | --- |
| Platforms | Windows only (Windows 11 x64) | Win32 gives full control of input and presentation | user |
| Basis | A new program. jspaint's MIT code is ported as the behaviour spec; ReactOS Paint (LGPL) is read as a reference for classic Paint's Win32 behaviour, never copied or translated | ReactOS Paint is the only native classic-Paint codebase, but its licence would bind the project to LGPL/GPL, and its DPI handling, renderer, undo and UI would be rewritten anyway | user, from foundations.md |
| Licence | MIT, with jspaint's notice kept for the ported code | | user |
| Language | Rust (stable, MSVC target) with Microsoft's `windows` crate; no GUI framework | 26 ms to first frame measured here (Windows 11 Paint shows its window at about 426 ms); the program owns its message loop and presentation, which every Rust GUI framework takes away; strongest compiler checks for AI-written code | user, from languages.md |
| Window frame | Windows 98-style title bar drawn by the program, in the theme's colours, with Windows 11 snap layouts on the maximise button | | user |
| Art | jspaint's bitmaps (Microsoft-derived tool icons, cursors, option sprites, history icons) while the project is personal; replaced before any publication (see Assets) | | user |
| Transparency | In the first version: documents with alpha are opened, edited and saved with alpha intact (jspaint's transparent-document mode). Every tool writes its colour as-is and never blends; the eraser and colour eraser write fully transparent `0x00000000` in a transparent document; fill matches all four channels. Opening a file turns every fully transparent pixel into `0x00000000`, as a browser canvas does, so a fill is not stopped by colour differences nobody can see | MS Paint flattens PNG alpha | user; semantics from jspaint |
| 100% zoom | One image pixel is one physical screen pixel at every DPI. On the 200% monitor an image looks half the size it does on the 100% monitors | | user |
| UI scale | Integer factor `max(1, round(dpi / 96))`, recomputed when the window crosses monitors; pixel-art UI drawn at that factor, text at the exact DPI | Integer factors keep the Win98 pixel art crisp | decided here |
| Canvas resize handles | All 8 handles drag. Top or left grows or crops the canvas on that side, shifting the content | | user |
| Pixel output | Classic Paint's (GDI's) rules win where jspaint differs: 1-pixel outlines (jspaint uses WebGL's line rule), how a Bézier is flattened (jspaint draws 100 straight segments), line end points. The curve's one-bend stage is a cubic with the bend point doubled in both jspaint and ReactOS Paint, so it stays that. GDI is the test oracle | It replaces MS Paint, and GDI can be called in tests to compare against | decided here |
| Windows integration | Right-click > Edit on images; Open with, optionally default for chosen image types. No `mspaint` Run alias | | user |
| Name | Working name **paintSimple**: `paintSimple.exe`, settings under `%APPDATA%\paintSimple` | | user |
| Mouse wheel | Wheel scrolls vertically, Shift+wheel (and the tilt wheel) horizontally, Ctrl+wheel zooms at the pointer | | user |
| Image placement | Centred in the view on each axis where the image and its pad fit; where they do not, scrolled, the pad in from the content's edge (`View::origin`). While a canvas handle is held the status bar shows the new size and leaves the pointer's position out | Classic Paint and jspaint keep the image at the top left, where the top, left and top-left handles sit against the view's edge and dragging them outwards has no room; centred, every handle can be dragged outwards, as in Windows 11 Paint. The position would differ from the new edge by where in its grab area the handle was taken, a second, disagreeing pair of numbers | user |
| Largest edit | A canvas handle or a selection's stretch or `+` stops at 2^26 pixels (8192 x 8192, 256 MB at 4 bytes a pixel): past it a handle's outline stays at its last size within it and a selection keeps its size (`editor::MAX_PIXELS`) | jspaint stops only at the browser's canvas limit; here a handle dragged at 3% could ask for gigabytes, and a failed allocation aborts the process | decided here |
| Window animation | Off for paintSimple's own window (`DWMWA_TRANSITIONS_FORCEDISABLED`): DWM's window transitions are turned off for it, so it appears at once | With Windows' animation effects on, DWM fades and scales a new window in and shows its content in its own colours only once that ends: launch to paintSimple's first exact frame measured 58.6 ms without it, 115.1 ms with it (median of 8, GDI presenter) | user |
| Read formats | As many as feasible: every WIC codec Windows has (Store extensions included), plus Rust decoders for what WIC lacks | Opening is cheap to widen; saving stays with the formats a Paint user expects | user |

## Architecture

Detailed reasoning: [performance.md](research/performance.md) (pipeline) and [languages.md](research/languages.md) (stack).

- **Threads.** The UI thread owns the window procedure and never blocks: it drains `WM_MOUSEMOVE` as it arrives and does only tiny work per message (one line segment into the document, a dirty-tile mark). A render thread presents. Workers run anything that can take longer than a frame: fill on large regions, stretch, rotate, codecs, undo compression.
- **Input.** Plain `WM_MOUSEMOVE` with `SetCapture`, coordinates through `GET_X_LPARAM`; no raw input (it floods with high-polling-rate mice), no `GetMouseMovePointsEx` (unreliable across mixed-DPI monitors). `WM_CAPTURECHANGED` cancels the stroke. Pen through `WM_POINTER` history.
- **Document.** One contiguous 32-bit BGRA buffer, with a 64x64 tile grid over it for dirty tracking, undo and GPU upload. Opaque documents keep alpha at 255.
- **Presentation.** A D3D11 flip-model swap chain on a child window covering only the canvas view (frame-latency waitable object, maximum latency 1, `Present(0)`), drawing the visible image region with nearest-neighbour sampling (box-filtered below 100%), the pixel grid and all overlays in one shader. The shader maps screen pixels to image pixels with the same integer arithmetic as the GDI presenter and reads texels with `Load`, so the two show identical pixels at every zoom ([render.rs](crates/core/src/render.rs) defines each pixel; a test compares the two on the hardware device and WARP); sampling with texture coordinates, as Direct2D's `DrawBitmap` does, matches at whole multiples but can pick the neighbouring pixel at isolated rows and columns at other zooms (GPU sub-texel precision). Transparent pixels show over jspaint's classic checkerboard, as jspaint shows a transparent canvas, in both presenters. A GDI presenter behind the same interface draws the first frame while the D3D11 device is created on a worker (164-212 ms on this PC) and is the fallback without a GPU. Present only when something changed. Chosen from measurements ([measurements.md](research/measurements.md)): even composed, the swap chain shows a click 7.5-8 ms sooner than GDI at the median and 11-12 ms at p95, and without screen capture DWM runs it as independent flip.
- **Editor.** paint-core's `Editor` owns the document, the history, the current tool and each tool's state. The shell turns window messages into its pointer, key and text events and carries out the `Response` each returns: what to repaint, capture or release the mouse, a timer for the airbrush, a changed view. Everything the editor does runs under `cargo test` without a window.
- **Overlays never touch the document.** A tool in progress shows in two kinds of overlay. Layers are image-space pixels with coverage, composed over the document as each row is drawn: a shape's preview, rasterised by the same code that commits it, so committing writes exactly the preview's pixels; a floating selection, its own buffer plus mask moved by an offset; an open text box. Marks are screen-space outlines, paths and handles (dashed, inverting, solid or dotted), defined once in render.rs's `mark_pixels`, which both presenters and the handles' hit tests use.
- **Undo.** Copy-on-first-write of touched tiles (a tile of one repeated value is saved as that value, which avoids page-faulting fresh memory on a whole-image fill), stored at commit as XOR deltas compressed with LZ4 in jobs the app runs on a worker; the same delta undoes and redoes, so jspaint's history tree, its redo rule, soft nodes and in-place updates (`make_or_update_undoable`) need nothing extra. Invertible operations (invert, flips, 90-degree rotations) store no pixels; crop and canvas resize store the strips cut off. History is capped in bytes (default a quarter of RAM), not steps; over the cap the oldest states go first, never the current one. The presenter checks the document's size epoch before using dirty rectangles, since undo can change the size.
- **UI.** Everything self-drawn, Win98-style: title bar (`WM_NCCALCSIZE`/`WM_NCHITTEST`, `HTMAXBUTTON` for snap layouts), menu bar and popup menus with keyboard access, tool box, options area, colour box, status bar, scroll bars, dialogs. A small widget layer, themed from the Windows system-colour names jspaint's schemes use ([jspaint-map.md](research/jspaint-map.md) section 5).
- **Services.** Codecs through WIC, plus own writers for ICO/CUR and a quantiser for indexed saves; text tool through GDI into a DIB (aliased, or grayscale antialiased, never ClearType); clipboard writes "PNG" + `CF_DIBV5` and reads them in that order; `IFileOpenDialog`/`IFileSaveDialog`; drag-and-drop of files.
- **Files.** A file is read or written on a worker while the program is busy: the status bar names the file, the canvas, editing keys and every command that changes the picture or starts another file operation do nothing, View, zoom, scrolling and the tool and colour boxes stay live, and a close waits for the operation. A modal progress dialog was the alternative; reads take well under a second for ordinary pictures, and the picture must not change between the save's snapshot and marking it saved. Saving re-reads the file in every format but PNG and, when the pixels differ, shows them as an undoable "Save As <format>" step (jspaint's `update_from_saved_file`). "Save changes to <name>?" comes before New, Open, a recent file and exit, as in Paint 98, and after decoding for a dropped picture; a dropped file that is no picture is tried as a palette, as jspaint does.
- **Settings and crash recovery.** Settings are `settings.ini` in `%APPDATA%\paintSimple`: `key=value` lines, unknown keys kept, written through a temporary file and a rename so a crash leaves the old file or the new. They hold the theme, View's parts, the window's normal rectangle and maximized state (not when `--pos` placed it), the 4 recent files, a palette that differs from the default, and the text font; the recent list is re-read before each change, so instances do not drop each other's files. Crash recovery writes unsaved work as PNG to `%LOCALAPPDATA%\paintSimple\recovery` once the history has been still for 2 s (30 s at most), never during a stroke; a lock file opened without sharing and deleted on close marks a running program's copy, so a copy whose lock opens belongs to a program that ended, a power cut included. `--data-dir` moves both, `--unattended` answers message boxes from a queue for tests and measurement (crates/app/src/args.rs).
- **Crates.** A core crate (document, tools, rasterisers, undo, codecs' pixel logic) with `#![forbid(unsafe_code)]`, testable without a window; a Win32 shell crate where all `unsafe` FFI lives, each block justified (`clippy::undocumented_unsafe_blocks`); a measurement-harness crate.
- **Start-up budget.** Under 100 ms to a usable window: user32, gdi32 and comctl32 only before the first paint; WIC, D3D11, DirectWrite, the font list, dialogs and OLE loaded on first use; a file named on the command line decoded on a worker in parallel with window creation. The `windows` crate imports every function it calls statically, so shell32, ole32 and advapi32 are delay-loaded (crates/app/build.rs); crash recovery looks for a copy to offer on a worker after the first paint.

## Scope

### Core: MS Paint 98 behaviour, ported from jspaint

The 16 tools with their options and modifiers; File New/Open/Save/Save As/Exit; Edit Undo/Repeat/Cut/Copy/Paste/Clear Selection/Select All/Copy To/Paste From; View Tool Box/Color Box/Status Bar/Text Toolbar, Zoom (Normal, Large, Zoom To Window, Custom, Show Grid, Show Thumbnail), View Bitmap; Image Flip/Rotate, Stretch/Skew, Invert Colors, Attributes, Clear Image, Draw Opaque; Colors Edit/Get/Save. Full list with jspaint's implementation: [jspaint-map.md](research/jspaint-map.md) section 2.

### Added

- **Resize handle follows the visible edge.** When an edge of the image is on screen but its midpoint is not, the edge's middle handle sits at the middle of the edge's visible part: the intersection of the edge with the view, recomputed on scroll, resize and zoom. Fully visible edges look as before.
- **Zoom to Window button** in the tool box, calling the same function as View > Zoom > Zoom To Window (fit the whole image in the canvas view, at the largest whole percent that fits).
- **All 8 canvas handles resize** (see Decisions); the view scrolls so the content under the pointer stays put.
- **Ctrl+Mousewheel zooms** at the pointer, one notch per step of a fixed ladder in percent: 3, 4, 5, 6, 8, 9, 11, 13, 16, 19, 23, 28, 33, 40, 50, 58, 69, 83, 100, 119, 142, 170, 200, 245, 300, 346, 400, 500, 600, 700, 800, 1000, 1200, 1400, 1700, 2000, 2400, 2800, 3300, 4000, 4800, 5600, 6600, 8000. These are the owner's IrfanView steps (about 1.19x each, landing on whole multiples where one is near), extended past 4000% by doubling the octave below to keep jspaint's 80x maximum; the steps between 100% and 400% keep the jump small when a large image is already near full screen; precision touchpads add up their small deltas to whole notches. Plain wheel scrolls vertically, Shift+wheel and the tilt wheel horizontally.
- **Zoom is a whole percent from 3% to 8000%**, for the wheel, Custom Zoom and Zoom To Window alike, so the screen-to-image mapping is exact integer arithmetic. A screen pixel shows the image pixel under its centre; at a zoom that is not a whole multiple some image pixels are one screen pixel wider than others, as in IrfanView.
- **Transparency editing** (see Decisions).

### jspaint extras: proposed defaults

Not on the removal list and not core MS Paint ([jspaint-map.md](research/jspaint-map.md) section 3.2). These are defaults chosen here; any can be flipped.

| Feature | Default |
| --- | --- |
| History window and non-linear undo (branches kept) | Keep: the undo design supports it at no extra cost |
| Local autosave | Keep as crash recovery: unsaved work written in the background to `%LOCALAPPDATA%`, offered at the next start; no Manage Storage |
| Black-and-white mode with jspaint's threshold and dither dialog | Keep |
| Third colour (Ctrl+click a swatch, Ctrl+draw) | Keep |
| Several tools selected at once (Shift-click in the tool box) | Drop |
| Ctrl+Select crops; Shift+Fill replaces a colour everywhere | Keep |
| Arbitrary-angle rotation; stretch above 500%; zoom below 100% at any percent | Keep (any whole percent from 3%: see Added) |
| +/- resize brushes and selections; Ctrl+, and Ctrl+. rotate | Keep |
| Fullscreen (F11) | Keep |
| Vertical Color Box | Drop |
| Vertical text | Stretch goal |
| Head Tracker; Project News, update check, menu badges; pride-month title; Konami easter egg | Drop |
| About box | Keep a minimal one under Extras: version, licence, credits (jspaint) |
| Drag-and-drop open | Keep (files) |
| Palette formats for Get/Save Colors | RIFF `.pal` (MS Paint's) and GIMP `.gpl` |
| Windows `.theme` loading; PDF open; palette from indexed images | Drop |
| Read formats | Through WIC: BMP, PNG, JPEG, GIF, TIFF, ICO, JPEG XR, DDS, and whatever Store extensions add (WebP, HEIF/AVIF, camera RAW; WebP, RAW and AV1 are installed here). Through Rust decoders: TGA, PCX, Netpbm (PBM/PGM/PPM/PAM), QOI, OpenEXR, Radiance HDR, JPEG XL, PSD (flattened composite), CUR and ANI (first frame), ICNS, SVG (rasterised); the BMP variants WIC refuses, if any. Each decoder is loaded on first use, so none costs start-up time |
| Save formats | PNG, BMP 1/4/8/24/32-bit, JPEG, GIF, TIFF, ICO; WebP is read-only (WIC has no WebP encoder) |
| Recent files | Keep (File menu, native list) |
| Grid from 400% zoom | Keep (MS Paint's rule) |
| Text antialiasing | A toggle in the Fonts toolbar; default aliased, as in classic Paint |

### Removed

Touch features; Load from URL; File > Upload to Imgur; printing; Set as wallpaper; links that open a web image in the app; multi-user collaboration; Extras > Draw Randomly; every theme except Classic Light, Classic Dark and Occult; Extras > Enlarge UI; Extras > Dwell Clicker; Extras > Speech Recognition; Extras > Quick Undo Button; animated GIF from document history; spellcheck; Help; links; every language except English. Also everything browser- or Electron-specific ([jspaint-map.md](research/jspaint-map.md) section 1.7). The code each item touches: [jspaint-map.md](research/jspaint-map.md) section 3.1.

### Stretch goals

Middle-drag (or Space+drag) panning; Image > Resize with smooth (bilinear/bicubic) resampling beside the pixel-exact Stretch; layers; vertical text; more palette formats; images dragged in from browsers; the colour under the pointer in the status bar.

## Pixel output and behaviour reference

- **Order of authority**: this plan's additions and removals, then classic Paint (GDI's rasterisation rules), then jspaint.
- **GDI as oracle**: each rasteriser (line, rectangle, ellipse, rounded rectangle, polygon, curve, thick outlines) has a differential test against GDI drawing into a DIB section over many random inputs, and a million-case run of each. The rasterisers themselves are native Rust: GDI clears alpha and costs a call per primitive. Pens up to 6 pixels wide match GDI exactly; from 7 GDI widens differently and the rasterisers approximate it, which no Paint tool reaches. The rules and their evidence: [gdi-raster.md](research/gdi-raster.md).
- **Paint's GDI calls and pens** ([gdi-raster.md](research/gdi-raster.md) section 6): Pencil and Line draw `LineTo` and then the end pixel. Rectangle, Ellipse and Rounded Rectangle use an inside-frame pen, so the outline stays inside the dragged box (jspaint: "show the outline inside"; ReactOS uses a solid pen); Rounded Rectangle's corner is 16 by 16. Polygon fills with `ALTERNATE`. The Curve's one-bend stage is the cubic `[p0, p2, p2, p1]`. Brush, Eraser and Airbrush strokes walk jspaint's Bresenham line between pointer positions (4-connected for Brush tips over one pixel), since classic Paint's walk for them is not known from any source.
- **jspaint as spec** for everything GDI doesn't define: tool options, modifiers, selection behaviour, brush shapes and stamping, airbrush density, dialogs, menus ([jspaint-map.md](research/jspaint-map.md) sections 2 and 7.2).
- **Behaviour checklist**: jspaint-map section 2 plus the 16 scenarios of js216/mspaint ([foundations.md](research/foundations.md)), as replays through the editor's public API ([crates/core/tests/checklist.rs](crates/core/tests/checklist.rs)), and in the real app through posted messages in both presenters ([tools/appdrive/compare.py](tools/appdrive/compare.py)). Posted messages leave the owner's mouse and focus alone; `SendInput` would move the mouse, so it runs only with the owner's OK.

## Assets

- jspaint's Microsoft-derived bitmaps are used while the project is personal ([jspaint-map.md](research/jspaint-map.md) section 6 lists each file and its origin). They live in one folder of their own ([crates/app/assets/jspaint/](crates/app/assets/jspaint/)), listed in an asset manifest that records each file's origin ([crates/app/assets/MANIFEST.md](crates/app/assets/MANIFEST.md)), so the publishing check can name every one still in use. The app embeds them as palette-and-index arrays a committed script converts them to, so no image decoder loads at start-up.
- Before anything is published: tool icons rasterised from jspaint's MIT SVGs and hand-corrected, new cursors, option sprites and history icons; Classic Dark credited to its CC BY-SA 3.0 scheme (tpenguinltg) or recoloured; Occult's scheme checked or recoloured; long status-bar descriptions reworded. Message-box icons and sounds come from Windows at run time from the start.

## Windows integration

- Windows 11 Paint (`Microsoft.Paint` 11.2609) is installed; `mspaint.exe` is only its app execution alias. The image "Edit" entry is Paint's packaged COM verb `EditInPaint` (CLSID `2430F218-B743-4FD6-97BF-5C76541B4AE9`); there is no static `shell\edit` key under `HKCR\SystemFileAssociations\image`. PNG's default handler is IrfanView.
- The app installs and uninstalls its own per-user keys from a menu item: an `edit` verb under `HKCU\Software\Classes\SystemFileAssociations\image\shell` (left alone if another program's is there), and an `Applications\<exe>` entry with `SupportedTypes` plus a `paintSimple.Image` ProgID listed in each readable extension's `OpenWithProgids` for Open with. Uninstall removes exactly those values and keys and prunes keys left empty; the code takes the root key as a parameter and its tests run against a scratch key under `HKCU\Software`. Hiding Paint's own "Edit with Paint" by listing its CLSID under `HKCU\Software\Microsoft\Windows\CurrentVersion\Shell Extensions\Blocked` is untested for a packaged verb; tried in the integration milestone.

## Toolchain and repository

- Rust stable, `x86_64-pc-windows-msvc`. The manifest is embedded through a `.rc` file, which works from any path (an absolute `/MANIFESTINPUT:` linker argument breaks at a comma in the path, LNK1117).
- `.cargo/config.toml` pins the MSVC v143 linker (`[env] VCToolsVersion = "14.44.35207"`); unpinned, cargo links with the Build Tools' default v145.
- Static CRT (`+crt-static`), so the exe is one file without the VC++ redistributable.
- Few, stable dependencies: `windows`/`windows-sys`, `lz4_flex`, `embed-resource`. No GUI framework.
- Checks: `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test` (includes the GDI differential tests).
- The start-up probes and timing scripts are kept in [research/probes/](research/probes/).

## Milestones

Each ends when its "done when" is shown by running it, not by reading code.

1. **Repository and skeleton.** Cargo workspace (core, shell, harness), pins, manifest, lints, project `CLAUDE.md`. Done when a blank per-monitor-v2 window builds in release here and the checks pass. **Status:** done.
2. **Prototype the risky parts.** Own window procedure with integer UI scale crossing the 100% and 200% monitors; GDI first frame with the D3D11 device on a worker; the flip-model canvas child window; pencil strokes into a BGRA document; zoom (Ctrl+wheel) and scrolling; the measurement harness (start-up through `CreateProcess` and window events; click-to-photon through posted mouse messages and Desktop Duplication, with a `SendInput` mode kept for comparisons with other programs, run only with the owner's OK since it moves their mouse). Settles [performance.md](research/performance.md) section 9: device-creation timing, whether the child swap chain gets an overlay plane on the RTX 3080 (landscape and the rotated portrait monitor), GDI against flip-model latency. Done when a usable window appears in under 100 ms and the default presenter is chosen from measurements. **Status:** done (first frame 55-57 ms, default `auto` with `Present(0)`; [measurements.md](research/measurements.md)).
3. **Document core.** Rasterisers with their GDI differential tests, flood fill (span fill, exact colour, 4-connected), brushes, undo deltas and the history tree, transparency semantics. Done when the tests pass, including a random-replay test that undoes everything back to the original bytes and redoes to the final ones. **Status:** done. The rasterisers match GDI with no difference in the million-case runs ([gdi-raster.md](research/gdi-raster.md)); brushes match jspaint's pixels ([tools/jspaint-oracle](tools/jspaint-oracle/README.md)); the random replays pass, the long one included.
4. **Tools.** The canvas shader (above: exact mapping, pixel grid, overlays) in place of the prototype's Direct2D draw; all 16 tools and their options; selections (rectangle and free-form, opaque and transparent, move, stretch, smear, stamp, arrow-key nudge, Ctrl+Select crop); text tool; magnifier; colour box and Pick Color; the 8 canvas handles with the visible-edge midpoint; the Zoom to Window button. Done when the behaviour checklist passes. **Status:** done. The checklist's replays cover the twelve js216 topics that are about tools (menus, dialogs, files and clipboard belong to milestones 5 and 6) and jspaint-map 2.2-2.4's tools, keys and mouse modifiers; compare.py shows the GDI and GPU presenters identical through every overlay at UI scales 1 and 2. Left for later milestones: the Fonts toolbar (milestone 5's widget layer; until then text uses a default font, set through `Editor::set_font`) and Image menu commands acting on a floating selection (milestone 6).
5. **Win98 chrome and themes.** Title bar with snap layouts, menus with keyboard access, tool box, options area, colour box, status bar, scroll bars, the dialog framework; Classic Light, Classic Dark, Occult. Done when every menu item works by mouse and keyboard in all three themes at 100% and 200%.
6. **Files and dialogs.** WIC open/save, BMP depths with quantiser, ICO/CUR, clipboard, Copy To/Paste From, Get/Save Colors, drag-and-drop, recent files, settings, crash recovery; Attributes, Stretch/Skew, Flip/Rotate, Edit Colors, Custom Zoom, History windows. Done when round-trip tests pass for every format and the dialogs match jspaint's options.
7. **Integration and measurement.** Edit verb and Open with (install and uninstall); the full comparison with Windows 11 Paint, jspaint and, if obtained, classic Paint ([performance.md](research/performance.md) section 8); fixes for whatever the numbers show. Done when the comparison table is filled in and the app is at or below MS Paint on every row.
8. **Before publishing** (only if publishing): replace the Microsoft-derived art, check every file's licence, write the README.

## Later decisions

- **The final name**, if paintSimple stays a working name (it sets the exe and settings folder names).
- **Classic mspaint.exe for the benchmarks**: extracting it from Microsoft's own Windows 10 ISO is the clean source; whether your Windows licence covers that is your call (milestone 7).
- **Measurement tools to download**, each to approve: PresentMon, the Windows ADK's WPR/WPA, RAMMap (milestone 7; milestone 2 manages with the harness alone).
- **Hiding Windows 11 Paint's "Edit with Paint"** entry, if the Blocked key works on it (milestone 7).
