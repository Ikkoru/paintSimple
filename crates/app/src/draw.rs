//! Windows 98 drawing primitives: bevels, captions and their buttons,
//! check boxes, radio buttons, focus rectangles and text, drawn into an
//! off-screen DIB section at the integer UI scale and blitted in one go.
//! The window frame, the dialogs and the tool windows draw with these.
//!
//! Sizes passed to a [`Painter`] are screen pixels except where a
//! function says "at 100%": pixel art (glyphs, sprites) is enlarged with
//! nearest-neighbour, each pixel an `s` x `s` block, so it stays crisp.
//! Text goes through GDI at the window's real DPI.
//!
//! The radio button, its dot, the check mark and the slider thumb are
//! 98.css's pixel art (MIT, Jordan Scales; see THIRD-PARTY-NOTICES.md).
//! The caption-button
//! glyphs and bevel orders were measured from a Windows 98 screenshot
//! (jspaint's `images/mspaint-win98-reference.png`).

use std::cell::RefCell;
use std::collections::HashMap;
use std::marker::PhantomData;

use windows::Win32::Foundation::{RECT, SIZE};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleDC, CreateDIBSection, CreateFontIndirectW,
    DIB_RGB_COLORS, DRAW_TEXT_FORMAT, DT_CALCRECT, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT,
    DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, DeleteDC, DeleteObject, DrawTextW, FW_BOLD, FW_NORMAL, GdiFlush,
    GetTextExtentPoint32W, GetTextMetricsW, HBITMAP, HDC, HFONT, HGDIOBJ, IntersectClipRect, LOGFONTW,
    NONANTIALIASED_QUALITY, SRCCOPY, SelectClipRgn, SelectObject, SetBkMode, SetTextColor, TEXTMETRICW, TRANSPARENT,
};
use windows::Win32::UI::WindowsAndMessaging::{DI_NORMAL, DrawIconEx, HICON};

use crate::art::Sprite;
use crate::shared::{Theme, colorref};

pub fn rc(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
    RECT { left, top, right, bottom }
}

/// `(x, y, w, h)` as a RECT.
pub fn xywh(x: i32, y: i32, w: i32, h: i32) -> RECT {
    RECT { left: x, top: y, right: x + w, bottom: y + h }
}

pub fn inset(r: RECT, d: i32) -> RECT {
    rc(r.left + d, r.top + d, r.right - d, r.bottom - d)
}

pub fn offset(r: RECT, dx: i32, dy: i32) -> RECT {
    rc(r.left + dx, r.top + dy, r.right + dx, r.bottom + dy)
}

pub fn contains(r: &RECT, x: i32, y: i32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

pub fn width(r: &RECT) -> i32 {
    r.right - r.left
}

pub fn height(r: &RECT) -> i32 {
    r.bottom - r.top
}

/// `RECT` scaled from pixels at 100% by `s`.
pub fn scaled(r: RECT, s: i32) -> RECT {
    rc(r.left * s, r.top * s, r.right * s, r.bottom * s)
}

/// The UI font: 8 pt "Microsoft Sans Serif" at `dpi`, regular or bold
/// (Windows 98's dialog and caption fonts), and its line height. Fonts
/// are made once per DPI and kept for the life of the process.
#[derive(Clone, Copy, Debug)]
pub struct Fonts {
    pub normal: HFONT,
    pub bold: HFONT,
    /// The regular font's cell height in pixels.
    pub line: i32,
}

thread_local! {
    static FONTS: RefCell<HashMap<u32, Fonts>> = RefCell::new(HashMap::new());
    /// A memory DC for measuring text outside a paint.
    static MEASURE_DC: HDC = {
        // SAFETY: a screen-compatible memory DC, kept for the thread's
        // life.
        unsafe { CreateCompatibleDC(None) }
    };
}

fn make_font(dpi: u32, bold: bool) -> HFONT {
    let mut lf = LOGFONTW {
        lfHeight: -((8 * dpi as i32 + 36) / 72),
        lfWeight: if bold { FW_BOLD.0 as i32 } else { FW_NORMAL.0 as i32 },
        lfQuality: NONANTIALIASED_QUALITY,
        ..Default::default()
    };
    for (d, c) in lf.lfFaceName.iter_mut().zip("Microsoft Sans Serif".encode_utf16()) {
        *d = c;
    }
    // SAFETY: `lf` is a valid LOGFONTW.
    unsafe { CreateFontIndirectW(&lf) }
}

pub fn fonts(dpi: u32) -> Fonts {
    let dpi = dpi.max(48);
    FONTS.with(|f| {
        *f.borrow_mut().entry(dpi).or_insert_with(|| {
            let normal = make_font(dpi, false);
            let bold = make_font(dpi, true);
            let line = MEASURE_DC.with(|&dc| {
                let mut tm = TEXTMETRICW::default();
                // SAFETY: our memory DC; the font is put back out of it.
                unsafe {
                    let old = SelectObject(dc, normal.into());
                    let _ = GetTextMetricsW(dc, &mut tm);
                    SelectObject(dc, old);
                }
                tm.tmHeight
            });
            Fonts { normal, bold, line }
        })
    })
}

/// The width and height `text` takes in `font`, `&` mnemonics left out
/// when `prefix` is set.
pub fn measure(font: HFONT, text: &str, prefix: bool) -> (i32, i32) {
    // DrawTextW reads an empty string's dangling pointer: see `text`.
    if text.is_empty() {
        return (0, 0);
    }
    MEASURE_DC.with(|&dc| {
        let mut w: Vec<u16> = text.encode_utf16().collect();
        let mut r = RECT::default();
        let flags = DT_CALCRECT | DT_SINGLELINE | if prefix { DRAW_TEXT_FORMAT(0) } else { DT_NOPREFIX };
        // SAFETY: our memory DC; the font is put back out of it; `w` and
        // `r` are locals.
        unsafe {
            let old = SelectObject(dc, font.into());
            DrawTextW(dc, &mut w, &mut r, flags);
            SelectObject(dc, old);
        }
        (r.right - r.left, r.bottom - r.top)
    })
}

/// The x of each character boundary of `text` in `font`: `text.chars()`
/// plus one entries, the first 0.
pub fn char_edges(font: HFONT, text: &str) -> Vec<i32> {
    MEASURE_DC.with(|&dc| {
        let mut out = vec![0];
        let mut units: Vec<u16> = Vec::new();
        // SAFETY: our memory DC; the font is put back out of it; the
        // slices are locals.
        unsafe {
            let old = SelectObject(dc, font.into());
            for ch in text.chars() {
                let mut buf = [0u16; 2];
                units.extend_from_slice(ch.encode_utf16(&mut buf));
                let mut size = SIZE::default();
                let _ = GetTextExtentPoint32W(dc, &units, &mut size);
                out.push(size.cx);
            }
            SelectObject(dc, old);
        }
        out
    })
}

/// Lines of `text` broken to fit `max_w` pixels in `font` (DrawText's
/// word break), as the rectangle they need.
pub fn measure_wrapped(font: HFONT, text: &str, max_w: i32) -> (i32, i32) {
    // DrawTextW reads an empty string's dangling pointer: see `text`.
    if text.is_empty() {
        return (0, 0);
    }
    MEASURE_DC.with(|&dc| {
        let mut w: Vec<u16> = text.encode_utf16().collect();
        let mut r = rc(0, 0, max_w, 0);
        // SAFETY: our memory DC; the font is put back out of it.
        unsafe {
            let old = SelectObject(dc, font.into());
            DrawTextW(dc, &mut w, &mut r, DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX);
            SelectObject(dc, old);
        }
        (r.right - r.left, r.bottom - r.top)
    })
}

/// An off-screen 32-bit top-down DIB section, drawn into by the CPU and
/// by GDI text, then blitted.
pub struct Surface {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u32,
    w: i32,
    h: i32,
}

impl Default for Surface {
    fn default() -> Self {
        Self::new()
    }
}

impl Surface {
    pub fn new() -> Self {
        // SAFETY: a screen-compatible memory DC; freed in drop.
        let dc = unsafe { CreateCompatibleDC(None) };
        Self { dc, bmp: HBITMAP::default(), old: HGDIOBJ::default(), bits: std::ptr::null_mut(), w: 0, h: 0 }
    }

    /// Makes the surface at least `w` x `h`; what it held is lost when it
    /// grows.
    pub fn reserve(&mut self, w: i32, h: i32) -> bool {
        if w <= self.w && h <= self.h && !self.bits.is_null() {
            return true;
        }
        self.free();
        let (w, h) = (w.max(self.w).max(1), h.max(self.h).max(1));
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        // SAFETY: `info` describes a top-down 32-bit DIB; its memory lives
        // until the bitmap is deleted in `free`, which first selects the
        // DC's own bitmap back.
        unsafe {
            if let Ok(bmp) = CreateDIBSection(Some(self.dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)
                && !bits.is_null()
            {
                self.bmp = bmp;
                self.old = SelectObject(self.dc, bmp.into());
                self.bits = bits.cast();
                self.w = w;
                self.h = h;
                return true;
            }
        }
        false
    }

    /// Copies `src` (surface pixels) to `(x, y)` of `to`.
    pub fn blit(&self, to: HDC, x: i32, y: i32, src: RECT) {
        // SAFETY: both DCs are valid for the call.
        let _ = unsafe { BitBlt(to, x, y, width(&src), height(&src), Some(self.dc), src.left, src.top, SRCCOPY) };
    }

    /// A painter over the whole surface; `None` if it could not be made.
    pub fn painter<'a>(&'a mut self, s: i32, t: &'a Theme) -> Option<Painter<'a>> {
        if self.bits.is_null() {
            return None;
        }
        Some(Painter {
            bits: self.bits,
            w: self.w,
            h: self.h,
            dc: self.dc,
            s: s.max(1),
            t,
            gdi: true,
            _surface: PhantomData,
        })
    }

    fn free(&mut self) {
        if !self.bmp.is_invalid() {
            // SAFETY: restore the DC's original bitmap, then delete ours.
            unsafe {
                SelectObject(self.dc, self.old);
                let _ = DeleteObject(self.bmp.into());
            }
            self.bmp = HBITMAP::default();
            self.bits = std::ptr::null_mut();
            self.w = 0;
            self.h = 0;
        }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        self.free();
        // SAFETY: created in new, deleted once.
        let _ = unsafe { DeleteDC(self.dc) };
    }
}

/// A caption button's glyph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Glyph {
    Close,
    Minimize,
    Maximize,
    Restore,
    /// A tool window's close button.
    SmallClose,
}

impl Glyph {
    /// The glyph's rows (`k` drawn) and its place in the button, at 100%.
    fn art(self) -> (&'static [&'static str], i32, i32) {
        match self {
            Glyph::Close => (&CLOSE, 4, 3),
            Glyph::Minimize => (&MINIMIZE, 4, 9),
            Glyph::Maximize => (&MAXIMIZE, 3, 2),
            Glyph::Restore => (&RESTORE, 3, 2),
            Glyph::SmallClose => (&SMALL_CLOSE, 3, 3),
        }
    }
}

const CLOSE: [&str; 7] = ["kk....kk", ".kk..kk.", "..kkkk..", "...kk...", "..kkkk..", ".kk..kk.", "kk....kk"];
const MINIMIZE: [&str; 2] = ["kkkkkk", "kkkkkk"];
const MAXIMIZE: [&str; 9] = [
    "kkkkkkkkk",
    "kkkkkkkkk",
    "k.......k",
    "k.......k",
    "k.......k",
    "k.......k",
    "k.......k",
    "k.......k",
    "kkkkkkkkk",
];
const RESTORE: [&str; 9] =
    ["..kkkkkk", "..kkkkkk", "..k....k", "kkkkkk.k", "kkkkkk.k", "k....kkk", "k....k..", "k....k..", "kkkkkk.."];
const SMALL_CLOSE: [&str; 5] = ["kk..kk", ".kkkk.", "..kk..", ".kkkk.", "kk..kk"];

/// 98.css's radio button: `s` ButtonShadow, `k` ButtonDkShadow, `l`
/// ButtonLight, `h` ButtonHilight, `w` the inside (Window, or ButtonFace
/// while disabled or pressed).
const RADIO: [&str; 12] = [
    "....ssss....",
    "..sskkkkss..",
    ".skkwwwwkkh.",
    ".skwwwwwwlh.",
    "skwwwwwwwwlh",
    "skwwwwwwwwlh",
    "skwwwwwwwwlh",
    "skwwwwwwwwlh",
    ".skwwwwwwlh.",
    ".sllwwwwllh.",
    "..hhllllhh..",
    "....hhhh....",
];
const RADIO_DOT: [&str; 4] = [".kk.", "kkkk", "kkkk", ".kk."];
const CHECK: [&str; 7] = ["......k", ".....kk", "k...kkk", "kk.kkk.", "kkkkk..", ".kkk...", "..k...."];
/// A drop-down arrow, as on a combo box's button and a scroll bar's.
pub const ARROW_DOWN: [&str; 4] = ["kkkkkkk", ".kkkkk.", "..kkk..", "...k..."];
/// 98.css's slider thumb (`indicator-horizontal.svg`): `h` ButtonHilight,
/// `f` ButtonFace, `s` ButtonShadow, `k` ButtonDkShadow.
const SLIDER_THUMB: [&str; 21] = [
    "hhhhhhhhhhk",
    "hffffffffsk",
    "hffffffffsk",
    "hffffffffsk",
    "hffffffffsk",
    "hffffffffsk",
    "hffffffffsk",
    "hffffffffsk",
    "hffffffffsk",
    "hffffffffsk",
    "hffffffffsk",
    "hffffffffsk",
    "hffffffffsk",
    "hffffffffsk",
    "hffffffffsk",
    "hffffffffsk",
    ".hffffffsk.",
    "..hffffsk..",
    "...hffsk...",
    "....hsk....",
    ".....k.....",
];
/// A slider thumb's size at 100%.
pub const SLIDER_THUMB_SIZE: (i32, i32) = (11, 21);

/// Size of a radio button's circle and a check box's box, at 100%.
pub const RADIO_SIZE: i32 = 12;
pub const CHECK_SIZE: i32 = 13;
/// A caption button, at 100%: a normal caption's and a tool window's.
pub const CAPTION_BUTTON: (i32, i32) = (16, 14);
pub const SMALL_CAPTION_BUTTON: (i32, i32) = (13, 11);

/// Draws into a [`Surface`]. CPU drawing and GDI text interleave: each
/// CPU access first lets GDI finish what it queued.
pub struct Painter<'a> {
    bits: *mut u32,
    w: i32,
    h: i32,
    dc: HDC,
    /// The UI scale.
    pub s: i32,
    pub t: &'a Theme,
    /// GDI may have drawing queued into the bitmap.
    gdi: bool,
    _surface: PhantomData<&'a mut Surface>,
}

impl Painter<'_> {
    /// The pixels for the CPU, after GDI has finished its queued work.
    fn px(&mut self) -> &mut [u32] {
        if self.gdi {
            // SAFETY: no arguments; it makes GDI write out what it
            // queued, so the CPU sees it and GDI's later writes land
            // after ours.
            let _ = unsafe { GdiFlush() };
            self.gdi = false;
        }
        // SAFETY: the surface's DIB holds w x h pixels at `bits` for as
        // long as the surface lives, which this painter borrows mutably;
        // the slice lives only until the caller's next call.
        unsafe { std::slice::from_raw_parts_mut(self.bits, (self.w * self.h) as usize) }
    }

    pub fn fill(&mut self, r: RECT, c: u32) {
        let (x0, x1) = (r.left.max(0), r.right.min(self.w));
        let (y0, y1) = (r.top.max(0), r.bottom.min(self.h));
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let w = self.w;
        let px = self.px();
        for y in y0..y1 {
            let row = (y * w) as usize;
            px[row + x0 as usize..row + x1 as usize].fill(c);
        }
    }

    /// One `s`-thick ring of a bevel, as Windows draws one: the top-left
    /// colour on the top and left edges, which stop one step short of the
    /// far corners, and the bottom-right colour on the rest.
    pub fn ring(&mut self, r: RECT, tl: u32, br: u32) {
        let s = self.s;
        self.fill(rc(r.left, r.top, r.right - s, r.top + s), tl);
        self.fill(rc(r.left, r.top, r.left + s, r.bottom - s), tl);
        self.fill(rc(r.left, r.bottom - s, r.right, r.bottom), br);
        self.fill(rc(r.right - s, r.top, r.right, r.bottom), br);
    }

    /// A ring of one colour.
    pub fn frame(&mut self, r: RECT, c: u32) {
        self.ring(r, c, c);
    }

    /// A raised button or caption button, two rings.
    pub fn raised(&mut self, r: RECT) {
        let (s, t) = (self.s, self.t);
        self.ring(r, t.hilight, t.dk_shadow);
        self.ring(inset(r, s), t.light, t.shadow);
    }

    /// A window's outer edge, Windows' `EDGE_RAISED`: ButtonLight outside
    /// and ButtonHilight inside, the reverse of [`raised`](Self::raised).
    pub fn window_edge(&mut self, r: RECT) {
        let (s, t) = (self.s, self.t);
        self.ring(r, t.light, t.dk_shadow);
        self.ring(inset(r, s), t.hilight, t.shadow);
    }

    /// The deep sunken edge of an edit box, a list or a check box.
    pub fn sunken(&mut self, r: RECT) {
        let (s, t) = (self.s, self.t);
        self.ring(r, t.shadow, t.hilight);
        self.ring(inset(r, s), t.dk_shadow, t.light);
    }

    /// A one-ring sunken edge (a status-bar panel, a colour preview).
    pub fn shallow(&mut self, r: RECT) {
        let t = self.t;
        self.ring(r, t.shadow, t.hilight);
    }

    /// A group box's etched line.
    pub fn etched(&mut self, r: RECT) {
        let (s, t) = (self.s, self.t);
        self.ring(r, t.shadow, t.hilight);
        self.ring(inset(r, s), t.hilight, t.shadow);
    }

    /// A push button: raised; with `outline` (the default button, or the
    /// focused one) inside a dark frame; pressed, a dark frame around a
    /// shadow line. Returns the face inside the edges.
    pub fn push_button(&mut self, r: RECT, outline: bool, pressed: bool) -> RECT {
        let (s, t) = (self.s, self.t);
        self.fill(r, t.face);
        if pressed {
            self.frame(r, t.dk_shadow);
            self.frame(inset(r, s), t.shadow);
            return inset(r, 2 * s);
        }
        let r = if outline {
            self.frame(r, t.dk_shadow);
            inset(r, s)
        } else {
            r
        };
        self.raised(r);
        inset(r, 2 * s)
    }

    /// A toggle button held down (a pressed tool button): sunken, over a
    /// dither of the face and the highlight.
    pub fn toggled(&mut self, r: RECT) {
        let (s, t) = (self.s, self.t);
        self.ring(r, t.shadow, t.hilight);
        self.ring(inset(r, s), t.dk_shadow, t.light);
        self.dither(inset(r, 2 * s), t.hilight, t.face);
    }

    /// A checkerboard of `a` and `b` in `s`-pixel cells, `a` at the
    /// rectangle's corner.
    pub fn dither(&mut self, r: RECT, a: u32, b: u32) {
        let s = self.s;
        let mut y = r.top;
        while y < r.bottom {
            let mut x = r.left;
            while x < r.right {
                let even = ((x - r.left) / s + (y - r.top) / s) % 2 == 0;
                self.fill(rc(x, y, (x + s).min(r.right), (y + s).min(r.bottom)), if even { a } else { b });
                x += s;
            }
            y += s;
        }
    }

    /// A dotted focus rectangle in `c`: every other `s`-block of its edge.
    pub fn focus_rect(&mut self, r: RECT, c: u32) {
        let s = self.s;
        let (w, h) = ((r.right - r.left) / s, (r.bottom - r.top) / s);
        if w <= 0 || h <= 0 {
            return;
        }
        let dot = |i: i32, j: i32, p: &mut Self| {
            if (i + j) % 2 == 0 {
                let (x, y) = (r.left + i * s, r.top + j * s);
                p.fill(rc(x, y, x + s, y + s), c);
            }
        };
        for i in 0..w {
            dot(i, 0, self);
            dot(i, h - 1, self);
        }
        for j in 0..h {
            dot(0, j, self);
            dot(w - 1, j, self);
        }
    }

    /// Pixel art: `rows` of characters, each mapped to a colour by `map`
    /// (`None` leaves the pixel), at `(x, y)`, each an `s` block.
    pub fn glyph(&mut self, rows: &[&str], x: i32, y: i32, map: impl Fn(u8) -> Option<u32>) {
        let s = self.s;
        for (j, row) in rows.iter().enumerate() {
            for (i, ch) in row.bytes().enumerate() {
                if let Some(c) = map(ch) {
                    let (px, py) = (x + i as i32 * s, y + j as i32 * s);
                    self.fill(rc(px, py, px + s, py + s), c);
                }
            }
        }
    }

    /// Part `(sx, sy, w, h)` of `sprite` at `(x, y)`, each pixel an `s`
    /// block; `map` gives the colour drawn for each opaque one.
    pub fn sprite(
        &mut self,
        sprite: &Sprite,
        (sx, sy, w, h): (i32, i32, i32, i32),
        x: i32,
        y: i32,
        map: impl Fn(u32) -> u32,
    ) {
        let s = self.s;
        for j in 0..h.min(sprite.h - sy) {
            for i in 0..w.min(sprite.w - sx) {
                let c = sprite.at(sx + i, sy + j);
                if c != 0 {
                    let (px, py) = (x + i * s, y + j * s);
                    self.fill(rc(px, py, px + s, py + s), map(c));
                }
            }
        }
    }

    /// A left-to-right gradient from `c0` to `c1`, one colour per column.
    pub fn hgradient(&mut self, r: RECT, c0: u32, c1: u32) {
        let n = (r.right - r.left).max(1);
        for i in 0..n {
            let c = mix(c0, c1, i, (n - 1).max(1));
            self.fill(rc(r.left + i, r.top, r.left + i + 1, r.bottom), c);
        }
    }

    /// `text` in `r` with DrawText's `flags`, in `color`.
    pub fn text(&mut self, r: RECT, text: &str, font: HFONT, color: u32, flags: DRAW_TEXT_FORMAT) {
        // An empty slice reaches DrawTextW as a dangling pointer with a
        // count of 0, which it reads anyway (an access violation).
        if text.is_empty() {
            return;
        }
        let mut w: Vec<u16> = text.encode_utf16().collect();
        let mut r = r;
        // SAFETY: our memory DC; the font stays valid (fonts are kept for
        // the process's life) and the string and rectangle are locals.
        unsafe {
            SelectObject(self.dc, font.into());
            SetBkMode(self.dc, TRANSPARENT);
            SetTextColor(self.dc, colorref(color));
            DrawTextW(self.dc, &mut w, &mut r, flags);
        }
        self.gdi = true;
    }

    /// Copies `w` x `h` pixels, rows `stride` apart in `src`, to `(x, y)`,
    /// clipped to the surface.
    pub fn put(&mut self, x: i32, y: i32, w: i32, h: i32, src: &[u32], stride: usize) {
        let (sw, sh) = (self.w, self.h);
        let px = self.px();
        for j in 0..h {
            let ty = y + j;
            if ty < 0 || ty >= sh {
                continue;
            }
            let (x0, x1) = (x.max(0), (x + w).min(sw));
            if x0 >= x1 {
                return;
            }
            let from = j as usize * stride + (x0 - x) as usize;
            let row = (ty * sw) as usize;
            px[row + x0 as usize..row + x1 as usize].copy_from_slice(&src[from..from + (x1 - x0) as usize]);
        }
    }

    /// Limits GDI drawing (text, icons) to `r`, or lifts the limit.
    pub fn clip(&mut self, r: Option<RECT>) {
        // SAFETY: our memory DC; a null region removes the clip.
        unsafe {
            SelectClipRgn(self.dc, None);
            if let Some(r) = r {
                IntersectClipRect(self.dc, r.left, r.top, r.right, r.bottom);
            }
        }
    }

    /// An icon at `(x, y)`, `size` pixels square, blended over what is
    /// there.
    pub fn icon(&mut self, icon: HICON, x: i32, y: i32, size: i32) {
        // SAFETY: our memory DC; the icon is the caller's, alive for the
        // call.
        let _ = unsafe { DrawIconEx(self.dc, x, y, icon, size, size, 0, None, DI_NORMAL) };
        self.gdi = true;
    }

    /// A label: one line, `&` marking the mnemonic underlined, greyed and
    /// embossed when disabled, as Windows 98 draws disabled text.
    pub fn label(&mut self, r: RECT, text: &str, font: HFONT, enabled: bool, align: Align) {
        let flags = DT_SINGLELINE | DT_VCENTER | align.flags();
        self.label_with(r, text, font, enabled, flags);
    }

    pub fn label_with(&mut self, r: RECT, text: &str, font: HFONT, enabled: bool, flags: DRAW_TEXT_FORMAT) {
        let t = self.t;
        if enabled {
            self.text(r, text, font, t.text, flags);
        } else {
            // The emboss is one pixel at any scale: text is drawn at the
            // DPI, not enlarged.
            self.text(offset(r, 1, 1), text, font, t.hilight, flags);
            self.text(r, text, font, t.gray_text, flags);
        }
    }

    /// A caption bar: the gradient, an optional icon, the title and the
    /// buttons `(glyph, rect, pressed)`.
    pub fn caption(&mut self, c: &Caption, font: HFONT) {
        let t = self.t;
        let s = self.s;
        let (c0, c1, tc) = if c.active {
            (t.active_title, t.active_title_gradient, t.title_text)
        } else {
            (t.inactive_title, t.inactive_title_gradient, t.inactive_title_text)
        };
        self.hgradient(c.rect, c0, c1);
        let mut text_left = c.rect.left + 3 * s;
        if let Some(icon) = c.icon {
            let y = c.rect.top + (height(&c.rect) - 16 * s) / 2;
            self.sprite(icon, (0, 0, 16, 16), c.rect.left + 2 * s, y, |p| p);
            text_left = c.rect.left + 21 * s;
        }
        let text_right = c.buttons.iter().map(|b| b.1.left).min().unwrap_or(c.rect.right) - 2 * s;
        if text_right > text_left {
            let r = rc(text_left, c.rect.top, text_right, c.rect.bottom);
            self.text(r, c.title, font, tc, DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS | DT_LEFT);
        }
        for &(g, r, pressed) in &c.buttons {
            self.caption_button(r, g, pressed, true);
        }
    }

    /// A caption button with its glyph, greyed when not `enabled`.
    pub fn caption_button(&mut self, r: RECT, g: Glyph, pressed: bool, enabled: bool) {
        let (s, t) = (self.s, self.t);
        self.fill(r, t.face);
        let d = if pressed {
            self.ring(r, t.dk_shadow, t.hilight);
            self.ring(inset(r, s), t.shadow, t.light);
            s
        } else {
            self.raised(r);
            0
        };
        let (rows, gx, gy) = g.art();
        let (x, y) = (r.left + gx * s + d, r.top + gy * s + d);
        if enabled {
            self.glyph(rows, x, y, |ch| (ch == b'k').then_some(t.text));
        } else {
            self.glyph(rows, x + s, y + s, |ch| (ch == b'k').then_some(t.hilight));
            self.glyph(rows, x, y, |ch| (ch == b'k').then_some(t.gray_text));
        }
    }

    /// A radio button's circle with its top-left at `(x, y)`.
    pub fn radio(&mut self, x: i32, y: i32, checked: bool, enabled: bool, pressed: bool) {
        let t = self.t;
        let inside = if enabled && !pressed { t.window } else { t.face };
        self.glyph(&RADIO, x, y, |ch| match ch {
            b's' => Some(t.shadow),
            b'k' => Some(t.dk_shadow),
            b'l' => Some(t.light),
            b'h' => Some(t.hilight),
            b'w' => Some(inside),
            _ => None,
        });
        if checked {
            let dot = if enabled { t.window_text } else { t.gray_text };
            let s = self.s;
            self.glyph(&RADIO_DOT, x + 4 * s, y + 4 * s, |ch| (ch == b'k').then_some(dot));
        }
    }

    /// A slider (trackbar) with its thumb's top-left at `(x, y)` and its
    /// channel, 4 pixels tall at 100%, under the thumb's middle from
    /// `left` to `right`.
    pub fn slider(&mut self, left: i32, right: i32, x: i32, y: i32) {
        let (s, t) = (self.s, self.t);
        self.sunken(rc(left, y + 8 * s, right, y + 12 * s));
        self.glyph(&SLIDER_THUMB, x, y, |ch| match ch {
            b'h' => Some(t.hilight),
            b'f' => Some(t.face),
            b's' => Some(t.shadow),
            b'k' => Some(t.dk_shadow),
            _ => None,
        });
    }

    /// A check box's box with its top-left at `(x, y)`.
    pub fn check_box(&mut self, x: i32, y: i32, checked: bool, enabled: bool, pressed: bool) {
        let (s, t) = (self.s, self.t);
        let r = xywh(x, y, CHECK_SIZE * s, CHECK_SIZE * s);
        self.sunken(r);
        self.fill(inset(r, 2 * s), if enabled && !pressed { t.window } else { t.face });
        if checked {
            let c = if enabled { t.window_text } else { t.gray_text };
            self.glyph(&CHECK, x + 3 * s, y + 3 * s, |ch| (ch == b'k').then_some(c));
        }
    }

    /// A group box: the etched frame, its top line through the middle of
    /// the label, which sits on the face colour 8 pixels in at 100%.
    pub fn group_box(&mut self, r: RECT, label: &str, font: HFONT, line: i32, enabled: bool) {
        let s = self.s;
        let top = r.top + line / 2;
        self.etched(rc(r.left, top, r.right, r.bottom));
        if !label.is_empty() {
            let (w, _) = measure(font, label, true);
            let lr = xywh(r.left + 6 * s, r.top, w + 4 * s, line);
            self.fill(lr, self.t.face);
            self.label(inset_x(lr, 2 * s), label, font, enabled, Align::Left);
        }
    }
}

fn inset_x(r: RECT, d: i32) -> RECT {
    rc(r.left + d, r.top, r.right - d, r.bottom)
}

/// A caption bar to draw.
pub struct Caption<'a> {
    pub rect: RECT,
    pub title: &'a str,
    pub active: bool,
    pub icon: Option<&'a Sprite>,
    pub buttons: Vec<(Glyph, RECT, bool)>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

impl Align {
    pub fn flags(self) -> DRAW_TEXT_FORMAT {
        match self {
            Align::Left => DT_LEFT,
            Align::Center => DT_CENTER,
            Align::Right => DT_RIGHT,
        }
    }
}

/// `a` towards `b` by `num / den`, per channel, rounded.
pub fn mix(a: u32, b: u32, num: i32, den: i32) -> u32 {
    let ch = |shift: u32| {
        let (x, y) = (((a >> shift) & 0xFF) as i32, ((b >> shift) & 0xFF) as i32);
        ((x + ((y - x) * num * 2 + den) / (2 * den).max(1)).clamp(0, 255) as u32) << shift
    };
    0xFF00_0000 | ch(16) | ch(8) | ch(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mix_ends_and_middle() {
        assert_eq!(mix(0xFF00_0080, 0xFF10_84D0, 0, 10), 0xFF00_0080);
        assert_eq!(mix(0xFF00_0080, 0xFF10_84D0, 10, 10), 0xFF10_84D0);
        assert_eq!(mix(0xFF00_0000, 0xFFFF_FFFF, 1, 2), 0xFF80_8080);
    }

    /// Every glyph row of one glyph is as wide as the first, so a glyph
    /// is a rectangle of pixels.
    #[test]
    fn glyphs_are_rectangular() {
        for rows in [&CLOSE[..], &MINIMIZE, &MAXIMIZE, &RESTORE, &SMALL_CLOSE, &RADIO, &RADIO_DOT, &CHECK, &ARROW_DOWN]
        {
            assert!(rows.iter().all(|r| r.len() == rows[0].len()), "{rows:?}");
        }
        assert_eq!(RADIO.len() as i32, RADIO_SIZE);
        assert_eq!(RADIO[0].len() as i32, RADIO_SIZE);
    }

    /// Each caption glyph fits inside its button's bevel (two rings).
    #[test]
    fn caption_glyphs_fit_their_buttons() {
        for (g, (w, h)) in [
            (Glyph::Close, CAPTION_BUTTON),
            (Glyph::Minimize, CAPTION_BUTTON),
            (Glyph::Maximize, CAPTION_BUTTON),
            (Glyph::Restore, CAPTION_BUTTON),
            (Glyph::SmallClose, SMALL_CAPTION_BUTTON),
        ] {
            let (rows, x, y) = g.art();
            assert!(x >= 2 && y >= 2, "{g:?}");
            // One pixel is left for the pressed shift.
            assert!(x + (rows[0].len() as i32) < w - 2, "{g:?} too wide");
            assert!(y + (rows.len() as i32) < h - 2, "{g:?} too tall");
        }
    }
}
