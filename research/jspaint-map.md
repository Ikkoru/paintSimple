# jspaint source map

Reference for the native rewrite described in [../PLAN.md](../PLAN.md). Source: jspaint at commit `53be67ab` (2026-04-09), cloned at `..\jspaint`. All `file:line` citations are relative to that folder and to that commit. Line counts come from `wc -l` or from the counting scripts noted in section 8.

Status labels used below: **Core** = a Windows 98 MS Paint feature that the rewrite keeps; **Remove** = on PLAN.md's removal list; **Decide** = a jspaint addition that is not on the list and needs a keep/drop call (collected in section 3.2).

Sections: 1 Architecture, 2 Feature inventory (menus, tools, keys, mouse modifiers, formats, colours), 3 Removal mapping, 4 Requested changes, 5 Themes, 6 Assets and licensing, 7 Performance and pixel output, 8 Size estimate.

## 1. Architecture

### 1.1 Module layout and global state

- `index.html` loads the libraries as classic scripts (index.html:1408-1424), then the app as ES modules (index.html:1428-1468) ending with `app-state.js` (deferred, not a module), `app.js`, `sessions.js`, `konami.js` and `vaporwave-fun.js`.
- `app-state.js` declares all document and UI state as global `let`s so every module can read and assign it. Defaults: canvas 683x384 (app-state.js:19-20); `aliasing = true`, `transparency = false`, `monochrome = false`, `magnification = 1`, `return_to_magnification = 4`; `brush_shape = "circle"`, sizes brush 4, eraser 8, airbrush 9, pencil 1, stroke 1; `text_tool_font` = Arial, 12 pt, `line_scale` 20/12, bold/italic/underline/vertical flags; history globals `undos`, `redos`, `root_history_node`, `current_history_node`, `history_node_to_cancel_to` (app-state.js:132-140); pointer state (`pointer`, `pointer_start`, `pointer_previous`, `pointer_active`, `button`).
- Other key globals: `main_canvas`/`main_ctx`, `selected_tools`, `selected_colors` {foreground, background, ternary}, `palette`, `selection` (OnCanvasSelection or null), `textbox` (OnCanvasTextBox or null), `helper_layer`, `tool_transparent_mode`, `show_grid`, `file_name`, `system_file_handle`, `saved`.
- Cross-module notification goes through a jQuery wrapper `$G` around `window`, with app events `session-update` (autosave), `history-update`, `option-changed`, `magnification-changed`, `theme-load`, `resize`, `invalidate-brush-canvases`. The native port needs an equivalent observer list or direct calls.

### 1.2 How tools are defined

- `tools` is an array of plain objects in tools.js; the 16 tool IDs are at tools.js:120-135.
- Fields every tool has: `id`, `name`, `description` (status-bar text), `help_icon`, `cursor: [name, [hotX, hotY], fallback]`, `speech_recognition`; most have `$options` (the options-area widget). Hooks: `pointerdown(ctx,x,y)`, `paint(ctx,x,y)`, `pointerup(ctx,x,y)`, `cancel()`, `end(ctx)`, `drawPreviewUnderGrid(...)`, `drawPreviewAboveGrid(...)`, `preload()`, `updateStatus()`, `complete()`, `reset()`. Flags and state: `deselect` (Pick Color and Magnifier: a temporary tool that returns to the previous one), `paint_on_time_interval` (Airbrush), `dynamic_preview_cursor` (Brush), `stroke_only`, `shape_colors`, `preview_canvas`, `points`.
- Capability hooks get generic behaviour attached in one `tools.forEach` (tools.js:1285-1591): `selectBox(rect)` gets rubber-band selection (tools.js:1286); `shape(ctx,x,y,w,h)` gets a full-canvas preview canvas and commit-on-pointerup (tools.js:1343); `paint_mask(ctx,x,y)` gets a binary mask canvas coloured on commit (tools.js:1379); `get_brush()` gets bresenham interpolation with brush stamping onto a mask canvas (tools.js:1476).
- Dispatch: canvas `pointerdown` (app.js:1609-1708) accepts button 0 (normal) and 2 (reversed colours) only, records pointer state and calls `tool_go(tool, "pointerdown")`; `canvas_pointer_move` (app.js:1401-1459) applies Shift snapping and calls `tool_go` for each selected tool; `pointerup` commits. `tool_go` (app.js:1391) first runs `update_fill_and_stroke_colors_and_lineWidth` (app.js:1356-1388), which sets fill/stroke from the button, Ctrl (ternary colour) and the tool type (shapes: fill = background, stroke = foreground, swapped when reversed).
- A tool with `paint_on_time_interval` (only Airbrush, 5 ms) is also driven by a `setInterval` at that period while the button is down (app.js:1665-1668).
- `selected_tools` can hold several tools at once (Shift/Ctrl-click in the toolbox, $ToolBox.js); every pointer event goes to all of them. Select + Free-Form Select together XOR the two selections.

### 1.3 Canvas, selection, text box, handles and rendering

- **Main canvas**: an HTML canvas inside `.canvas-area`, a scrolling div with 3px padding (layout.css:620-631). Zoom sets its CSS size to canvas size x `magnification` (`update_magnified_canvas_size`, functions.js:149). On integer-DPR screens every element, the canvas included, is drawn pixelated (nearest neighbour) at any zoom (classic.css:55-70). On fractional-DPR screens the canvas is smoothed when it gets fewer than 3 screen dots per canvas pixel at a non-integer ratio (`update_disable_aa`, functions.js:384-388; classic.css:72-77). The thumbnail is always smoothed (classic.css:78-81).
- **Helper layer**: an `OnCanvasHelperLayer` (OnCanvasHelperLayer.js) holds a canvas the size of the visible viewport plus a 15px margin, at `magnification x devicePixelRatio` (functions.js:189-234). `update_helper_layer` (functions.js:170) queues a `requestAnimationFrame`; the frame calls `render_canvas_view` (functions.js:278-383), which draws in order: each tool's `drawPreviewUnderGrid`, the floating selection's canvas, the textbox canvas, the grid (`draw_grid` when magnification >= 4 and Show Grid is on), then each tool's `drawPreviewAboveGrid` (selection dashes, eraser outline, magnifier rectangle, curve/polygon previews).
- **Thumbnail**: a 108x92 resizable tool window (`toggle_thumbnail`, functions.js:563) drawn by the same `render_canvas_view` (functions.js:236-268).
- **Grid** (`draw_grid`, image-manipulation.js:1216): a pattern cell of `floor(scale)` px whose top row and left column are #808080 with every other pixel #c0c0c0.
- **Selection** (`OnCanvasSelection.js`): a positioned DOM element (OnCanvasObject.js: left = `magnification * x + padding`) holding `source_canvas` and `canvas`, with its own `Handles` (outset 2). Resizing is a soft "Resize Selection"; drag is "Move Selection" through `make_or_update_undoable`; Shift+drag smears; Shift- or Ctrl-click stamps (OnCanvasSelection.js:103-145). `cut_out_background` (OnCanvasSelection.js:163) fills the hole with the background colour unless the document is transparent; `update_tool_transparent_mode` (OnCanvasSelection.js:219) knocks out the background colour (threshold 1) when Draw Opaque is off. Resize/scale use nearest-neighbour `drawImage`.
- **Selection border**: `draw_selection_box`/`draw_dashes` (image-manipulation.js:1263-1323) draw a 4px dash pattern with "difference" compositing, so it inverts what lies under it.
- **Text box** (`OnCanvasTextBox.js`): a `textarea` for editing; the visible text is rendered by building an SVG `foreignObject` holding a styled copy of the text, serialising it to a data URL, decoding it as an image and drawing that to a canvas (OnCanvasTextBox.js:25-150). The font is family, size in pt, bold, italic, underline, vertical (`writing-mode: vertical-rl`), line height `size x line_scale` px, colour = foreground, background = background or transparent. Text is antialiased by the browser; nothing thresholds it.
- **Handles** (`Handles.js`): 8 handles plus invisible 32px grab regions (Handles.js:52-61, 184); details in section 4(b).
- **Implication for the port**: jspaint layers DOM elements and a separate overlay canvas. A native window can composite image -> floating selection -> text box -> grid -> overlays in one paint pass clipped to the visible region. PLAN.md's "one image pixel = one physical pixel at 100%" removes the devicePixelRatio scaling.

### 1.4 Undo and the history tree

- `make_history_node` (functions.js:699) stores `parent`, `futures[]`, `timestamp`, `soft`, `image_data` (the whole canvas), selection image data and position, textbox text and rectangle, `text_tool_font`, `tool_transparent_mode`, the three colours, `name`, `icon`.
- `undoable({name, icon, soft, assume_saved}, callback)` (functions.js:2125-2178) runs the callback, then calls `getImageData` on the entire canvas (functions.js:2148), pushes the current node to `undos`, clears `redos`, appends the new node to `futures`, and fires `history-update` and `session-update`.
- `make_or_update_undoable` (functions.js:2184) updates the current node in place when it has no futures and its `match` test passes (Move Selection drags, Resize Canvas For New Document, Make Monochrome).
- `undo`/`redo` (functions.js:2199, 2218) skip soft nodes; redo with an empty stack shows a message pointing to the History window. `go_to_history_node` (functions.js:2010) restores the full state and rebuilds `undos`/`redos` along the path, preferring the previous route.
- Undo is unlimited and non-linear: undoing then drawing creates a branch instead of discarding redos.
- `cancel` (functions.js:2416) returns to `history_node_to_cancel_to` (set at stroke start) and can discard that node. It runs on Esc and when the other mouse button or a different pointer type joins mid-stroke (app.js:1405-1416), which is MS Paint's "press the other button to abort a stroke".
- `get_help_folder_icon` (helpers.js:278) supplies history icons from `help/p_*.png|gif`; it has 29 call sites (counted with grep).

### 1.5 Menus, components and dialogs

- Menus are data: the `menus` object in menus.js with keys `&File`, `&Edit`, `&View`, `&Image`, `&Colors`, `&Help`, `E&xtras`. Items are `{label, shortcutLabel (via shortcut(), menus.js:1448), speech_recognition, action, enabled(), checkbox {toggle, check}, submenu, description, emoji_icon}`. `description` is the status-bar text. The os-gui `MenuBar` renders them (app.js:646-670). Shortcut labels are display-only; keys are handled in app.js:906-1169.
- Components: toolbox ($ToolBox.js), colour box ($ColorBox.js), font box ($FontBox.js), all dockable to the top/bottom/left/right component areas or floating as tool windows ($Component.js:12-86; areas at app.js:500-507). Dialogs use `$DialogWindow` ($ToolWindow.js) on os-gui `$Window`. Message boxes (msgbox.js) play `audio/chord.wav` through Web Audio and show `images/{error,warning,info,nuke}-32x32-8bpp.png`.
- Status bar (app.js:520-641): tool or menu description, cursor position, selection size.

### 1.6 lib/ dependencies

| Library | Used for | Native rewrite |
| --- | --- | --- |
| jquery-3.4.1.min.js | DOM everywhere | not needed |
| os-gui (`$Window.js`, `MenuBar.js`, `parse-theme.js`, `build/*.css`) | windows, menus, the Win98 colour scheme CSS | not needed; the scheme colours (section 5) are the useful part |
| 98.css custom build | form controls | not needed |
| UPNG.js + pako-2.0.3 | PNG read/write with palette; `UPNG.quantize` also feeds the BMP encoder | WIC (or libpng/stb) plus a quantizer |
| UTIF.js (+pako) | TIFF read/write | WIC |
| bmp.js | BMP 1/4/8/24-bit encode, decode with palette | port (it is small) |
| pdf.js | open page 1 of a PDF | Decide (PDF open) |
| anypalette-0.6.0.js | Get/Save Colors in many palette formats | reimplement the chosen formats (RIFF .pal at minimum) |
| libtess.min.js | triangulates polygons for the WebGL fill | scanline polygon fill instead |
| gif.js | history GIF | Remove |
| FileSaver.js | browser downloads | not needed |
| font-detective.js | font list fallback ($FontBox.js:9-10) | `EnumFontFamiliesEx` |
| imagetracer_v1.2.5.js | only speech-recognition.js:1990 ("sketch") | Remove |
| tracky-mouse | head tracker, dwell clicker | Remove |
| firebase.js (loaded on demand, sessions.js:245) | multi-user | Remove |
| discord-embedded-app-sdk | Discord activity | Remove |

### 1.7 What is browser-specific

Each of these needs a native replacement or is dropped:

- File open/save: File System Access API (disabled: `enable_fs_access_api = false`, app-state.js:60), `<input type=file>`, FileSaver `saveAs`, `systemHooks` overrides (app.js:63-308). Native: common file dialogs.
- Clipboard: async Clipboard API with `execCommand` fallbacks (functions.js:2551-2705, app.js:1220-1288). Native: `CF_DIB`/`CF_DIBV5`, plus PNG on the clipboard for transparency.
- Fonts: `queryLocalFonts` or FontDetective ($FontBox.js:9-17).
- Persistence: localStorage (theme, default canvas size, language, news-seen, overwrite confirmation, dev flags; storage.js) and the local autosave session (sessions.js). Native: registry or an INI/JSON file.
- Text rendering through SVG `foreignObject` (OnCanvasTextBox.js:25-150). Native: GDI/DirectWrite.
- Polygon, ellipse and 1px outline rasterization through WebGL (image-manipulation.js:1485-1676). Native: software rasterizer (section 7).
- Fullscreen API (View > Fullscreen), CSS cursors from PNGs (`make_css_cursor`, helpers.js:54-56), Web Audio, `requestAnimationFrame`, CSS-scaled canvas zoom, `devicePixelRatio`.
- URL hash parameters drive many modes (functions.js:27-147, app.js:313-467, sessions.js:907-998). None of these exist in a native app.

## 2. Feature inventory

### 2.1 Menus (menus.js)

| Menu item | Shortcut | Implementation | Status |
| --- | --- | --- | --- |
| File > New | Ctrl+N (Ctrl+Alt+N on the web) | menus.js:25, `file_new` functions.js:1087 | Core |
| File > Open | Ctrl+O | menus.js:34, `file_open` functions.js:1104, `open_from_file` functions.js:1012 | Core |
| File > Save | Ctrl+S | menus.js:46, `file_save` functions.js:1191 | Core |
| File > Save As | Ctrl+Shift+S | menus.js:60, `file_save_as` functions.js:1221, `save_as_prompt` functions.js:3701 | Core |
| File > Load From URL | | menus.js:80, `file_load_from_url` functions.js:1111 | Remove |
| File > Upload To Imgur | | menus.js:120, imgur.js | Remove |
| File > Manage Storage | | menus.js:138, manage-storage.js | Decide (autosave) |
| File > Print Preview / Page Setup / Print | Ctrl+P | menus.js:149/160/172, all call `file_print` functions.js:1250 (`window.print()`) | Remove |
| File > Set As Wallpaper (Tiled / Centered) | | menus.js:192/205, `systemHooks.setWallpaperTiled/Centered` app.js:281/289 | Remove |
| File > Recent File | | menus.js:218, disabled placeholder | Decide (native MRU) |
| File > Exit | | menus.js:224, `are_you_sure` then `window.close` or a redirect to 98.js.org | Core (native close) |
| Edit > Undo | Ctrl+Z | menus.js:275, `undo` functions.js:2199 | Core |
| Edit > Repeat | F4 (also Ctrl+Y, Ctrl+Shift+Z) | menus.js:285, `redo` functions.js:2218 | Core |
| Edit > History | Ctrl+Shift+Y | menus.js:295, `show_document_history` functions.js:2261 | Decide |
| Edit > Cut / Copy / Paste | Ctrl+X/C/V, Shift+Del, Ctrl+Ins, Shift+Ins | menus.js:305/319/333, functions.js:2586-2705 | Core |
| Edit > Clear Selection | Del | menus.js:347, `delete_selection` functions.js:2521 | Core |
| Edit > Select All | Ctrl+A | menus.js:357, `select_all` functions.js:2533 | Core |
| Edit > Copy To | | menus.js:369, `save_selection_to_file` functions.js:4111 | Core |
| Edit > Paste From | | menus.js:382, `choose_file_to_paste` functions.js:1807 | Core |
| View > Tool Box | Ctrl+T | menus.js:392 | Core |
| View > Color Box | Ctrl+L | menus.js:407 | Core |
| View > Status Bar | | menus.js:422 | Core |
| View > Text Toolbar | | menus.js:436 | Core |
| View > Zoom > Normal Size | Ctrl+PgUp | menus.js:459, `set_magnification(1)` | Core |
| View > Zoom > Large Size | Ctrl+PgDn | menus.js:475, `set_magnification(4)` | Core |
| View > Zoom > Zoom To Window | | menus.js:491-524 | Keep (PLAN.md addition) |
| View > Zoom > Custom | | menus.js:525, `show_custom_zoom_window` functions.js:442 (100-800% radio buttons plus a free 10-1000% field) | Core; free percent is Decide |
| View > Zoom > Show Grid | Ctrl+G | menus.js:534, `toggle_grid` functions.js:557; enabled at magnification >= 4 | Core |
| View > Zoom > Show Thumbnail | | menus.js:549, `toggle_thumbnail` functions.js:563 | Core |
| View > View Bitmap | Ctrl+F | menus.js:566, `view_bitmap` functions.js:2741 | Core |
| View > Fullscreen | F11 | menus.js:580 | Decide |
| Image > Flip/Rotate | Ctrl+R (Ctrl+Alt+R on the web) | menus.js:613, `image_flip_and_rotate` functions.js:3397 | Core; arbitrary angle is Decide |
| Image > Stretch/Skew | Ctrl+W (Ctrl+Alt+W on the web) | menus.js:625, `image_stretch_and_skew` functions.js:3544 (stretch 1-5000%, skew -90..90) | Core; >500% is Decide |
| Image > Invert Colors | Ctrl+I | menus.js:637, `image_invert_colors` functions.js:2707 | Core |
| Image > Attributes | Ctrl+E | menus.js:650, `image_attributes` functions.js:3178 (px/in/cm at 72 dpi; Black and white / Colors; Transparent / Opaque; Default) | Core; Transparent is Decide |
| Image > Clear Image | Ctrl+Shift+N | menus.js:664, `clear` functions.js:2721 | Core |
| Image > Draw Opaque | | menus.js:684, toggles `tool_transparent_mode` | Core |
| Colors > Edit Colors | | menus.js:706, `show_edit_colors_window` edit-colors.js:68 | Core |
| Colors > Get Colors | | menus.js:718, `AnyPalette.loadPalette` | Core (extra formats Decide) |
| Colors > Save Colors | | menus.js:737, `AnyPalette.writePalette` | Core (extra formats Decide) |
| Help > Help Topics | F1 | menus.js:773, help.js | Remove |
| Help > About Paint | | menus.js:783, `show_about_paint` functions.js:1557 | Remove with Help (Decide whether an About box lives elsewhere) |
| Extras > History | Ctrl+Shift+Y | menus.js:797 | Decide (same as Edit > History) |
| Extras > Render History As GIF | Ctrl+Shift+G | menus.js:807, `render_history_as_gif` functions.js:1897 | Remove |
| Extras > Draw Randomly | | menus.js:858, simulate-random-gestures.js | Remove |
| Extras > Multi-User | | menus.js:879, sessions.js, `show_multi_user_setup_dialog` functions.js:4173 | Remove |
| Extras > Themes | | menus.js:971; Classic Light :975, Classic Dark :1008, Modern Light :1028, Modern Dark :1042, Winter :1056, Occult :1071, Bubblegum :1122 | Keep three, Remove the rest |
| Extras > Language | | menus.js:1180, app-localization.js | Remove |
| Extras > Head Tracker | | menus.js:1195, eye-gaze-mode.js, lib/tracky-mouse | Decide (not on the list; goes naturally with Dwell Clicker) |
| Extras > Dwell Clicker | | menus.js:1228, eye-gaze-mode.js | Remove |
| Extras > Enlarge UI | | menus.js:1262, $Component.js:110-165, eye-gaze-mode.js:417-545, layout.css enlarge-ui rules | Remove |
| Extras > Quick Undo Button | | menus.js:1284, eye-gaze-mode.js:338-410 | Remove |
| Extras > Vertical Color Box | | menus.js:1305 | Decide |
| Extras > Speech Recognition | | menus.js:1327, speech-recognition.js | Remove |
| Extras > Manage Storage | | menus.js:1350 | Decide (duplicate of File) |
| Extras > Project News | | menus.js:1360, `show_news` functions.js:1741 | Decide |
| Extras > Discord / GitHub / Donate | | menus.js:1373/1384/1393 | Remove (links) |

### 2.2 Tools and their options

| Tool | Options area | Behaviour and modifiers | Implementation |
| --- | --- | --- | --- |
| Free-Form Select | Draw Opaque / transparent | Draws an inverted 2px trail via `bresenham_line`; on release copies the polygon (`copy_contents_within_polygon`, image-manipulation.js:1678) into a selection and cuts the hole | tools.js:138 |
| Select | Draw Opaque / transparent | Rubber band; Ctrl+drag crops the canvas to the box ("Crop", tools.js:298) | tools.js:275 |
| Eraser/Color Eraser | sizes 4, 6, 8, 10 | Square `ceil(x - size/2)`, interpolated by `bresenham_line`; erases to the background colour (or to transparent in a transparent document); right button = Color Eraser, replacing pixels equal to the foreground (threshold 1) with the background | tools.js:374-531 |
| Fill With Color | none | Scanline flood fill, threshold 1; Shift = replace that colour everywhere (`draw_noncontiguous_fill`) | tools.js:532, image-manipulation.js:384-760 |
| Pick Color | none | Left -> foreground, right -> background, Ctrl -> ternary; returns to the previous tool | tools.js:563 |
| Magnifier | 1x, 2x, 6x, 8x (+ hidden 10x) | Click toggles between 1 and `return_to_magnification`; shows an inverted viewport rectangle; zooming in centres on the click | tools.js:615, tool-options.js `$choose_magnification` |
| Pencil | none (size via +/-, 1-50) | `get_brush` circle of `pencil_size` | tools.js:743 |
| Brush | circle 7/4/1, square 8/5/2, / and \ diagonals 8/5/2 | `get_brush` with `bresenham_dense_line` for size > 1 | tools.js:756 |
| Airbrush | 9, 16, 24 | `6 + r/5` random points per 5 ms tick within radius `r = size/2` | tools.js:776-800 |
| Text | Draw Opaque / transparent; Fonts toolbar (family, 8-72 pt, B, I, U, vertical) | `selectBox` creates an `OnCanvasTextBox` | tools.js:801, OnCanvasTextBox.js, $FontBox.js |
| Line | stroke 1-5 | Shift snaps to 8 directions (app.js:1418-1434) | tools.js:819 |
| Curve | stroke 1-5 | Drag the line, then click/drag up to two control points (quadratic after 3 points, cubic after 4); Shift snaps | tools.js:835 |
| Rectangle | outline / outline+fill / fill | Shift = square (app.js:1435-1451); if w or h < 2 x stroke the whole box fills with the stroke colour | tools.js:947-990 |
| Polygon | outline / outline+fill / fill | Closes on a click within `stroke_size x 5.1010101` px of the first point or on a double click (< 4.1 px, < 250 ms) | tools.js:991 |
| Ellipse | outline / outline+fill / fill | Shift = circle; outline inset by `stroke/2` | tools.js:1179-1207 |
| Rounded Rectangle | outline / outline+fill / fill | Radius `min(8, w/2, h/2)` | tools.js:1209-1282 |

Shape tools take their stroke width from the Line/Curve stroke chooser (`stroke_size`). Options widgets are in tool-options.js: `$Choose` (:117) and the choosers listed above; the selected option is drawn in `--Hilight` with inverted colours; dragging across options selects them.

### 2.3 Keyboard shortcuts (app.js:906-1169)

| Key | Action | Line |
| --- | --- | --- |
| Esc | cancel the stroke, else deselect | app.js:913, 971 |
| Ctrl+Shift+Y | History window | app.js:923 |
| Arrow keys | nudge the selection 1px | app.js:951-964 |
| Enter | deselect | app.js:979 |
| F1 | Help | app.js:983 |
| F4 | Repeat (redo) | app.js:986 |
| Del / Backspace | delete selection; Shift+Del cut; Alt+Backspace undo | app.js:988-999 |
| Ctrl+Ins / Shift+Ins | copy / paste | app.js:1000 |
| + / - / = and numpad +/- | scale the selection by 2^delta, else change the brush (1-500), eraser, airbrush (1-500), pencil (1-50) or stroke (1-500) size | app.js:1011-1052 |
| Ctrl+PgDn / Ctrl+PgUp | zoom to 4 / to 1 | app.js:1071-1078 |
| Ctrl+, < [ { / Ctrl+. > ] } | rotate -90 / +90 | app.js:1081-1092 |
| Ctrl+Z, Ctrl+Y, Ctrl+Shift+Z | undo, redo | app.js:1093-1103 |
| Ctrl+G, Ctrl+Shift+G | grid, history GIF | app.js:1104 |
| Ctrl+F, O, S, Shift+S, A, I, E | view bitmap, open, save, save as, select all, invert, attributes | app.js:1111-1133 |
| Ctrl+N, Ctrl+Shift+N | new, clear image | app.js:1143-1149 |
| Ctrl+T, L, R, W | toolbox, colour box, flip/rotate, stretch/skew | app.js:1150-1159 |
| Ctrl+A/Z/Y/I/B/U in a text box | passed to the text editor | app.js:1054-1065 |
| Alt+wheel | zoom at the cursor | app.js:1172-1217 |

### 2.4 Mouse modifiers

- Right button: reversed colours for every drawing tool; Color Eraser; Pick Color into the background; palette right-click sets the background.
- Ctrl: draws with the ternary colour (app.js:1356-1388); Ctrl-click a palette swatch sets the ternary colour; Ctrl+drag with Select crops; Ctrl-click a selection stamps it.
- Shift: Line/Curve snap to 8 directions; shape tools constrain to square/circle; Fill replaces globally; Shift+drag a selection smears it; Shift-click stamps.
- Shift- or Ctrl-click a toolbox button: add the tool to `selected_tools`.
- Pressing the other button (or a second pointer) during a stroke cancels it (app.js:1405-1416, 1536-1552, 1608-1625).
- Middle button: ignored on the canvas.
- Double click a palette swatch (within 400 ms): Edit Colors for that slot ($ColorBox.js). Click the current-colours area: swap foreground and background.
- Click the empty canvas area: deselect (app.js:1712-1720).

### 2.5 File formats

- Write (`write_image_file`, functions.js:3843; list in file-format-data.js): PNG (UPNG), WebP, GIF and JPEG (browser `toBlob`), TIFF (UTIF), BMP at 1, 4, 8 and 24 bits (bmp.js `encodeBMP`, palette from `UPNG.quantize`). Saving re-opens the written file so colour reduction shows (`update_from_saved_file`, functions.js:4093); the reduction is undoable.
- Read (`read_image_file`, functions.js:3886): magic-number detection for PNG, BMP, JPEG, GIF, WebP, TIFF, ICO, CUR, ICNS and PDF. BMP via bmp.js (a 2-colour palette switches to monochrome mode), PNG via UPNG, TIFF via UTIF (first page), PDF via pdf.js (page 1 at 1.5x), everything else via an `<img>`. An image with any translucent pixel opens in Transparent mode (`has_any_transparency`, functions.js:2933).
- Palettes: every AnyPalette format (file-format-data.js:116); README lists RIFF .pal, GIMP .gpl, Adobe .aco/.ase/.act, Paint.NET .txt, PSP .pal, and more. Dropped files that are not images are tried as palettes (`open_from_file`, functions.js:1012-1048). `.theme`/`.themepack` files load as a UI theme (`load_theme_from_text`, functions.js:1074).
- Palette loading from indexed images exists but is switched off (`apply_file_format_and_palette_info`, functions.js:1049).

### 2.6 Colour data (color-data.js)

`default_palette` (color-data.js:5-34) holds 28 colours in two rows of 14:

- Row 1: 000000, 808080, 800000, 808000, 008000, 008080, 000080, 800080, 808040, 004040, 0080FF, 004080, 4000FF, 804000
- Row 2: FFFFFF, C0C0C0, FF0000, FFFF00, 00FF00, 00FFFF, 0000FF, FF00FF, FFFF80, 00FF80, 80FFFF, 8080FF, FF0080, FF8040

Also `monochrome_palette_as_colors`, the Edit Colors `basic_colors` (taken from Windows 98), `custom_colors`, and `get_winter_palette` (color-data.js:108, Winter only). Monochrome mode uses 28 dither patterns from an 8x8 Bayer matrix (`make_monochrome_pattern`, functions.js:3000).

## 3. Removal mapping

### 3.1 The requested removals, and the code each one touches

| Item | Code |
| --- | --- |
| Touch features | pinch zoom and two-finger pan (app.js:1489-1605); multi-pointer quick undo (app.js:1536-1552, 1608-1625; keep the mouse-button cancel at app.js:1405-1416); iOS fullscreen (app.js:1757-1780, `exit_fullscreen_if_ios` functions.js:1682-1721); `touch-action` styles; small-screen media queries (layout.css:79, 84, 89, 554, 1020, 1033) and `.ios.fullscreen` rules (layout.css:1093-1130) |
| Load from URL | menus.js:80; `file_load_from_url` functions.js:1111-1158; `get_uris`/`load_image_from_uri` with CORS proxies (functions.js:765-956); paste of URL text in `edit_paste` |
| Upload to Imgur | menus.js:120; imgur.js (227 lines) |
| Printing | menus.js:149-191; `file_print` functions.js:1250; styles/print.css (39 lines) |
| Set as wallpaper | menus.js:192-217; app.js:281-296; electron-main.js wallpaper code; `wallpaper` npm dependency |
| `#load:` links | sessions.js:920, 961-979 |
| Multi-user | sessions.js `FirebaseSession` (213-770) and `RESTSession` (771-904); menus.js:879; `show_multi_user_setup_dialog` functions.js:4173; lib/firebase.js; images/cursors/default.png (other users' cursors, sessions.js:209-211) |
| Draw Randomly | menus.js:858; simulate-random-gestures.js (272 lines) |
| Other themes | menus.js:1028-1070, 1122-1179 (Modern Light, Modern Dark, Winter, Bubblegum); styles/themes/modern*.css, winter.css, bubblegum.css; images/modern, images/winter, images/bubblegum; Winter palette (color-data.js:108, app.js:1338-1346); December override and grinch button (theme.js:23-38, 80-175); Bubblegum news bubbles (app.js:572-635); modern checks in $ToolBox.js:39, tool-options.js:75, theme.js:77 |
| Enlarge UI | menus.js:1262; $Component.js:110-165; eye-gaze-mode.js:417-545; layout.css `.enlarge-ui` rules (206-306, 569-578) |
| Dwell Clicker | menus.js:1228; eye-gaze-mode.js:1-337 (dwell clicker and the Tracky Mouse head-tracker UI share this part); `eye-gaze-mode` URL mapping (app.js:454) |
| Speech Recognition | speech-recognition.js (2291 lines); `speech_recognition` arrays in tools.js (131 lines) and menus.js (550 lines); menus.js:1403-1440; lib/imagetracer |
| Quick Undo Button | menus.js:1284; eye-gaze-mode.js:338-410 |
| History GIF | menus.js:807; `render_history_as_gif` functions.js:1897-2009; Ctrl+Shift+G (app.js:1104); lib/gif.js |
| Spellcheck | `spellcheck` on the textbox textarea (browser feature, nothing to port); cspell.json and the `cspell-cli` dev dependency |
| Help | menus.js:772-782; help.js (507 lines); help/ folder; F1 (app.js:983); the help icons used for history nodes (see 3.2) |
| Links | Extras > Discord/GitHub/Donate (menus.js:1373-1402); About window links (index.html:81-141) |
| Languages | app-localization.js (1122 lines); localization/ (26 language folders plus extraction scripts); menus.js:1180. English needs only an identity `localize()`; access-key handling (`&File`) stays |

### 3.2 Other non-core features, for a keep/drop decision

Each is a jspaint addition not on the removal list. One line each: what it is, where it lives.

- **History window** (Edit > History, Extras > History, Ctrl+Shift+Y): browse and jump around the non-linear undo tree (functions.js:2261-2415).
- **Non-linear undo itself**: redo branches are kept instead of discarded (functions.js:2010-2250). The alternative is MS Paint's linear stack.
- **Redo hint**: redo with nothing to redo shows a message about the History window (functions.js:2218-2249).
- **Local autosave and Manage Storage**: the canvas saved as a PNG data URL to localStorage 100 ms after every change, restored on reload, plus a "canvas became empty" recovery dialog (sessions.js:30-175, manage-storage.js). Natively this would be a crash-recovery file.
- **History icons** from the Microsoft help folder (`get_help_folder_icon`, 29 call sites): needed only if the History window stays, and would need new art (section 6).
- **Transparent documents** (Image > Attributes > Transparent; auto-on when an opened image has translucency), with the animated rainbow preview for translucent strokes (tools.js:1536-1557, 445-466).
- **Monochrome mode** with dithered pattern swatches (Attributes > Black and white; `make_monochrome_pattern`, functions.js:3000; `show_convert_to_black_and_white` threshold slider, functions.js:3356). MS Paint 98 has Black and white mode; the threshold dialog and dithers are jspaint's.
- **Ternary colour** (Ctrl+click a swatch, Ctrl+draw): app.js:1356-1388, $ColorBox.js.
- **Multiple tools at once** (Shift/Ctrl-click toolbox buttons) and Select XOR Free-Form Select: $ToolBox.js, tools.js:275-372.
- **Ctrl+Select crops** (tools.js:298).
- **Selection smear and stamp** (Shift+drag, Shift/Ctrl-click): MS Paint 98 has these; listed in case the Ctrl variant should go (OnCanvasSelection.js:103-145).
- **Shift+Fill global replace** (`draw_noncontiguous_fill`, image-manipulation.js:698-760).
- **Arbitrary-angle rotation** in Flip/Rotate and stretch above 500% (functions.js:3397, 3544).
- **Free custom zoom percent** (10-1000%) and the hidden 10x magnifier option (functions.js:442; tool-options.js `$choose_magnification`).
- **+/- keys resize brushes and selections** (app.js:1011-1052).
- **Rotate shortcuts** Ctrl+, and Ctrl+. (app.js:1081-1092).
- **Fullscreen** (View > Fullscreen, F11; menus.js:580).
- **Vertical Color Box** layout (menus.js:1305; `vertical-color-box-mode`).
- **Vertical text** writing mode in the Fonts toolbar ($FontBox.js, OnCanvasTextBox.js:114-116).
- **Head Tracker** (Extras > Head Tracker, tracky-mouse; menus.js:1195).
- **Project News** window and the status-bar news indicator (functions.js:1741, app.js:530-636), the About window's update check against jspaint.app (functions.js:1557), and the "New"/"Updated" GIF badges in menus (app.js:673-688).
- **About Paint** content itself, if an About box should survive without the Help menu (index.html:81-141).
- **Exit's redirect** to 98.js.org (menus.js:224): becomes a plain window close natively.
- **Drag-and-drop open** of images, palettes and themes onto the window (app.js:819-901).
- **Many palette formats** for Get/Save Colors (AnyPalette) versus MS Paint's RIFF .pal only.
- **Windows .theme/.themepack loading** as a UI theme (functions.js:1074).
- **PDF open** (page 1 via pdf.js) and the extra read formats WebP, ICO/CUR/ICNS, TIFF.
- **Saving in WebP/GIF/JPEG/TIFF** beyond MS Paint 98's BMP set.
- **Palette from indexed images** (present but switched off, functions.js:1049).
- **Pride-month** title and icon (`is_pride_month`, helpers.js:29; `update_title`, functions.js:745).
- **Konami code** easter egg (konami.js, vaporwave-fun.js).
- **Recent File** menu placeholder: drop, or implement a native MRU list.
- **Grid at 4x and above only**: MS Paint behaviour, listed because the enable rule is a choice (menus.js:534).
- **Text antialiasing**: jspaint renders text antialiased (browser); MS Paint 98 renders it aliased. A choice for the native text tool.
- **Zoom below 100%** (to 50% with the wheel, 10% with Custom, any fit with Zoom To Window): MS Paint 98 cannot zoom below 100%. Zoom To Window needs it for large images, so this is mostly a question of the lower limit and of nearest-neighbour versus smoothed display when zoomed out.
- **Developer helpers**: compare-reference overlay (classic.css:9-39, app.js:1199-1216), `dev_custom_zoom`, `dev_edit_colors`, `dev_theme_tool_icons` localStorage flags; drop.
- **Electron app and `systemHooks` API** (electron-main.js, electron-injected.js, app.js:63-308): replaced by the native app; drop.
- **Discord activity** (discord-activity-client.js) and **error-reporting dialogs** (error-handling-basic.js, error-handling-enhanced.js): drop; a native crash handler is a separate decision.
- **extra-tools.js** (commented-out "Airbrushbrush" and others), **save-history-as-spritesheet.js**, **repack-spritesheet.js**, **copy-inkscape-labels.js**, **test-news.js**: developer scripts; drop.

## 4. Requested changes

### 4(a) Alt+wheel zoom becomes Ctrl+wheel

Current code (app.js:1172-1217):

```js
let alt_zooming = false;
addEventListener("keyup", (e) => { if (e.key === "Alt" && alt_zooming) { e.preventDefault(); } if (!e.altKey) { alt_zooming = false; } });
addEventListener("wheel", (e) => {
  if (e.altKey) {
    e.preventDefault();
    let new_magnification = magnification;
    const factor = 1 + Math.min(0.5, Math.abs(e.deltaY) / 100);
    if (e.deltaY < 0) { new_magnification *= factor; } else { new_magnification /= factor; }
    new_magnification = Math.max(0.5, Math.min(new_magnification, 80));
    set_magnification(new_magnification, to_canvas_coords(e));
    alt_zooming = true; return;
  }
  if (e.ctrlKey || e.metaKey) { return; } // leaves Ctrl+wheel to the browser's page zoom
  // ... compare-reference opacity dev helper
}, { passive: false });
```

- The change in jspaint terms: test `e.ctrlKey` instead of `e.altKey`, delete the early `return` for Ctrl, and delete the Alt keyup suppression (app.js:1173-1181), which only exists to stop Alt from activating the menu bar after an Alt-zoom.
- Native: handle `WM_MOUSEWHEEL` with `MK_CONTROL`. A browser reports about 100 `deltaY` per notch, so one notch is a 1.5x step (the cap). With Windows' 120 units per notch, `factor = 1 + min(0.5, |delta| / 240)` keeps one notch at 1.5x and gives precision touchpads proportionally smaller steps. Zoom in for a positive `WM_MOUSEWHEEL` delta (wheel away from the user), clamp to 0.5-80, and anchor at the cursor's canvas position (`set_magnification(m, anchor)`, see 4(c)).
- README.md:85 documents Alt+wheel; only relevant if text is reused.

### 4(b) Canvas resize handles

How it works now:

- `canvas_handles = new Handles({... get_rect: () => ({x: 0, y: 0, width, height}), set_rect: ({width, height}) => resize_canvas_and_save_dimensions(width, height), outset: 4, get_handles_offset_left/top: padding + 1, size_only: true})` (app.js:486-497).
- With `size_only`, every handle whose axis is TOP or LEFT gets class `useless-handle` and loses its grab region (Handles.js:75-77). Active: right-middle, bottom-middle, bottom-right. Inactive: top-left, top-middle, top-right, left-middle, bottom-left (the corners with a TOP or LEFT component). Inactive handles are drawn as `--HilightText` with a `--Hilight` inset line; active ones as solid `--Hilight` (classic.css:94-100). Handles are 3x3 px (layout.css:632-638).
- Position (`update_handle`, Handles.js:177-235), in canvas-area content pixels, per axis with `offset` = padding + 1 and `hs` = handle size: START at `offset - outset`; MIDDLE at `offset + (len x magnification - hs) / 2`, the midpoint of the whole edge; END at `offset + len x magnification - hs / 2`. Grab regions are 32 px; with `size_only` the middle regions extend into the unused START space (Handles.js:209-214).
- Updates run on the container's `update resize scroll` and on global `resize theme-load` (Handles.js:237-238).
- Drag (Handles.js:101-154) converts the pointer with `to_canvas_coords` (truncating with `~~`), and already computes `delta_x`/`delta_y` and the far-edge width for LEFT/TOP; width and height are clamped to >= 1 and x/y to at most the opposite edge. A dotted "difference" ghost is shown at the new rectangle (Handles.js:146-152, classic.css:101-107). On release `set_rect(rect)` is called (Handles.js:155-171).
- `resize_canvas_without_saving_dimensions` (functions.js:3123-3159) does `getImageData(0, 0, new_w, new_h)`, resizes, fills with the background colour if the document is opaque, and draws the old data at (0, 0). There is no offset parameter: it can only grow or crop at the right and bottom. `resize_canvas_and_save_dimensions` (functions.js:3168) also stores the size as the default for new documents.

Mid-edge handle at the midpoint of the visible part of the edge:

- In content coordinates the canvas spans `[ox, ox + W x m]` horizontally (`ox` = padding + 1) and the viewport spans `[scrollX, scrollX + clientWidth]` (client width excludes the scrollbar).
- For the bottom-middle handle: `a = max(ox, scrollX)`, `b = min(ox + W x m, scrollX + clientWidth)`. If `b > a`, centre the handle at `(a + b) / 2` and centre its grab region there too (clamped so it does not overlap the corner regions); otherwise the edge is not on screen horizontally and the handle can be hidden. The right-middle handle does the same vertically.
- When the whole edge is visible this equals today's midpoint, so the unzoomed look is unchanged.
- jspaint already re-runs `update_handle` on the canvas area's `scroll` event (Handles.js:237), so in jspaint this is a local change to the MIDDLE branch (Handles.js:221-226). Natively: recompute on `WM_HSCROLL`/`WM_VSCROLL`, `WM_SIZE` and zoom changes, before invalidating.

Top, left and top-corner handles with content shift:

- Drop the `size_only` branch (Handles.js:75-77) and the middle-region extension that depends on it (Handles.js:209-214), so all 8 handles get grab regions and cursors.
- `set_rect` must pass x and y through (app.js:490 currently takes only width and height). `rect.x`/`rect.y` are the new left/top edge in old-canvas coordinates: negative grows the canvas, positive crops it.
- Add a resize with offset: create the new canvas, fill it with the background colour if opaque, draw the old image at `(-x, -y)`, inside one `undoable` ("Resize Canvas"). The existing function becomes the special case `x = y = 0`.
- Keep the view still: scroll by `-x x m`, `-y x m` so the content under the cursor does not jump, and move a floating selection or text box by `(-x, -y)` (their coordinates are canvas coordinates) or meld them first.
- The ghost already supports an offset rectangle (Handles.js:146-152).
- Rounding: `to_canvas_coords` truncates toward zero (helpers.js:397-405), so a pointer 0.9 canvas px left of the canvas gives 0, not -1. Right/bottom drags never see negative values, but left/top drags do; use `floor` (or round to the nearest pixel boundary) there so the two sides behave the same.
- The Attributes dialog keeps resizing from the bottom-right.

### 4(c) Zoom To Window

The menu action (menus.js:513-523):

```js
const rect = $canvas_area[0].getBoundingClientRect();
const margin = 30; // leave a margin so scrollbars won't appear
let mag = Math.min((rect.width - margin) / main_canvas.width, (rect.height - margin) / main_canvas.height);
mag = Math.floor(100 * mag) / 100; // whole percent, so View > Zoom > Custom shows it as valid
set_magnification(mag);
```

- It fits the whole canvas inside the canvas area minus a 30 px margin, floors to a whole percent and zooms. It zooms in as well as out (a small image can exceed 100%), with no clamp.
- `set_magnification(new_scale, anchor_point)` (functions.js:394-422) defaults the anchor to the viewport's top-left in canvas coordinates, sets `magnification`, stores any value other than 1 in `return_to_magnification` (so the Magnifier's toggle returns to the fitted zoom), resizes the canvas element, `scrollBy`s so the anchor stays put, and fires `resize`, `option-changed` and `magnification-changed`.
- For the toolbox button: move the five lines into a `zoom_to_window()` function and call it from both the menu item and the button. Natively, use the client rectangle of the canvas view (without scrollbars). The 30 px margin then only needs to cover the canvas padding and the resize handles.
- Layout note: MS Paint's toolbox is a 2-column grid of 16 tools, so a 17th button leaves one cell empty. Options include a full-width button under the options area, or a cell paired with another future button.

## 5. Themes (the three kept)

All three use the same structure: `classic.css` (layout, borders, icons) plus a colour scheme. The colour scheme files are "generated" CSS custom properties in Windows system-colour names (the os-gui `parse-theme.js` output from Windows `.theme` files). The canvas palette is `default_palette` for all three (app.js:1338-1346). Cursors are the same PNGs in every theme (`make_css_cursor` always uses `images/cursors/`, helpers.js:54-56). No theme swaps the message-box icons or sounds.

| Property | Classic Light | Classic Dark | Occult |
| --- | --- | --- | --- |
| CSS | classic.css + os-gui windows-98.css | dark.css = classic.css + vista-esque-midnight-green.css | occult.css = classic.css + red-wine.css |
| Tool icons | images/classic/tools.png (16 px sprite), tools.svg at non-integer DPR (classic.css:190-198) | images/dark/tools.png (grayscale of classic) and tools.svg (dark.css:8-16) | images/occult/tools.png (classic art with an eyeball magnifier and a cauldron fill bucket); no SVG (occult.css:8-13) |
| Transparency option icons | images/classic/options-transparency.png/.svg | classic's (not overridden) | images/occult/options-transparency.png (occult.css:29-32) |
| Colour scheme source | Windows 98 standard | "Vista-esque Midnight Green" by tpenguinltg, CC BY-SA 3.0 (vista-esque-midnight-green.css:1-2) | "Red Wine", source not recorded in the repo (red-wine.css; added in commit 715d315f) |

Colour values (`--Name: r, g, b`):

| Variable | Classic Light (windows-98.css:19-47) | Classic Dark (vista-esque-midnight-green.css) | Occult (red-wine.css) |
| --- | --- | --- | --- |
| ButtonFace | 192,192,192 | 32,32,32 | 102,12,8 |
| ButtonHilight | 255,255,255 | 128,128,128 | 192,64,56 |
| ButtonLight | 223,223,223 | 32,32,32 | 102,12,8 |
| ButtonShadow | 128,128,128 | 21,21,21 | 67,9,5 |
| ButtonDkShadow | 0,0,0 | 0,0,0 | 64,32,32 |
| ButtonText | 0,0,0 | 255,255,255 | 255,255,255 |
| GrayText | 128,128,128 | 32,32,32 | 192,64,64 |
| AppWorkspace | 128,128,128 | 21,21,21 | 67,9,5 |
| Window / WindowText | 255,255,255 / 0,0,0 | 0,0,0 / 255,255,255 | 64,0,0 / 255,255,255 |
| Hilight / HilightText | 0,0,128 / 255,255,255 | 32,128,44 / 255,255,255 | 192,0,0 / 255,255,255 |
| Menu / MenuText | 192,192,192 / 0,0,0 | 32,32,32 / 255,255,255 | 102,12,8 / 255,255,255 |
| ActiveTitle / GradientActiveTitle | 0,0,128 / 16,132,208 | 18,91,30 / 100,168,60 | 64,0,12 / 217,11,0 |
| InactiveTitle / GradientInactiveTitle | 128,128,128 / 181,181,181 | 18,91,30 / 18,91,30 | 0,0,0 / 134,4,2 |
| TitleText / InactiveTitleText | 255,255,255 / 192,192,192 | 255,255,255 / 192,192,192 | 255,255,255 / 239,44,33 |
| InfoWindow / InfoText | 255,255,225 / 0,0,0 | 0,30,0 / 255,255,255 | 64,0,0 / 255,217,173 |
| Scrollbar | 192,192,192 | 128,128,128 | 192,64,56 |
| ActiveBorder / InactiveBorder | 192,192,192 | 32,32,32 | 102,12,8 |
| ButtonAlternateFace | 180,180,180 | 192,192,192 | 192,192,192 |
| HotTrackingColor | 0,0,255 | 64,180,64 | 255,0,0 |
| Background (desktop) | 0,128,128 | 15,45,30 | 147,9,0 |

Each scheme also has a `--checker` 2x2 dither (used behind transparent canvases, selected tool buttons and the current-colours box) and SVG border images for buttons, built from the same colours. Classic Dark's GrayText equals its ButtonFace, so disabled text is invisible there; a native port might adjust it.

What classic.css itself defines that a native port reproduces with GDI drawing: tool buttons 25x25 with 1px Hilight/Shadow/DkShadow bevels and a checker background when selected (classic.css:135-189); toolbox 50 px wide (classic.css:200-203); colour box swatch bevels (classic.css:206-271); text-toolbar icons from images/text-tools.png with a mask for the disabled look (classic.css:326-359); tool-window title bars 15 px high, 12 px font (classic.css:361-378); status fields 21 px high, "Segoe UI" 12 px (classic.css:109-121).

## 6. Assets and licensing

jspaint's code is MIT (LICENSE.txt: "Copyright (c) 2022 Isaiah Odhner"; package.json `"license": "MIT"`). A rewrite that translates jspaint code is a derivative of it and should carry that notice. The assets are mixed: several come from Microsoft software, which the MIT licence does not cover.

| Asset | Used for | Origin (evidence) |
| --- | --- | --- |
| help/ (88 files: `.html`, `mspaint.hhc/.hhk`, `p_*.gif`) | Help window; history icons | Microsoft's Paint help. help/default.html:30 says "Original documentation (c) 1998 Microsoft Corporation, all rights reserved"; help/memcopy.html:11-14 is Microsoft's copyright page. Added in db0b1a13 "Paint help files" (2015). The later `p_*.png` icons (e.g. p_make_opaque.png, 8ac97e56) are jspaint's own |
| images/classic/tools.png, tools-and-stuff.png | Classic tool icons | Derived from `mspaint-toolbar.png`, added in 3ac6cb57 "Collect resources" (2014) together with `mspaint-palette.png` and `mspaint-reference.png`, i.e. captured from MS Paint and cleaned up (4aafcbc8, aa060bb7) |
| images/dark/tools.png | Classic Dark icons | Grayscale of the classic sprite (cdf48f50) |
| images/occult/tools.png, options-transparency.png | Occult icons | Classic sprite with edits (715d315f, f77622c3, 478a5250) |
| images/classic/tools.svg, dark/tools.svg, options-magnification.svg, classic/options-transparency.svg | Icons at non-integer scale | jspaint's own vector redraws (3a91161e "Add vector tool icons"; README.md:59 "handcrafted to match the pixel art versions"; 92baef4b) |
| images/text-tools.png, text-tools-mask.png | Fonts toolbar buttons | Same 2014 MS Paint capture (3ac6cb57) |
| images/options-magnification.png, options-airbrush-size.png, classic/options-transparency.png, transforms/*.png | Options area, Stretch/Skew dialog | Pixel copies of MS Paint UI; commits do not name a source (9f190ca7, 9f912246, 4c6f679a, 7a572f48) |
| images/cursors/*.png (14 files) | All canvas and handle cursors | Added in 4be83eb1 "cursors!" (2014) with no source stated; they reproduce MS Paint's cursors. TODO.md:25 says the author also extracted MS Paint's `.cur` files outside the repo |
| images/{error,info,warning,question}-*.png, nuke-32x32-8bpp.png, windows-16x16.png, windows-32x32.png | Message boxes | Added in 9c88f205 (2021) with no source stated; these are Windows 98 system icons and the Windows logo |
| audio/chord.wav | Message-box sound | Same commit 9c88f205; the name and use match the Windows "Chord" system sound |
| images/mspaint-win98-reference*.png | Developer overlay | Screenshots of MS Paint (e14f00c8) |
| localization/ | Translations | Strings extracted from Windows 98 VMs (localization/grab-files-from-vm.sh, parse-rc-file.js). The English strings in the source (menu labels, status-bar descriptions such as "Draws a rectangle with the selected fill style.") are MS Paint's own UI text |
| images/icons/ | App icons | 16x16.png and 32x32.png are MS Paint's Windows 98 program icon: 49264071 "new old icon" replaced `mspaint-icon.png` with `images/icon.png` (the same 362 bytes as today's 16x16.png), and d31451cf added the 32 px one (818 bytes, as today's). The larger sizes and the SVGs were not checked |
| images/about/, images/88x31/ (150 files) | About window, Help web page | Third-party retro web buttons and GIFs; leave out with Help and links |
| images/bubblegum, images/winter, images/modern | Removed themes | jspaint's own; Bubblegum icons are AI-generated (README.md:62) |

Library licences: jQuery MIT (file header); os-gui MIT (same author); 98.css MIT (lib/98.css/98.custom-src.css:1-5, Jordan Scales); UPNG and UTIF from Photopea, MIT upstream (no header in the vendored files); bmp.js MIT (header); pdf.js Apache-2.0 (lib/pdf.js/LICENSE); AnyPalette MIT (header); libtess SGI Free Software License B style plus Google, permissive (header); gif.js MIT upstream; FileSaver MIT (header); font-detective MIT upstream (same author); pako MIT/Zlib upstream; imagetracer public domain (header); tracky-mouse MIT (lib/tracky-mouse/LICENSE.txt); Firebase Apache-2.0 (header). A native rewrite would ship none of these files, only reimplementations or native APIs.

Implications for a public GitHub repository:

- The MS Paint-derived bitmaps (tool sprite, text-toolbar sprite, option sprites, Stretch/Skew icons, cursors), the Windows icons and chord.wav, and the help folder are Microsoft material that jspaint ships on its own judgement. The license file does not grant rights to them.
- Lower-risk sources for the three kept themes: rasterise jspaint's MIT-licensed SVG tool icons to 16 px and hand-correct them, or draw new pixel art. The occult and dark sprites then become edits of that new art.
- Cursors, option sprites and history icons would be drawn new.
- Message-box icons and sounds can come from Windows at run time (`LoadIcon(NULL, IDI_ERROR)`, `MessageBeep`/`PlaySound` with system aliases) instead of being shipped. That gives Windows 11 icons rather than 98-style ones.
- Classic Dark's colours come from a CC BY-SA 3.0 scheme: credit tpenguinltg, or choose your own values.
- UI strings: short functional labels ("Edit Colors...", "Draw Opaque") are needed for the classic look anyway; the long status-bar descriptions can be reworded if wanted.

## 7. Performance and pixel output

### 7.1 Hotspots in jspaint (what not to copy)

- **Every undo step snapshots the whole canvas** with `getImageData` (functions.js:2148), including Move Selection updates through `make_or_update_undoable` on every pointermove of a drag. Memory grows by `4 x W x H` bytes per step without limit. Natively: store dirty-rectangle deltas (the stroke's bounding box before and after), with full snapshots only for whole-image operations.
- **Full-canvas mask canvases per stroke**: brush, pencil, eraser and airbrush allocate a mask the size of the canvas at pointerdown (tools.js:1480-1491, 1385-1394, 435). Each preview frame then copies the whole mask and recolours it with `source-in` (`make_canvas(this.mask_canvas)` + `replace_colors_with_swatch`, tools.js:465-466, 1561). Work per frame is proportional to the canvas area, not the stroke.
- **Shape previews** clear and redraw a full-canvas `shape_canvas` on every move (tools.js:1343-1378).
- **WebGL round trip per shape**: every polygon, ellipse (a 126-point polygon at a 0.05 rad step) and rounded rectangle resizes a WebGL canvas, triangulates with libtess, draws, copies to a 2D canvas, recolours and composites (image-manipulation.js:1564-1676). Brush and ellipse previews pay this per frame.
- **Color Eraser** calls `getImageData` and `putImageData` per bresenham step (tools.js:496-526).
- **Flood fill** reads and writes the whole canvas (image-manipulation.js:384-500).
- **Magnifier preview** reads the whole prospective-viewport rectangle from the canvas and from the helper layer (at screen scale) on every frame, only to invert its 1px border (tools.js:679-700). Pick Color's per-move read is a single pixel (tools.js:602) and is cheap.
- **Whole-canvas scans**: `has_any_transparency` and `detect_monochrome` (functions.js:2933-2999) on open and on attribute changes; the autosave "canvas became empty" check (sessions.js:30-31) on every save.
- **Autosave** encodes the full canvas to a PNG data URL 100 ms after each change (sessions.js:124-157).
- **Free-Form Select** copies the whole canvas before cropping to the polygon (image-manipulation.js:1678).
- **Text box** re-serialises an SVG and decodes an image on every keystroke and font change (OnCanvasTextBox.js:125-148).
- **Airbrush** is a 5 ms `setInterval` that also schedules a helper-layer redraw per tick (tools.js:787-798, app.js:1665-1668).
- **Thumbnail** redraws on every helper-layer update (functions.js:236-268).
- **The helper layer** redraws everything (previews, selection, text, grid) every time anything changes (functions.js:278-383).

### 7.2 Algorithms the port must reproduce for identical pixels

- **Pointer to canvas**: `x = trunc((clientX - rect.left) / rect.width x canvas.width)` (helpers.js:397-405). Truncation toward zero makes -0.5 into 0.
- **bresenham_line** (image-manipulation.js:321-349): integer endpoints via `~~`, standard error-term Bresenham, callback at every step including both ends. Used for Pencil (size 1), Eraser, Free-Form Select trail, and thick-line stamping.
- **bresenham_dense_line** (image-manipulation.js:351-374): the same, but with an extra callback between the x step and the y step, giving a 4-connected path. Used by brushes with size > 1.
- **Brush stroke** (`get_brush` wrapper, tools.js:1507-1519): for each segment from `pointer_previous` to `pointer`, walk the line (dense if size > 1) and at each point plot the brush's **circumference points** only (pixels of the brush with alpha > 127 that have a 4-neighbour outside it; `get_circumference_points_for_brush`, image-manipulation.js:218-257), then stamp the full brush at both endpoints (`stamp_brush_canvas`, image-manipulation.js:203-210, offset `-ceil(canvas/2)`). The mask is coloured with the stroke colour/pattern at commit.
- **Brush shapes** (`render_brush`, image-manipulation.js:32-63): brush canvas size `ceil(size x (circle ? 2.1 : 1) / 2) x 2`; centre `round(w/2)`; `left = round(mid - size/2)`, `right = round(mid + size/2)` (diagonals use `size - 0.4`). Circle = filled `draw_ellipse(left, top, size, size)`; square = `fillRect(left, top, trunc(size), trunc(size))`; diagonals = 1px `draw_line` from corner to corner.
- **Ellipse** (`draw_ellipse`, image-manipulation.js:85-108): a polygon of points `centre + (cos t x w/2, sin t x h/2)` for `t = 0, 0.05, ... < 2 pi`, then `draw_polygon`.
- **Rounded rectangle** (`draw_rounded_rectangle`, image-manipulation.js:110-146): four quarter arcs at a 0.05 rad step, each followed by its exact end point, joined clockwise from the top-right corner, then `draw_polygon`.
- **Polygon fill**: libtess triangulation rasterised by WebGL with `antialias: false`, i.e. GL's top-left fill rule at pixel centres, inside a bounding box `[min - 1, max + 1]` (image-manipulation.js:1592-1632). A scanline fill with the same pixel-centre and top-left tie rule reproduces it.
- **1px outlines** of polygons and ellipses use `GL_LINE_LOOP`/`GL_LINE_STRIP` (image-manipulation.js:1660-1672), which follows GL's diamond-exit line rule, not Bresenham. Matching it exactly needs a diamond-exit rasterizer; Bresenham will differ by a pixel at some slopes. This is the one place where exact parity is costly; decide whether it matters.
- **Thick outlines** (stroke > 1): for each edge, `bresenham_line` stamping a circle brush of `stroke_size` at `trunc(x - w/2), trunc(y - h/2)` (image-manipulation.js:289-307, 1634-1658).
- **Fractional offsets**: ellipse points are fractional, so the WebGL bounding box and its `drawImage` destination can be fractional, and the result snaps by nearest-neighbour. Reproduce by computing the box the same way.
- **Line tool**: `draw_line` (image-manipulation.js:1195) = `draw_line_without_pattern_support` on an op canvas, then recoloured.
- **Curve**: `compute_bezier` with 100 segments, each drawn with `draw_line` (image-manipulation.js:1094-1194). The 3-point stage is not a true quadratic: `draw_quadratic_curve` draws a cubic with both control points at the one control point (image-manipulation.js:1155-1157), which bends less than the quadratic would.
- **Rectangle**: four `fillRect` bands of `stroke_size`; a box smaller than `2 x stroke` fills solid (tools.js:966-988).
- **Shape insets**: Ellipse and Rounded Rectangle draw at `x + trunc(stroke/2), y + trunc(stroke/2), w - stroke, h - stroke`; shapes smaller than the stroke fill solid with the stroke colour (tools.js:1189-1205, 1250-1281).
- **Flood fill**: stack-based scanline fill, matching every channel within 1 (`fill_threshold`, image-manipulation.js:9, 384-500); with a pattern swatch, fill a mask separately and recolour (`draw_fill_separately`, image-manipulation.js:527).
- **Colour application**: everything is drawn as a binary mask and then coloured with `source-in` using the swatch translated by the mask's canvas offset (`replace_colors_with_swatch`, image-manipulation.js:1077-1086), so dither patterns stay aligned to the image origin.
- **Eraser**: square `ceil(x - size/2), ceil(y - size/2), size, size` per bresenham point (tools.js:388-394).
- **Airbrush**: uses `Math.random()`; output is not reproducible, so only the distribution needs to match (`6 + r/5` tries per 5 ms tick, uniform in the square, kept inside the circle, plotted at `x + trunc(rx)`).
- **Selection scaling and rotation by 90/180/270** are exact (nearest neighbour); arbitrary rotation and skew draw through a canvas `rotate`/`transform` with image smoothing disabled (image-manipulation.js:840-899, 954-970), so they are nearest-neighbour resamples whose exact pixels depend on the browser's sampling.
- **Text** is browser-rasterised and antialiased; no native renderer will match it pixel for pixel. Decide between aliased GDI text (MS Paint 98) and antialiased text.

### 7.3 Native design notes from the above

- Keep the document as a plain 32-bit pixel buffer and draw tools straight into a stroke-sized buffer or into the document with a dirty rectangle. Preview by compositing only the dirty region.
- Undo as region deltas; full snapshots only for whole-image operations (flip, rotate, stretch, resize, invert, clear).
- Rasterise shapes in software (scanline fill, Bresenham or diamond-exit lines, brush stamping); no GPU round trip.
- Present with one blit per paint of the visible region at the current zoom (nearest neighbour), with grid and overlays drawn on top in screen space.

## 8. Size estimate

Measured with `wc -l` and two scratch scripts that count `speech_recognition` array lines and the line spans named below (spans run from a function's first line to the line before the next top-level function). jspaint's `src/` holds 23753 lines.

| Group | Lines now | After removals | Notes |
| --- | --- | --- | --- |
| Files removed whole | 8153 | 0 | speech-recognition 2291, app-localization 1122, sessions 1060, electron-main 720, eye-gaze-mode 545, help 507, simulate-random-gestures 272, electron-injected 247, vaporwave-fun 228, imgur 227, discord-activity-client 216, manage-storage 137, error-handling 134, extra-tools 121, test-news 101, copy-inkscape-labels 90, save-history-as-spritesheet 54, repack-spritesheet 41, konami 40 |
| functions.js | 4241 | 3556 | minus URL params, URL loading, FS-access confirm, print, iOS, news, history GIF, multi-user dialog |
| app.js | 1803 | 1363 | minus URL modes, news indicator, menu badges, Electron menus, pinch/pan, iOS |
| menus.js | 1550 | 588 | minus speech phrases (550 lines plus the adder at 1403-1440), the web and print File items, Help, and the Extras items from Render GIF to Multi-User and from Bubblegum to Donate. This assumes the Decide items in those ranges (File/Extras Manage Storage, Head Tracker, Vertical Color Box, Project News) are dropped; Extras > History and the three themes stay |
| tools.js | 1601 | 1470 | minus speech phrases |
| image-manipulation.js | 1740 | 1740 | WebGL setup (about 190 lines) would be replaced by a software rasterizer |
| UI components (edit-colors 673, $Component 477, tool-options 423, $FontBox 197, $ColorBox 173, msgbox 169, $ToolWindow 163, $ToolBox 147) | 2422 | 2422 | $Component's enlarge-ui code (about 55 lines) goes |
| Objects (OnCanvasTextBox 340, OnCanvasSelection 314, Handles 252, OnCanvasObject 57, OnCanvasHelperLayer 29) | 992 | 992 | |
| State and data (helpers 476, color-data 190, app-state 184, theme 180, file-format-data 136, storage 85) | 1251 | 1251 | theme.js's December/grinch code and the Winter palette also go |
| Total kept JavaScript | 15600 | 13382 | |

Reading the numbers: about 13,400 lines of jspaint logic carry over as the behaviour spec. A native rewrite replaces the DOM, CSS (layout.css 1169, classic.css 585, the three scheme files 159) and library layers with Win32 code. It also adds what the browser gave for free: codecs (BMP is small; PNG/TIFF/JPEG via WIC), the font list, clipboard formats, file dialogs, menus, scrolling and DPI handling. Those native layers will likely offset what the DOM glue saves, so a total of the same order as the kept JavaScript is a reasonable first guess.
