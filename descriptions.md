# Status-bar texts

Fill the New column for each text to change; leave it empty to keep the text. `py -3 tools/descriptions.py apply` writes the filled ones into the source. "jspaint" marks a text jspaint has word for word; for the commands and tools MS Paint 98 has, that is Microsoft's wording. Keep the `{}` and `{button}` placeholders: the program fills them in.

| Where | Item | Current | Words | Same in | New |
| --- | --- | --- | --- | --- | --- |
| crates/app/src/chrome.rs:37 | Tool box > Zoom To Window button | Zooms the picture to fit within the view. | 8 | jspaint | Zooms image to fit within the view. |
| crates/app/src/chrome.rs:39 | Tool box > Normal Size button | Zooms the picture to 100%. | 5 | jspaint | Zooms image to 100%. |
| crates/app/src/commands.rs:95 | File > a recent file | Opens this document. | 3 |  | Opens this image. |
| crates/app/src/commands.rs:98 | File > New | Creates a new document. | 4 | jspaint | Creates new image. |
| crates/app/src/commands.rs:99 | File > Open... | Opens an existing document. | 4 | jspaint | Opens an existing image. |
| crates/app/src/commands.rs:100 | File > Save | Saves the active document. | 4 | jspaint | Saves current image. |
| crates/app/src/commands.rs:101 | File > Save As... | Saves the active document with a new name. | 8 | jspaint | Saves a copy of current image with a new name. |
| crates/app/src/commands.rs:104 | File > Exit | Quits Paint. | 2 | jspaint |  |
| crates/app/src/commands.rs:108 | Edit > Undo | Undoes the last action. | 4 | jspaint | Undoes last action. |
| crates/app/src/commands.rs:109 | Edit > Repeat | Redoes the previously undone action. | 5 | jspaint | Redoes previously undone action. |
| crates/app/src/commands.rs:114 | Edit > History | Shows the document history and lets you navigate to states not accessible with Undo or Repeat. | 16 | jspaint | Shows document history and lets you navigate to states not accessible with Undo or Repeat. |
| crates/app/src/commands.rs:117 | Edit > Cut | Cuts the selection and puts it on the Clipboard. | 9 | jspaint | Cuts selection and puts it in the Clipboard. |
| crates/app/src/commands.rs:118 | Edit > Copy | Copies the selection and puts it on the Clipboard. | 9 | jspaint | Copies selection and puts it in the Clipboard. |
| crates/app/src/commands.rs:119 | Edit > Paste | Inserts the contents of the Clipboard. | 6 | jspaint | Inserts contents of the Clipboard. |
| crates/app/src/commands.rs:120 | Edit > Clear Selection | Deletes the selection. | 3 | jspaint | Deletes selection. |
| crates/app/src/commands.rs:121 | Edit > Select All | Selects everything. | 2 | jspaint | Selects everything. |
| crates/app/src/commands.rs:123 | Edit > Copy To... | Copies the selection to a file. | 6 | jspaint | Saves selection to a new file. |
| crates/app/src/commands.rs:124 | Edit > Paste From... | Pastes a file into the selection. | 6 | jspaint | Pastes file into the selection. |
| crates/app/src/commands.rs:128 | View > Zoom > Normal Size | Zooms the picture to 100%. | 5 | jspaint | Zooms image to 100%. |
| crates/app/src/commands.rs:129 | View > Zoom > Large Size | Zooms the picture to 400%. | 5 | jspaint | Zooms image to 400%. |
| crates/app/src/commands.rs:130 | View > Zoom > Zoom To Window | Zooms the picture to fit within the view. | 8 | jspaint | Zooms image to fit within the view. |
| crates/app/src/commands.rs:131 | View > Zoom > Custom... | Zooms the picture. | 3 | jspaint | Zooms image. |
| crates/app/src/commands.rs:133 | View > Zoom > Show Grid | Shows or hides the grid. | 5 | jspaint | Shows or hides grid. |
| crates/app/src/commands.rs:134 | View > Zoom > Show Thumbnail | Shows or hides the thumbnail view of the picture. | 9 | jspaint | Shows or hides thumbnail view of the image. |
| crates/app/src/commands.rs:138 | View > Tool Box | Shows or hides the tool box. | 6 | jspaint | Shows or hides tool box. |
| crates/app/src/commands.rs:139 | View > Color Box | Shows or hides the color box. | 6 | jspaint | Shows or hides color box. |
| crates/app/src/commands.rs:140 | View > Status Bar | Shows or hides the status bar. | 6 | jspaint | Shows or hides status bar. |
| crates/app/src/commands.rs:141 | View > Text Toolbar | Shows or hides the text toolbar. | 6 | jspaint | Shows or hides text toolbar. |
| crates/app/src/commands.rs:143 | View > Zoom (submenu) | Zooms the picture. | 3 | jspaint | Zooms image. |
| crates/app/src/commands.rs:144 | View > Fullscreen Image | Displays the entire picture. | 4 | jspaint | Makes image take up the entire screen. |
| crates/app/src/commands.rs:145 | View > Fullscreen Paint | Makes the application take up the entire screen. | 8 | jspaint | Makes paintSimple take up the entire screen. |
| crates/app/src/commands.rs:149 | Image > Flip/Rotate... | Flips or rotates the picture or a selection. | 8 | jspaint | Flips or rotates image or selection. |
| crates/app/src/commands.rs:150 | Image > Stretch/Skew... | Stretches or skews the picture or a selection. | 8 | jspaint | Stretches or skews image or selection. |
| crates/app/src/commands.rs:151 | Image > Invert Colors | Inverts the colors of the picture or a selection. | 9 | jspaint | Inverts colors of the image or a selection. |
| crates/app/src/commands.rs:152 | Image > Attributes... | Changes the attributes of the picture. | 6 | jspaint | Changes attributes of the image. |
| crates/app/src/commands.rs:153 | Image > Clear Image | Clears the picture. | 3 | jspaint | Deletes image. |
| crates/app/src/commands.rs:154 | Image > Draw Opaque | Makes the current selection either opaque or transparent. | 8 | jspaint | Makes current selection either opaque or transparent. |
| crates/app/src/commands.rs:158 | Colors > Edit Colors... | Creates a new color. | 4 | jspaint | Creates new color. |
| crates/app/src/commands.rs:159 | Colors > Get Colors... | Uses a previously saved palette of colors. | 7 | jspaint | Uses previously saved palette of colors. |
| crates/app/src/commands.rs:160 | Colors > Save Colors... | Saves the current palette of colors to a file. | 9 | jspaint | Saves current palette of colors to a file. |
| crates/app/src/commands.rs:166 | Colors > Blend Transparency | Lays translucent colors over the picture instead of replacing it. | 10 |  | Lays translucent colors over image instead of replacing it. |
| crates/app/src/commands.rs:175 | Extras > Themes > Classic Light | Makes paintSimple look like MS Paint from Windows 98. | 9 |  | Appearance of MS Paint from Windows 98. |
| crates/app/src/commands.rs:181 | Extras > Themes > Classic Dark | Makes paintSimple look like MS Paint from Windows 98, with a dark color scheme. | 14 |  | Appearance of MS Paint from Windows 98, but dark. |
| crates/app/src/commands.rs:183 | Extras > Themes > Occult | Starts the ritual. | 3 | jspaint | Starts the ritual. |
| crates/app/src/commands.rs:187 | Extras > Themes (submenu) | Changes how paintSimple looks. | 4 |  |  |
| crates/app/src/commands.rs:192 | Extras > Low-Latency Drawing | Shows drawing up to a screen refresh sooner where the screen allows it; a change can show a seam for one refresh. | 22 |  | Shows changes faster; Turn off on weaker machines. |
| crates/app/src/commands.rs:199 | Extras > Add To Explorer | Adds Edit and Open With entries for images to File Explorer for this user, or removes them again. | 18 |  | Adds or removes "Edit with paintSimple" to File Explorer's context menu. |
| crates/app/src/commands.rs:205 | Extras > Hide "Edit with Paint" | Hides Windows 11 Paint's Edit with Paint entry from File Explorer's menus, or shows it again. | 16 |  | Removes or adds back default "Edit with Paint" from File Explorer's menu. |
| crates/app/src/commands.rs:208 | Extras > About paintSimple | Displays information about this application. | 5 | jspaint | Displays information about paintSimple. |
| crates/app/src/files.rs:290 | While a file is read or written ({} is its name) | Recovering the picture... | 3 |  |  |
| crates/app/src/files.rs:590 | While a file is read or written ({} is its name) | Opening {}... | 2 |  |  |
| crates/app/src/files.rs:714 | While a file is read or written ({} is its name) | Saving {}... | 2 |  |  |
| crates/app/src/files.rs:905 | While a file is read or written ({} is its name) | Opening {}... | 2 |  |  |
| crates/app/src/files.rs:1005 | While a file is read or written ({} is its name) | Opening {}... | 2 |  |  |
| crates/app/src/files.rs:1042 | While a file is read or written ({} is its name) | Opening {name}... | 2 |  |  |
| crates/app/src/ui.rs:398 | Color box > an opacity slider ({button} is left or right, {} the percent) | Opacity of the {button} button's color: {}% | 7 |  | Opacity of {button} mouse button's color: {}% |
| crates/core/src/editor/mod.rs:109 | Tool box > Free Form Select | Selects a free-form part of the picture to move, copy, or edit. | 12 | jspaint | Click and drag to select outline of an area. |
| crates/core/src/editor/mod.rs:110 | Tool box > Select | Selects a rectangular part of the picture to move, copy, or edit. | 12 | jspaint | Click and drag to select a rectangular area. Hold Shift to select square. |
| crates/core/src/editor/mod.rs:111 | Tool box > Eraser | Erases a portion of the picture, using the selected eraser shape. | 11 | jspaint | Click and drag to erase. |
| crates/core/src/editor/mod.rs:112 | Tool box > Fill | Fills an area with the selected drawing color. | 8 | jspaint | Left or right click to fill an area with the primary or secondary color. |
| crates/core/src/editor/mod.rs:113 | Tool box > Pick Color | Picks up a color from the picture for drawing. | 9 | jspaint | Left or right click to set primary or secondary color. |
| crates/core/src/editor/mod.rs:114 | Tool box > Magnifier | Changes the magnification. | 3 | jspaint | Left or right click to zoom in or out. |
| crates/core/src/editor/mod.rs:115 | Tool box > Pencil | Draws a free-form line one pixel wide. | 7 | jspaint | Left or right click to draw one-pixel wide with the primary or secondary color. |
| crates/core/src/editor/mod.rs:116 | Tool box > Brush | Draws using a brush with the selected shape and size. | 10 | jspaint | Left or right click to draw using the selected brush with the primary or secondary color. |
| crates/core/src/editor/mod.rs:117 | Tool box > Airbrush | Draws using an airbrush of the selected size. | 8 | jspaint | Left or right click to draw using the selected airbrush with the primary or secondary color. |
| crates/core/src/editor/mod.rs:118 | Tool box > Text | Inserts text into the picture. | 5 | jspaint | Click and drag to select a rectangular area to insert text in. Hold Shift to select square. |
| crates/core/src/editor/mod.rs:119 | Tool box > Line | Draws a straight line with the selected line width. | 9 | jspaint | Left or right click and drag to draw a straight line of the primary or secondary color. Hold Shift to constrain. |
| crates/core/src/editor/mod.rs:120 | Tool box > Curve | Draws a curved line with the selected line width. | 9 | jspaint | Left or right click and drag to draw a straight line of the primary or secondary color. After letting go, left click to curve. |
| crates/core/src/editor/mod.rs:121 | Tool box > Rectangle | Draws a rectangle with the selected fill style. | 8 | jspaint | Left or right click and drag to draw a rectangle of the primary or secondary color. Hold Shift to draw a square. |
| crates/core/src/editor/mod.rs:122 | Tool box > Polygon | Draws a polygon with the selected fill style. | 8 | jspaint | Left or right click and drag to draw a straight line of the primary or secondary color. After letting go, click again to continue. Click next to the beginning to complete. |
| crates/core/src/editor/mod.rs:123 | Tool box > Ellipse | Draws an ellipse with the selected fill style. | 8 | jspaint | Left or right click and drag to draw an ellipse of the primary or secondary color. Hold Shift to draw a circle. |
| crates/core/src/editor/mod.rs:124 | Tool box > Rounded Rectangle | Draws a rounded rectangle with the selected fill style. | 9 | jspaint | Left or right click and drag to draw a rounded rectangle of the primary or secondary color. Hold Shift to draw a rounded square. |
