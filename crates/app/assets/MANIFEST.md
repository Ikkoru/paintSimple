# Asset manifest

Every bitmap the app embeds, with where it came from. The files in [jspaint/](jspaint/) are copied unchanged from jspaint (MIT code, but these bitmaps are Microsoft-derived and not covered by its licence: [research/jspaint-map.md](../../../research/jspaint-map.md) section 6), at commit `53be67ab` of the clone at `..\jspaint`. PLAN.md's Assets section says they are used only while the project is personal and replaced before anything is published; this list is what the publishing check reads to name every one still in use.

Each `X.png` has a generated `X.idx` beside it, which is what the app embeds (`include_bytes!` in [src/art.rs](../src/art.rs)): a palette and one index per pixel, so no PNG decoder runs at start-up. [convert.py](convert.py) writes them and refuses to run while a PNG in `jspaint/` has no row here or a row names a missing file; rerun it after changing any PNG:

```powershell
py -3 "C:\Users\Ikkoru\Desktop\Coding\Claude Code\paint\crates\app\assets\convert.py"
```

| File | jspaint path | Derives from | Used for |
| --- | --- | --- | --- |
| `jspaint/tools.png` | `images/classic/tools.png` | MS Paint's tool bar, captured in jspaint commit 3ac6cb57 ("Collect resources", as `mspaint-toolbar.png`) and cleaned up in 4aafcbc8 and aa060bb7 | Tool box icons |
| `jspaint/dark/tools.png` | `images/dark/tools.png` | The classic tool sprite above in grey (jspaint commits 30fde8ba, 527fe7aa, cdf48f50) | Tool box icons, Classic Dark |
| `jspaint/occult/tools.png` | `images/occult/tools.png` | The classic tool sprite above with edits: an eyeball magnifier, a cauldron fill bucket, a dagger eye dropper (jspaint commits 715d315f, f77622c3, 478a5250, 1c0b1644) | Tool box icons, Occult |
| `jspaint/occult/options-transparency.png` | `images/occult/options-transparency.png` | The classic opaque/transparent options below with edits, blue candles among them (jspaint commits 715d315f, 80a537e4) | Options box: selections and Text, Occult |
| `jspaint/options-magnification.png` | `images/options-magnification.png` | MS Paint's Magnifier options, a pixel copy (source not named in jspaint's history) | Options box: Magnifier |
| `jspaint/options-airbrush-size.png` | `images/options-airbrush-size.png` | MS Paint's Airbrush options, a pixel copy (source not named) | Options box: Airbrush |
| `jspaint/options-transparency.png` | `images/classic/options-transparency.png` | MS Paint's opaque/transparent options, a pixel copy (source not named) | Options box: selections and Text |
| `jspaint/cursors/precise.png` | `images/cursors/precise.png` | MS Paint's cursors, reproduced in jspaint commit 4be83eb1 ("cursors!"; source not named) | Cursor: shapes, selections, eraser, text |
| `jspaint/cursors/precise-dotted.png` | `images/cursors/precise-dotted.png` | as above | Cursor: brush |
| `jspaint/cursors/pencil.png` | `images/cursors/pencil.png` | as above | Cursor: pencil |
| `jspaint/cursors/fill-bucket.png` | `images/cursors/fill-bucket.png` | as above | Cursor: Fill With Color |
| `jspaint/cursors/eye-dropper.png` | `images/cursors/eye-dropper.png` | as above | Cursor: Pick Color |
| `jspaint/cursors/magnifier.png` | `images/cursors/magnifier.png` | as above | Cursor: Magnifier |
| `jspaint/cursors/airbrush.png` | `images/cursors/airbrush.png` | as above | Cursor: Airbrush |
| `jspaint/cursors/move.png` | `images/cursors/move.png` | as above | Cursor: moving a selection or text box |
| `jspaint/cursors/ns-resize.png` | `images/cursors/ns-resize.png` | as above | Cursor: handles |
| `jspaint/cursors/ew-resize.png` | `images/cursors/ew-resize.png` | as above | Cursor: handles |
| `jspaint/cursors/nwse-resize.png` | `images/cursors/nwse-resize.png` | as above | Cursor: handles |
| `jspaint/cursors/nesw-resize.png` | `images/cursors/nesw-resize.png` | as above | Cursor: handles |
| `jspaint/icon-16.png` | `images/icons/16x16.png` | MS Paint's Windows 98 program icon, added to jspaint in 49264071 ("new old icon") and d31451cf | Title bar icon, taskbar's small icon |
| `jspaint/icon-32.png` | `images/icons/32x32.png` | as above | Taskbar's large icon, About box |
| `jspaint/text-tools.png` | `images/text-tools.png` | MS Paint's Fonts toolbar buttons, from the 2014 capture (jspaint commit dc15a395) | Fonts toolbar: Bold, Italic, Underline |
| `jspaint/transforms/stretch-x.png` | `images/transforms/stretch-x.png` | MS Paint's Stretch and Skew dialog pictures, pixel copies (jspaint commit 7a572f48; source not named) | Stretch and Skew dialog |
| `jspaint/transforms/stretch-y.png` | `images/transforms/stretch-y.png` | as above | Stretch and Skew dialog |
| `jspaint/transforms/skew-x.png` | `images/transforms/skew-x.png` | as above | Stretch and Skew dialog |
| `jspaint/transforms/skew-y.png` | `images/transforms/skew-y.png` | as above | Stretch and Skew dialog |

Not from jspaint: the Zoom To Window button's glyph is this project's own pixel art, defined in [src/chrome.rs](../src/chrome.rs) (`FIT_GLYPH`). The arrow and I-beam pointers are the system's. Other pixel art defined in code: the radio button, its dot, the check mark and the slider thumb in src/draw.rs (98.css, MIT: THIRD-PARTY-NOTICES.md); the caption-button glyphs in src/draw.rs, the menu marks in src/menu.rs and the arrows in src/scrollbar.rs, src/panel.rs and src/draw.rs, drawn after Windows 98's; `SMOOTH_ART` in src/toolwin.rs, drawn for this project (commit 8e781d5).
