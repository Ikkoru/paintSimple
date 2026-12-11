//! The main window's frame, drawn by the program in the non-client area:
//! a Windows 98 border, the caption with its gradient, icon, title and
//! minimise, maximise-or-restore and close buttons.
//!
//! The window keeps its standard style, so Windows still moves, sizes,
//! snaps, maximises and minimises it; this module only answers where the
//! frame is (`WM_NCCALCSIZE`, `WM_NCHITTEST`) and draws it (`WM_NCPAINT`).
//! DWM's own frame is switched off (`DWMWA_NCRENDERING_POLICY`), so what
//! is drawn here is what shows. The hit test answers `HTMAXBUTTON` over
//! the maximise button, which is what makes Windows 11 offer its snap
//! layouts there; the buttons' presses are tracked here, since the
//! default handling would draw the system's own buttons over them.
//!
//! Default window handling paints a caption of its own on a few messages
//! (setting the title or icon, activation, the theme's private caption
//! messages): each is answered here without letting it draw.
//!
//! Geometry at 100%, measured from Windows 98 (jspaint's
//! `images/mspaint-win98-reference.png`): a 4-pixel border (two bevel
//! rings and two of ButtonFace), an 18-pixel caption, the icon 2 pixels
//! in, 16 x 14 buttons 2 pixels from the caption's top and right with 2
//! between Maximise and Close.

use std::cell::Cell;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMNCRP_DISABLED, DWMWA_NCRENDERING_POLICY, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
    DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS, DeleteObject,
    GetMonitorInfoW, GetWindowDC, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow, RDW_FRAME, RDW_INVALIDATE,
    RedrawWindow, ReleaseDC,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, DefWindowProcW, GWL_STYLE, GetWindowLongPtrW, GetWindowRect, HICON, HTBOTTOM, HTBOTTOMLEFT,
    HTBOTTOMRIGHT, HTCAPTION, HTCLIENT, HTCLOSE, HTLEFT, HTMAXBUTTON, HTMINBUTTON, HTNOWHERE, HTRIGHT, HTSYSMENU,
    HTTOP, HTTOPLEFT, HTTOPRIGHT, ICON_BIG, ICON_SMALL, ICONINFO, IsZoomed, NCCALCSIZE_PARAMS, PostMessageW, SC_CLOSE,
    SC_MAXIMIZE, SC_MINIMIZE, SC_RESTORE, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    SendMessageW, SetWindowLongPtrW, SetWindowPos, WM_CAPTURECHANGED, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCACTIVATE,
    WM_NCCALCSIZE, WM_NCHITTEST, WM_NCLBUTTONDBLCLK, WM_NCLBUTTONDOWN, WM_NCLBUTTONUP, WM_NCPAINT, WM_SETICON,
    WM_SETTEXT, WM_SIZE, WM_SYSCOMMAND, WS_VISIBLE,
};
use windows::core::BOOL;

use crate::art::{self, Sprite};
use crate::draw::{self, CAPTION_BUTTON, Caption, Glyph, Surface, contains, rc};
use crate::shared::Theme;

/// The border's thickness and the caption's height, at 100%.
pub const BORDER: i32 = 4;
pub const CAPTION: i32 = 18;

/// Messages the theme engine sends to have the default handler draw the
/// caption and frame; undocumented, stable since Windows Vista.
const WM_NCUAHDRAWCAPTION: u32 = 0x00AE;
const WM_NCUAHDRAWFRAME: u32 = 0x00AF;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Minimize,
    Maximize,
    Close,
}

thread_local! {
    /// Whether the app is the active one: the main window or one of its
    /// tool windows is active. Every caption of the app draws with it.
    static ACTIVE: Cell<bool> = const { Cell::new(false) };
    /// A caption button held down, and whether the pointer is over it.
    static PRESS: Cell<Option<(Button, bool)>> = const { Cell::new(None) };
    /// Fullscreen: no frame at all.
    static HIDDEN: Cell<bool> = const { Cell::new(false) };
    static MAIN: Cell<HWND> = Cell::new(HWND::default());
    static SURFACE: std::cell::RefCell<Surface> = std::cell::RefCell::new(Surface::new());
}

fn scale_for(dpi: u32) -> i32 {
    (((dpi + 48) / 96) as i32).max(1)
}

/// Where the parts of the frame are, in screen coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Geometry {
    pub scale: i32,
    /// The window rectangle.
    pub window: RECT,
    /// The part of it that shows: a maximised window overhangs its
    /// monitor's work area by the system's frame width.
    pub visible: RECT,
    pub maximized: bool,
    /// The border's thickness; 0 when maximised.
    pub border: i32,
    pub caption: RECT,
    pub icon: RECT,
    pub minimize: RECT,
    pub maximize: RECT,
    pub close: RECT,
    pub client: RECT,
}

impl Geometry {
    /// The frame of a window at `window` (screen pixels), at `scale`;
    /// `work` is the monitor's work area when maximised.
    pub fn new(window: RECT, scale: i32, maximized: bool, work: RECT, hidden: bool) -> Self {
        let s = scale;
        let visible = if maximized && !hidden { intersect(window, work) } else { window };
        let border = if maximized || hidden { 0 } else { BORDER * s };
        let caption_h = if hidden { 0 } else { CAPTION * s };
        let caption =
            rc(visible.left + border, visible.top + border, visible.right - border, visible.top + border + caption_h);
        let (bw, bh) = (CAPTION_BUTTON.0 * s, CAPTION_BUTTON.1 * s);
        let top = caption.top + 2 * s;
        let close = rc(caption.right - 2 * s - bw, top, caption.right - 2 * s, top + bh);
        let maximize = rc(close.left - 2 * s - bw, top, close.left - 2 * s, top + bh);
        let minimize = rc(maximize.left - bw, top, maximize.left, top + bh);
        let icon_top = caption.top + (caption_h - 16 * s) / 2;
        let icon = rc(caption.left + 2 * s, icon_top, caption.left + 18 * s, icon_top + 16 * s);
        let mut client = rc(visible.left + border, caption.bottom, visible.right - border, visible.bottom - border);
        client.right = client.right.max(client.left);
        client.bottom = client.bottom.max(client.top);
        Self { scale, window, visible, maximized, border, caption, icon, minimize, maximize, close, client }
    }

    fn button(&self, b: Button) -> RECT {
        match b {
            Button::Minimize => self.minimize,
            Button::Maximize => self.maximize,
            Button::Close => self.close,
        }
    }

    /// What is at screen point `(x, y)`: an `HT*` value.
    pub fn hit(&self, x: i32, y: i32, hidden: bool) -> u32 {
        if !contains(&self.window, x, y) {
            return HTNOWHERE;
        }
        if hidden {
            return HTCLIENT;
        }
        if contains(&self.close, x, y) {
            return HTCLOSE;
        }
        if contains(&self.maximize, x, y) {
            return HTMAXBUTTON;
        }
        if contains(&self.minimize, x, y) {
            return HTMINBUTTON;
        }
        if self.border > 0 {
            let v = &self.visible;
            let b = self.border;
            // Corners reach along each edge as far as a caption is high,
            // so they are easy to grab.
            let corner = (CAPTION + BORDER) * self.scale;
            let (top, bottom) = (y < v.top + b, y >= v.bottom - b);
            let (left, right) = (x < v.left + b, x >= v.right - b);
            let near_left = x < v.left + corner;
            let near_right = x >= v.right - corner;
            let near_top = y < v.top + corner;
            let near_bottom = y >= v.bottom - corner;
            if top || bottom || left || right {
                return match () {
                    _ if (top && near_left) || (left && near_top) => HTTOPLEFT,
                    _ if (top && near_right) || (right && near_top) => HTTOPRIGHT,
                    _ if (bottom && near_left) || (left && near_bottom) => HTBOTTOMLEFT,
                    _ if (bottom && near_right) || (right && near_bottom) => HTBOTTOMRIGHT,
                    _ if top => HTTOP,
                    _ if bottom => HTBOTTOM,
                    _ if left => HTLEFT,
                    _ => HTRIGHT,
                };
            }
        }
        if contains(&self.icon, x, y) {
            return HTSYSMENU;
        }
        if contains(&self.caption, x, y) {
            return HTCAPTION;
        }
        HTCLIENT
    }
}

fn intersect(a: RECT, b: RECT) -> RECT {
    let r = rc(a.left.max(b.left), a.top.max(b.top), a.right.min(b.right), a.bottom.min(b.bottom));
    if r.left >= r.right || r.top >= r.bottom { a } else { r }
}

fn geometry_at(hwnd: HWND, window: RECT) -> Geometry {
    // SAFETY: plain queries on our own window.
    let (dpi, zoomed) = unsafe { (GetDpiForWindow(hwnd), IsZoomed(hwnd).as_bool()) };
    let mut work = window;
    if zoomed {
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        // SAFETY: `mi` is a local with its size set.
        if unsafe { GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut mi) }.as_bool() {
            work = mi.rcWork;
        }
    }
    Geometry::new(window, scale_for(dpi), zoomed, work, HIDDEN.get())
}

pub fn geometry(hwnd: HWND) -> Geometry {
    let mut r = RECT::default();
    // SAFETY: `r` is a local.
    let _ = unsafe { GetWindowRect(hwnd, &mut r) };
    geometry_at(hwnd, r)
}

/// Whether the app's windows draw their captions active.
pub fn app_active() -> bool {
    ACTIVE.get()
}

/// The main window or a tool window gained (`on`) or lost activation;
/// `other` is the window losing or gaining it in its place. The app
/// stays active while activation moves among its own windows, and every
/// caption of it repaints when that changes.
pub fn activation_changed(on: bool, other: HWND) {
    let main = MAIN.get();
    let app = on || (!other.is_invalid() && (other == main || crate::panel::is_tool_window(other)));
    if ACTIVE.replace(app) != app {
        if !main.is_invalid() {
            paint(main);
        }
        crate::panel::app_activation_changed();
    }
}

/// Fullscreen: hides the frame, so the client area covers the window.
#[expect(dead_code, reason = "Fullscreen (View > Fullscreen) calls this when it is built")]
pub fn set_hidden(main: HWND, hidden: bool) {
    if HIDDEN.replace(hidden) != hidden {
        // SAFETY: our own window; the frame change sends WM_NCCALCSIZE,
        // answered from HIDDEN without the app state.
        let _ = unsafe {
            SetWindowPos(
                main,
                None,
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            )
        };
    }
}

/// Repaints the frame, as after a theme change.
pub fn repaint(main: HWND) {
    // SAFETY: our own window; only queues the frame's repaint.
    let _ = unsafe { RedrawWindow(Some(main), None, None, RDW_FRAME | RDW_INVALIDATE) };
}

/// Sets up a new main window: no DWM frame or rounded corners, and the
/// program's icon. Called before it is first shown.
pub fn init(hwnd: HWND) {
    MAIN.set(hwnd);
    let off = DWMNCRP_DISABLED;
    let square = DWMWCP_DONOTROUND;
    // SAFETY: our own window; each value is a local of the attribute's
    // documented type and size.
    unsafe {
        let _ =
            DwmSetWindowAttribute(hwnd, DWMWA_NCRENDERING_POLICY, (&raw const off).cast(), size_of_val(&off) as u32);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&raw const square).cast(),
            size_of_val(&square) as u32,
        );
    }
    for (which, sprite) in [(ICON_SMALL, &art::ICON_16), (ICON_BIG, &art::ICON_32)] {
        if let Some(icon) = make_icon(sprite) {
            // SAFETY: our own window; the icon lives for the process's life.
            unsafe { SendMessageW(hwnd, WM_SETICON, Some(WPARAM(which as usize)), Some(LPARAM(icon.0 as isize))) };
        }
    }
    // SAFETY: our own window; makes Windows ask for the frame again now
    // that DWM no longer draws one.
    let _ = unsafe {
        SetWindowPos(hwnd, None, 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE)
    };
}

/// An icon from `sprite`: its colours, transparent where it is.
pub fn make_icon(sprite: &Sprite) -> Option<HICON> {
    let (w, h) = (sprite.w, sprite.h);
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
    // One bit per pixel, rows padded to 16 bits, 1 where transparent.
    let stride = (w as usize).div_ceil(16) * 2;
    let mut mask = vec![0u8; stride * h as usize];
    for y in 0..h {
        for x in 0..w {
            if sprite.at(x, y) == 0 {
                mask[y as usize * stride + x as usize / 8] |= 0x80 >> (x % 8);
            }
        }
    }
    // SAFETY: `info` describes a top-down 32-bit DIB of w x h; its pixels
    // are written within that size before the icon copies them; both
    // bitmaps are deleted once CreateIconIndirect has made its copies.
    unsafe {
        let color = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        let px = std::slice::from_raw_parts_mut(bits.cast::<u32>(), (w * h) as usize);
        for y in 0..h {
            for x in 0..w {
                px[(y * w + x) as usize] = sprite.at(x, y);
            }
        }
        let mask_bmp = CreateBitmap(w, h, 1, 1, Some(mask.as_ptr().cast()));
        let ii = ICONINFO { fIcon: BOOL(1), xHotspot: 0, yHotspot: 0, hbmMask: mask_bmp, hbmColor: color };
        let icon = CreateIconIndirect(&ii).ok();
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask_bmp.into());
        icon
    }
}

/// Draws the frame of `hwnd` into its window DC.
pub fn paint(hwnd: HWND) {
    if HIDDEN.get() {
        return;
    }
    let g = geometry(hwnd);
    let t = crate::ui::theme_colors();
    let title = window_text(hwnd);
    let press = PRESS.get();
    let pressed = |b: Button| press == Some((b, true));
    // SAFETY: plain query on our own window.
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    let font = draw::fonts(dpi).bold;
    let (ox, oy) = (g.window.left, g.window.top);
    let v = g.visible;
    // The frame in window coordinates, drawn a strip at a time so the
    // surface stays the size of a strip, not of the window.
    let strips = [
        rc(v.left, v.top, v.right, g.client.top),
        rc(v.left, g.client.bottom, v.right, v.bottom),
        rc(v.left, g.client.top, g.client.left, g.client.bottom),
        rc(g.client.right, g.client.top, v.right, g.client.bottom),
    ];
    // SAFETY: our own window; the DC is released below.
    let dc = unsafe { GetWindowDC(Some(hwnd)) };
    SURFACE.with(|surface| {
        let mut surface = surface.borrow_mut();
        for strip in strips {
            let (w, h) = (strip.right - strip.left, strip.bottom - strip.top);
            if w <= 0 || h <= 0 || !surface.reserve(w, h) {
                continue;
            }
            let Some(mut p) = surface.painter(g.scale, t) else { continue };
            let sh = |r: RECT| draw::offset(r, -strip.left, -strip.top);
            draw_frame(&mut p, &g, t, sh, &title, font, pressed);
            surface.blit(dc, strip.left - ox, strip.top - oy, rc(0, 0, w, h));
        }
    });
    // SAFETY: pairs GetWindowDC.
    unsafe { ReleaseDC(Some(hwnd), dc) };
}

fn draw_frame(
    p: &mut draw::Painter,
    g: &Geometry,
    t: &Theme,
    sh: impl Fn(RECT) -> RECT,
    title: &str,
    font: windows::Win32::Graphics::Gdi::HFONT,
    pressed: impl Fn(Button) -> bool,
) {
    let s = g.scale;
    if g.border > 0 {
        let v = sh(g.visible);
        p.window_edge(v);
        p.frame(draw::inset(v, 2 * s), t.active_border);
        p.frame(draw::inset(v, 3 * s), t.active_border);
    }
    let maximize = if g.maximized { Glyph::Restore } else { Glyph::Maximize };
    let caption = Caption {
        rect: sh(g.caption),
        title,
        active: app_active(),
        icon: Some(&art::ICON_16),
        buttons: vec![
            (Glyph::Minimize, sh(g.minimize), pressed(Button::Minimize)),
            (maximize, sh(g.maximize), pressed(Button::Maximize)),
            (Glyph::Close, sh(g.close), pressed(Button::Close)),
        ],
    };
    p.caption(&caption, font);
}

fn window_text(hwnd: HWND) -> String {
    let mut buf = [0u16; 512];
    // SAFETY: our own window; the buffer is a local of the length given.
    let n = unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowTextW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// Runs the default handler for `msg` without letting it draw the
/// window: it paints its own caption for some messages, over ours.
fn default_without_drawing(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: our own window. Clearing WS_VISIBLE in the style word (not
    // through ShowWindow) hides nothing, but makes the default handler
    // skip its drawing; the style is put back at once.
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
        SetWindowLongPtrW(hwnd, GWL_STYLE, style & !(WS_VISIBLE.0 as isize));
        let r = DefWindowProcW(hwnd, msg, wp, lp);
        SetWindowLongPtrW(hwnd, GWL_STYLE, style);
        r
    }
}

fn button_at(g: &Geometry, x: i32, y: i32) -> Option<Button> {
    [Button::Minimize, Button::Maximize, Button::Close].into_iter().find(|&b| contains(&g.button(b), x, y))
}

fn button_for_hit(hit: u32) -> Option<Button> {
    match hit {
        HTMINBUTTON => Some(Button::Minimize),
        HTMAXBUTTON => Some(Button::Maximize),
        HTCLOSE => Some(Button::Close),
        _ => None,
    }
}

/// The client point in `lp` in screen coordinates.
fn client_to_screen(hwnd: HWND, lp: LPARAM) -> (i32, i32) {
    let mut pt = POINT { x: (lp.0 & 0xFFFF) as i16 as i32, y: ((lp.0 >> 16) & 0xFFFF) as i16 as i32 };
    // SAFETY: `pt` is a local.
    let _ = unsafe { windows::Win32::Graphics::Gdi::ClientToScreen(hwnd, &mut pt) };
    (pt.x, pt.y)
}

fn screen_point(lp: LPARAM) -> (i32, i32) {
    ((lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32)
}

/// The main window's frame messages, ahead of its own handling: `Some`
/// when the message was answered here.
pub fn handle(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    match msg {
        WM_NCCALCSIZE => {
            // The first rectangle (in both forms of the message) is the
            // window's new rectangle; it becomes the client's.
            let r = lp.0 as *mut RECT;
            if r.is_null() {
                return Some(LRESULT(0));
            }
            // SAFETY: for WM_NCCALCSIZE, lParam points at an
            // NCCALCSIZE_PARAMS (wParam TRUE) or a RECT (FALSE), both of
            // which start with the window rectangle, writable for the
            // message's duration.
            let window = unsafe { *r };
            let g = geometry_at(hwnd, window);
            // SAFETY: as above.
            unsafe { *r = g.client };
            let _ = size_of::<NCCALCSIZE_PARAMS>();
            Some(LRESULT(0))
        }
        WM_NCHITTEST => {
            let (x, y) = screen_point(lp);
            Some(LRESULT(geometry(hwnd).hit(x, y, HIDDEN.get()) as isize))
        }
        WM_NCPAINT => {
            paint(hwnd);
            Some(LRESULT(0))
        }
        WM_NCACTIVATE => {
            // lParam is the window losing or gaining activation in our
            // place; the app stays active while it is a tool window of
            // ours.
            activation_changed(wp.0 != 0, HWND(lp.0 as *mut _));
            paint(hwnd);
            // TRUE lets the activation change go ahead.
            Some(LRESULT(1))
        }
        WM_SETTEXT | WM_SETICON => {
            let r = default_without_drawing(hwnd, msg, wp, lp);
            paint(hwnd);
            Some(r)
        }
        WM_NCUAHDRAWCAPTION | WM_NCUAHDRAWFRAME => Some(LRESULT(0)),
        WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK => {
            let b = button_for_hit(wp.0 as u32)?;
            PRESS.set(Some((b, true)));
            // SAFETY: our own window; the capture brings the release here
            // wherever it happens.
            unsafe { SetCapture(hwnd) };
            paint(hwnd);
            Some(LRESULT(0))
        }
        WM_NCLBUTTONUP if button_for_hit(wp.0 as u32).is_some() => Some(LRESULT(0)),
        WM_MOUSEMOVE => {
            let (b, over) = PRESS.get()?;
            let (x, y) = client_to_screen(hwnd, lp);
            let now = button_at(&geometry(hwnd), x, y) == Some(b);
            if now != over {
                PRESS.set(Some((b, now)));
                paint(hwnd);
            }
            Some(LRESULT(0))
        }
        WM_LBUTTONUP => {
            let (b, _) = PRESS.get()?;
            let (x, y) = client_to_screen(hwnd, lp);
            let over = button_at(&geometry(hwnd), x, y) == Some(b);
            // Ends the press through WM_CAPTURECHANGED.
            // SAFETY: no arguments.
            let _ = unsafe { ReleaseCapture() };
            PRESS.set(None);
            paint(hwnd);
            if over {
                // SAFETY: plain query on our own window.
                let zoomed = unsafe { IsZoomed(hwnd).as_bool() };
                let cmd = match b {
                    Button::Minimize => SC_MINIMIZE,
                    Button::Maximize if zoomed => SC_RESTORE,
                    Button::Maximize => SC_MAXIMIZE,
                    Button::Close => SC_CLOSE,
                };
                // SAFETY: posting to our own window.
                let _ = unsafe { PostMessageW(Some(hwnd), WM_SYSCOMMAND, WPARAM(cmd as usize), LPARAM(0)) };
            }
            Some(LRESULT(0))
        }
        WM_CAPTURECHANGED => {
            PRESS.take()?;
            paint(hwnd);
            Some(LRESULT(0))
        }
        WM_SIZE => {
            // Maximising swaps the maximise glyph for the restore glyph.
            paint(hwnd);
            None
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn geo(s: i32) -> Geometry {
        Geometry::new(rc(100, 50, 100 + 567 * s, 50 + 402 * s), s, false, RECT::default(), false)
    }

    /// The Windows 98 screenshot's frame at 100%: caption rows 4 to 21,
    /// buttons at x 511, 527 and 545 of a 567-pixel window, 6 to 19 high.
    #[test]
    fn matches_windows_98() {
        let g = Geometry::new(rc(0, 0, 567, 402), 1, false, RECT::default(), false);
        assert_eq!(g.caption, rc(4, 4, 563, 22));
        assert_eq!(g.client, rc(4, 22, 563, 398));
        assert_eq!(g.minimize, rc(511, 6, 527, 20));
        assert_eq!(g.maximize, rc(527, 6, 543, 20));
        assert_eq!(g.close, rc(545, 6, 561, 20));
        assert_eq!(g.icon, rc(6, 5, 22, 21));
    }

    #[test]
    fn hit_test_finds_each_part() {
        for s in [1, 2] {
            let g = geo(s);
            let mid = |r: RECT| ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
            let at = |(x, y): (i32, i32)| g.hit(x, y, false);
            assert_eq!(at(mid(g.close)), HTCLOSE);
            assert_eq!(at(mid(g.maximize)), HTMAXBUTTON);
            assert_eq!(at(mid(g.minimize)), HTMINBUTTON);
            assert_eq!(at(mid(g.icon)), HTSYSMENU);
            assert_eq!(at(mid(g.caption)), HTCAPTION);
            assert_eq!(at(mid(g.client)), HTCLIENT);
            let w = g.window;
            assert_eq!(at((w.left, w.top)), HTTOPLEFT);
            assert_eq!(at((w.right - 1, w.bottom - 1)), HTBOTTOMRIGHT);
            assert_eq!(at((w.left, (w.top + w.bottom) / 2)), HTLEFT);
            assert_eq!(at(((w.left + w.right) / 2, w.top)), HTTOP);
            assert_eq!(at(((w.left + w.right) / 2, w.bottom - 1)), HTBOTTOM);
            assert_eq!(at((w.right - 1, (w.top + w.bottom) / 2)), HTRIGHT);
            assert_eq!(at((w.right, w.bottom)), HTNOWHERE);
            // The top-right corner zone reaches down the right edge.
            assert_eq!(at((w.right - 1, w.top + 10 * s)), HTTOPRIGHT);
            // Every pixel of the maximise button answers HTMAXBUTTON, the
            // hit snap layouts look for.
            for y in g.maximize.top..g.maximize.bottom {
                for x in g.maximize.left..g.maximize.right {
                    assert_eq!(at((x, y)), HTMAXBUTTON, "{x},{y} at scale {s}");
                }
            }
        }
    }

    /// Maximised, the frame's border is off the screen and the caption
    /// sits at the work area's top; nothing resizes.
    #[test]
    fn maximised_frame() {
        let work = rc(0, 0, 1920, 1040);
        let g = Geometry::new(rc(-8, -8, 1928, 1048), 1, true, work, false);
        assert_eq!(g.visible, work);
        assert_eq!(g.caption, rc(0, 0, 1920, 18));
        assert_eq!(g.client, rc(0, 18, 1920, 1040));
        assert_eq!(g.hit(0, 500, false), HTCLIENT);
        assert_eq!(g.hit(5, 5, false), HTSYSMENU);
    }

    #[test]
    fn hidden_frame_is_all_client() {
        let g = Geometry::new(rc(0, 0, 800, 600), 2, false, RECT::default(), true);
        assert_eq!(g.client, rc(0, 0, 800, 600));
        assert_eq!(g.hit(1, 1, true), HTCLIENT);
    }
}
