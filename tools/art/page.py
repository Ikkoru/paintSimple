r"""Builds tools/art/out/icons.html: every bitmap and glyph paintSimple
draws: jspaint's bitmaps beside sprites.py's drawings that replaced them,
and the art kept, each on the colour the app draws it on in the chosen
theme, at a chosen zoom.

The theme colours are read from crates/app/src/shared.rs and the glyphs
drawn in code from the Rust sources, so the page follows the app. The
system cursors the app shows for the move and resize pointers are drawn from
this machine's own, which follow its mouse-pointer settings.

    py -3 tools/art/page.py

Writes tools/art/out/png (sprites.py's PNGs, a draft that reaches the
app only through sprites.py and assets/convert.py) and
tools/art/out/icons.html; out/ is rebuilt each run and holds a
CACHEDIR.TAG. jspaint's bitmaps are read from the jspaint clone.
"""
import base64
import ctypes
import ctypes.wintypes as wt
import io
import json
import os
import re

from PIL import Image

import sprites

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.normpath(os.path.join(HERE, "..", ".."))
SRC = os.path.join(ROOT, "crates", "app", "src")
OLD = sprites.JSPAINT_IMAGES
# Where jspaint keeps each bitmap a page path names, where it differs.
JSPAINT_PATH = {"tools.png": "classic/tools.png", "options-transparency.png": "classic/options-transparency.png",
                "icon-16.png": "icons/16x16.png", "icon-32.png": "icons/32x32.png"}
OUT = os.path.join(HERE, "out")
NEW = os.path.join(OUT, "png")

THEMES = {"light": "CLASSIC_LIGHT", "dark": "CLASSIC_DARK", "occult": "OCCULT"}
THEME_NAMES = {"light": "Classic Light", "dark": "Classic Dark", "occult": "Occult"}
ICON_DIR = {"light": "", "dark": "dark/", "occult": "occult/"}

MS = "Replaced: Microsoft's art from MS Paint, as jspaint ships it"
MS_OCCULT = "Replaced: jspaint's edit of Microsoft's icon"
MS_SAME = "Replaced: Microsoft's icon, which jspaint's Occult keeps unchanged"
JSP = "Keep: jspaint's own drawing (MIT)"
DARK_DECLINED = "Declined: the classic icon in colour, black in the text colour; the app keeps the grey set"
SYS = "Keep: Windows' own cursor, loaded at run time"
OWN = "Keep: drawn for paintSimple"
CSS98 = "Keep: from 98.css (MIT)"
PLAIN = "Keep: a plain shape drawn after Windows 98's"


def theme_colours():
    text = open(os.path.join(SRC, "shared.rs"), encoding="utf-8").read()
    out = {}
    for key, const in THEMES.items():
        body = re.search(rf"pub const {const}: Theme = Theme \{{(.*?)\n\}};", text, re.S).group(1)
        out[key] = {m.group(1): "#" + m.group(2).replace("_", "")[2:]
                    for m in re.finditer(r"(\w+): 0x([0-9A-Fa-f_]+),", body)}
    return out


def rust_rows(file, name):
    """A `const NAME: [&str; N] = [...]` from a Rust source, as its rows."""
    text = open(os.path.join(SRC, file), encoding="utf-8").read()
    m = re.search(rf"const {name}: \[&str; \d+\] =\s*\[(.*?)\];", text, re.S)
    return re.findall(r'"([^"]*)"', m.group(1))


def data_uri(im):
    b = io.BytesIO()
    im.save(b, "PNG")
    return "data:image/png;base64," + base64.b64encode(b.getvalue()).decode()


# --- The system's cursors, drawn through GDI --------------------------------

def system_cursor(idc):
    """The cursor as RGBA: drawn on black and on white, alpha from the
    difference."""
    u32, g32 = ctypes.windll.user32, ctypes.windll.gdi32
    u32.LoadCursorW.restype = wt.HANDLE
    u32.LoadCursorW.argtypes = [wt.HINSTANCE, ctypes.c_void_p]
    g32.CreateCompatibleDC.restype = wt.HDC
    g32.CreateDIBSection.restype = wt.HBITMAP
    g32.SelectObject.restype = wt.HGDIOBJ
    g32.SelectObject.argtypes = [wt.HDC, wt.HGDIOBJ]
    g32.DeleteObject.argtypes = [wt.HGDIOBJ]
    g32.DeleteDC.argtypes = [wt.HDC]
    g32.CreateDIBSection.argtypes = [wt.HDC, ctypes.c_void_p, wt.UINT, ctypes.POINTER(ctypes.c_void_p),
                                     wt.HANDLE, wt.DWORD]
    u32.DrawIconEx.argtypes = [wt.HDC, ctypes.c_int, ctypes.c_int, wt.HANDLE, ctypes.c_int, ctypes.c_int,
                               wt.UINT, wt.HBRUSH, wt.UINT]
    size = u32.GetSystemMetrics(13)  # SM_CXCURSOR
    cursor = u32.LoadCursorW(None, ctypes.c_void_p(idc))

    class BMI(ctypes.Structure):
        _fields_ = [("biSize", wt.DWORD), ("biWidth", wt.LONG), ("biHeight", wt.LONG), ("biPlanes", wt.WORD),
                    ("biBitCount", wt.WORD), ("biCompression", wt.DWORD), ("biSizeImage", wt.DWORD),
                    ("biXPelsPerMeter", wt.LONG), ("biYPelsPerMeter", wt.LONG), ("biClrUsed", wt.DWORD),
                    ("biClrImportant", wt.DWORD)]

    shots = []
    for fill in (0x00, 0xFF):
        bmi = BMI(ctypes.sizeof(BMI), size, -size, 1, 32, 0, 0, 0, 0, 0, 0)
        bits = ctypes.c_void_p()
        dc = g32.CreateCompatibleDC(None)
        bmp = g32.CreateDIBSection(dc, ctypes.byref(bmi), 0, ctypes.byref(bits), None, 0)
        old = g32.SelectObject(dc, bmp)
        ctypes.memset(bits, fill, size * size * 4)
        u32.DrawIconEx(dc, 0, 0, cursor, size, size, 0, None, 3)  # DI_NORMAL
        shots.append(ctypes.string_at(bits, size * size * 4))
        g32.SelectObject(dc, old)
        g32.DeleteObject(bmp)
        g32.DeleteDC(dc)
    im = Image.new("RGBA", (size, size))
    on_black, on_white = shots
    for i in range(size * size):
        b0, g0, r0 = on_black[4 * i:4 * i + 3]
        b1, g1, r1 = on_white[4 * i:4 * i + 3]
        a = 255 - (r1 - r0)
        if a > 0:
            im.putpixel((i % size, i // size), (min(255, r0 * 255 // a), min(255, g0 * 255 // a),
                                                min(255, b0 * 255 // a), a))
    return im


IDC = {"IDC_SIZEALL": 32646, "IDC_SIZENS": 32645, "IDC_SIZEWE": 32644, "IDC_SIZENWSE": 32642,
       "IDC_SIZENESW": 32643}


# --- The page's data ------------------------------------------------------------

def build():
    os.makedirs(OUT, exist_ok=True)
    with open(os.path.join(OUT, "CACHEDIR.TAG"), "w", encoding="ascii", newline="\n") as f:
        f.write("Signature: 8a477f597d28d172789f06886806bc55\n"
                "# tools/art/page.py's output: rebuilt by running it.\n")
    sprites.build(NEW)
    images = {}

    def img(path, base):
        key = ("old:" if base == OLD else "new:") + path
        if key not in images:
            file = JSPAINT_PATH.get(path, path) if base == OLD else path
            images[key] = data_uri(Image.open(os.path.join(base, file)).convert("RGBA"))
        return key

    def per_theme(path, base, dirs=ICON_DIR):
        return {t: img(dirs[t] + path, base) for t in THEMES}

    # Classic Dark draws the classic opaque and transparent pictures
    # (art::transparency).
    opaque_dirs = {"light": "", "dark": "", "occult": "occult/"}

    def piece(src, rect, bg, ink="none"):
        return {"src": src, "rect": rect, "bg": bg, "map": ink}

    sections = []

    rows = []
    for i, name in enumerate(sprites.TOOL_NAMES):
        r = [16 * i, 0, 16, 16]
        occult = JSP if i in sprites.KEEP_OCCULT else (MS_SAME if i in (2, 6) else MS_OCCULT)
        old = dict(per_theme("tools.png", OLD), dark=img("tools.png", NEW))
        rows.append({"name": name, "where": "Tool box button",
                     "old": [piece(old, r, "face", {"light": "none", "dark": "ink", "occult": "none"})],
                     "new": [piece(per_theme("tools.png", NEW), r, "face")],
                     "status": {"light": MS, "dark": DARK_DECLINED, "occult": occult}})
    sections.append({"title": "Tool box", "note": "Each theme has its own set; Occult keeps five of "
                     "jspaint's own drawings. In Classic Dark the left column is not "
                     "jspaint's but a declined alternative: the classic icons in colour, black turned "
                     "to the theme's text colour, beside the grey set the app keeps.", "rows": rows})

    strip_old = [piece(img("tools.png", OLD), [16 * i, 0, 16, 16], "window", "ink") for i in range(16)]
    strip_new = [piece(img("tools.png", NEW), [16 * i, 0, 16, 16], "window", "ink") for i in range(16)]
    sections.append({"title": "History window", "note": "Its list draws the classic icons in every "
                     "theme, black turned to the theme's text colour.", "rows": [
                         {"name": "Tool icons", "where": "History list line", "old": strip_old,
                          "new": strip_new, "status": MS}]})

    rows = []
    for k, label in enumerate(("Opaque", "Transparent")):
        r = [0, 22 * k, 35, 23]
        rows.append({"name": label, "where": "Options box: selections and Text, plain and chosen",
                     "old": [piece(per_theme("options-transparency.png", OLD, opaque_dirs), r, "face"),
                             piece(per_theme("options-transparency.png", OLD, opaque_dirs), r, "selection")],
                     "new": [piece(per_theme("options-transparency.png", NEW, opaque_dirs), r, "face"),
                             piece(per_theme("options-transparency.png", NEW, opaque_dirs), r, "selection")],
                     "status": {"light": MS, "dark": MS, "occult": MS_OCCULT}})
    for k, z in enumerate((1, 2, 6, 8)):
        r = [23 * k, 0, 23, 9]
        rows.append({"name": f"{z}x", "where": "Options box: Magnifier, plain and chosen",
                     "old": [piece(img("options-magnification.png", OLD), r, "face", "ink"),
                             piece(img("options-magnification.png", OLD), r, "selection", "invert")],
                     "new": [piece(img("options-magnification.png", NEW), r, "face", "ink"),
                             piece(img("options-magnification.png", NEW), r, "selection", "invert")],
                     "status": MS})
    for k, (label, x, w) in enumerate((("Small", 4, 16), ("Medium", 28, 16), ("Large", 48, 24))):
        r = [x, 0, w, 23]
        rows.append({"name": label, "where": "Options box: Airbrush, plain and chosen",
                     "old": [piece(img("options-airbrush-size.png", OLD), r, "face", "ink"),
                             piece(img("options-airbrush-size.png", OLD), r, "selection", "invert")],
                     "new": [piece(img("options-airbrush-size.png", NEW), r, "face", "ink"),
                             piece(img("options-airbrush-size.png", NEW), r, "selection", "invert")],
                     "status": MS})
    sections.append({"title": "Options box", "note": "A chosen item has the selection colour behind it; "
                     "its Magnifier and Airbrush pictures are inverted, as jspaint draws them, and their "
                     "black is the theme's text colour while not chosen.", "rows": rows})

    rows = []
    for k, label in enumerate(("Bold", "Italic", "Underline")):
        r = [16 * k, 0, 16, 15]
        rows.append({"name": label, "where": "Fonts toolbar button",
                     "old": [piece(img("text-tools.png", OLD), r, "face", "ink")],
                     "new": [piece(img("text-tools.png", NEW), r, "face", "ink")], "status": MS})
    smooth = {"rows": rust_rows("toolwin.rs", "SMOOTH_ART"), "colours": {"k": "text", "g": "shadow"}}
    rows.append({"name": "Smooth", "where": "Fonts toolbar button",
                 "old": [piece(smooth, None, "face")], "new": None, "status": OWN})
    sections.append({"title": "Fonts toolbar", "note": "Black is drawn in the theme's text colour.",
                     "rows": rows})

    rows = []
    for kind, label in (("stretch-x", "Stretch, horizontal"), ("stretch-y", "Stretch, vertical"),
                        ("skew-x", "Skew, horizontal"), ("skew-y", "Skew, vertical")):
        p = f"transforms/{kind}.png"
        rows.append({"name": label, "where": "Stretch and Skew dialog",
                     "old": [piece(img(p, OLD), [0, 0, 32, 32], "face", "ink")],
                     "new": [piece(img(p, NEW), [0, 0, 32, 32], "face", "ink")], "status": MS})
    sections.append({"title": "Stretch and Skew", "note": "Black is drawn in the theme's text colour.",
                     "rows": rows})

    sections.append({"title": "Program icon", "note": "Also the taskbar's and Alt+Tab's icon, drawn by "
                     "Windows on its own colours.", "rows": [
                         {"name": "16 x 16", "where": "Title bar",
                          "old": [piece(img("icon-16.png", OLD), [0, 0, 16, 16], "active_title")],
                          "new": [piece(img("icon-16.png", NEW), [0, 0, 16, 16], "active_title")], "status": MS},
                         {"name": "32 x 32", "where": "About box",
                          "old": [piece(img("icon-32.png", OLD), [0, 0, 32, 32], "face", "ink")],
                          "new": [piece(img("icon-32.png", NEW), [0, 0, 32, 32], "face", "ink")], "status": MS},
                     ]})

    rows = []
    for name, label, bg in (("precise", "Crosshair: shapes, selections, eraser, text", "picture"),
                            ("precise-dotted", "Dotted crosshair: brush", "picture"),
                            ("pencil", "Pencil", "picture"), ("fill-bucket", "Fill With Color", "picture"),
                            ("eye-dropper", "Pick Color", "picture"), ("magnifier", "Magnifier", "picture"),
                            ("airbrush", "Airbrush", "picture"), ("move", "Moving a selection", "picture"),
                            ("ns-resize", "Handle, up and down", "workspace"),
                            ("ew-resize", "Handle, left and right", "workspace"),
                            ("nwse-resize", "Handle, corner", "workspace"),
                            ("nesw-resize", "Handle, corner", "workspace")):
        if name in sprites.SYSTEM_CURSORS:
            idc = sprites.SYSTEM_CURSORS[name]
            key = "sys:" + idc
            im = system_cursor(IDC[idc])
            images[key] = data_uri(im)
            old, new = [piece(key, [0, 0, im.width, im.height], bg)], None
            status = SYS + f" ({idc})"
        else:
            old = [piece(img(f"cursors/{name}.png", OLD), [0, 0, 32, 32], bg)]
            new = [piece(img(f"cursors/{name}.png", NEW), [0, 0, 32, 32], bg)]
            status = MS
        rows.append({"name": label, "where": "Over the picture" if bg == "picture" else "Over a canvas handle",
                     "old": old, "new": new, "status": status})
    sections.append({"title": "Pointers", "note": "The same in every theme. The arrow, the I-beam and the "
                     "move and resize pointers are Windows' own, and follow the user's pointer size and "
                     "colour settings, as these captures from this PC do.", "rows": rows})

    def glyph(file, name, colours, bg):
        return piece({"rows": rust_rows(file, name), "colours": colours}, None, bg)

    k_text = {"k": "text"}
    rows = [
        {"name": "Zoom To Window", "where": "Tool box button",
         "old": [glyph("chrome.rs", "FIT_GLYPH", {"k": "text", "w": "#FFFFFF"}, "face")], "status": OWN},
        {"name": "Normal Size", "where": "Tool box button",
         "old": [glyph("chrome.rs", "NORMAL_SIZE_GLYPH", {"k": "text"}, "face")], "status": OWN},
        {"name": "Caption buttons", "where": "Title bar buttons",
         "old": [glyph("draw.rs", n, k_text, "face") for n in ("MINIMIZE", "MAXIMIZE", "RESTORE", "CLOSE",
                                                                 "SMALL_CLOSE")], "status": PLAIN},
        {"name": "Arrows", "where": "Scroll bars, combo boxes, spin buttons",
         "old": [glyph("scrollbar.rs", n, {"#": "text"}, "face") for n in ("UP", "DOWN", "LEFT", "RIGHT")]
         + [glyph("draw.rs", "ARROW_DOWN", k_text, "face"), glyph("panel.rs", "ARROW_UP", k_text, "face")],
         "status": PLAIN},
        {"name": "Menu marks", "where": "Menus: check, radio, submenu",
         "old": [glyph("menu.rs", n, {"#": "menu_text"}, "menu") for n in ("CHECK", "RADIO", "ARROW")],
         "status": PLAIN},
        {"name": "Check box mark", "where": "Dialogs",
         "old": [glyph("draw.rs", "CHECK", {"k": "window_text"}, "window")], "status": PLAIN},
        {"name": "Radio button, slider thumb", "where": "Dialogs",
         "old": [glyph("draw.rs", "RADIO", {"s": "shadow", "k": "dk_shadow", "l": "light", "h": "hilight",
                                            "w": "window"}, "face"),
                 glyph("draw.rs", "SLIDER_THUMB", {"h": "hilight", "f": "face", "s": "shadow", "k": "dk_shadow"},
                       "face")], "status": CSS98},
    ]
    for r in rows:
        r["new"] = None
    sections.append({"title": "Drawn in code", "note": "Pixel rows in the Rust sources, coloured from the "
                     "theme; nothing here needs replacing.", "rows": rows})

    return {"themes": theme_colours(), "themeNames": THEME_NAMES, "images": images, "sections": sections}


PAGE = r"""<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>paintSimple art: replaced and kept</title>
<style>
  :root { --face: #c0c0c0; --text: #000; --shadow: #808080; --hilight: #fff; --dk: #000; }
  body { margin: 0; background: var(--face); color: var(--text);
         font: 13px/1.4 "Segoe UI", Tahoma, sans-serif; }
  header { position: sticky; top: 0; z-index: 2; background: var(--face); padding: 10px 16px;
           border-bottom: 1px solid var(--shadow); display: flex; gap: 24px; align-items: center;
           flex-wrap: wrap; }
  h1 { font-size: 15px; margin: 0; }
  .group { display: flex; gap: 4px; align-items: center; }
  button { font: inherit; color: var(--text); background: var(--face); padding: 3px 10px;
           border: 2px solid; border-color: var(--hilight) var(--dk) var(--dk) var(--hilight); cursor: pointer; }
  button.on { border-color: var(--dk) var(--hilight) var(--hilight) var(--dk); font-weight: 600; }
  main { padding: 4px 16px 32px; }
  h2 { font-size: 14px; margin: 22px 0 2px; }
  p.note { margin: 0 0 8px; opacity: .85; }
  table { border-collapse: collapse; }
  th { text-align: left; font-weight: 600; padding: 4px 10px; border-bottom: 1px solid var(--shadow); }
  td { padding: 6px 10px; border-bottom: 1px solid var(--shadow); vertical-align: middle; }
  td.art { max-width: 40vw; }
  .cell { display: inline-block; padding: 6px; margin: 2px 4px 2px 0; line-height: 0;
          outline: 1px solid var(--shadow); vertical-align: middle; }
  canvas { image-rendering: pixelated; display: block; }
  .status { font-size: 12px; }
  .keep { font-weight: 600; }
  .same { opacity: .7; font-style: italic; }
</style>
</head>
<body>
<header>
  <h1>paintSimple art</h1>
  <div class="group" id="themes"></div>
  <div class="group" id="zooms">Zoom:</div>
</header>
<main id="main"></main>
<script>
const DATA = __DATA__;
const ZOOMS = [1, 2, 3, 4, 6, 8];
let theme = "light", zoom = 4;
const pixels = {};

function hex(c) { return [1, 3, 5].map(i => parseInt(c.slice(i, i + 2), 16)); }
function colour(name) { return name.startsWith("#") ? name : DATA.themes[theme][name]; }

async function load() {
  await Promise.all(Object.entries(DATA.images).map(([k, uri]) => new Promise(ok => {
    const im = new Image();
    im.onload = () => {
      const c = document.createElement("canvas");
      c.width = im.width; c.height = im.height;
      const g = c.getContext("2d");
      g.drawImage(im, 0, 0);
      pixels[k] = g.getImageData(0, 0, im.width, im.height);
      ok();
    };
    im.src = uri;
  })));
}

// One piece: a part of an image, or rows of letters, on the colour the
// app draws it on; "ink" turns pure black into the theme's text colour,
// "invert" flips every colour, as a chosen option's picture. `src` and
// `map` may each be one value or one per theme.
function draw(p) {
  const bg = hex(colour(p.bg));
  let w, h, at;
  if (p.src.rows) {
    const rows = p.src.rows;
    w = rows[0].length; h = rows.length;
    at = (x, y) => {
      const ch = rows[y][x], name = p.src.colours[ch];
      return name ? [...hex(colour(name)), 255] : null;
    };
  } else {
    const src = typeof p.src === "string" ? p.src : p.src[theme];
    const map = typeof p.map === "string" ? p.map : p.map[theme];
    const im = pixels[src];
    const [sx, sy] = p.rect;
    w = p.rect[2]; h = p.rect[3];
    at = (x, y) => {
      const i = ((sy + y) * im.width + sx + x) * 4, d = im.data;
      if (d[i + 3] === 0) return null;
      let c = [d[i], d[i + 1], d[i + 2], d[i + 3]];
      if (map === "ink" && c[0] === 0 && c[1] === 0 && c[2] === 0) c = [...hex(colour("text")), 255];
      if (map === "invert") c = [255 - c[0], 255 - c[1], 255 - c[2], c[3]];
      return c;
    };
  }
  const cv = document.createElement("canvas");
  cv.width = w; cv.height = h;
  const g = cv.getContext("2d"), out = g.createImageData(w, h);
  for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) {
    const c = at(x, y), i = (y * w + x) * 4;
    const a = c ? c[3] / 255 : 0;
    for (let k = 0; k < 3; k++) out.data[i + k] = Math.round(c ? c[k] * a + bg[k] * (1 - a) : bg[k]);
    out.data[i + 3] = 255;
  }
  g.putImageData(out, 0, 0);
  cv.style.width = w * zoom + "px"; cv.style.height = h * zoom + "px";
  const wrap = document.createElement("span");
  wrap.className = "cell";
  wrap.style.background = colour(p.bg);
  wrap.append(cv);
  return wrap;
}

function render() {
  const t = DATA.themes[theme];
  const root = document.documentElement.style;
  root.setProperty("--face", t.face); root.setProperty("--text", t.text);
  root.setProperty("--shadow", t.shadow); root.setProperty("--hilight", t.hilight);
  root.setProperty("--dk", t.dk_shadow);
  const main = document.getElementById("main");
  main.replaceChildren();
  for (const s of DATA.sections) {
    const h = document.createElement("h2"); h.textContent = s.title;
    const n = document.createElement("p"); n.className = "note"; n.textContent = s.note;
    const table = document.createElement("table");
    table.innerHTML = "<tr><th>Item</th><th>Where</th><th>jspaint's, or kept</th><th>paintSimple's</th><th>Status</th></tr>";
    for (const r of s.rows) {
      const tr = document.createElement("tr");
      const status = typeof r.status === "string" ? r.status : r.status[theme];
      const keep = status.startsWith("Keep");
      const cells = [r.name, r.where].map(x => { const td = document.createElement("td"); td.textContent = x; return td; });
      const oldTd = document.createElement("td"); oldTd.className = "art";
      r.old.forEach(p => oldTd.append(draw(p)));
      const newTd = document.createElement("td"); newTd.className = "art";
      if (r.new && !keep) r.new.forEach(p => newTd.append(draw(p)));
      else { newTd.className = "same"; newTd.textContent = "kept as it is"; }
      const st = document.createElement("td"); st.className = "status" + (keep ? " keep" : "");
      st.textContent = status;
      tr.append(...cells, oldTd, newTd, st);
      table.append(tr);
    }
    main.append(h, n, table);
  }
  for (const b of document.querySelectorAll("header button"))
    b.classList.toggle("on", b.dataset.theme === theme || Number(b.dataset.zoom) === zoom);
}

function buttons() {
  const th = document.getElementById("themes");
  for (const k of Object.keys(DATA.themes)) {
    const b = document.createElement("button");
    b.textContent = DATA.themeNames[k]; b.dataset.theme = k;
    b.onclick = () => { theme = k; render(); };
    th.append(b);
  }
  const zs = document.getElementById("zooms");
  for (const z of ZOOMS) {
    const b = document.createElement("button");
    b.textContent = z + "x"; b.dataset.zoom = z;
    b.onclick = () => { zoom = z; render(); };
    zs.append(b);
  }
}

DATA.themes.light.picture = DATA.themes.dark.picture = DATA.themes.occult.picture = "#FFFFFF";
// The address may name a theme and a zoom: icons.html#dark,2
for (const part of location.hash.slice(1).split(",")) {
  if (part in DATA.themes) theme = part;
  if (ZOOMS.includes(Number(part))) zoom = Number(part);
}
buttons();
load().then(render);
</script>
</body>
</html>
"""


if __name__ == "__main__":
    data = build()
    html = PAGE.replace("__DATA__", json.dumps(data))
    path = os.path.join(OUT, "icons.html")
    with open(path, "w", encoding="utf-8", newline="\n") as f:
        f.write(html)
    print(path, len(html), "bytes,", sum(len(s["rows"]) for s in data["sections"]), "rows")
