# Status-bar texts

Fill the New column for each text to change; leave it empty to keep the text. `py -3 tools/descriptions.py apply` writes the filled ones into the source. "jspaint" marks a text jspaint has word for word; for the commands and tools MS Paint 98 has, that is Microsoft's wording. Keep the `{}` and `{button}` placeholders: the program fills them in.

| Where | Item | Current | Words | Same in | New |
| --- | --- | --- | --- | --- | --- |
| crates/app/src/chrome.rs:37 | Tool box > Zoom To Window button | Zooms the picture to fit within the view. | 8 | jspaint |  |
| crates/app/src/chrome.rs:39 | Tool box > Normal Size button | Zooms the picture to 100%. | 5 | jspaint |  |
| crates/app/src/commands.rs:96 | File > a recent file | Opens this document. | 3 |  |  |
| crates/app/src/commands.rs:99 | File > New | Creates a new document. | 4 | jspaint |  |
| crates/app/src/commands.rs:100 | File > Open... | Opens an existing document. | 4 | jspaint |  |
| crates/app/src/commands.rs:101 | File > Save | Saves the active document. | 4 | jspaint |  |
| crates/app/src/commands.rs:102 | File > Save As... | Saves the active document with a new name. | 8 | jspaint |  |
| crates/app/src/commands.rs:105 | File > Exit | Quits Paint. | 2 | jspaint |  |
| crates/app/src/commands.rs:109 | Edit > Undo | Undoes the last action. | 4 | jspaint |  |
| crates/app/src/commands.rs:110 | Edit > Repeat | Redoes the previously undone action. | 5 | jspaint |  |
| crates/app/src/commands.rs:115 | Edit > History | Shows the document history and lets you navigate to states not accessible with Undo or Repeat. | 16 | jspaint |  |
| crates/app/src/commands.rs:118 | Edit > Cut | Cuts the selection and puts it on the Clipboard. | 9 | jspaint |  |
| crates/app/src/commands.rs:119 | Edit > Copy | Copies the selection and puts it on the Clipboard. | 9 | jspaint |  |
| crates/app/src/commands.rs:120 | Edit > Paste | Inserts the contents of the Clipboard. | 6 | jspaint |  |
| crates/app/src/commands.rs:121 | Edit > Clear Selection | Deletes the selection. | 3 | jspaint |  |
| crates/app/src/commands.rs:122 | Edit > Select All | Selects everything. | 2 | jspaint |  |
| crates/app/src/commands.rs:124 | Edit > Copy To... | Copies the selection to a file. | 6 | jspaint |  |
| crates/app/src/commands.rs:125 | Edit > Paste From... | Pastes a file into the selection. | 6 | jspaint |  |
| crates/app/src/commands.rs:129 | View > Zoom > Normal Size | Zooms the picture to 100%. | 5 | jspaint |  |
| crates/app/src/commands.rs:130 | View > Zoom > Large Size | Zooms the picture to 400%. | 5 | jspaint |  |
| crates/app/src/commands.rs:131 | View > Zoom > Zoom To Window | Zooms the picture to fit within the view. | 8 | jspaint |  |
| crates/app/src/commands.rs:132 | View > Zoom > Custom... | Zooms the picture. | 3 | jspaint |  |
| crates/app/src/commands.rs:134 | View > Zoom > Show Grid | Shows or hides the grid. | 5 | jspaint |  |
| crates/app/src/commands.rs:135 | View > Zoom > Show Thumbnail | Shows or hides the thumbnail view of the picture. | 9 | jspaint |  |
| crates/app/src/commands.rs:139 | View > Tool Box | Shows or hides the tool box. | 6 | jspaint |  |
| crates/app/src/commands.rs:140 | View > Color Box | Shows or hides the color box. | 6 | jspaint |  |
| crates/app/src/commands.rs:141 | View > Status Bar | Shows or hides the status bar. | 6 | jspaint |  |
| crates/app/src/commands.rs:142 | View > Text Toolbar | Shows or hides the text toolbar. | 6 | jspaint |  |
| crates/app/src/commands.rs:144 | View > Zoom (submenu) | Zooms the picture. | 3 | jspaint |  |
| crates/app/src/commands.rs:145 | View > View Bitmap | Displays the entire picture. | 4 | jspaint |  |
| crates/app/src/commands.rs:146 | View > Fullscreen | Makes the application take up the entire screen. | 8 | jspaint |  |
| crates/app/src/commands.rs:150 | Image > Flip/Rotate... | Flips or rotates the picture or a selection. | 8 | jspaint |  |
| crates/app/src/commands.rs:151 | Image > Stretch/Skew... | Stretches or skews the picture or a selection. | 8 | jspaint |  |
| crates/app/src/commands.rs:152 | Image > Invert Colors | Inverts the colors of the picture or a selection. | 9 | jspaint |  |
| crates/app/src/commands.rs:153 | Image > Attributes... | Changes the attributes of the picture. | 6 | jspaint |  |
| crates/app/src/commands.rs:154 | Image > Clear Image | Clears the picture. | 3 | jspaint |  |
| crates/app/src/commands.rs:155 | Image > Draw Opaque | Makes the current selection either opaque or transparent. | 8 | jspaint |  |
| crates/app/src/commands.rs:159 | Colors > Edit Colors... | Creates a new color. | 4 | jspaint |  |
| crates/app/src/commands.rs:160 | Colors > Get Colors... | Uses a previously saved palette of colors. | 7 | jspaint |  |
| crates/app/src/commands.rs:161 | Colors > Save Colors... | Saves the current palette of colors to a file. | 9 | jspaint |  |
| crates/app/src/commands.rs:167 | Colors > Blend Transparency | Lays translucent colors over the picture instead of replacing it. | 10 |  |  |
| crates/app/src/commands.rs:176 | Extras > Themes > Classic Light | Makes paintSimple look like MS Paint from Windows 98. | 9 |  |  |
| crates/app/src/commands.rs:182 | Extras > Themes > Classic Dark | Makes paintSimple look like MS Paint from Windows 98, with a dark color scheme. | 14 |  |  |
| crates/app/src/commands.rs:184 | Extras > Themes > Occult | Starts the ritual. | 3 | jspaint |  |
| crates/app/src/commands.rs:188 | Extras > Themes (submenu) | Changes how paintSimple looks. | 4 |  |  |
| crates/app/src/commands.rs:193 | Extras > Low-Latency Drawing | Shows drawing up to a screen refresh sooner where the screen allows it; a change can show a seam for one refresh. | 22 |  |  |
| crates/app/src/commands.rs:200 | Extras > Add To Explorer | Adds Edit and Open With entries for images to File Explorer, for this user. | 14 |  |  |
| crates/app/src/commands.rs:202 | Extras > Remove From Explorer | Removes the entries Add To Explorer made. | 7 |  |  |
| crates/app/src/commands.rs:207 | Extras > Hide "Edit with Paint" | Hides Windows 11 Paint's Edit with Paint entry from File Explorer's menus, or shows it again. | 16 |  |  |
| crates/app/src/commands.rs:210 | Extras > About paintSimple | Displays information about this application. | 5 | jspaint |  |
| crates/app/src/files.rs:290 | While a file is read or written ({} is its name) | Recovering the picture... | 3 |  |  |
| crates/app/src/files.rs:590 | While a file is read or written ({} is its name) | Opening {}... | 2 |  |  |
| crates/app/src/files.rs:714 | While a file is read or written ({} is its name) | Saving {}... | 2 |  |  |
| crates/app/src/files.rs:905 | While a file is read or written ({} is its name) | Opening {}... | 2 |  |  |
| crates/app/src/files.rs:1005 | While a file is read or written ({} is its name) | Opening {}... | 2 |  |  |
| crates/app/src/files.rs:1042 | While a file is read or written ({} is its name) | Opening {name}... | 2 |  |  |
| crates/app/src/ui.rs:398 | Colour box > an opacity slider ({button} is left or right, {} the percent) | Opacity of the {button} button's color: {}% | 7 |  |  |
| crates/core/src/editor/mod.rs:109 | Tool box > Free Form Select | Selects a free-form part of the picture to move, copy, or edit. | 12 | jspaint |  |
| crates/core/src/editor/mod.rs:110 | Tool box > Select | Selects a rectangular part of the picture to move, copy, or edit. | 12 | jspaint |  |
| crates/core/src/editor/mod.rs:111 | Tool box > Eraser | Erases a portion of the picture, using the selected eraser shape. | 11 | jspaint |  |
| crates/core/src/editor/mod.rs:112 | Tool box > Fill | Fills an area with the selected drawing color. | 8 | jspaint |  |
| crates/core/src/editor/mod.rs:113 | Tool box > Pick Color | Picks up a color from the picture for drawing. | 9 | jspaint |  |
| crates/core/src/editor/mod.rs:114 | Tool box > Magnifier | Changes the magnification. | 3 | jspaint |  |
| crates/core/src/editor/mod.rs:115 | Tool box > Pencil | Draws a free-form line one pixel wide. | 7 | jspaint |  |
| crates/core/src/editor/mod.rs:116 | Tool box > Brush | Draws using a brush with the selected shape and size. | 10 | jspaint |  |
| crates/core/src/editor/mod.rs:117 | Tool box > Airbrush | Draws using an airbrush of the selected size. | 8 | jspaint |  |
| crates/core/src/editor/mod.rs:118 | Tool box > Text | Inserts text into the picture. | 5 | jspaint |  |
| crates/core/src/editor/mod.rs:119 | Tool box > Line | Draws a straight line with the selected line width. | 9 | jspaint |  |
| crates/core/src/editor/mod.rs:120 | Tool box > Curve | Draws a curved line with the selected line width. | 9 | jspaint |  |
| crates/core/src/editor/mod.rs:121 | Tool box > Rectangle | Draws a rectangle with the selected fill style. | 8 | jspaint |  |
| crates/core/src/editor/mod.rs:122 | Tool box > Polygon | Draws a polygon with the selected fill style. | 8 | jspaint |  |
| crates/core/src/editor/mod.rs:123 | Tool box > Ellipse | Draws an ellipse with the selected fill style. | 8 | jspaint |  |
| crates/core/src/editor/mod.rs:124 | Tool box > Rounded Rectangle | Draws a rounded rectangle with the selected fill style. | 9 | jspaint |  |
