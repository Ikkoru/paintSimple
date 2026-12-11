//! Placeholder Windows 98 chrome around the canvas (tool box, colour box,
//! status bar), drawn with GDI. Every size is in pixels at 100% and is
//! multiplied by the integer UI scale, so bevels stay crisp at any DPI.

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DC_BRUSH, DeleteDC, DeleteObject, FillRect, GetStockObject,
    HBITMAP, HBRUSH, HDC, HFONT, HGDIOBJ, SRCCOPY, SelectObject, SetBkMode, SetDCBrushColor, SetTextColor, TRANSPARENT,
    TextOutW,
};

use crate::shared::{PALETTE, Theme, colorref};

/// Tool buttons; the Zoom To Window button follows them.
pub const TOOLS: usize = 16;
const TOOLBOX_W: i32 = 56;
const COLORBOX_H: i32 = 48;
const STATUS_H: i32 = 20;
const BUTTON: i32 = 25;
const SWATCH: i32 = 16;

fn rc(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
    RECT { left, top, right, bottom }
}

fn inset(r: RECT, d: i32) -> RECT {
    rc(r.left + d, r.top + d, r.right - d, r.bottom - d)
}

fn contains(r: &RECT, x: i32, y: i32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Layout {
    pub scale: i32,
    pub toolbox: RECT,
    pub colorbox: RECT,
    pub status: RECT,
    /// The sunken border around the canvas area.
    pub frame: RECT,
    /// Where the canvas-area window goes.
    pub area: RECT,
}

pub enum Hit {
    /// Tool button `i`, in `ToolId::ALL`'s order.
    Tool(usize),
    Fit,
    Swatch(usize),
    Nothing,
}

impl Layout {
    pub fn new(w: i32, h: i32, s: i32) -> Self {
        let status_top = (h - STATUS_H * s).max(0);
        let colorbox_top = (status_top - COLORBOX_H * s).max(0);
        let toolbox_w = (TOOLBOX_W * s).min(w);
        let frame = rc(toolbox_w, 0, w.max(toolbox_w), colorbox_top);
        let mut area = inset(frame, 2 * s);
        area.right = area.right.max(area.left);
        area.bottom = area.bottom.max(area.top);
        Self {
            scale: s,
            toolbox: rc(0, 0, toolbox_w, colorbox_top),
            colorbox: rc(0, colorbox_top, w, status_top),
            status: rc(0, status_top, w, h),
            frame,
            area,
        }
    }

    /// Tool button `i`; `i == TOOLS` is the Zoom To Window button.
    pub fn tool(&self, i: usize) -> RECT {
        let s = self.scale;
        let x = self.toolbox.left + 3 * s + (i % 2) as i32 * BUTTON * s;
        let y = self.toolbox.top + 3 * s + (i / 2) as i32 * BUTTON * s;
        rc(x, y, x + BUTTON * s, y + BUTTON * s)
    }

    pub fn current_colors(&self) -> RECT {
        let s = self.scale;
        let (x, y) = (self.colorbox.left + 4 * s, self.colorbox.top + 8 * s);
        rc(x, y, x + 32 * s, y + 32 * s)
    }

    pub fn swatch(&self, i: usize) -> RECT {
        let s = self.scale;
        let x = self.colorbox.left + 40 * s + (i % 14) as i32 * SWATCH * s;
        let y = self.colorbox.top + 8 * s + (i / 14) as i32 * SWATCH * s;
        rc(x, y, x + SWATCH * s, y + SWATCH * s)
    }

    /// Status bar panels, left to right: message, cursor position, the
    /// size of a selection or shape, zoom.
    pub fn status_panels(&self) -> [RECT; 4] {
        let s = self.scale;
        let (t, b) = (self.status.top + 2 * s, self.status.bottom);
        let zoom = rc(self.status.right - 64 * s, t, self.status.right - 2 * s, b);
        let size = rc(zoom.left - 98 * s, t, zoom.left - 2 * s, b);
        let pos = rc(size.left - 98 * s, t, size.left - 2 * s, b);
        let msg = rc(self.status.left + 2 * s, t, (pos.left - 2 * s).max(self.status.left + 2 * s), b);
        [msg, pos, size, zoom]
    }

    pub fn hit(&self, x: i32, y: i32) -> Hit {
        if contains(&self.toolbox, x, y) {
            for i in 0..=TOOLS {
                if contains(&self.tool(i), x, y) {
                    return if i == TOOLS { Hit::Fit } else { Hit::Tool(i) };
                }
            }
        }
        if contains(&self.colorbox, x, y) {
            for i in 0..PALETTE.len() {
                if contains(&self.swatch(i), x, y) {
                    return Hit::Swatch(i);
                }
            }
        }
        Hit::Nothing
    }
}

/// What the chrome shows that changes: the chosen tool, the status bar's
/// text and the current colours.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    /// The chosen tool's button.
    pub tool: usize,
    pub message: String,
    pub position: String,
    pub size: String,
    pub zoom: String,
    pub primary: u32,
    pub secondary: u32,
}

struct Painter<'a> {
    hdc: HDC,
    s: i32,
    t: &'a Theme,
}

impl Painter<'_> {
    fn fill(&self, r: RECT, c: u32) {
        // SAFETY: `hdc` is a valid DC for the duration of the paint; the
        // DC brush is a stock object and needs no freeing.
        unsafe {
            SetDCBrushColor(self.hdc, colorref(c));
            FillRect(self.hdc, &r, HBRUSH(GetStockObject(DC_BRUSH).0));
        }
    }

    /// One ring of a Windows 98 bevel, `s` pixels thick: the top-left
    /// colour on the top and left edges, which stop one step short of
    /// the far corners, and the bottom-right colour on the rest.
    fn ring(&self, r: RECT, tl: u32, br: u32) {
        let s = self.s;
        self.fill(rc(r.left, r.top, r.right - s, r.top + s), tl);
        self.fill(rc(r.left, r.top, r.left + s, r.bottom - s), tl);
        self.fill(rc(r.left, r.bottom - s, r.right, r.bottom), br);
        self.fill(rc(r.right - s, r.top, r.right, r.bottom), br);
    }

    fn raised(&self, r: RECT) {
        let t = self.t;
        self.ring(r, t.hilight, t.dk_shadow);
        self.ring(inset(r, self.s), t.light, t.shadow);
    }

    fn sunken(&self, r: RECT) {
        let t = self.t;
        self.ring(r, t.shadow, t.hilight);
        self.ring(inset(r, self.s), t.dk_shadow, t.light);
    }

    fn text(&self, x: i32, y: i32, s: &str) {
        let wide: Vec<u16> = s.encode_utf16().collect();
        // SAFETY: valid DC; the string outlives the call.
        unsafe {
            let _ = TextOutW(self.hdc, x, y, &wide);
        }
    }
}

/// Draws all of the chrome into `hdc`, which covers `client`.
pub fn paint(hdc: HDC, l: &Layout, t: &Theme, font: HFONT, font_h: i32, st: &State, client: RECT) {
    let p = Painter { hdc, s: l.scale, t };
    let s = l.scale;
    p.fill(client, t.face);

    for i in 0..=TOOLS {
        if i == st.tool {
            p.sunken(l.tool(i));
        } else {
            p.raised(l.tool(i));
        }
    }
    // Zoom To Window glyph: a frame with a smaller frame inside.
    let g = inset(l.tool(TOOLS), 6 * s);
    p.ring(g, t.text, t.text);
    p.ring(inset(g, 3 * s), t.shadow, t.shadow);
    // Tool options box below the buttons.
    let below = l.tool(TOOLS + 2);
    p.sunken(rc(l.toolbox.left + 6 * s, below.top + 4 * s, l.toolbox.right - 6 * s, below.top + 70 * s));

    p.sunken(l.frame);

    let cc = l.current_colors();
    p.sunken(cc);
    let sec = rc(cc.left + 13 * s, cc.top + 13 * s, cc.left + 28 * s, cc.top + 28 * s);
    p.raised(sec);
    p.fill(inset(sec, 2 * s), st.secondary);
    let pri = rc(cc.left + 5 * s, cc.top + 5 * s, cc.left + 20 * s, cc.top + 20 * s);
    p.raised(pri);
    p.fill(inset(pri, 2 * s), st.primary);
    for (i, &c) in PALETTE.iter().enumerate() {
        let r = l.swatch(i);
        p.sunken(r);
        p.fill(inset(r, 2 * s), c);
    }

    // SAFETY: valid DC; the font outlives the paint and stays selected
    // only until the caller's DC is released or reselected.
    unsafe {
        SelectObject(hdc, font.into());
        SetBkMode(hdc, TRANSPARENT);
        SetTextColor(hdc, colorref(t.text));
    }
    let panels = l.status_panels();
    for (r, text) in panels.iter().zip([&st.message, &st.position, &st.size, &st.zoom]) {
        if r.right - r.left <= 2 * s {
            continue;
        }
        p.ring(*r, t.shadow, t.hilight);
        let y = r.top + (r.bottom - r.top - font_h) / 2;
        p.text(r.left + 3 * s, y, text);
    }
}

/// An off-screen bitmap the chrome is drawn into before one blit, so a
/// repaint never shows half-drawn chrome.
pub struct Backbuffer {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    w: i32,
    h: i32,
}

impl Backbuffer {
    pub fn new() -> Self {
        // SAFETY: a screen-compatible memory DC; freed in drop.
        let dc = unsafe { CreateCompatibleDC(None) };
        Self { dc, bmp: HBITMAP::default(), old: HGDIOBJ::default(), w: 0, h: 0 }
    }

    /// A DC of at least `w` x `h` pixels compatible with `like`.
    pub fn dc(&mut self, like: HDC, w: i32, h: i32) -> HDC {
        if w > self.w || h > self.h || self.bmp.is_invalid() {
            self.free();
            // SAFETY: `like` is a valid DC; the new bitmap is selected
            // into our DC and freed in `free`.
            unsafe {
                self.bmp = CreateCompatibleBitmap(like, w.max(1), h.max(1));
                self.old = SelectObject(self.dc, self.bmp.into());
            }
            self.w = w;
            self.h = h;
        }
        self.dc
    }

    pub fn blit(&self, to: HDC, r: RECT) {
        // SAFETY: both DCs are valid for the call.
        let _ = unsafe {
            BitBlt(to, r.left, r.top, r.right - r.left, r.bottom - r.top, Some(self.dc), r.left, r.top, SRCCOPY)
        };
    }

    fn free(&mut self) {
        if !self.bmp.is_invalid() {
            // SAFETY: restore the DC's original bitmap, then delete ours.
            unsafe {
                SelectObject(self.dc, self.old);
                let _ = DeleteObject(self.bmp.into());
            }
            self.bmp = HBITMAP::default();
        }
    }
}

impl Drop for Backbuffer {
    fn drop(&mut self) {
        self.free();
        // SAFETY: created in new, deleted once.
        let _ = unsafe { DeleteDC(self.dc) };
    }
}
