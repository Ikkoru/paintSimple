# jspaint oracle

Reproduces the jspaint output that paint-core's tests compare against, read back from jspaint's canvas in Chromium:

- `crates/core/src/brush.rs` pins digests (`brushes_match_jspaint`, `strokes_match_jspaint`) of jspaint's own brush stamps, brush outlines and Brush, Pencil and Eraser strokes (blocks 1 and 2).
- `crates/core/tests/checklist.rs` (`transforms_match_jspaint`) reads `crates/core/tests/jspaint_transforms.txt`, jspaint's Flip/Rotate and Stretch/Skew of small numbered pictures (block 3), as is.

Rerun it when one of those tests is in doubt or jspaint's code for them changes.

1. Serve the jspaint clone: `py -3 -m http.server 8765 --bind 127.0.0.1 --directory "C:\Users\Ikkoru\Desktop\Coding\Claude Code\jspaint"`.
2. Start the receiver with an output folder outside the repository: `py -3 oracle_server.py 8766 <out-dir>`.
3. Open http://127.0.0.1:8765/ in the Claude desktop app's Browser pane and run each numbered block of `oracle_snippets.js` as one `javascript_exec` call. They write `jspaint_brushes.txt`, `jspaint_strokes.txt` and `jspaint_transforms.txt` into the output folder.
4. `py -3 digests.py <out-dir>` prints one FNV-1a digest per brush and stroke group, the values brush.rs holds. `jspaint_transforms.txt` is copied over `crates/core/tests/jspaint_transforms.txt`.

`quantize.js` needs no browser: `node quantize.js "<jspaint clone>\lib\UPNG.js"` runs jspaint's `UPNG.quantize` on the images `matches_upng_js` in `crates/core/src/quantize.rs` builds, with `Math.random` replaced by that file's fixed start vector, and prints the digests the test pins.

The browser matters: jspaint rasterises its circle brushes with WebGL, and the results here came from Chromium with ANGLE on Direct3D 11. Chromium also antialiases the edges of a rotated or skewed image, which block 3 marks `**` and the test skips.
