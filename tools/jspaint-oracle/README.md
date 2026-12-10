# jspaint oracle

Reproduces the jspaint output that `crates/core/src/brush.rs` pins as digests (`brushes_match_jspaint`, `strokes_match_jspaint`): jspaint's own brush stamps, brush outlines and Brush, Pencil and Eraser strokes, read back from its canvas in Chromium. Rerun it when a brush test's digest is in doubt or jspaint's brush code changes.

1. Serve the jspaint clone: `py -3 -m http.server 8765 --bind 127.0.0.1 --directory "C:\Users\Ikkoru\Desktop\Coding\Claude Code\jspaint"`.
2. Start the receiver with an output folder outside the repository: `py -3 oracle_server.py 8766 <out-dir>`.
3. Open http://127.0.0.1:8765/ in the Claude desktop app's Browser pane and run each numbered block of `oracle_snippets.js` as one `javascript_exec` call. They write `jspaint_brushes.txt` and `jspaint_strokes.txt` into the output folder.
4. `py -3 digests.py <out-dir>` prints one FNV-1a digest per group, the values the tests hold.

The browser matters: jspaint rasterises its circle brushes with WebGL, and the results here came from Chromium with ANGLE on Direct3D 11.
