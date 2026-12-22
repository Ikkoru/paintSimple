//! What covers the whole screen: View > Fullscreen and View > View Bitmap.
//!
//! Fullscreen keeps the window as it is, menu bar and parts included, and
//! takes the frame and caption away so its client area covers its
//! monitor, as a browser's F11 does to a page (jspaint's Fullscreen is
//! the browser's). Leaving restores the style and placement saved on
//! entering, maximized or not.
//!
//! View Bitmap shows the picture alone at 100% in the middle of the
//! monitor, over the theme's desktop colour as jspaint draws it, until a
//! key (not a held key's repeats, nor Space or a modifier) or a click. It shows the
//! picture as composed, a floating selection in place, without marks.
//! It zooms as the canvas does: Ctrl+wheel at the pointer, and the zoom
//! shortcuts (Ctrl+=, Ctrl+-, the keypad's + and -, Ctrl+PgUp,
//! Ctrl+PgDn) about the middle, which therefore do not close it. A picture larger than the monitor
//! scrolls as the canvas does: the wheel, Shift+wheel and the tilt wheel,
//! a middle-button drag, or a left drag with Space held; a pan that never
//! moved is a click.

use std::cell::RefCell;

use paint_core::render::{Scene, ViewColors};
use paint_core::{Editor, Rect, View};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow, PAINTSTRUCT,
    ScreenToClient,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, GetKeyState, ReleaseCapture, SetCapture, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
    VK_SPACE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GWL_STYLE, GetForegroundWindow, GetWindowLongPtrW,
    GetWindowPlacement, HWND_TOP, IDC_ARROW, LoadCursorW, RegisterClassExW, SW_SHOW, SW_SHOWNOACTIVATE,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER, SetWindowLongPtrW,
    SetWindowPlacement, SetWindowPos, ShowWindow, WA_INACTIVE, WINDOWPLACEMENT, WM_ACTIVATE, WM_CAPTURECHANGED,
    WM_ERASEBKGND, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEHWHEEL,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETCURSOR, WM_SYSKEYDOWN, WM_SYSKEYUP,
    WM_XBUTTONDOWN, WM_XBUTTONUP, WNDCLASSEXW, WS_CAPTION, WS_EX_TOOLWINDOW, WS_POPUP, WS_THICKFRAME,
};
use windows::core::{PCWSTR, w};

use crate::commands::{self, Command, KeyMods};
use crate::gdi::GdiPresenter;
use crate::ui;

const BITMAP_CLASS: PCWSTR = w!("paintSimple.ViewBitmap");

/// The monitor `hwnd` is on, in screen coordinates.
fn monitor_of(hwnd: HWND) -> Option<RECT> {
    let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: `mi` is a local with its size set.
    unsafe { GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut mi) }
        .as_bool()
        .then_some(mi.rcMonitor)
}

// ---- Fullscreen.

/// The style and placement fullscreen took over.
struct Saved {
    style: isize,
    placement: WINDOWPLACEMENT,
}

/// The frame and caption fullscreen removes from the window's style.
const FRAME_STYLE: isize = (WS_CAPTION.0 | WS_THICKFRAME.0) as isize;

thread_local! {
    static SAVED: RefCell<Option<Saved>> = const { RefCell::new(None) };
}

/// Puts the main window `main` in fullscreen or takes it out. Sends
/// messages (the window's WM_SIZE lays it out again), so the app's state
/// must not be borrowed.
pub fn set_fullscreen(main: HWND, on: bool) {
    if on == SAVED.with(|s| s.borrow().is_some()) {
        return;
    }
    if on {
        let Some(m) = monitor_of(main) else { return };
        let mut placement = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        // SAFETY: our own window; `placement` is a local with its length
        // set.
        let (style, ok) = unsafe { (GetWindowLongPtrW(main, GWL_STYLE), GetWindowPlacement(main, &mut placement)) };
        if ok.is_err() {
            return;
        }
        SAVED.with(|s| *s.borrow_mut() = Some(Saved { style, placement }));
        // SAFETY: our own window. The style change takes effect with the
        // SWP_FRAMECHANGED move, which covers the monitor.
        unsafe {
            SetWindowLongPtrW(main, GWL_STYLE, style & !FRAME_STYLE);
            let _ = SetWindowPos(
                main,
                Some(HWND_TOP),
                m.left,
                m.top,
                m.right - m.left,
                m.bottom - m.top,
                SWP_NOOWNERZORDER | SWP_FRAMECHANGED | SWP_NOACTIVATE,
            );
        }
    } else {
        let Some(saved) = SAVED.with(|s| s.borrow_mut().take()) else { return };
        // SAFETY: our own window; the placement was read from it.
        // SetWindowPlacement before the frame-changed move: the placement
        // restores the size and the maximized state, the move recomputes
        // the frame for the style.
        unsafe {
            SetWindowLongPtrW(main, GWL_STYLE, saved.style);
            let _ = SetWindowPlacement(main, &saved.placement);
            let _ = SetWindowPos(
                main,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_FRAMECHANGED | SWP_NOACTIVATE,
            );
        }
    }
}

// ---- View Bitmap.

/// The picture as composed, without the marks drawn over it: the
/// trait's `marks` gives none.
struct Bare<'a>(&'a Editor);

impl Scene for Bare<'_> {
    fn size(&self) -> (u32, u32) {
        self.0.size()
    }

    fn compose_row(&self, y: u32, x0: u32, out: &mut [u32]) {
        self.0.compose_row(y, x0, out);
    }
}

/// The picture at 100% in a viewport `w` x `h`: centred, and where it is
/// larger, its middle.
fn bitmap_view(image_w: i32, image_h: i32, w: i32, h: i32) -> View {
    let mut v = View::new(image_w, image_h, 0);
    v.set_viewport(w, h);
    v.scroll_x = v.max_scroll_x() / 2;
    v.scroll_y = v.max_scroll_y() / 2;
    v
}

struct Bitmap {
    hwnd: HWND,
    view: View,
    background: u32,
    gdi: GdiPresenter,
    /// Space is held: a left press pans.
    space: bool,
    /// A pan under way: the pointer's last client point, and whether it
    /// has moved the picture (a pan that has not is a click).
    pan: Option<((i32, i32), bool)>,
    /// Wheel travel not yet a whole pixel, in 1/120 notch units.
    wheel: (i32, i32),
    /// Ctrl+wheel travel not yet a whole zoom step, in 1/120 notches.
    zoom_acc: i32,
}

fn with_bitmap<R>(f: impl FnOnce(&mut Bitmap) -> R) -> Option<R> {
    BITMAP.with(|b| b.borrow_mut().as_mut().map(f))
}

/// Scrolls the picture by `(dx, dy)` screen pixels, repainting when it
/// moved.
fn scroll(dx: i32, dy: i32) -> bool {
    let Some((hwnd, moved)) = with_bitmap(|b| {
        let before = (b.view.scroll_x, b.view.scroll_y);
        b.view.scroll_by(dx, dy);
        (b.hwnd, before != (b.view.scroll_x, b.view.scroll_y))
    }) else {
        return false;
    };
    if moved {
        // SAFETY: our own window.
        let _ = unsafe { windows::Win32::Graphics::Gdi::InvalidateRect(Some(hwnd), None, false) };
    }
    moved
}

/// Zooms the picture to `pct(current zoom)` about client point `at`, or
/// about the middle of the screen, repainting when it changed.
fn zoom(pct: impl FnOnce(u32) -> u32, at: Option<(i32, i32)>) {
    let Some((hwnd, changed)) = with_bitmap(|b| {
        let v = &mut b.view;
        let before = (v.zoom_pct, v.scroll_x, v.scroll_y);
        let (x, y) = at.unwrap_or((v.viewport_w / 2, v.viewport_h / 2));
        v.zoom_at(pct(v.zoom_pct), x, y);
        (b.hwnd, before != (v.zoom_pct, v.scroll_x, v.scroll_y))
    }) else {
        return;
    };
    if changed {
        // SAFETY: our own window.
        let _ = unsafe { windows::Win32::Graphics::Gdi::InvalidateRect(Some(hwnd), None, false) };
    }
}

/// A wheel notch while View Bitmap shows: zooms it with Ctrl, otherwise
/// scrolls it, as `ui`'s wheel does the canvas. `lp` holds the pointer
/// in screen coordinates. Returns whether it took the message.
pub fn bitmap_wheel(wp: WPARAM, lp: LPARAM, horizontal: bool) -> bool {
    let delta = (wp.0 >> 16) as u16 as i16 as i32;
    let shift = wp.0 & 0x0004 != 0;
    let ctrl = wp.0 & 0x0008 != 0;
    if ctrl && !horizontal {
        let Some((hwnd, steps, (w, h))) = with_bitmap(|b| {
            b.zoom_acc += delta;
            let steps = b.zoom_acc / 120;
            b.zoom_acc -= steps * 120;
            (b.hwnd, steps, (b.view.viewport_w, b.view.viewport_h))
        }) else {
            return false;
        };
        let mut pt = POINT { x: client_point(lp).0, y: client_point(lp).1 };
        // SAFETY: our own window; `pt` is a local.
        let _ = unsafe { ScreenToClient(hwnd, &mut pt) };
        let at = (pt.x >= 0 && pt.y >= 0 && pt.x < w && pt.y < h).then_some((pt.x, pt.y));
        if steps != 0 {
            zoom(|z| View::ladder_step(z, steps), at);
        }
        return true;
    }
    let along_x = horizontal || shift;
    let Some((dx, dy)) = with_bitmap(|b| {
        let len = if along_x { b.view.viewport_w } else { b.view.viewport_h };
        let px = ui::notch_px(along_x, len, ui::scale());
        let d = if horizontal { delta } else { -delta };
        let acc = if along_x { &mut b.wheel.0 } else { &mut b.wheel.1 };
        *acc += d * px;
        let step = *acc / 120;
        *acc -= step * 120;
        if along_x { (step, 0) } else { (0, step) }
    }) else {
        return false;
    };
    scroll(dx, dy);
    true
}

fn client_point(lp: LPARAM) -> (i32, i32) {
    (lp.0 as u16 as i16 as i32, (lp.0 >> 16) as u16 as i16 as i32)
}

/// Starts a pan at client point `at`, holding the mouse.
fn pan_start(hwnd: HWND, at: (i32, i32)) {
    with_bitmap(|b| b.pan = Some((at, false)));
    // SAFETY: our own window.
    unsafe { SetCapture(hwnd) };
    ui::pan_cursor();
}

/// The zoom a zoom shortcut gives from `pct`, for key `vk` with the
/// modifiers held: the canvas's own shortcuts (`commands::accelerator`).
fn zoom_key(vk: u16, alt: bool, pct: u32) -> Option<u32> {
    // SAFETY: reads this thread's keyboard state; no side effects.
    let down = |k: VIRTUAL_KEY| unsafe { GetKeyState(i32::from(k.0)) } < 0;
    let m = KeyMods { ctrl: down(VK_CONTROL), shift: down(VK_SHIFT), alt };
    Some(match commands::accelerator(vk, m)? {
        Command::ZoomIn => View::ladder_step(pct, 1),
        Command::ZoomOut => View::ladder_step(pct, -1),
        Command::ZoomNormal => 100,
        Command::ZoomLarge => 400,
        _ => return None,
    })
}

/// A key while View Bitmap shows, in its window or the main one: Space
/// readies a pan, the zoom shortcuts zoom (held, they repeat), Shift,
/// Ctrl, Alt and Windows do nothing (Shift+wheel scrolls, Ctrl+wheel
/// zooms), any other key (but a held key's repeats) closes it.
fn key(msg: u32, wp: WPARAM, lp: LPARAM) -> bool {
    let vk = wp.0 as u16;
    let space = vk == VK_SPACE.0;
    let modifier = [VK_SHIFT, VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN].iter().any(|k| k.0 == vk);
    let pct = with_bitmap(|b| b.view.zoom_pct).unwrap_or(100);
    match msg {
        _ if modifier => {}
        WM_KEYDOWN | WM_SYSKEYDOWN if let Some(z) = zoom_key(vk, msg == WM_SYSKEYDOWN, pct) => {
            zoom(|_| z, None);
        }
        WM_KEYDOWN if space => {
            with_bitmap(|b| b.space = true);
            ui::pan_cursor();
        }
        WM_KEYUP if space => {
            with_bitmap(|b| b.space = false);
        }
        WM_KEYDOWN | WM_SYSKEYDOWN if lp.0 & (1 << 30) == 0 => {
            close_bitmap();
        }
        _ => {}
    }
    true
}

thread_local! {
    static BITMAP: RefCell<Option<Bitmap>> = const { RefCell::new(None) };
}

/// Whether View Bitmap is showing.
pub fn showing_bitmap() -> bool {
    BITMAP.with(|b| b.borrow().is_some())
}

/// Shows the picture alone over `main`'s monitor in the desktop colour
/// `background`. It takes the activation only from an active `main`, so
/// a test driving a window in the background leaves the foreground
/// alone; keys then reach `main`, which hands them to [`bitmap_input`].
pub fn view_bitmap(main: HWND, background: u32) {
    if showing_bitmap() {
        return;
    }
    let Some(m) = monitor_of(main) else { return };
    let Some((iw, ih)) = ui::with_editor(|ed, _| {
        let (w, h) = ed.size();
        (w as i32, h as i32)
    }) else {
        return;
    };
    let (w, h) = (m.right - m.left, m.bottom - m.top);
    // SAFETY: the class struct is a local; the name is a static string.
    // Registering again fails harmlessly.
    unsafe {
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(bitmap_proc),
            hInstance: GetModuleHandleW(None).expect("module handle").into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: BITMAP_CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
    }
    // SAFETY: a registered class; owned by the main window, which keeps
    // it above. Its messages find no state until it is registered below,
    // and paint nothing before then.
    let Ok(hwnd) = (unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            BITMAP_CLASS,
            w!("Fullscreen Image"),
            WS_POPUP,
            m.left,
            m.top,
            w,
            h,
            Some(main),
            None,
            GetModuleHandleW(None).ok().map(Into::into),
            None,
        )
    }) else {
        return;
    };
    let off = windows::core::BOOL(1);
    // SAFETY: a live window of ours; the value is a local BOOL.
    let _ = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            (&raw const off).cast(),
            size_of::<windows::core::BOOL>() as u32,
        )
    };
    let view = bitmap_view(iw, ih, w, h);
    BITMAP.with(|b| {
        *b.borrow_mut() = Some(Bitmap {
            hwnd,
            view,
            background,
            gdi: GdiPresenter::new(),
            space: false,
            pan: None,
            wheel: (0, 0),
            zoom_acc: 0,
        });
    });
    // SAFETY: no arguments.
    let active = unsafe { GetForegroundWindow() } == main;
    // SAFETY: our own window; its messages are handled between borrows.
    let _ = unsafe { ShowWindow(hwnd, if active { SW_SHOW } else { SW_SHOWNOACTIVATE }) };
}

/// Closes View Bitmap; false when it was not showing.
pub fn close_bitmap() -> bool {
    let Some(b) = BITMAP.with(|b| b.borrow_mut().take()) else { return false };
    // SAFETY: our own window; its WM_DESTROY needs no state, and the
    // activation goes back to the owner.
    let _ = unsafe { DestroyWindow(b.hwnd) };
    true
}

/// A message for the main window while View Bitmap shows: keys as in
/// its own window ([`key`]), and a button closes it. Returns whether it
/// took the message.
pub fn bitmap_input(msg: u32, wp: WPARAM, lp: LPARAM) -> bool {
    if !showing_bitmap() {
        return false;
    }
    match msg {
        WM_KEYDOWN | WM_SYSKEYDOWN | WM_KEYUP | WM_SYSKEYUP => key(msg, wp, lp),
        WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN => close_bitmap(),
        _ => false,
    }
}

fn paint_bitmap(hwnd: HWND) {
    let mut ps = PAINTSTRUCT::default();
    // SAFETY: `ps` is a local; EndPaint is called on every path.
    let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
    BITMAP.with(|b| {
        let mut b = b.borrow_mut();
        let Some(b) = b.as_mut().filter(|b| b.hwnd == hwnd) else { return };
        let r = ps.rcPaint;
        let (view, background) = (b.view, b.background);
        let gdi = &mut b.gdi;
        // Bare gives no marks, so no handle is drawn in its colour.
        let colors = ViewColors { workspace: background, canvas_handles: background };
        ui::with_editor(|ed, _| {
            gdi.draw(hdc, &Bare(ed), &view, Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top), colors);
        });
    });
    // SAFETY: pairs the BeginPaint above.
    let _ = unsafe { EndPaint(hwnd, &ps) };
}

extern "system" fn bitmap_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => paint_bitmap(hwnd),
        WM_ERASEBKGND => return LRESULT(1),
        WM_KEYDOWN | WM_SYSKEYDOWN | WM_KEYUP | WM_SYSKEYUP => {
            key(msg, wp, lp);
        }
        WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
            bitmap_wheel(wp, lp, msg == WM_MOUSEHWHEEL);
        }
        WM_SETCURSOR if with_bitmap(|b| b.space || b.pan.is_some()) == Some(true) => {
            ui::pan_cursor();
            return LRESULT(1);
        }
        WM_MBUTTONDOWN => pan_start(hwnd, client_point(lp)),
        WM_LBUTTONDOWN if with_bitmap(|b| b.space) == Some(true) => pan_start(hwnd, client_point(lp)),
        WM_MOUSEMOVE => {
            let (x, y) = client_point(lp);
            let step = with_bitmap(|b| {
                let ((lx, ly), _) = b.pan?;
                b.pan = Some(((x, y), true));
                Some((lx - x, ly - y))
            })
            .flatten();
            if let Some((dx, dy)) = step {
                scroll(dx, dy);
            }
        }
        // A press closes it when the button comes up, so the release
        // does not reach the canvas under it.
        WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_XBUTTONDOWN => {
            // SAFETY: our own window.
            unsafe { SetCapture(hwnd) };
        }
        WM_LBUTTONUP | WM_MBUTTONUP if with_bitmap(|b| b.pan.is_some()) == Some(true) => {
            let moved = with_bitmap(|b| b.pan.is_some_and(|(_, m)| m)) == Some(true);
            // SAFETY: a query with no arguments.
            if unsafe { GetCapture() } == hwnd {
                // SAFETY: no arguments; the pan is still set, so the
                // WM_CAPTURECHANGED it sends ends the pan and closes
                // nothing.
                let _ = unsafe { ReleaseCapture() };
            }
            with_bitmap(|b| b.pan = None);
            if !moved {
                close_bitmap();
            }
        }
        WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP | WM_XBUTTONUP => {
            // SAFETY: no arguments; the WM_CAPTURECHANGED it sends closes
            // the view, as does the call after it when it was not held.
            let _ = unsafe { ReleaseCapture() };
            close_bitmap();
        }
        WM_CAPTURECHANGED => {
            // Losing the mouse mid-pan ends the pan; otherwise a press's
            // capture ending closes the view.
            if with_bitmap(|b| b.pan.take().is_some()) != Some(true) {
                close_bitmap();
            }
        }
        // The Windows key and Alt+Tab leave it open, under whatever comes
        // forward. Closing it here destroys the window while Windows is
        // moving the activation away from it, and the main window's
        // shortcuts may then stay dead. Space's release goes to the
        // window that has the focus.
        WM_ACTIVATE if u32::from(wp.0 as u16) == WA_INACTIVE => {
            with_bitmap(|b| b.space = false);
        }
        // SAFETY: the default handler, with the message as received.
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bitmap_sits_in_the_middle_at_100_percent() {
        let v = bitmap_view(300, 200, 1920, 1080);
        assert_eq!(v.zoom_pct, 100);
        assert_eq!(v.origin(), ((1920 - 300) / 2, (1080 - 200) / 2));
        // Larger than the screen: its middle shows, cut evenly.
        let v = bitmap_view(4000, 1080, 1920, 1080);
        assert_eq!(v.origin(), (-(4000 - 1920) / 2, 0));
        assert_eq!(v.screen_to_image(960, 540), (2000, 540));
    }
}
