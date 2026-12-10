//! The UI thread: windows, layout and input.
//!
//! Window tree: `paintSimple.Main` (the frame; it draws the chrome itself)
//! holds `paintSimple.CanvasArea` (owns the scroll bars), which holds
//! `paintSimple.View` (the canvas). The view is a window of its own
//! because a flip-model swap chain replaces all GDI drawing in its
//! window's client area.
//!
//! State lives in a thread-local `App`. A handler borrows it only for
//! work that sends no window messages: calls that do (`SetWindowPos`,
//! `SetScrollInfo`, `SetCapture`, `ReleaseCapture`, `UpdateWindow`) run
//! between borrows, since their messages re-enter the handlers.

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::mpsc::Sender;

use paint_core::{Rect, View, raster};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontIndirectW, DeleteObject, EndPaint, GetDC, GetTextMetricsW, HFONT, InvalidateRect, LOGFONTW,
    NONANTIALIASED_QUALITY, PAINTSTRUCT, ReleaseDC, ScreenToClient, SelectObject, TEXTMETRICW, UpdateWindow,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{SetScrollInfo, WM_MOUSELEAVE};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DispatchMessageW, GetClientRect,
    GetMessageW, GetScrollInfo, IDC_ARROW, IDC_CROSS, LoadCursorW, MSG, PostMessageW, PostQuitMessage,
    RegisterClassExW, SB_BOTTOM, SB_HORZ, SB_LINEDOWN, SB_LINEUP, SB_PAGEDOWN, SB_PAGEUP, SB_THUMBPOSITION,
    SB_THUMBTRACK, SB_TOP, SB_VERT, SCROLLBAR_CONSTANTS, SCROLLINFO, SIF_ALL, SIF_PAGE, SIF_POS, SIF_RANGE,
    SPI_GETWHEELSCROLLCHARS, SPI_GETWHEELSCROLLLINES, SW_SHOW, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOCOPYBITS,
    SWP_NOZORDER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetWindowPos, ShowWindow, SystemParametersInfoW,
    TranslateMessage, WINDOW_EX_STYLE, WM_APP, WM_CAPTURECHANGED, WM_CLOSE, WM_DESTROY, WM_DPICHANGED, WM_ERASEBKGND,
    WM_HSCROLL, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_RBUTTONDOWN,
    WM_RBUTTONUP, WM_SIZE, WM_VSCROLL, WNDCLASSEXW, WS_CHILD, WS_CLIPCHILDREN, WS_EX_TOPMOST, WS_HSCROLL,
    WS_OVERLAPPEDWINDOW, WS_VISIBLE, WS_VSCROLL,
};
use windows::core::BOOL;
use windows::core::{PCWSTR, w};

use crate::args::{Args, Presenter};
use crate::chrome::{self, Backbuffer, Hit, Layout};
use crate::flip::Target;
use crate::gdi::GdiPresenter;
use crate::shared::{PALETTE, PresentMode, Shared};
use crate::timing;

/// From the render thread: the swap chain has presented its first frame.
pub const WM_APP_FLIP_READY: u32 = WM_APP + 1;
/// From the render thread: the swap chain could not be made or failed;
/// wParam is the HRESULT.
pub const WM_APP_FLIP_FAILED: u32 = WM_APP + 2;
/// From the render thread: the present mode changed.
pub const WM_APP_STATUS: u32 = WM_APP + 3;

const MAIN_CLASS: PCWSTR = w!("paintSimple.Main");
const AREA_CLASS: PCWSTR = w!("paintSimple.CanvasArea");
const VIEW_CLASS: PCWSTR = w!("paintSimple.View");

// Key-state bits of a wheel message's wParam.
const MK_SHIFT: usize = 0x0004;
const MK_CONTROL: usize = 0x0008;
/// Pixels per wheel "line", at 100%.
const WHEEL_LINE: i32 = 32;
/// Pixels per scroll-bar arrow click, at 100%.
const ARROW_STEP: i32 = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Flip {
    /// `--presenter gdi`: no GPU device.
    Off,
    /// The render thread is still creating the device or swap chain.
    Pending,
    Active,
    Failed(i32),
}

#[derive(Clone, Copy)]
struct Stroke {
    color: u32,
    last: (i32, i32),
    right: bool,
}

struct App {
    shared: Arc<Shared>,
    args: Args,
    main: HWND,
    area: HWND,
    view_hwnd: HWND,
    scale: i32,
    font: HFONT,
    font_h: i32,
    layout: Layout,
    view: View,
    gdi: GdiPresenter,
    chrome_buf: Backbuffer,
    flip: Flip,
    stroke: Option<Stroke>,
    primary: u32,
    secondary: u32,
    cursor: Option<(i32, i32)>,
    tracking_leave: bool,
    zoom_acc: i32,
    scroll_acc: (i32, i32),
    gdi_frames: u32,
    syncing_scrollbars: bool,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Runs `f` on the app state; `None` before the state exists, and when a
/// handler re-entered while another holds it (a bug, caught in debug).
fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|cell| match cell.try_borrow_mut() {
        Ok(mut app) => app.as_mut().map(f),
        Err(_) => {
            debug_assert!(false, "app state borrowed re-entrantly");
            None
        }
    })
}

fn loword(v: usize) -> u16 {
    (v & 0xFFFF) as u16
}

fn hiword(v: usize) -> u16 {
    ((v >> 16) & 0xFFFF) as u16
}

fn point_from(lp: LPARAM) -> (i32, i32) {
    (loword(lp.0 as usize) as i16 as i32, hiword(lp.0 as usize) as i16 as i32)
}

fn scale_for(dpi: u32) -> i32 {
    // round(dpi / 96), halves up, at least 1.
    (((dpi + 48) / 96) as i32).max(1)
}

fn to_rect(r: RECT) -> Rect {
    Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top)
}

fn invalidate(hwnd: HWND, r: Option<&RECT>) {
    // SAFETY: invalidation only queues a WM_PAINT; a stale handle fails
    // harmlessly.
    let _ = unsafe { InvalidateRect(Some(hwnd), r.map(|r| r as *const RECT), false) };
}

/// The status-bar font: 8 pt at the window's real DPI, so text is sized
/// like the system's even where the UI scale rounds.
fn make_font(dpi: u32) -> (HFONT, i32) {
    let mut lf =
        LOGFONTW { lfHeight: -((8 * dpi as i32 + 36) / 72), lfQuality: NONANTIALIASED_QUALITY, ..Default::default() };
    for (d, c) in lf.lfFaceName.iter_mut().zip("Microsoft Sans Serif".encode_utf16()) {
        *d = c;
    }
    // SAFETY: `lf` is a valid LOGFONTW; the screen DC is released before
    // returning and the font is restored out of it.
    unsafe {
        let font = CreateFontIndirectW(&lf);
        let dc = GetDC(None);
        let old = SelectObject(dc, font.into());
        let mut tm = TEXTMETRICW::default();
        let _ = GetTextMetricsW(dc, &mut tm);
        SelectObject(dc, old);
        ReleaseDC(None, dc);
        (font, tm.tmHeight)
    }
}

impl App {
    fn gdi_draws(&self) -> bool {
        !self.shared.flip_active() && (self.args.presenter != Presenter::Flip || matches!(self.flip, Flip::Failed(_)))
    }

    fn set_dpi(&mut self, dpi: u32) {
        self.scale = scale_for(dpi);
        // SAFETY: the old font is no longer selected anywhere: the chrome
        // selects it only during a paint.
        let _ = unsafe { DeleteObject(self.font.into()) };
        (self.font, self.font_h) = make_font(dpi);
        self.view.set_pad(4 * self.scale);
    }

    /// Hands the view to the render thread and repaints whatever shows it.
    fn view_changed(&mut self) {
        *self.shared.view.lock().unwrap() = self.view;
        self.shared.wake.set();
        if self.gdi_draws() {
            invalidate(self.view_hwnd, None);
        }
        self.invalidate_status();
    }

    fn invalidate_status(&self) {
        invalidate(self.main, Some(&self.layout.status));
    }

    /// Draws the pencil from `(x0, y0)` to `(x1, y1)` (image pixels) and
    /// puts it on screen at once.
    fn plot(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, color: u32) {
        let mut doc = self.shared.doc.lock().unwrap();
        raster::line(x0, y0, x1, y1, |x, y| doc.put(x, y, color));
        if !self.gdi_draws() {
            drop(doc);
            self.shared.wake.set();
            return;
        }
        let bbox = Rect::new(x0.min(x1), y0.min(y1), (x1 - x0).abs() + 1, (y1 - y0).abs() + 1);
        let r = self.view.image_rect_to_screen(bbox);
        if r.is_empty() {
            return;
        }
        // SAFETY: the view window lives as long as the app; the DC is
        // released right after drawing.
        unsafe {
            let hdc = GetDC(Some(self.view_hwnd));
            self.gdi.draw(hdc, &doc, &self.view, r, self.shared.theme.workspace);
            ReleaseDC(Some(self.view_hwnd), hdc);
        }
    }

    fn chrome_state(&self) -> chrome::State {
        let message = match self.flip {
            Flip::Off => "GDI".to_string(),
            Flip::Pending => "GDI (GPU starting)".to_string(),
            Flip::Failed(hr) => format!("GDI (GPU failed: 0x{:08X})", hr as u32),
            Flip::Active => {
                let how = match self.shared.present_mode() {
                    PresentMode::Unknown => "",
                    PresentMode::Composed => ", composed",
                    PresentMode::Overlay => ", overlay",
                    PresentMode::Direct => ", independent flip",
                    PresentMode::Failed => ", composition failed",
                };
                format!("GPU flip{how}")
            }
        };
        let position = match self.cursor {
            Some((x, y)) => format!("{x},{y}"),
            None => String::new(),
        };
        let z = self.view.zoom * 100.0;
        let zoom = if (z - z.round()).abs() < 0.05 { format!("{}%", z.round()) } else { format!("{z:.1}%") };
        chrome::State { message, position, zoom, primary: self.primary, secondary: self.secondary }
    }
}

/// Lays out the chrome and moves the canvas area into it.
fn layout() {
    let Some((area, r)) = with_app(|a| {
        let mut c = RECT::default();
        // SAFETY: `c` is a local; a failure leaves it empty.
        let _ = unsafe { GetClientRect(a.main, &mut c) };
        a.layout = Layout::new(c.right, c.bottom, a.scale);
        invalidate(a.main, None);
        (a.area, a.layout.area)
    }) else {
        return;
    };
    // SAFETY: a child window of ours; sends WM_SIZE, handled between
    // borrows.
    let _ = unsafe {
        SetWindowPos(area, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE)
    };
}

/// The canvas area's size changed: fit the view window and scroll bars.
fn area_resized() {
    let Some((view, w, h, syncing)) = with_app(|a| {
        let mut c = RECT::default();
        // SAFETY: `c` is a local; a failure leaves it empty.
        let _ = unsafe { GetClientRect(a.area, &mut c) };
        a.view.set_viewport(c.right, c.bottom);
        (a.view_hwnd, c.right, c.bottom, a.syncing_scrollbars)
    }) else {
        return;
    };
    // SAFETY: a child window of ours; its WM_SIZE needs no app state.
    let _ = unsafe { SetWindowPos(view, None, 0, 0, w, h, SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOCOPYBITS) };
    if !syncing {
        sync_scrollbars();
    }
    with_app(App::view_changed);
}

fn scroll_info(content: i32, page: i32, pos: i32) -> SCROLLINFO {
    SCROLLINFO {
        cbSize: size_of::<SCROLLINFO>() as u32,
        fMask: SIF_RANGE | SIF_PAGE | SIF_POS,
        nMin: 0,
        nMax: content - 1,
        nPage: page.max(0) as u32,
        nPos: pos,
        nTrackPos: 0,
    }
}

/// Sets both scroll bars from the view. Showing or hiding a bar resizes
/// the canvas area, which can change whether the other bar is needed, so
/// this repeats until the size stops changing.
fn sync_scrollbars() {
    let Some(area) = with_app(|a| {
        a.syncing_scrollbars = true;
        a.area
    }) else {
        return;
    };
    for _ in 0..4 {
        let before = with_app(|a| (a.view.viewport_w, a.view.viewport_h));
        for bar in [SB_HORZ, SB_VERT] {
            let Some(si) = with_app(|a| {
                let v = &a.view;
                if bar == SB_HORZ {
                    scroll_info(v.content_w(), v.viewport_w, v.scroll_x)
                } else {
                    scroll_info(v.content_h(), v.viewport_h, v.scroll_y)
                }
            }) else {
                return;
            };
            // SAFETY: `si` is a local; a resize this causes re-enters
            // `area_resized`, which skips syncing while the flag is set.
            unsafe { SetScrollInfo(area, bar, &si, true) };
        }
        if with_app(|a| (a.view.viewport_w, a.view.viewport_h)) == before {
            break;
        }
    }
    with_app(|a| a.syncing_scrollbars = false);
}

fn set_scroll_pos(area: HWND, bar: SCROLLBAR_CONSTANTS, pos: i32) {
    let si = SCROLLINFO { cbSize: size_of::<SCROLLINFO>() as u32, fMask: SIF_POS, nPos: pos, ..Default::default() };
    // SAFETY: `si` is a local.
    unsafe { SetScrollInfo(area, bar, &si, true) };
}

fn scroll_by(dx: i32, dy: i32) {
    let Some((area, x, y)) = with_app(|a| {
        a.view.scroll_by(dx, dy);
        a.view_changed();
        (a.area, a.view.scroll_x, a.view.scroll_y)
    }) else {
        return;
    };
    set_scroll_pos(area, SB_HORZ, x);
    set_scroll_pos(area, SB_VERT, y);
}

fn on_scrollbar(bar: SCROLLBAR_CONSTANTS, code: i32) {
    let Some((area, scale)) = with_app(|a| (a.area, a.scale)) else { return };
    let mut si = SCROLLINFO { cbSize: size_of::<SCROLLINFO>() as u32, fMask: SIF_ALL, ..Default::default() };
    // SAFETY: `si` is a local.
    if unsafe { GetScrollInfo(area, bar, &mut si) }.is_err() {
        return;
    }
    let pos = si.nPos;
    let new = match code {
        c if c == SB_LINEUP.0 => pos - ARROW_STEP * scale,
        c if c == SB_LINEDOWN.0 => pos + ARROW_STEP * scale,
        c if c == SB_PAGEUP.0 => pos - si.nPage as i32,
        c if c == SB_PAGEDOWN.0 => pos + si.nPage as i32,
        c if c == SB_THUMBTRACK.0 || c == SB_THUMBPOSITION.0 => si.nTrackPos,
        c if c == SB_TOP.0 => 0,
        c if c == SB_BOTTOM.0 => i32::MAX / 2,
        _ => return,
    };
    if bar == SB_HORZ { scroll_by(new - pos, 0) } else { scroll_by(0, new - pos) }
}

fn on_wheel(wp: WPARAM, lp: LPARAM, horizontal: bool) {
    let delta = hiword(wp.0) as i16 as i32;
    let keys = wp.0 & 0xFFFF;
    if keys & MK_CONTROL != 0 && !horizontal {
        let (sx, sy) = point_from(lp);
        let zoomed = with_app(|a| {
            let mut pt = POINT { x: sx, y: sy };
            // SAFETY: `pt` is a local.
            let _ = unsafe { ScreenToClient(a.view_hwnd, &mut pt) };
            if pt.x < 0 || pt.y < 0 || pt.x >= a.view.viewport_w || pt.y >= a.view.viewport_h {
                pt = POINT { x: a.view.viewport_w / 2, y: a.view.viewport_h / 2 };
            }
            a.zoom_acc += delta;
            let steps = a.zoom_acc / 120;
            a.zoom_acc -= steps * 120;
            if steps == 0 {
                return false;
            }
            a.view.zoom_at(View::ladder_step(a.view.zoom, steps), pt.x, pt.y);
            true
        });
        if zoomed == Some(true) {
            sync_scrollbars();
            with_app(App::view_changed);
        }
        return;
    }
    let along_x = horizontal || keys & MK_SHIFT != 0;
    let mut per_notch = 3u32;
    let action = if along_x { SPI_GETWHEELSCROLLCHARS } else { SPI_GETWHEELSCROLLLINES };
    // SAFETY: the call writes one u32 into `per_notch`.
    let _ = unsafe {
        SystemParametersInfoW(action, 0, Some((&raw mut per_notch).cast()), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0))
    };
    let Some((dx, dy)) = with_app(|a| {
        // "One screen per notch" is reported as u32::MAX.
        let px = if per_notch == u32::MAX {
            if along_x { a.view.viewport_w } else { a.view.viewport_h }
        } else {
            per_notch as i32 * WHEEL_LINE * a.scale
        };
        // Wheel down (negative) scrolls down; Shift+wheel down scrolls
        // right; the tilt wheel's positive delta scrolls right.
        let d = if horizontal { delta } else { -delta };
        let acc = if along_x { &mut a.scroll_acc.0 } else { &mut a.scroll_acc.1 };
        *acc += d * px;
        let step = *acc / 120;
        *acc -= step * 120;
        if along_x { (step, 0) } else { (0, step) }
    }) else {
        return;
    };
    if dx != 0 || dy != 0 {
        scroll_by(dx, dy);
    }
}

fn on_dpi_changed(wp: WPARAM, lp: LPARAM) {
    let dpi = loword(wp.0) as u32;
    // SAFETY: for WM_DPICHANGED, lParam points at the suggested window
    // rectangle for the duration of the message.
    let r = unsafe { *(lp.0 as *const RECT) };
    let Some(main) = with_app(|a| {
        a.set_dpi(dpi);
        a.main
    }) else {
        return;
    };
    // SAFETY: our own window; sends WM_SIZE, handled between borrows.
    let _ = unsafe {
        SetWindowPos(main, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE)
    };
    layout();
    area_resized();
}

fn paint_main(hwnd: HWND) {
    let mut ps = PAINTSTRUCT::default();
    // SAFETY: `ps` is a local; EndPaint is called on every path.
    let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
    with_app(|a| {
        let mut c = RECT::default();
        // SAFETY: `c` is a local.
        let _ = unsafe { GetClientRect(hwnd, &mut c) };
        let state = a.chrome_state();
        let dc = a.chrome_buf.dc(hdc, c.right, c.bottom);
        chrome::paint(dc, &a.layout, &a.shared.theme, a.font, a.font_h, &state, c);
        a.chrome_buf.blit(hdc, ps.rcPaint);
    });
    // SAFETY: pairs the BeginPaint above.
    let _ = unsafe { EndPaint(hwnd, &ps) };
}

fn paint_view(hwnd: HWND) {
    let mut ps = PAINTSTRUCT::default();
    // SAFETY: `ps` is a local; EndPaint is called on every path.
    let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
    let first = with_app(|a| {
        if !a.gdi_draws() {
            return None;
        }
        let doc = a.shared.doc.lock().unwrap();
        a.gdi.draw(hdc, &doc, &a.view, to_rect(ps.rcPaint), a.shared.theme.workspace);
        a.gdi_frames += 1;
        (a.gdi_frames == 1).then_some((
            a.args.timing_log.is_some(),
            a.args.exit_after_first_frame,
            a.args.presenter,
            a.main,
        ))
    })
    .flatten();
    // SAFETY: pairs the BeginPaint above.
    let _ = unsafe { EndPaint(hwnd, &ps) };
    if let Some((timed, exit, presenter, main)) = first {
        timing::mark("gdi_frame");
        if timed {
            timing::mark_after_composition("gdi_composed");
        }
        if exit && presenter == Presenter::Gdi {
            // SAFETY: posting to our own window.
            let _ = unsafe { PostMessageW(Some(main), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        }
    }
}

fn on_flip_done(failed: Option<i32>) {
    let exit = with_app(|a| {
        a.flip = match failed {
            Some(hr) => Flip::Failed(hr),
            None => Flip::Active,
        };
        if failed.is_some() {
            // GDI takes over; repaint what the swap chain showed.
            invalidate(a.view_hwnd, None);
        }
        a.invalidate_status();
        a.args.exit_after_first_frame.then_some(a.main)
    })
    .flatten();
    if let Some(main) = exit {
        // SAFETY: posting to our own window.
        let _ = unsafe { PostMessageW(Some(main), WM_CLOSE, WPARAM(0), LPARAM(0)) };
    }
}

fn on_chrome_click(x: i32, y: i32, right: bool) {
    let fit = with_app(|a| match a.layout.hit(x, y) {
        Hit::Swatch(i) => {
            if right {
                a.secondary = PALETTE[i];
            } else {
                a.primary = PALETTE[i];
            }
            invalidate(a.main, Some(&a.layout.colorbox));
            false
        }
        Hit::Fit => {
            a.view.zoom = a.view.fit_zoom();
            a.view.scroll_x = 0;
            a.view.scroll_y = 0;
            a.view.clamp_scroll();
            true
        }
        Hit::Tool | Hit::Nothing => false,
    });
    if fit == Some(true) {
        sync_scrollbars();
        with_app(App::view_changed);
    }
}

extern "system" fn main_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_SIZE => layout(),
        WM_PAINT => paint_main(hwnd),
        WM_ERASEBKGND => return LRESULT(1),
        WM_LBUTTONDOWN | WM_RBUTTONDOWN => {
            let (x, y) = point_from(lp);
            on_chrome_click(x, y, msg == WM_RBUTTONDOWN);
        }
        WM_MOUSEWHEEL => on_wheel(wp, lp, false),
        WM_MOUSEHWHEEL => on_wheel(wp, lp, true),
        WM_DPICHANGED => on_dpi_changed(wp, lp),
        WM_APP_FLIP_READY => on_flip_done(None),
        WM_APP_FLIP_FAILED => on_flip_done(Some(wp.0 as u32 as i32)),
        WM_APP_STATUS => {
            with_app(|a| a.invalidate_status());
        }
        WM_DESTROY => {
            with_app(|a| {
                a.shared.quit.store(true, std::sync::atomic::Ordering::Release);
                a.shared.wake.set();
                if let Some(log) = &a.args.timing_log {
                    let name = match a.args.presenter {
                        Presenter::Auto => "auto",
                        Presenter::Gdi => "gdi",
                        Presenter::Flip => "flip",
                    };
                    timing::write_log(log, name);
                }
            });
            // SAFETY: no arguments.
            unsafe { PostQuitMessage(0) };
        }
        // SAFETY: the default handler, with the message as received.
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
    LRESULT(0)
}

extern "system" fn area_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_SIZE => area_resized(),
        WM_HSCROLL => on_scrollbar(SB_HORZ, loword(wp.0) as i32),
        WM_VSCROLL => on_scrollbar(SB_VERT, loword(wp.0) as i32),
        WM_ERASEBKGND => return LRESULT(1),
        // SAFETY: the default handler, with the message as received; it
        // passes wheel messages up to the main window.
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
    LRESULT(0)
}

extern "system" fn view_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => paint_view(hwnd),
        WM_ERASEBKGND => return LRESULT(1),
        WM_LBUTTONDOWN | WM_RBUTTONDOWN => {
            let (x, y) = point_from(lp);
            let right = msg == WM_RBUTTONDOWN;
            let started = with_app(|a| {
                if a.stroke.is_some() {
                    return false;
                }
                let (ix, iy) = a.view.screen_to_image(x, y);
                let color = if right { a.secondary } else { a.primary };
                a.stroke = Some(Stroke { color, last: (ix, iy), right });
                a.plot(ix, iy, ix, iy, color);
                true
            });
            if started == Some(true) {
                // SAFETY: our own window.
                unsafe { SetCapture(hwnd) };
            }
        }
        WM_MOUSEMOVE => {
            let (x, y) = point_from(lp);
            with_app(|a| {
                let (ix, iy) = a.view.screen_to_image(x, y);
                let inside = ix >= 0 && iy >= 0 && ix < a.view.image_w && iy < a.view.image_h;
                let cursor = inside.then_some((ix, iy));
                if cursor != a.cursor {
                    a.cursor = cursor;
                    a.invalidate_status();
                }
                if let Some(s) = a.stroke
                    && s.last != (ix, iy)
                {
                    a.plot(s.last.0, s.last.1, ix, iy, s.color);
                    a.stroke = Some(Stroke { last: (ix, iy), ..s });
                }
                if !a.tracking_leave {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    // SAFETY: `tme` is a local; the call only posts.
                    a.tracking_leave = unsafe { TrackMouseEvent(&mut tme) }.is_ok();
                }
            });
        }
        WM_MOUSELEAVE => {
            with_app(|a| {
                a.tracking_leave = false;
                if a.cursor.take().is_some() {
                    a.invalidate_status();
                }
            });
        }
        WM_LBUTTONUP | WM_RBUTTONUP => {
            let right = msg == WM_RBUTTONUP;
            let ended = with_app(|a| match a.stroke {
                Some(s) if s.right == right => {
                    a.stroke = None;
                    true
                }
                _ => false,
            });
            if ended == Some(true) {
                // SAFETY: no arguments; sends WM_CAPTURECHANGED, which
                // finds no stroke.
                let _ = unsafe { ReleaseCapture() };
            }
        }
        WM_CAPTURECHANGED => {
            with_app(|a| a.stroke = None);
        }
        // SAFETY: the default handler, with the message as received; it
        // passes wheel messages up to the main window.
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
    LRESULT(0)
}

fn register(class: PCWSTR, proc_: extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT, cross: bool, redraw: bool) {
    // SAFETY: the class struct is a local; names are static strings.
    unsafe {
        let hinst = GetModuleHandleW(None).expect("module handle");
        let cursor = LoadCursorW(None, if cross { IDC_CROSS } else { IDC_ARROW }).unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: if redraw { CS_HREDRAW | CS_VREDRAW } else { Default::default() },
            lpfnWndProc: Some(proc_),
            hInstance: hinst.into(),
            hCursor: cursor,
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassExW(&wc);
    }
}

pub fn run(shared: Arc<Shared>, args: Args, hwnd_tx: Sender<Target>) {
    register(MAIN_CLASS, main_proc, false, true);
    register(AREA_CLASS, area_proc, false, false);
    register(VIEW_CLASS, view_proc, true, false);

    let (x, y, w, h) = args.pos.unwrap_or((CW_USEDEFAULT, CW_USEDEFAULT, CW_USEDEFAULT, CW_USEDEFAULT));
    let ex = if args.topmost { WS_EX_TOPMOST } else { WINDOW_EX_STYLE(0) };
    // SAFETY: registered classes and static strings; the app state does
    // not exist yet, so messages sent during creation take the default
    // paths.
    let (main, area, view_hwnd) = unsafe {
        let hinst = GetModuleHandleW(None).expect("module handle");
        let main = CreateWindowExW(
            ex,
            MAIN_CLASS,
            w!("untitled - paintSimple"),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            x,
            y,
            w,
            h,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .expect("create the main window");
        let area = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            AREA_CLASS,
            None,
            WS_CHILD | WS_VISIBLE | WS_CLIPCHILDREN | WS_HSCROLL | WS_VSCROLL,
            0,
            0,
            0,
            0,
            Some(main),
            None,
            Some(hinst.into()),
            None,
        )
        .expect("create the canvas area");
        let view = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            VIEW_CLASS,
            None,
            WS_CHILD | WS_VISIBLE,
            0,
            0,
            0,
            0,
            Some(area),
            None,
            Some(hinst.into()),
            None,
        )
        .expect("create the canvas view");
        (main, area, view)
    };
    timing::mark("windows");

    // SAFETY: a live window of ours.
    let dpi = unsafe { GetDpiForWindow(main) };
    let (font, font_h) = make_font(dpi);
    let view = *shared.view.lock().unwrap();
    let flip = if args.presenter == Presenter::Gdi { Flip::Off } else { Flip::Pending };
    let noactivate = args.noactivate;
    if args.no_transitions {
        let off = BOOL(1);
        // SAFETY: a live window of ours; the value is a local BOOL. Only
        // the window's own process can turn its animation off.
        let _ = unsafe {
            DwmSetWindowAttribute(
                main,
                DWMWA_TRANSITIONS_FORCEDISABLED,
                (&raw const off).cast(),
                size_of::<BOOL>() as u32,
            )
        };
    }
    let app = App {
        shared,
        args,
        main,
        area,
        view_hwnd,
        scale: 1,
        font,
        font_h,
        layout: Layout::default(),
        view,
        gdi: GdiPresenter::new(),
        chrome_buf: Backbuffer::new(),
        flip,
        stroke: None,
        primary: PALETTE[0],
        secondary: PALETTE[14],
        cursor: None,
        tracking_leave: false,
        zoom_acc: 0,
        scroll_acc: (0, 0),
        gdi_frames: 0,
        syncing_scrollbars: false,
    };
    APP.with(|cell| *cell.borrow_mut() = Some(app));
    with_app(|a| {
        a.scale = scale_for(dpi);
        a.view.set_pad(4 * a.scale);
    });
    layout();
    area_resized();
    if flip == Flip::Pending {
        // The render thread sizes its swap chain from the view, which the
        // layout above has just set.
        let _ = hwnd_tx.send(Target { view: view_hwnd.0 as usize, main: main.0 as usize });
    }

    // SAFETY: our own windows; ShowWindow and UpdateWindow send
    // messages, handled between borrows.
    unsafe {
        let _ = ShowWindow(main, if noactivate { SW_SHOWNOACTIVATE } else { SW_SHOW });
        timing::mark("shown");
        let _ = UpdateWindow(main);
        let _ = UpdateWindow(view_hwnd);
    }

    let mut msg = MSG::default();
    // SAFETY: the standard loop; `msg` is a local.
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    APP.with(|cell| cell.borrow_mut().take());
}
