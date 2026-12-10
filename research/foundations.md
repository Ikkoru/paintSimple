# Foundations for a native classic-MS-Paint program

Research date: 2026-12-10. Markers: **[S]** verified by reading the source or the repository itself (clone, `gh api`, GitLab API); **[D]** taken from a README, project page or web search result only; **[I]** my inference from what was read. Nothing was built or run.

## Verdict

**Yes, one candidate is a better starting point than jspaint for a *native* program: ReactOS Paint** (`base/applications/mspaint` in the ReactOS tree, C++ / Win32 / ATL / GDI). It is the only actively maintained, open-source, Windows-native program that already behaves like the classic (95/98/XP) Paint tool for tool. Every other native option either imitates a different program (Paint.NET, Deluxe Paint, pixel-art editors), is an unlicensed or toy project, or is Microsoft's own binary repackaged. No native port of jspaint exists.

What it offers, verified in source **[S]**:

- About 11,000 lines of C++ in 18 `.cpp` files plus headers, one `.rc` per language (31 languages). Small enough to read in full.
- All 16 classic tools with the classic modifiers: free-form and rectangle select (free-form builds a polygon mask), eraser (right-drag replaces the foreground colour with the background colour, as in Paint), fill (`ExtFloodFill`, exact-colour), pick colour (returns to the previous tool), magnifier (12.5%–800%, grid from 400%), pencil, brush (4 shapes × sizes), airbrush, text, line, curve (two bend points, as in Paint), rectangle, polygon (double-click or click on the start point closes it), ellipse, rounded rectangle. Shift constrains lines, shapes and freehand strokes.
- Selection behaviour: opaque/transparent mode (Image > Draw Opaque and the tool-options icons), Ctrl-drag copies, Shift-drag smears (stamps a trail), Ctrl+Plus/Minus resizes tools and selections, right-click context menu, crop to selection, Copy To / Paste From.
- Text tool on an overlaid EDIT control with a font toolbar (font, size, bold, italic, underline).
- Image menu: Flip/Rotate, Stretch/Skew (dialog with percent and degrees, applied to the selection or the whole image), Invert Colors, Attributes (width/height in inches/cm/pixels, black-and-white option, file date/size/resolution), Clear Image.
- Colours: Modern/Old/Grayscale/Monochrome palettes, double-click a palette cell to edit it through the standard colour dialog (as in Paint), Edit Colors menu.
- View: toolbox/palette/status bar toggles, thumbnail ("miniature"), View Bitmap full screen, grid.
- File: BMP/PNG/JPEG/GIF/TIFF through GDI+, set as wallpaper (tiled/centred/stretched), Send (MAPI mail), 4-entry recent-file list.
- 10 undo steps (`HISTORYSIZE 11`), stored as partial-rectangle snapshots, with redo.
- Drawing goes through GDI (`Ellipse`, `RoundRect`, `Polygon`, `PolyBezier`, `ExtFloodFill`). **[I]** Classic Paint was itself a GDI program, so this gets Paint's aliased pixel shapes for free, where jspaint has to emulate them in JavaScript.

What it lacks or does worse, verified in source **[S]** unless marked:

- **No DPI awareness.** The manifest declares only Common Controls v6; no `dpiAware`/`dpiAwareness`. Toolbox icons are a 256×16 strip of 16-pixel bitmaps; toolbox buttons (25 px), palette cells (16 px), tool-options panel (140 px) are fixed pixel constants. On a 150% display Windows will bitmap-stretch the whole window (blurry). Fixing this is real work: per-monitor DPI handling plus integer-scaled or redrawn icons.
- **Rendering cost grows with image size.** Every `WM_PAINT` allocates a client-sized DIB *and* an image-sized DIB, copies, then `StretchBlt`s the whole image; every mouse move during drawing invalidates the whole canvas; freehand tools re-render the entire stroke from its point list on every move (O(n²) over a stroke). **[I]** Fine at screen-sized images, likely sluggish on large images and long strokes. This is the main thing that "fast" would need rewritten: a persistent back buffer, dirty-rectangle invalidation, incremental stroke drawing.
- Airbrush sprays only when the mouse moves: there is no timer anywhere in the code, so holding still does not keep spraying as Paint does.
- Undo is 10 linear steps (better than Win98's 3, far short of jspaint's unlimited, branching history).
- Printing is a bare `BitBlt` to the printer DC at 0,0 with no scaling (the code says "TODO: Test whether it actually works"); Page Setup is a dummy dialog ("DUMMY: Shows the dialog only"); File > Page View, File > From Scanner or Camera and Edit > Invert Selection are menu items with no command handler. Vertical text is a disabled TODO button. True 1-bpp monochrome mode is open (CORE-15990); the PR implementing it (#9277) was closed unmerged on 2026-10-02.
- Settings are read and written under `HKCU\Software\Microsoft\Windows\CurrentVersion\Applets\Paint`, the same key real MS Paint uses; a fork should move them.
- Code style: global singletons (`toolsModel`, `imageModel`, `selectionModel`, `canvasWindow`, `mainWindow`), fixed constants, ATL `CWindowImpl` message maps, Win32 dialogs from `.rc`. Readable and well-commented, not elaborate.
- Built inside the ReactOS tree: it links ReactOS's own ATL (`atl_classes`), includes `ui/CWaitCursor.h` and ReactOS `debug.h`, and uses the ReactOS CMake macros. It does not build standalone as-is (but see RPaint below).
- **[I]** Look: it uses stock Win32 controls (toolbar, status bar, dialogs). On Windows 11 these get Windows 11 visual styles through the comctl32 v6 manifest. Classic 3D rendering of the controls is reachable by dropping visual styles, but the title bar and menu bar stay Windows 11 unless custom-drawn. jspaint's Win98 look, by contrast, is self-drawn CSS. This cost applies to every native foundation.

**A standalone build already exists: [katahiromz/RPaint](https://github.com/katahiromz/RPaint)** ("Independent ReactOS Paint"), by Katayama Hirofumi MZ, who is also the main ReactOS Paint maintainer (211 of the folder's commits since 2017). It copies the ReactOS files with `reactos2rp.sh`, adds a standalone `CMakeLists.txt`, and pulls ReactOS's ATL as the [RATL](https://github.com/katahiromz/RATL) submodule (LGPL-2.1). README says it was tested with RosBE, Visual Studio 2015 and 2019 and runs on Windows XP and later **[D]**; x86/x64 zips are attached to its releases **[S]**. But its last sync is **2024-05-16** **[S]**, so it misses about two and a half years of upstream work (dithering, grayscale palette, zoom/cursor/colour-picker/scroll fixes, low-memory handling). The right move would be to take the current ReactOS files and reuse RPaint's build scaffolding, not to fork RPaint's stale copy.

**License (decisive).** Every `.cpp`, `.h` and `.rc` file carries `LICENSE: LGPL-2.0-or-later` (SPDX) **[S]**. The bitmaps, cursors, icons and help files have no header; ReactOS's README says the code base defaults to GNU GPL 2.0 **[S]**, so the conservative reading is that those assets are GPL-2.0. Consequences for a derived program published on GitHub:

- Publishing a modified version on GitHub is allowed.
- The derived program must stay under LGPL-2.0-or-later, or be converted to GPL-2.0-or-later (LGPL §3 allows that; "or later" also allows GPL-3.0). Including the unlabelled assets makes GPL-2.0-or-later the safe overall licence. **It cannot be relicensed MIT**, and its code cannot be pasted into an MIT project.
- Obligations: keep the copyright and licence notices, ship the licence text, mark modified files with a notice of the change and its date (LGPL-2.0 §2(b) / GPL-2.0 §2(a)), and provide complete source with any binary (a public repo with the release binaries attached satisfies this).
- jspaint's MIT code can be ported *into* such a fork (MIT is compatible with LGPL/GPL; keep jspaint's notice). The reverse is not possible.

**Where the choice hinges.** If a copyleft licence for the project is acceptable and C++/Win32 is the language, ReactOS Paint is clearly the better native starting point: it already does what the jspaint port would spend months recreating, and what it lacks (DPI, a faster canvas path, deeper undo, the "better" extras) can be added in place, using jspaint as the behaviour and feature reference. If the project must be MIT, or written in another language (Rust, C#, Zig), nothing native is better than jspaint: the job is then a fresh native program with jspaint (MIT) as the source to port and ReactOS Paint as a reading reference only, since its code cannot be copied into an MIT project.

## Comparison

| Candidate | Language / UI | License (may a modified copy go on GitHub? obligations) | MS Paint fidelity | Size / code | Last activity | Windows-native | High-DPI |
|---|---|---|---|---|---|---|---|
| **ReactOS Paint** | C++, Win32 + ATL + GDI/GDI+ | LGPL-2.0-or-later code, unlabelled assets under ReactOS GPL-2.0 default. Yes; stays LGPL/GPL, source + notices + change marks | Very high for 95/98/XP Paint: all 16 tools, transparent/free-form selection, smear, Stretch/Skew, Attributes, text toolbar, palette editing. Gaps listed above | ~11.0k lines C++ (18 .cpp), 31 .rc translations; readable, globals | Code 2026-07-10, translations 2026-10-17; 13 commits in 2026 | Yes (pure Win32) | None (DPI-unaware manifest, fixed pixel sizes) |
| RPaint (standalone ReactOS Paint) | Same + RATL submodule, plain CMake | LGPL-2.0+ (LICENSE file), RATL LGPL-2.1 | Same as ReactOS as of 2024-05 | Same files, older | 2024-05-16 (one fork commit 2026-06-12) | Yes | None |
| **jspaint** (baseline) | JavaScript, DOM/canvas, Electron ^20.3 | MIT. Yes; keep notice | Highest: Win98 look via CSS themes, all tools, unlimited branching undo, many formats | ~23.8k lines in `src/*.js` | Last commit 2026-04-10 | No (browser/Electron) | Browser-handled; `devicePixelRatio` code present |
| KolourPaint | C++, Qt 6 + KDE Frameworks 6 | BSD-2-Clause, a few LGPL files. Yes; keep notices | High in behaviour (MS-Paint-like tool set incl. free-form/elliptical select, transparent selection, smear, curve, polygon, spraycan); KDE look, not classic | ~57.8k lines C++ | Code 2026-11-11; release metadata 2026-12-03 | Runs on Windows via KDE Craft nightlies [D]; heavy KF6 dependency stack | Qt-handled [I] |
| Pinta | C#, GTK 4 + libadwaita (GirCore) | MIT | Low: Paint.NET clone with layers | Large .NET app | 3.1.2 on 2026-04-02; commit 2026-11-15 | No (GTK on Windows) | GTK-handled [I] |
| mtPaint | C, GTK 2/3 | GPL-3.0 | Low: indexed/pixel-art editor | Medium C | 2026-03-05 (3.50.14) | No (GTK) | Limited [I] |
| LazPaint | Free Pascal, Lazarus LCL (Win32 widgetset on Windows) | GPL-3.0 | Low: Paint.NET-like, layers | Large | Commit 2026-12-09; release 7.3 2025-05-24 | Mostly (LCL wraps Win32 controls) | LCL scaling [I] |
| GrafX2 | C, SDL2 (also a native Win32 GDI backend, `API=win32`) | GPL-2.0-only | Low: Deluxe Paint style, 256 colours | Large C | 2026-10-13 | Optional Win32 backend | Own pixel-zoom UI [I] |
| Pixelorama | GDScript, Godot 4 | MIT | Low: pixel-art/animation tool | Large | 2026-12-09 | No (Godot engine) | Godot UI scale [I] |
| js216/mspaint | C99, raw Xlib | GPL-3.0-only | Aims at Win98 Paint (16 tools, 28 colours, 3 undo); 16 screenshot-diff test scenarios | ~190 KB C (main.c 93 KB) | Created 2026-12-05, last 2026-12-09 | No (X11 only) | None |
| Codrax/mspaint-rewritten | Delphi VCL | MIT, but needs Codrut's Visual Library, which has **no licence** | Windows 10 ribbon Paint, not classic | One 113 KB form unit | 2025-04-09 | Yes | VCL [I] |
| NKPaint | C/C++, Win32, CxImage + GDI+ | zlib/libpng [D] | XP-Paint look, no selection [D] | Unknown | 2014-03-08 [D] | Yes | Unknown |
| Small Rust/egui and C++ clones (PaintRS, OpenBrush, paint-10, rpaint, MiniPaint, others) | Rust egui, C++ Win32 | Mixed: MIT or none | Low or Win10/11 style; mostly days-old single-author projects | Small | 2026 | egui / Win32 | egui-handled |
| "Classic Paint" installers | Microsoft's own mspaint.exe | Proprietary | Win7-era ribbon Paint | n/a | n/a | Yes | n/a |

## Per-candidate notes

### ReactOS Paint

- Source: <https://github.com/reactos/reactos/tree/master/base/applications/mspaint>. Read in a sparse clone of the current `master` (latest commit touching the folder: c139fd378b, 2026-10-17).
- Files **[S]**: `main.cpp` (1402 lines, main window and commands), `mouse.cpp` (1275, all tool classes), `canvas.cpp` (909), `drawing.cpp` (714, GDI drawing helpers), `dib.cpp` (696, DIB and file I/O), `dialogs.cpp` (628, Rotate/Mirror, Attributes, Stretch/Skew, font dialog), `textedit.cpp` (518), `selectionmodel.cpp` (515), `toolsettings.cpp` (511), `toolsmodel.cpp` (365), `history.cpp` (359), `registry.cpp` (301), `palette.cpp`, `palettemodel.cpp`, `toolbox.cpp`, `sizebox.cpp`, `miniature.cpp`, `fullscreen.cpp`, `atlimagedx.h` (GDI+ load/save with resolution), plus `img/` (cursors, icons, toolbar strips), `help/` (CHM and HTML help), `lang/` (31 `.rc` files). Total of `.cpp`+`.h`: 10,966 lines.
- Architecture **[S]**: a `ToolBase` class hierarchy (`TwoPointDrawTool`, `SmoothDrawTool`, `SelectionBaseTool`, and one struct per tool) driven by the canvas window; models (`ToolsModel`, `PaletteModel`, `SelectionModel`, `ImageModel`) notify windows by posted `WM_APP` messages; the image is one GDI `HBITMAP` selected into a memory DC; the in-progress stroke or shape is drawn as an "overlay" onto a copy during paint and committed to the bitmap on mouse-up.
- Undo **[S]**: ring buffer of 11 `IMAGE_PART`s (10 undo steps), each holding either the whole bitmap or only the changed rectangle.
- Maintenance **[S]**: commits per year touching the folder: 2017: 7, 2018: 19, 2019: 16, 2020: 15, 2021: 23, 2022: 22, 2023: 174 (a large refactor), 2024: 13, 2025: 2, 2026: 13. 2026 work: brush/eraser cursor shapes, grayscale palette, zoom tool and cursor, colour-picker fix, scroll amount, dithering, unzooming coordinate fix. Open ReactOS JIRA issues mentioning mspaint (queried 2026-12-10): CORE-20865 (text loses quality after magnified view, 2026-11-26), CORE-20853 (select tool grabs only on second attempt, 2026-11-17), CORE-19629 (fill not working on an opened bitmap), CORE-19106 (bad GIF output), CORE-15990 (monochrome unimplemented), CORE-19618, CORE-19466, CORE-13290, CORE-10048.
- Standalone build: see RPaint in the verdict. Its `CMakeLists.txt` **[S]** compiles the same 18 sources with `__RPAINT__`, `UNICODE`, all `LANGUAGE_*` defines, links user32/gdi32/comctl32/comdlg32/advapi32/shell32 plus RATL, and uses `/entry:wWinMainCRTStartup /MANIFEST:NO` under MSVC. A one-line `RPaint.diff.txt` adds `min`/`max` macros to `precomp.h`. **[I]** Building against Microsoft's own ATL (shipped with Visual Studio) instead of RATL is plausible but unverified; `ui/CWaitCursor.h`, `debug.h` and `version.h` would need small replacements, which RPaint's `reactos/` and `ui/` folders already provide.
- Responsiveness: not measured (no build or run). The concerns in the verdict come from reading `CCanvasWindow::DoDraw`, `ImageModel::NotifyImageChanged` and `SmoothDrawTool`.

### jspaint (current candidate, for reference)

- <https://github.com/1j01/jspaint>, MIT. Local clone: `src/*.js` totals 23,753 lines **[S]**. Last commit 2026-04-10 "Enable macOS build" **[S]**. Electron dependency `^20.3.12` (2022 era) **[S]**.
- Strengths over ReactOS Paint **[D]** (its README): unlimited undo with a branching history tree, Win98/XP/7-style themes drawn in CSS, many image and palette formats, extras (multi-user, eye-gaze mode, speech, etc.). Its value for a native program is as the most complete *behaviour reference* and as MIT code that can be ported freely.

### KolourPaint

- <https://invent.kde.org/graphics/kolourpaint>. Shallow-cloned **[S]**: 57,797 lines of C++ in 382 files outside `po/`. `COPYING` is BSD-2-Clause; `lgpl/generic/kpColorCollection*` and `kpColorCellsBase*`, `scan/sanedialog*` and `widgets/imagelib/effects/kpNumInput*` are LGPL **[S]**.
- Tools **[S]**: pen, brush, eraser, colour eraser, spraycan, line, polyline, polygon, curve, rectangle, rounded rectangle, ellipse, rectangular/elliptical/free-form selection, text, flood fill, colour picker, zoom; selection transparency command and smear-move exist in code.
- Depends on Qt 6 and eight KF6 components (I18n, GuiAddons, WidgetsAddons, KIO, XmlGui, TextWidgets, JobWidgets, Crash) plus ECM **[S]**. Windows availability is through KDE nightly/Craft builds **[D]** (apps.kde.org; a 2023 KDE bug, 468848, reports it failing to install on Windows).
- The closest open-source *behavioural* cousin of MS Paint with a permissive licence, but neither native Win32 nor classic-looking, and its framework stack is the opposite of "native and fast". Useful as a second reference for tool behaviour.

### Pinta, mtPaint, LazPaint, GrafX2, Pixelorama

- **Pinta** <https://github.com/PintaProject/Pinta>: C#, GTK 4 + libadwaita through GirCore 0.9 **[S]**, MIT, a Paint.NET-style editor with layers. Latest release 3.1.2 (2026-04-02), last commit 2026-11-15 **[S]**. Not MS Paint in UI or behaviour.
- **mtPaint** <https://github.com/wjaguar/mtPaint>: C, GTK, GPL-3.0, last commit 2026-03-05 (version 3.50.14) **[S]**. Indexed-colour/pixel-art editor.
- **LazPaint** <https://github.com/bgrabitmap/lazpaint>: Free Pascal/Lazarus, GPL-3.0, last commit 2026-12-09, latest release v7.3 (2025-05-24) **[S]**. Paint.NET-like, layers; LCL gives native Win32 controls on Windows **[I]**.
- **GrafX2** <https://gitlab.com/GrafX2/grafX2>: C, GPL-2.0-only (`main.c` header, `doc/gpl-2.0.txt`) **[S]**; default SDL2, with a native Win32 GDI backend selectable by `API=win32` in `src/Makefile` **[S]**. Last commit 2026-10-13 **[S]**. Deluxe Paint-style 256-colour editor.
- **Pixelorama** <https://github.com/Orama-Interactive/Pixelorama>: Godot 4/GDScript, MIT, last commit 2026-12-09 **[S]**. Pixel-art and animation.
- None imitates MS Paint's UI or tool behaviour closely enough to be a foundation.

### Explicit MS Paint clones found

- **js216/mspaint** <https://github.com/js216/mspaint> **[S]**: "clean-room rewrite" of Win98 Paint in C99 for raw Xlib, GPL-3.0-only, created 2026-12-05, three commits. README claims 16 tools, 28-colour palette, 3 undo levels, BMP read/24-bit write, PNG/BMP clipboard paste, single-key tool shortcuts. Its `tests/scenarios/` has 16 scripted scenarios (startup, shapes, freehand, fill/pick, selection, free-form, text, zoom, menus, dialogs, files, clipboard, undo, polygon/curve, canvas resize, keys) compared against 36 reference screenshots under Xvfb. Not Windows, five days old; worth watching, and its scenarios read as a compact behaviour checklist.
- **Codrax/mspaint-rewritten** <https://github.com/Codrax/mspaint-rewritten> **[S]**: Delphi VCL re-creation of *Windows 10* (ribbon) Paint, MIT, last commit 2025-04-09, 45 stars. Depends on Codrut's Visual Library, whose repository has no licence (all rights reserved by default), and needs a Delphi compiler. Wrong era and a licence blocker.
- **NKPaint** <https://sourceforge.net/projects/nkpaint/> **[D]**: Win32 C/C++ on CxImage and GDI+, zlib licence, last update 2014-03-08; a reviewer calls it an XP-Paint clone without selection tools. Abandoned.
- **kamil-lll/MiniPaint** <https://github.com/kamil-lll/MiniPaint> **[S]**: one 6,200-line `paint.cpp`, pure Win32, MIT, created 2026-10-15. Its own design (36 tools, manga tools, effects), not an MS Paint clone. A reference for WIC file I/O and scanline fill at most.
- Rust/egui projects (fabi0casa/PaintRS, techyminati/OpenBrush, eiis1000/paint-10, Hvemmse/rpaint, FabPL-62/RS-Paint) **[S]** metadata: all created in 2026, 0–2 stars, most without a licence or self-described as vibe-coded, mostly Windows 10/11 style. Not foundations.
- pisaiah/vpaint <https://github.com/pisaiah/vpaint> **[S]**: V language with its own immediate-mode UI library, MIT, 90 stars, last commit 2026-01-17; ribbon-style "MS Paint alternative", not classic.
- Others seen in GitHub search and not pursued: browser clones (XP Paint fork of jspaint, joelmatejka/mspaint, win98-paint), Python/Qt or Tk clones (AdrianNenu/MSPaint-Clone, blankresearch/ClassicPaint), Swift/AppKit macOS clones (usame-cetinkaya/classic-paint, windysoul126/ClassicPaint, joshlin2201/itspaint), Java Swing (mohitsainiknl/MSPaint), and student projects.

### "Classic Paint"

- I could not find a Microsoft Store listing called "Classic Paint"; Microsoft's Store listing "Paint" (9PCFS5B6T72H) is the current Windows 11 Paint **[D]**.
- What circulates under that name is Microsoft's own Win32 `mspaint.exe` (the Windows 7/10 ribbon version) repackaged: the Winaero / win7games.com installer for Windows 10 **[D]**, and [dobbelina/Mspaint](https://github.com/dobbelina/Mspaint), whose README says it is built from Windows 11 24H2 (26100.1742) genuine files and installs `mspaint.exe` into System32 **[S]**. Proprietary Microsoft binaries, so not a foundation (and not the 95/98 look).

### Native ports of jspaint, and behaviour specs

- No native port or rewrite of jspaint was found (GitHub repository search for "jspaint" turned up only web forks, a Python wrapper around jspaint.app and a Colab notebook) **[S]**. FabPL-62/RS-Paint describes itself as a Spanish-language Rust/egui port of JS Paint, unlicensed and in progress **[D]**.
- No formal MS Paint behaviour specification exists that I found. The usable references are: jspaint's source, README and `TODO.md`; ReactOS Paint's source (above); js216/mspaint's scenario tests; KolourPaint's tool code; and informal "Paint tricks" pages (for example <https://www.albinoblacksheep.com/tutorial/mspaint>, <https://tpenguinltg.wordpress.com/2013/04/30/ms-paint-tricks-that-you-probably-didnt-know-you-could-do/>) **[D]**. The jspaint author's [textual-paint](https://github.com/1j01/textual-paint) (Python, MIT) is a second implementation of the same behaviours by the same person.

## Method and limits

- Read in full or in part from source: ReactOS Paint (sparse clone), KolourPaint (shallow clone), RPaint, RATL, js216/mspaint, Codrax/mspaint-rewritten, MiniPaint, dobbelina/Mspaint, vpaint, Pinta's package list, GrafX2's Makefile and licence header. Clones are in `C:\Users\Ikkoru\AppData\Local\Temp\claude\s\289700143584\scratchpad\clones\` (`reactos`, `kolourpaint`).
- Nothing was built or run, so all responsiveness statements are inferences from code.
- The session's web-search budget ran out before a final sweep of Codeberg/SourceForge for Win32 clones; GitHub was covered through its own repository search. A native classic-Paint clone hosted only on those sites could have been missed.
