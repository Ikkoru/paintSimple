//! The UI thread: windows, layout and input.
//!
//! Window tree: `paintSimple.Main` (the frame; it draws the chrome itself)
//! holds `paintSimple.CanvasArea` (owns the scroll bars), which holds
//! `paintSimple.View` (the canvas). The view is a window of its own
//! because a flip-model swap chain replaces all GDI drawing in its
//! window's client area.
//!
//! Mouse and keyboard input goes to the editor (`paint_core::Editor`),
//! which holds every tool's behaviour; [`apply`] carries out the
//! `Response` each event returns. Menu items and shortcuts end in
//! [`run_command`]; the modules behind the menus (`files`, `clipboard`,
//! `dialogs`, `integration`) reach the app through the `pub(crate)`
//! functions here.
//!
//! State lives in a thread-local `App`. A handler borrows it only for
//! work that sends no window messages: calls that do (`SetWindowPos`,
//! `SetScrollInfo`, `SetCapture`, `ReleaseCapture`, `UpdateWindow`) run
//! between borrows, since their messages re-enter the handlers.

use std::cell::{Cell, RefCell};
use std::sync::mpsc::Sender;
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use paint_core::editor::{ColorSlot, Colors, Cursor, FlipRotate, MARK_MARGIN};
use paint_core::{Button, Editor, Key, Mods, Pointer, Rect, Response, ToolId, Turn, View};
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
    GetKeyState, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VIRTUAL_KEY, VK_ADD, VK_BACK,
    VK_CONTROL, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_INSERT, VK_LEFT, VK_MENU, VK_OEM_MINUS, VK_OEM_PLUS,
    VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SUBTRACT, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DispatchMessageW, GetClientRect,
    GetMessageW, GetScrollInfo, HTCLIENT, IDC_APPSTARTING, IDC_ARROW, IDC_CROSS, KillTimer, LoadCursorW, MSG,
    PostMessageW, PostQuitMessage, RegisterClassExW, SB_BOTTOM, SB_HORZ, SB_LINEDOWN, SB_LINEUP, SB_PAGEDOWN,
    SB_PAGEUP, SB_THUMBPOSITION, SB_THUMBTRACK, SB_TOP, SB_VERT, SCROLLBAR_CONSTANTS, SCROLLINFO, SIF_ALL, SIF_PAGE,
    SIF_POS, SIF_RANGE, SPI_GETWHEELSCROLLCHARS, SPI_GETWHEELSCROLLLINES, SW_SHOW, SW_SHOWMAXIMIZED, SW_SHOWNOACTIVATE,
    SWP_NOACTIVATE, SWP_NOCOPYBITS, SWP_NOZORDER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetCursor, SetTimer,
    SetWindowPos, ShowWindow, SystemParametersInfoW, TranslateMessage, WINDOW_EX_STYLE, WM_APP, WM_CAPTURECHANGED,
    WM_CHAR, WM_CLOSE, WM_COPYDATA, WM_DESTROY, WM_DPICHANGED, WM_DROPFILES, WM_ERASEBKGND, WM_HSCROLL, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_RBUTTONDOWN, WM_RBUTTONUP,
    WM_SETCURSOR, WM_SIZE, WM_SYSCHAR, WM_SYSKEYDOWN, WM_TIMER, WM_VSCROLL, WNDCLASSEXW, WS_CHILD, WS_CLIPCHILDREN,
    WS_EX_ACCEPTFILES, WS_EX_TOPMOST, WS_HSCROLL, WS_OVERLAPPEDWINDOW, WS_VISIBLE, WS_VSCROLL,
};
use windows::core::BOOL;
use windows::core::{PCWSTR, w};

use crate::args::{Args, Presenter};
use crate::chrome::{self, Backbuffer, Chooser, Hit, Layout};
use crate::commands::{self, Command, KeyMods};
use crate::cursor;
use crate::flip::Target;
use crate::gdi::GdiPresenter;
use crate::shared::{CLASSIC_LIGHT, PresentMode, Shared, Theme, ThemeId};
use crate::timing;
use crate::{clipboard, dialogs, files, integration, jobs};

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

// Key-state bits of a mouse message's wParam.
const MK_LBUTTON: usize = 0x0001;
const MK_SHIFT: usize = 0x0004;
const MK_CONTROL: usize = 0x0008;
/// Pixels per wheel "line", at 100%.
const WHEEL_LINE: i32 = 32;
/// Pixels per scroll-bar arrow click, at 100%.
const ARROW_STEP: i32 = 16;
/// The view's timer for [`paint_core::Editor::tick`].
const TICK_TIMER: usize = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Flip {
    /// `--presenter gdi`: no GPU device.
    Off,
    /// The render thread is still creating the device or swap chain.
    Pending,
    Active,
    Failed(i32),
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
    /// The image pixel under the pointer, while it is over the image.
    cursor: Option<(i32, i32)>,
    /// The pointer is over the view: the status bar shows the tool's
    /// description instead of the presenter's state.
    over_view: bool,
    tracking_leave: bool,
    /// The tool button (`chrome::TOOLS` for Zoom To Window) under the
    /// pointer: the status bar shows what it does.
    hover_button: Option<usize>,
    tracking_main_leave: bool,
    /// A press in the options box is held: moving over other items
    /// chooses them, as jspaint's choosers let the pointer glide.
    option_glide: bool,
    /// What the status bar last showed, to repaint it only on change.
    shown_status: chrome::State,
    /// The clock of `Pointer::time` and `Editor::tick`.
    start: Instant,
    /// The first half of a character typed as a UTF-16 surrogate pair.
    high_surrogate: Option<u16>,
    zoom_acc: i32,
    scroll_acc: (i32, i32),
    gdi_frames: u32,
    syncing_scrollbars: bool,
    /// View > Tool Box, Color Box, Status Bar and Text Toolbar.
    parts: Parts,
}

/// Which parts of the window View shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Parts {
    pub tool_box: bool,
    pub color_box: bool,
    pub status_bar: bool,
    pub text_toolbar: bool,
    pub thumbnail: bool,
    pub fullscreen: bool,
}

impl Default for Parts {
    fn default() -> Self {
        Self {
            tool_box: true,
            color_box: true,
            status_bar: true,
            // Shown while a text box is open, as in Paint and jspaint.
            text_toolbar: true,
            thumbnail: false,
            fullscreen: false,
        }
    }
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    /// `--noactivate` and `--topmost`, for windows opened later.
    static WINDOW_FLAGS: Cell<(bool, bool)> = const { Cell::new((false, false)) };
}

/// The shared state, for reads that must work while the app state is
/// borrowed (the theme, from a frame repaint inside a window call).
static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();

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

fn key_down(vk: VIRTUAL_KEY) -> bool {
    // SAFETY: reads this thread's keyboard state; no side effects.
    unsafe { GetKeyState(vk.0 as i32) < 0 }
}

/// Shows `c` as the pointer: jspaint's cursors at the UI scale (see
/// `cursor`). Called over the view or while it has the capture, where no
/// `WM_SETCURSOR` arrives.
fn set_cursor(c: Cursor) {
    cursor::show(c);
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
        self.view.ui_scale = self.scale;
        cursor::set_scale(self.scale);
    }

    /// Hands the view to the render thread and repaints whatever shows it.
    fn view_changed(&mut self) {
        *self.shared.view.lock().unwrap() = self.view;
        self.shared.wake.set();
        if self.gdi_draws() {
            invalidate(self.view_hwnd, None);
        }
        self.invalidate_status();
        // Only queues a repaint: the thumbnail reads the view when it
        // paints, outside this borrow.
        crate::toolwin::view_moved();
    }

    fn invalidate_status(&self) {
        invalidate(self.main, Some(&self.layout.status));
    }

    /// The pointer at view-client pixel `(x, y)`, with the modifier keys
    /// of a mouse message's `wp`.
    fn pointer(&self, x: i32, y: i32, wp: WPARAM) -> Pointer {
        let mods = Mods { shift: wp.0 & MK_SHIFT != 0, ctrl: wp.0 & MK_CONTROL != 0, alt: key_down(VK_MENU) };
        Pointer::at(&self.view, x, y, mods, self.start.elapsed())
    }

    /// Queues the repaints, timer and status a response asks for; returns
    /// whether the view should be painted at once.
    fn show(&mut self, r: &Response) -> bool {
        if let Some(t) = r.tick {
            // SAFETY: a timer on our own window; it posts WM_TIMER.
            unsafe { SetTimer(Some(self.view_hwnd), TICK_TIMER, (t.as_millis() as u32).max(1), None) };
        }
        if r.capture == Some(false) {
            // SAFETY: our own window's timer; failing when none is set is
            // harmless.
            let _ = unsafe { KillTimer(Some(self.view_hwnd), TICK_TIMER) };
        }
        if r.chrome {
            invalidate(self.main, Some(&self.layout.toolbox));
            invalidate(self.main, Some(&self.layout.colorbox));
        }
        self.refresh_status();
        let all = r.redraw_all || r.view_changed;
        if !all && r.dirty.is_none() {
            return false;
        }
        if !self.gdi_draws() {
            self.shared.wake.set();
            return false;
        }
        let rect = match r.dirty {
            Some(d) if !all => {
                // Marks reach past the image rectangle they belong to.
                let m = MARK_MARGIN * self.scale;
                let s = self.view.image_rect_on_screen(d);
                Some(RECT { left: s.x - m, top: s.y - m, right: s.right() + m, bottom: s.bottom() + m })
            }
            _ => None,
        };
        invalidate(self.view_hwnd, rect.as_ref());
        true
    }

    /// Repaints the status bar if what it shows changed.
    fn refresh_status(&mut self) {
        let st = self.chrome_state();
        if st != self.shown_status {
            self.shown_status = st;
            self.invalidate_status();
        }
    }

    fn chrome_state(&self) -> chrome::State {
        let ed = self.shared.editor.lock().unwrap();
        let message = if let Some(m) = files::busy_message() {
            m
        } else if let Some(i) = self.hover_button {
            ToolId::ALL.get(i).map_or(chrome::FIT_DESCRIPTION, |t| t.description()).to_string()
        } else if self.over_view {
            ed.status().to_string()
        } else {
            match self.flip {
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
            }
        };
        let position = match self.cursor {
            Some((x, y)) if !ed.resizing_canvas() => format!("{x},{y}"),
            _ => String::new(),
        };
        let size = match ed.status_size() {
            Some((w, h)) => format!("{w}x{h}"),
            None => String::new(),
        };
        let zoom = format!("{}%", self.view.zoom_pct);
        let tool = ToolId::ALL.iter().position(|&t| t == ed.tool()).unwrap_or(0);
        let chooser = Chooser::for_tool(ed.tool(), ed.picked_color());
        let chosen = chooser.chosen(&ed.options(), self.view.zoom_pct);
        let c = ed.colors();
        chrome::State {
            tool,
            chooser,
            chosen,
            message,
            position,
            size,
            zoom,
            // A dithered black-and-white swatch shows as its colour at
            // the origin until the colour box draws patterns.
            primary: c.primary.color(),
            secondary: c.secondary.color(),
            palette: ed.palette_colors(),
        }
    }

    /// The chooser the options box shows.
    fn chooser(&self) -> Chooser {
        let ed = self.shared.editor.lock().unwrap();
        Chooser::for_tool(ed.tool(), ed.picked_color())
    }
}

/// Carries out what an editor event asked for. Runs outside `with_app`:
/// capture changes, scroll-bar updates and `UpdateWindow` send messages
/// that re-enter the handlers.
fn apply(r: Response) {
    if r.view_changed {
        // Undo, a crop or a canvas resize may have changed the image's
        // size.
        with_app(|a| {
            let ed = a.shared.editor.lock().unwrap();
            let (w, h) = (ed.doc().width() as i32, ed.doc().height() as i32);
            if (a.view.image_w, a.view.image_h) != (w, h) {
                a.view.image_w = w;
                a.view.image_h = h;
                a.view.clamp_scroll();
            }
        });
    }
    let Some((view_hwnd, paint_now)) = with_app(|a| (a.view_hwnd, a.show(&r))) else { return };
    if r.view_changed {
        sync_scrollbars();
        with_app(App::view_changed);
    }
    match r.capture {
        // SAFETY: our own window.
        Some(true) => unsafe {
            SetCapture(view_hwnd);
        },
        // SAFETY: no arguments; sends WM_CAPTURECHANGED, which finds no
        // press left to cancel.
        Some(false) => unsafe {
            let _ = ReleaseCapture();
        },
        None => {}
    }
    if paint_now {
        // A stroke shows at once rather than when the queue next idles.
        // SAFETY: our own window; WM_PAINT is handled between borrows.
        let _ = unsafe { UpdateWindow(view_hwnd) };
    }
    crate::toolwin::after_response(&r);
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

/// The app changed the zoom: scroll bars, repaint, and the editor's
/// magnifier and previews.
fn zoomed() {
    sync_scrollbars();
    with_app(App::view_changed);
    if let Some(r) = with_app(|a| a.shared.editor.lock().unwrap().view_zoomed(&a.view)) {
        apply(r);
    }
}

fn on_wheel(wp: WPARAM, lp: LPARAM, horizontal: bool) {
    let delta = hiword(wp.0) as i16 as i32;
    let keys = wp.0 & 0xFFFF;
    if keys & MK_CONTROL != 0 && !horizontal {
        let (sx, sy) = point_from(lp);
        let zoomed_now = with_app(|a| {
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
            a.view.zoom_at(View::ladder_step(a.view.zoom_pct, steps), pt.x, pt.y);
            true
        });
        if zoomed_now == Some(true) {
            zoomed();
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
        a.chrome_buf.reserve(c.right, c.bottom);
        chrome::paint(&mut a.chrome_buf, &a.layout, a.shared.theme(), a.font, a.font_h, &state, ps.rcPaint);
        a.chrome_buf.blit(hdc, ps.rcPaint);
        a.shown_status = state;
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
        let ed = a.shared.editor.lock().unwrap();
        a.gdi.draw(hdc, &*ed, &a.view, to_rect(ps.rcPaint), a.shared.theme().workspace);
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

/// What a click in the chrome leads to, once the app state is released.
enum Then {
    /// The view's zoom changed.
    Zoomed,
    Apply(Response),
}

/// Chooses item `i` of the options box's chooser, unless it is chosen
/// already. The magnifier's items zoom the view, as jspaint's
/// `set_magnification` does: about the view's top-left corner.
fn choose_option(a: &mut App, chooser: Chooser, i: usize) -> Option<Then> {
    let mut ed = a.shared.editor.lock().unwrap();
    if chooser.chosen(&ed.options(), a.view.zoom_pct) == Some(i) {
        return None;
    }
    if chooser == Chooser::Magnifier {
        a.view.zoom_at(chrome::MAGNIFIER_CHOICES[i], 0, 0);
        return Some(Then::Zoomed);
    }
    let o = chooser.choose(i, ed.options());
    Some(Then::Apply(ed.set_options(o)))
}

fn after_chrome(then: Option<Then>) {
    match then {
        Some(Then::Zoomed) => zoomed(),
        Some(Then::Apply(r)) => apply(r),
        None => {}
    }
}

fn on_chrome_click(x: i32, y: i32, right: bool, wp: WPARAM) {
    let ctrl = wp.0 & MK_CONTROL != 0;
    let then = with_app(|a| match a.layout.hit(x, y, a.chooser()) {
        Hit::Option(i) => {
            a.option_glide = !right;
            choose_option(a, a.chooser(), i)
        }
        Hit::Swatch(i) => {
            let mut ed = a.shared.editor.lock().unwrap();
            let button = if right { Button::Right } else { Button::Left };
            Some(Then::Apply(ed.pick_swatch(i, button, ctrl)))
        }
        Hit::Colors => {
            let mut ed = a.shared.editor.lock().unwrap();
            let c = ed.colors();
            Some(Then::Apply(ed.set_colors(Colors { primary: c.secondary, secondary: c.primary, ..c })))
        }
        Hit::Tool(i) => Some(Then::Apply(a.shared.editor.lock().unwrap().select_tool(ToolId::ALL[i]))),
        Hit::Fit => {
            fit(&mut a.view);
            Some(Then::Zoomed)
        }
        Hit::Nothing => None,
    })
    .flatten();
    after_chrome(then);
}

/// The pointer moved over the chrome: the status bar describes the tool
/// button under it, and a press held in the options box chooses what it
/// glides over.
fn on_chrome_move(hwnd: HWND, x: i32, y: i32, wp: WPARAM) {
    let then = with_app(|a| {
        if !a.tracking_main_leave {
            let mut tme = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            // SAFETY: `tme` is a local; the call only posts.
            a.tracking_main_leave = unsafe { TrackMouseEvent(&mut tme) }.is_ok();
        }
        a.option_glide &= wp.0 & MK_LBUTTON != 0;
        let chooser = a.chooser();
        let hit = a.layout.hit(x, y, chooser);
        a.hover_button = match hit {
            Hit::Tool(i) => Some(i),
            Hit::Fit => Some(chrome::TOOLS),
            _ => None,
        };
        a.refresh_status();
        match hit {
            Hit::Option(i) if a.option_glide => choose_option(a, chooser, i),
            _ => None,
        }
    })
    .flatten();
    after_chrome(then);
}

/// The pointer left the chrome, for the canvas or another window.
fn on_chrome_leave() {
    with_app(|a| {
        a.tracking_main_leave = false;
        a.hover_button = None;
        a.refresh_status();
    });
}

/// A key for the editor or one of jspaint's shortcuts (research/jspaint-map.md
/// section 2.3); returns whether it was used. `alt` is set for
/// WM_SYSKEYDOWN.
fn on_key(wp: WPARAM, alt: bool) -> bool {
    let vk = VIRTUAL_KEY(wp.0 as u16);
    let m = KeyMods { shift: key_down(VK_SHIFT), ctrl: key_down(VK_CONTROL), alt };
    // The floating selection and the text box take their keys first;
    // Shift+Del and Shift+Ins are Cut and Paste.
    let shortcut_first = m.ctrl || m.alt || (m.shift && (vk == VK_DELETE || vk == VK_INSERT));
    // While a file is read or written the picture must not change; the
    // shortcuts are gated in `run_command`.
    if !shortcut_first && !files::busy() {
        let r = with_app(|a| {
            let mut ed = a.shared.editor.lock().unwrap();
            let key = match vk {
                VK_ESCAPE => Key::Escape,
                VK_RETURN => Key::Enter,
                VK_DELETE => Key::Delete,
                VK_BACK => Key::Backspace,
                VK_LEFT => Key::Left,
                VK_RIGHT => Key::Right,
                VK_UP => Key::Up,
                VK_DOWN => Key::Down,
                VK_HOME => Key::Home,
                VK_END => Key::End,
                VK_ADD | VK_OEM_PLUS => Key::Plus,
                VK_SUBTRACT | VK_OEM_MINUS => Key::Minus,
                _ => return None,
            };
            let mods = Mods { shift: m.shift, ctrl: false, alt: false };
            ed.key(&mut a.view, key, mods)
        })
        .flatten();
        if let Some(r) = r {
            apply(r);
            return true;
        }
    }
    // Ctrl+A in a text box belongs to the text box, which has no text
    // selection: nothing happens.
    if m.ctrl && vk.0 == u16::from(b'A') && with_editor(|ed, _| ed.has_text_box()) == Some(true) {
        return true;
    }
    match commands::accelerator(vk.0, m) {
        Some(c) => {
            run_command(c);
            true
        }
        None => false,
    }
}

/// A typed UTF-16 unit, for the text tool. Control characters arrive as
/// keys instead (`on_key`).
fn on_char(unit: u16) {
    if files::busy() {
        return;
    }
    let r = with_app(|a| {
        let s = match unit {
            0xD800..=0xDBFF => {
                a.high_surrogate = Some(unit);
                return None;
            }
            0xDC00..=0xDFFF => {
                let hi = a.high_surrogate.take()?;
                String::from_utf16(&[hi, unit]).ok()?
            }
            u if u < 0x20 || u == 0x7F => return None,
            u => char::from_u32(u32::from(u))?.to_string(),
        };
        a.high_surrogate = None;
        Some(a.shared.editor.lock().unwrap().text_input(&s))
    })
    .flatten();
    if let Some(r) = r {
        apply(r);
    }
}

/// View > Zoom > Zoom To Window.
fn fit(v: &mut View) {
    v.zoom_pct = v.fit_zoom();
    v.scroll_x = 0;
    v.scroll_y = 0;
    v.clamp_scroll();
}

// ---- The app's internal API, for the modules behind the menus.

/// The main window, owner of dialogs and message boxes.
pub(crate) fn main_window() -> HWND {
    with_app(|a| a.main).unwrap_or_default()
}

/// The colours the windows draw in. Reads no app state, so it works
/// from any handler.
pub(crate) fn theme_colors() -> &'static Theme {
    SHARED.get().map_or(&CLASSIC_LIGHT, |s| s.theme())
}

/// `--noactivate`: windows open without taking the activation.
pub(crate) fn noactivate() -> bool {
    WINDOW_FLAGS.get().0
}

/// `--topmost`: windows open above others.
pub(crate) fn topmost() -> bool {
    WINDOW_FLAGS.get().1
}

/// Runs `f` on the editor and the view. It must send no window messages
/// (no dialogs, no `SetWindowPos`): see the module comment.
pub(crate) fn with_editor<R>(f: impl FnOnce(&mut Editor, &mut View) -> R) -> Option<R> {
    with_app(|a| {
        let mut ed = a.shared.editor.lock().unwrap();
        f(&mut ed, &mut a.view)
    })
}

/// Runs an editor call and carries out its response.
pub(crate) fn editor_do(f: impl FnOnce(&mut Editor, &mut View) -> Response) {
    if let Some(r) = with_editor(f) {
        apply(r);
    }
}

/// Zooms to `pct` about the view's top-left corner, as jspaint's
/// `set_magnification` does.
pub(crate) fn set_zoom(pct: u32) {
    with_app(|a| a.view.zoom_at(pct, 0, 0));
    zoomed();
}

/// The document was replaced (File > New, Open): 100%, unscrolled, and
/// the title names it.
pub(crate) fn document_replaced() {
    with_app(|a| {
        let ed = a.shared.editor.lock().unwrap();
        a.view.image_w = ed.doc().width() as i32;
        a.view.image_h = ed.doc().height() as i32;
        a.view.zoom_pct = 100;
        a.view.scroll_x = 0;
        a.view.scroll_y = 0;
        a.view.clamp_scroll();
    });
    zoomed();
    apply(Response { redraw_all: true, chrome: true, ..Default::default() });
    update_title();
}

/// Sets the main window's title from `files::title`.
pub(crate) fn update_title() {
    let main = main_window();
    let title = windows::core::HSTRING::from(files::title());
    // SAFETY: our own window; the string lives until the call returns.
    let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::SetWindowTextW(main, &title) };
}

/// Repaints the status bar if what it shows changed, as when a file
/// operation starts or ends.
pub(crate) fn refresh_status() {
    with_app(App::refresh_status);
}

/// Extras > Themes' choice.
pub(crate) fn theme() -> ThemeId {
    with_app(|a| a.shared.theme_id()).unwrap_or(ThemeId::ClassicLight)
}

/// What View shows.
pub(crate) fn parts() -> Parts {
    with_app(|a| a.parts).unwrap_or_default()
}

/// Shows or hides parts of the window and lays it out again.
pub(crate) fn set_parts(p: Parts) {
    with_app(|a| a.parts = p);
    layout();
    crate::toolwin::sync();
}

/// Extras > Themes: repaints the chrome and the canvas in the new theme.
pub(crate) fn set_theme(id: ThemeId) {
    let Some((main, view)) = with_app(|a| {
        a.shared.set_theme(id);
        a.shared.wake.set();
        (a.main, a.view_hwnd)
    }) else {
        return;
    };
    invalidate(main, None);
    invalidate(view, None);
    crate::frame::repaint(main);
    crate::panel::repaint_all();
    apply(Response { redraw_all: true, chrome: true, ..Default::default() });
}

/// Whether a menu item is greyed or checked.
#[expect(dead_code, reason = "the menu bar, dialogs and file flows call these as they are built")]
pub(crate) fn command_state(c: Command) -> commands::State {
    let on = |enabled: bool| commands::State { enabled, checked: false };
    let check = |checked: bool| commands::State { enabled: true, checked };
    let Some((has_sel, can_undo, can_redo, opaque, zoom, grid, parts, theme)) = with_app(|a| {
        let ed = a.shared.editor.lock().unwrap();
        (
            ed.has_selection(),
            ed.history().can_undo(),
            ed.history().can_redo(),
            ed.options().draw_opaque,
            a.view.zoom_pct,
            a.view.grid,
            a.parts,
            a.shared.theme_id(),
        )
    }) else {
        return commands::State::default();
    };
    if files::busy() && !files::allowed_while_busy(c) {
        return commands::State { enabled: false, checked: false };
    }
    match c {
        Command::Undo => on(can_undo),
        Command::Repeat => on(can_redo),
        Command::Cut | Command::Copy | Command::ClearSelection | Command::CopyTo => on(has_sel),
        Command::Paste => on(clipboard::can_paste()),
        Command::ToolBox => check(parts.tool_box),
        Command::ColorBox => check(parts.color_box),
        Command::StatusBar => check(parts.status_bar),
        Command::TextToolbar => check(parts.text_toolbar),
        Command::ShowThumbnail => check(parts.thumbnail),
        Command::Fullscreen => check(parts.fullscreen),
        // Paint shows the grid from 400%; the item is greyed below it.
        Command::ShowGrid => commands::State { enabled: zoom >= paint_core::view::GRID_MIN_ZOOM, checked: grid },
        Command::DrawOpaque => check(opaque),
        Command::Theme(t) => check(t == theme),
        Command::UninstallIntegration => on(integration::is_installed()),
        _ => on(true),
    }
}

/// Runs a menu command, from the menu bar, a shortcut or a button.
pub(crate) fn run_command(c: Command) {
    if files::busy() && !files::allowed_while_busy(c) {
        return;
    }
    let owner = main_window();
    match c {
        Command::New => files::new_document(),
        Command::Open => files::open(),
        Command::Save => {
            files::save();
        }
        Command::SaveAs => {
            files::save_as();
        }
        Command::Recent(i) => files::open_recent(i),
        Command::Exit => {
            files::exit();
        }
        Command::Undo => editor_do(|ed, _| ed.undo()),
        Command::Repeat => editor_do(|ed, _| ed.redo()),
        Command::History => dialogs::history(owner),
        Command::Cut => clipboard::cut(),
        Command::Copy => clipboard::copy(),
        Command::Paste => clipboard::paste(),
        Command::ClearSelection => editor_do(|ed, _| ed.clear_selection()),
        Command::SelectAll => editor_do(|ed, _| ed.select_all()),
        Command::CopyTo => files::copy_to(),
        Command::PasteFrom => files::paste_from(),
        Command::ToolBox => set_parts(Parts { tool_box: !parts().tool_box, ..parts() }),
        Command::ColorBox => set_parts(Parts { color_box: !parts().color_box, ..parts() }),
        Command::StatusBar => set_parts(Parts { status_bar: !parts().status_bar, ..parts() }),
        Command::TextToolbar => set_parts(Parts { text_toolbar: !parts().text_toolbar, ..parts() }),
        Command::ShowThumbnail => set_parts(Parts { thumbnail: !parts().thumbnail, ..parts() }),
        Command::Fullscreen => set_parts(Parts { fullscreen: !parts().fullscreen, ..parts() }),
        Command::ZoomNormal => set_zoom(100),
        Command::ZoomLarge => set_zoom(400),
        Command::ZoomToWindow => {
            with_app(|a| fit(&mut a.view));
            zoomed();
        }
        Command::ZoomCustom => {
            let current = with_app(|a| a.view.zoom_pct).unwrap_or(100);
            if let Some(p) = dialogs::custom_zoom(owner, current) {
                set_zoom(p);
            }
        }
        Command::ShowGrid => {
            with_app(|a| {
                a.view.grid = !a.view.grid;
                a.view_changed();
            });
        }
        Command::ViewBitmap => {}
        Command::FlipRotate => {
            if let Some(op) = dialogs::flip_rotate(owner) {
                editor_do(|ed, _| ed.flip_rotate(op));
            }
        }
        Command::StretchSkew => {
            if let Some(s) = dialogs::stretch_skew(owner) {
                editor_do(|ed, _| ed.stretch_skew(s));
            }
        }
        Command::InvertColors => editor_do(|ed, _| ed.invert_colors()),
        Command::Attributes => {
            let Some(current) = with_editor(|ed, _| ed.attributes()) else { return };
            if let Some(a) = dialogs::attributes(owner, current) {
                editor_do(|ed, _| ed.set_attributes(a));
                if with_editor(|ed, _| ed.needs_monochrome_conversion()) == Some(true) {
                    dialogs::black_and_white(owner);
                }
            }
        }
        Command::ClearImage => editor_do(|ed, _| ed.clear_image()),
        Command::DrawOpaque => editor_do(|ed, _| {
            let o = ed.options();
            ed.set_options(paint_core::editor::Options { draw_opaque: !o.draw_opaque, ..o })
        }),
        Command::EditColors => {
            let Some(initial) = with_editor(|ed, _| ed.colors().primary.color()) else { return };
            if let Some(c) = dialogs::edit_colors(owner, initial) {
                editor_do(|ed, _| ed.edit_color(ed.edited_swatch(), ColorSlot::Primary, c));
            }
        }
        Command::GetColors => files::get_colors(),
        Command::SaveColors => files::save_colors(),
        Command::Theme(t) => set_theme(t),
        Command::InstallIntegration => integration::install(owner),
        Command::UninstallIntegration => integration::uninstall(owner),
        Command::About => dialogs::about(owner),
        Command::RotateLeft => editor_do(|ed, _| ed.flip_rotate(FlipRotate::Rotate(Turn::Ccw90))),
        Command::RotateRight => editor_do(|ed, _| ed.flip_rotate(FlipRotate::Rotate(Turn::Cw90))),
    }
}

extern "system" fn main_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // The frame (caption, border, their buttons) is the program's own.
    if let Some(r) = crate::frame::handle(hwnd, msg, wp, lp) {
        return r;
    }
    match msg {
        WM_SIZE => layout(),
        WM_PAINT => paint_main(hwnd),
        WM_ERASEBKGND => return LRESULT(1),
        WM_LBUTTONDOWN | WM_RBUTTONDOWN => {
            let (x, y) = point_from(lp);
            on_chrome_click(x, y, msg == WM_RBUTTONDOWN, wp);
        }
        WM_LBUTTONUP => {
            with_app(|a| a.option_glide = false);
        }
        WM_MOUSEMOVE => {
            let (x, y) = point_from(lp);
            on_chrome_move(hwnd, x, y, wp);
        }
        WM_MOUSELEAVE => on_chrome_leave(),
        WM_KEYDOWN => {
            if !on_key(wp, false) {
                // SAFETY: the default handler, with the message as received.
                return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
            }
        }
        WM_CHAR => on_char(wp.0 as u16),
        // Alt+Backspace undoes, as in Windows edit controls and jspaint;
        // its WM_SYSCHAR is swallowed, or the default handler beeps.
        WM_SYSKEYDOWN if VIRTUAL_KEY(wp.0 as u16) == VK_BACK => {
            on_key(wp, true);
        }
        WM_SYSCHAR if wp.0 == 0x08 => {}
        WM_MOUSEWHEEL => on_wheel(wp, lp, false),
        WM_MOUSEHWHEEL => on_wheel(wp, lp, true),
        WM_DPICHANGED => on_dpi_changed(wp, lp),
        WM_APP_FLIP_READY => on_flip_done(None),
        WM_APP_FLIP_FAILED => on_flip_done(Some(wp.0 as u32 as i32)),
        WM_APP_STATUS => {
            with_app(|a| a.invalidate_status());
        }
        jobs::WM_APP_JOB_DONE => jobs::run_finished(),
        WM_TIMER if wp.0 == files::TIMER => files::on_timer(),
        // The close box, Alt+F4 and File > Exit: `files::exit` asks to save
        // and destroys the window itself.
        WM_CLOSE => {
            files::exit();
        }
        WM_DROPFILES => files::dropped(windows::Win32::UI::Shell::HDROP(wp.0 as *mut _)),
        WM_COPYDATA => return LRESULT(isize::from(files::test_command(lp))),
        WM_SETCURSOR if u32::from(loword(lp.0 as usize)) == HTCLIENT && files::busy() => {
            busy_cursor();
            return LRESULT(1);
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

/// A button pressed or released over the view (or anywhere while it has
/// the capture).
fn on_button(msg: u32, wp: WPARAM, lp: LPARAM) {
    let (x, y) = point_from(lp);
    let button = if msg == WM_LBUTTONDOWN || msg == WM_LBUTTONUP { Button::Left } else { Button::Right };
    let down = msg == WM_LBUTTONDOWN || msg == WM_RBUTTONDOWN;
    // While a file is read or written no stroke starts (`files`).
    if down && files::busy() {
        return;
    }
    let r = with_app(|a| {
        let p = a.pointer(x, y, wp);
        let mut ed = a.shared.editor.lock().unwrap();
        let r = if down { ed.pointer_down(&mut a.view, p, button) } else { ed.pointer_up(&mut a.view, p, button) };
        set_cursor(ed.cursor());
        r
    });
    if let Some(r) = r {
        apply(r);
    }
}

fn on_mouse_move(hwnd: HWND, wp: WPARAM, lp: LPARAM) {
    let (x, y) = point_from(lp);
    let r = with_app(|a| {
        let p = a.pointer(x, y, wp);
        a.over_view = true;
        let inside = p.x >= 0 && p.y >= 0 && p.x < a.view.image_w && p.y < a.view.image_h;
        a.cursor = inside.then_some((p.x, p.y));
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
        let mut ed = a.shared.editor.lock().unwrap();
        let r = ed.pointer_move(&mut a.view, p);
        if files::busy() {
            busy_cursor();
        } else {
            set_cursor(ed.cursor());
        }
        r
    });
    if let Some(r) = r {
        apply(r);
    }
}

extern "system" fn view_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => paint_view(hwnd),
        WM_ERASEBKGND => return LRESULT(1),
        WM_SETCURSOR if u32::from(loword(lp.0 as usize)) == HTCLIENT => {
            if files::busy() {
                busy_cursor();
            } else if with_app(|a| set_cursor(a.shared.editor.lock().unwrap().cursor())).is_none() {
                // SAFETY: the default handler, with the message as received.
                return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
            }
            return LRESULT(1);
        }
        WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONUP => on_button(msg, wp, lp),
        WM_MOUSEMOVE => on_mouse_move(hwnd, wp, lp),
        WM_MOUSELEAVE => {
            let r = with_app(|a| {
                a.tracking_leave = false;
                a.over_view = false;
                a.cursor = None;
                a.shared.editor.lock().unwrap().pointer_leave()
            });
            if let Some(r) = r {
                apply(r);
            }
        }
        WM_TIMER if wp.0 == TICK_TIMER => {
            let r = with_app(|a| {
                let r = a.shared.editor.lock().unwrap().tick(a.start.elapsed());
                if r.tick.is_none() {
                    // SAFETY: our own window's timer.
                    let _ = unsafe { KillTimer(Some(hwnd), TICK_TIMER) };
                }
                r
            });
            if let Some(r) = r {
                apply(r);
            }
        }
        WM_CAPTURECHANGED => {
            // Lost to another window, or released after a press ended
            // (then nothing is left to cancel).
            if let Some(mut r) = with_app(|a| a.shared.editor.lock().unwrap().cancel()) {
                r.capture = None;
                // SAFETY: our own window's timer.
                let _ = unsafe { KillTimer(Some(hwnd), TICK_TIMER) };
                apply(r);
            }
        }
        // SAFETY: the default handler, with the message as received; it
        // passes wheel messages up to the main window.
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
    LRESULT(0)
}

/// The arrow with an hourglass: the program works, and still takes the
/// input `files::allowed_while_busy` lets through.
fn busy_cursor() {
    // SAFETY: a shared system cursor, never freed.
    unsafe {
        if let Ok(c) = LoadCursorW(None, IDC_APPSTARTING) {
            SetCursor(Some(c));
        }
    }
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

pub fn run(shared: Arc<Shared>, args: Args, parts: Parts, hwnd_tx: Sender<Target>) {
    register(MAIN_CLASS, main_proc, false, true);
    register(AREA_CLASS, area_proc, false, false);
    register(VIEW_CLASS, view_proc, true, false);

    // `--pos`, else where the window was when the program last closed.
    let saved = if args.pos.is_none() { files::placement() } else { None };
    let (x, y, w, h) = args.pos.or(saved.map(|p| (p.x, p.y, p.w, p.h))).unwrap_or((
        CW_USEDEFAULT,
        CW_USEDEFAULT,
        CW_USEDEFAULT,
        CW_USEDEFAULT,
    ));
    let maximized = saved.is_some_and(|p| p.maximized);
    // Files dropped on the window, or on its children, come to it as
    // WM_DROPFILES.
    let mut ex = WS_EX_ACCEPTFILES;
    if args.topmost {
        ex |= WS_EX_TOPMOST;
    }
    let title = windows::core::HSTRING::from(files::title());
    // SAFETY: registered classes and static strings; the app state does
    // not exist yet, so messages sent during creation take the default
    // paths.
    let (main, area, view_hwnd) = unsafe {
        let hinst = GetModuleHandleW(None).expect("module handle");
        let main = CreateWindowExW(
            ex,
            MAIN_CLASS,
            &title,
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
    WINDOW_FLAGS.set((noactivate, args.topmost));
    let _ = SHARED.set(shared.clone());
    crate::frame::init(main);
    if !args.transitions {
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
        cursor: None,
        over_view: false,
        tracking_leave: false,
        hover_button: None,
        tracking_main_leave: false,
        option_glide: false,
        shown_status: chrome::State::default(),
        start: Instant::now(),
        high_surrogate: None,
        zoom_acc: 0,
        scroll_acc: (0, 0),
        gdi_frames: 0,
        syncing_scrollbars: false,
        parts,
    };
    APP.with(|cell| *cell.borrow_mut() = Some(app));
    with_app(|a| {
        a.scale = scale_for(dpi);
        a.view.set_pad(4 * a.scale);
        a.view.ui_scale = a.scale;
        cursor::set_scale(a.scale);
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
        let show = match (noactivate, maximized) {
            (true, _) => SW_SHOWNOACTIVATE,
            (false, true) => SW_SHOWMAXIMIZED,
            (false, false) => SW_SHOW,
        };
        let _ = ShowWindow(main, show);
        timing::mark("shown");
        let _ = UpdateWindow(main);
        let _ = UpdateWindow(view_hwnd);
    }
    files::window_started(main);

    let mut msg = MSG::default();
    // SAFETY: the standard loop; `msg` is a local.
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    APP.with(|cell| cell.borrow_mut().take());
    cursor::free_all();
}
