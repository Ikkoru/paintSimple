# Status-bar texts

Fill the New column for each text to change; leave it empty to keep the text. `py -3 tools/descriptions.py apply` writes the filled ones into the source. "jspaint" marks a text jspaint has word for word; for the commands and tools MS Paint 98 has, that is Microsoft's wording. Keep the `{}` and `{button}` placeholders: the program fills them in.

| Where | Item | Current | Words | Same in | New |
| --- | --- | --- | --- | --- | --- |
| crates/app/src/chrome.rs:37 | Tool box > Zoom To Window button | Zooms image to fit within the view. | 7 |  |  |
| crates/app/src/chrome.rs:39 | Tool box > Normal Size button | Zooms image to 100%. | 4 |  |  |
| crates/app/src/commands.rs:96 | File > a recent file | Opens this image. | 3 |  |  |
| crates/app/src/commands.rs:99 | File > New | Creates new image. | 3 |  |  |
| crates/app/src/commands.rs:100 | File > Open... | Opens an existing image. | 4 |  |  |
| crates/app/src/commands.rs:101 | File > Save | Saves current image. | 3 |  |  |
| crates/app/src/commands.rs:102 | File > Save As... | Saves a copy of current image with a new name. | 10 |  |  |
| crates/app/src/commands.rs:105 | File > Exit | Quits Paint. | 2 | jspaint |  |
| crates/app/src/commands.rs:109 | Edit > Undo | Undoes last action. | 3 |  |  |
| crates/app/src/commands.rs:110 | Edit > Repeat | Redoes previously undone action. | 4 |  |  |
| crates/app/src/commands.rs:115 | Edit > History | Shows document history and lets you navigate to states not accessible with Undo or Repeat. | 15 |  |  |
| crates/app/src/commands.rs:118 | Edit > Cut | Cuts selection and puts it in the Clipboard. | 8 |  |  |
| crates/app/src/commands.rs:119 | Edit > Copy | Copies selection and puts it in the Clipboard. | 8 |  |  |
| crates/app/src/commands.rs:120 | Edit > Paste | Inserts contents of the Clipboard. | 5 |  |  |
| crates/app/src/commands.rs:121 | Edit > Clear Selection | Deletes selection. | 2 |  |  |
| crates/app/src/commands.rs:122 | Edit > Select All | Selects everything. | 2 | jspaint |  |
| crates/app/src/commands.rs:124 | Edit > Copy To... | Saves selection to a new file. | 6 |  |  |
| crates/app/src/commands.rs:125 | Edit > Paste From... | Pastes file into the selection. | 5 |  |  |
| crates/app/src/commands.rs:129 | View > Zoom > Normal Size | Zooms image to 100%. | 4 |  |  |
| crates/app/src/commands.rs:130 | View > Zoom > Large Size | Zooms image to 400%. | 4 |  |  |
| crates/app/src/commands.rs:131 | View > Zoom > Zoom To Window | Zooms image to fit within the view. | 7 |  |  |
| crates/app/src/commands.rs:132 | View > Zoom > Custom... | Zooms image. | 2 |  |  |
| crates/app/src/commands.rs:134 | View > Zoom > Show Grid | Shows or hides grid. | 4 |  |  |
| crates/app/src/commands.rs:135 | View > Zoom > Show Thumbnail | Shows or hides thumbnail view of image. | 7 |  |  |
| crates/app/src/commands.rs:139 | View > Tool Box | Shows or hides tool box. | 5 |  |  |
| crates/app/src/commands.rs:140 | View > Color Box | Shows or hides color box. | 5 |  |  |
| crates/app/src/commands.rs:141 | View > Status Bar | Shows or hides status bar. | 5 |  |  |
| crates/app/src/commands.rs:142 | View > Text Toolbar | Shows or hides text toolbar. | 5 |  |  |
| crates/app/src/commands.rs:144 | View > Zoom (submenu) | Zooms image. | 2 |  |  |
| crates/app/src/commands.rs:145 | View > Fullscreen Image | Makes image take up the entire screen. | 7 |  |  |
| crates/app/src/commands.rs:146 | View > Fullscreen Paint | Makes paintSimple take up the entire screen. | 7 |  |  |
| crates/app/src/commands.rs:150 | Image > Flip/Rotate... | Flips or rotates image or selection. | 6 |  |  |
| crates/app/src/commands.rs:151 | Image > Stretch/Skew... | Stretches or skews image or selection. | 6 |  |  |
| crates/app/src/commands.rs:152 | Image > Invert Colors | Inverts colors of image or selection. | 6 |  |  |
| crates/app/src/commands.rs:153 | Image > Attributes... | Changes attributes of image. | 4 |  |  |
| crates/app/src/commands.rs:154 | Image > Clear Image | Fills image with blank color. | 5 |  |  |
| crates/app/src/commands.rs:155 | Image > Draw Opaque | Makes current selection either opaque or transparent. | 7 |  |  |
| crates/app/src/commands.rs:159 | Colors > Edit Colors... | Creates new color. | 3 |  |  |
| crates/app/src/commands.rs:160 | Colors > Get Colors... | Uses previously saved palette of colors. | 6 |  |  |
| crates/app/src/commands.rs:161 | Colors > Save Colors... | Saves current palette of colors to a file. | 8 |  |  |
| crates/app/src/commands.rs:167 | Colors > Blend Transparency | Lays translucent colors over image instead of replacing it. | 9 |  |  |
| crates/app/src/commands.rs:172 | Extras > Themes > Classic Light | Appearance of MS Paint from Windows 98. | 7 |  |  |
| crates/app/src/commands.rs:173 | Extras > Themes > Classic Dark | Appearance of MS Paint from Windows 98, but dark. | 9 |  |  |
| crates/app/src/commands.rs:174 | Extras > Themes > Occult | Starts the ritual. | 3 | jspaint |  |
| crates/app/src/commands.rs:180 | Extras > Themes > Blank Image in Theme Color | Makes new and cleared images white, black or red to match the theme. | 13 |  |  |
| crates/app/src/commands.rs:185 | Extras > Themes (submenu) | Changes how paintSimple looks. | 4 |  |  |
| crates/app/src/commands.rs:186 | Extras > Low-Latency Drawing | Shows changes faster. Turn off on weaker machines. | 8 |  |  |
| crates/app/src/commands.rs:192 | Extras > Add To Explorer | Adds or removes "Edit with paintSimple" in File Explorer's context menu. | 11 |  |  |
| crates/app/src/commands.rs:198 | Extras > Hide "Edit with Paint" | Removes or adds back default "Edit with Paint" from File Explorer's menu. | 12 |  |  |
| crates/app/src/commands.rs:201 | Extras > About paintSimple | Displays information about paintSimple. | 4 |  |  |
| crates/app/src/files.rs:290 | While a file is read or written ({} is its name) | Recovering the picture... | 3 |  |  |
| crates/app/src/files.rs:599 | While a file is read or written ({} is its name) | Opening {}... | 2 |  |  |
| crates/app/src/files.rs:723 | While a file is read or written ({} is its name) | Saving {}... | 2 |  |  |
| crates/app/src/files.rs:915 | While a file is read or written ({} is its name) | Opening {}... | 2 |  |  |
| crates/app/src/files.rs:1015 | While a file is read or written ({} is its name) | Opening {}... | 2 |  |  |
| crates/app/src/files.rs:1052 | While a file is read or written ({} is its name) | Opening {name}... | 2 |  |  |
| crates/app/src/ui.rs:398 | Color box > an opacity slider ({button} is left or right, {} the percent) | Opacity of {button} mouse button's color: {}% | 7 |  |  |
| crates/core/src/editor/mod.rs:109 | Tool box > Free Form Select | Click and drag to select outline of an area. | 9 |  |  |
| crates/core/src/editor/mod.rs:110 | Tool box > Select | Click and drag to select a rectangular area. Hold Shift to select square. | 13 |  |  |
| crates/core/src/editor/mod.rs:112 | Tool box > Eraser | Left click and drag to erase. Right click and drag to replace primary color with secondary. | 16 |  |  |
| crates/core/src/editor/mod.rs:114 | Tool box > Fill | Left or right click to fill an area with the primary or secondary color. | 14 |  |  |
| crates/core/src/editor/mod.rs:115 | Tool box > Pick Color | Left or right click to set primary or secondary color. | 10 |  |  |
| crates/core/src/editor/mod.rs:116 | Tool box > Magnifier | Hold Ctrl and scroll up or down to zoom in or out. | 12 |  |  |
| crates/core/src/editor/mod.rs:118 | Tool box > Pencil | Left or right click and drag to draw one-pixel wide with the primary or secondary color. | 16 |  |  |
| crates/core/src/editor/mod.rs:121 | Tool box > Brush | Left or right click and drag to draw using the selected brush with the primary or secondary color. | 18 |  |  |
| crates/core/src/editor/mod.rs:124 | Tool box > Airbrush | Left or right click and drag to draw using the selected airbrush with the primary or secondary color. | 18 |  |  |
| crates/core/src/editor/mod.rs:127 | Tool box > Text | Click and drag to select a rectangular area to insert text in. Hold Shift to select square. | 17 |  |  |
| crates/core/src/editor/mod.rs:130 | Tool box > Line | Left or right click and drag to draw a straight line of the primary or secondary color. Hold Shift to constrain. | 21 |  |  |
| crates/core/src/editor/mod.rs:133 | Tool box > Curve | Left or right click and drag to draw a straight line of the primary or secondary color. After letting go, click up to twice to bend. | 26 |  |  |
| crates/core/src/editor/mod.rs:136 | Tool box > Rectangle | Left or right click and drag to draw a rectangle of the primary or secondary color. Hold Shift to draw a square. | 22 |  |  |
| crates/core/src/editor/mod.rs:139 | Tool box > Polygon | Left or right click and drag to draw a straight line of the primary or secondary color. After letting go, click again to continue. Click next to the beginning or double-click to complete. | 33 |  |  |
| crates/core/src/editor/mod.rs:142 | Tool box > Ellipse | Left or right click and drag to draw an ellipse of the primary or secondary color. Hold Shift to draw a circle. | 22 |  |  |
| crates/core/src/editor/mod.rs:145 | Tool box > Rounded Rectangle | Left or right click and drag to draw a rounded rectangle of the primary or secondary color. Hold Shift to draw a rounded square. | 24 |  |  |
