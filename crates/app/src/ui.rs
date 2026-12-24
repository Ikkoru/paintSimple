//! The UI thread: windows, layout and input.
//!
//! Window tree: `paintSimple.Main` (the frame; it draws the chrome and
//! the menu bar itself) holds `paintSimple.CanvasArea` (it draws the
//! scroll bars), which holds `paintSimple.View` (the canvas), sized to
//! the room between the bars. The view is a window of its own because a
//! flip-model swap chain replaces all GDI drawing in its window's client
//! area. Open menus are popup windows of `menu`.
//!
//! Mouse and keyboard input goes to the menus first while they are
//! active, then to the editor (`paint_core::Editor`), which holds every
//! tool's behaviour; [`apply`] carries out the `Response` each event
//! returns. Menu items and shortcuts end in [`run_command`]; the modules
//! behind the menus (`files`, `clipboard`, `dialogs`, `integration`)
//! reach the app through the `pub(crate)` functions here.
//!
//! State lives in a thread-local `App`. A handler borrows it only for
//! work that sends no window messages: calls that do (`SetWindowPos`,
//! `SetCapture`, `ReleaseCapture`, `UpdateWindow`, anything in `menu`
//! that opens or closes a menu) run between borrows, since their messages
//! re-enter the handlers.

use std::cell::{Cell, RefCell};
use std::sync::atomic::Ordering;
use std::sync::mpsc::Sender;
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use paint_core::editor::{ColorSlot, Colors, Cursor, FlipRotate, MARK_MARGIN, Swatch};
use paint_core::{Button, Editor, Key, Mods, Pointer, Rect, Response, ToolId, Turn, View};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontIndirectW, DeleteObject, EndPaint, GetDC, GetMonitorInfoW, GetTextMetricsW, HFONT,
    InvalidateRect, LOGFONTW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MapWindowPoints, MonitorFromPoint,
    NONANTIALIASED_QUALITY, PAINTSTRUCT, ReleaseDC, ScreenToClient, SelectObject, TEXTMETRICW, UpdateWindow,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, GetDoubleClickTime, GetKeyState, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT,
    TrackMouseEvent, VIRTUAL_KEY, VK_ADD, VK_BACK, VK_CONTROL, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME,
    VK_INSERT, VK_LEFT, VK_MENU, VK_OEM_MINUS, VK_OEM_PLUS, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_SUBTRACT,
    VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DispatchMessageW, GetClientRect,
    GetMessageW, HTCLIENT, IDC_APPSTARTING, IDC_ARROW, IDC_CROSS, IDC_SIZEALL, KillTimer, LoadCursorW, MSG,
    PostMessageW, PostQuitMessage, RegisterClassExW, SC_KEYMENU, SPI_GETWHEELSCROLLCHARS, SPI_GETWHEELSCROLLLINES,
    SW_SHOW, SW_SHOWMAXIMIZED, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOCOPYBITS, SWP_NOZORDER,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetCursor, SetTimer, SetWindowPos, ShowWindow, SystemParametersInfoW,
    TranslateMessage, WINDOW_EX_STYLE, WM_ACTIVATEAPP, WM_APP, WM_CANCELMODE, WM_CAPTURECHANGED, WM_CHAR, WM_CLOSE,
    WM_COPYDATA, WM_DESTROY, WM_DPICHANGED, WM_DROPFILES, WM_ERASEBKGND, WM_IME_ENDCOMPOSITION,
    WM_IME_STARTCOMPOSITION, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP,
    WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETCURSOR, WM_SIZE,
    WM_SYSCHAR, WM_SYSCOMMAND, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_TIMER, WNDCLASSEXW, WS_CHILD, WS_CLIPCHILDREN,
    WS_EX_ACCEPTFILES, WS_EX_TOPMOST, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
};
use windows::core::BOOL;
use windows::core::{PCWSTR, w};

use crate::args::{Args, Presenter};
use crate::chrome::{self, Backbuffer, Chooser, Hit, Layout, Painter};
use crate::commands::{self, Command, KeyMods};
use crate::cursor;
use crate::flip::Target;
use crate::gdi::GdiPresenter;
use crate::scrollbar::{self, Axis, ScrollBars};
use crate::shared::{CLASSIC_LIGHT, Shared, Theme, ThemeId};
use crate::timing;
use crate::{clipboard, dialogs, files, ime, integration, jobs, menu, screen};

/// From the render thread: the swap chain has presented its first frame.
pub const WM_APP_FLIP_READY: u32 = WM_APP + 1;
/// From the render thread: the swap chain could not be made or failed;
/// wParam is the HRESULT.
pub const WM_APP_FLIP_FAILED: u32 = WM_APP + 2;

const MAIN_CLASS: PCWSTR = w!("paintSimple.Main");
const AREA_CLASS: PCWSTR = w!("paintSimple.CanvasArea");
const VIEW_CLASS: PCWSTR = w!("paintSimple.View");

// Key-state bits of a mouse message's wParam.
const MK_LBUTTON: usize = 0x0001;
const MK_SHIFT: usize = 0x0004;
const MK_CONTROL: usize = 0x0008;
/// Pixels per wheel "line", at 100%.
const WHEEL_LINE: i32 = 32;
/// The view's timer for [`paint_core::Editor::tick`].
const TICK_TIMER: usize = 1;
/// The canvas area's timer for a held scroll-bar arrow or track.
const SCROLL_TIMER: usize = 2;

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
    /// The pointer is over the view: the status bar shows the editor's
    /// status text (the tool's description by default); off it, none.
    over_view: bool,
    tracking_leave: bool,
    /// The tool button (`chrome::TOOLS` for Zoom To Window) under the
    /// pointer: the status bar shows what it does.
    hover_button: Option<usize>,
    tracking_main_leave: bool,
    /// A press in the options box is held: moving over other items
    /// chooses them, as jspaint's choosers let the pointer glide.
    option_glide: bool,
    /// A press on opacity slider `k` is held, the main window holding the
    /// capture: the pointer sets the alpha wherever it moves.
    alpha_drag: Option<usize>,
    /// The opacity slider under the pointer or held: the status bar shows
    /// its colour's opacity.
    hover_alpha: Option<usize>,
    /// What the status bar last showed, to repaint it only on change.
    shown_status: chrome::State,
    /// The clock of `Pointer::time` and `Editor::tick`.
    start: Instant,
    /// The first half of a character typed as a UTF-16 surrogate pair.
    high_surrogate: Option<u16>,
    zoom_acc: i32,
    scroll_acc: (i32, i32),
    gdi_frames: u32,
    /// The canvas area's scroll bars and the buffer they are drawn in.
    scroll: ScrollBars,
    area_buf: Backbuffer,
    /// While the menus are active, what the status bar shows instead.
    menu_status: Option<&'static str>,
    /// What the View menu shows: the boxes, the status bar, the tool
    /// windows and fullscreen.
    parts: Parts,
    /// A pan is held: the view moves with the pointer (`pan_start`).
    pan: Option<Pan>,
    /// Space is held with no text box open: a left press pans.
    space_held: bool,
    /// The main window has its input method: a text box is open.
    ime_allowed: bool,
    /// An input method is composing in the main window.
    composing: bool,
}

/// A held pan: the pointer's last position in the view, and the release
/// that ends it (the middle button's, or the left's for Space+drag).
#[derive(Clone, Copy)]
struct Pan {
    last: (i32, i32),
    up: u32,
}

/// Which parts of the window View shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Parts {
    pub tool_box: bool,
    pub color_box: bool,
    /// View > Color Box in Tool Box: the colour box stands at the foot of
    /// the tool box's column, a quarter turn anticlockwise, instead of
    /// across the window's foot. Kept while the colour box is hidden.
    pub color_box_in_tool_box: bool,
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
            // Chosen for the main screen at the first start
            // (`color_box_in_tool_box_fits`).
            color_box_in_tool_box: false,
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
    /// A history compression job is on a worker (`compress_history`).
    static COMPRESSING: Cell<bool> = const { Cell::new(false) };
    /// The last press on a swatch: its index, whether it was the right
    /// button, and when (`swatch_double_click`).
    static LAST_SWATCH: Cell<Option<(usize, bool, Instant)>> = const { Cell::new(None) };
}

/// The most uncompressed bytes one history compression job takes, so a
/// job's result comes back while the user is still drawing.
const COMPRESS_JOB_BYTES: usize = 64 << 20;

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

/// The main screen's height, in pixels at 100% (its pixels over the UI
/// scale), from which View > Color Box in Tool Box starts on when no
/// settings say otherwise.
pub const COLOR_BOX_IN_TOOL_BOX_SCREEN_H: i32 = 850;

/// Whether View > Color Box in Tool Box starts on, at a first start:
/// whether the main screen is at least [`COLOR_BOX_IN_TOOL_BOX_SCREEN_H`]
/// tall at its UI scale.
pub(crate) fn color_box_in_tool_box_default() -> bool {
    let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: queries with no side effects; `mi` is a local of the size
    // its cbSize says.
    let (ok, dpi) = unsafe {
        let ok = GetMonitorInfoW(MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY), &mut mi).as_bool();
        (ok, GetDpiForSystem())
    };
    let h = mi.rcMonitor.bottom - mi.rcMonitor.top;
    ok && h / scale_for(dpi) >= COLOR_BOX_IN_TOOL_BOX_SCREEN_H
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

/// Shows `c` as the pointer: the tools' cursors at the UI scale (see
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

    /// Sets the UI scale and font for `dpi`. The menus must be closed
    /// ([`menu::cancel`]): their sizes change.
    fn set_dpi(&mut self, dpi: u32) {
        self.scale = scale_for(dpi);
        let old = self.font;
        (self.font, self.font_h) = make_font(dpi);
        // The menus select the new font into their DC before the old one
        // is deleted.
        menu::set_font(self.font, self.font_h, self.scale);
        // SAFETY: the old font is no longer selected anywhere: the chrome
        // selects it only during a paint.
        let _ = unsafe { DeleteObject(old.into()) };
        self.view.set_pad(4 * self.scale);
        self.view.ui_scale = self.scale;
        cursor::set_scale(self.scale);
    }

    /// Hands the view to the render thread and repaints whatever shows
    /// it, the scroll bars included.
    fn view_changed(&mut self) {
        *self.shared.view.lock().unwrap() = self.view;
        self.shared.wake.set();
        if self.gdi_draws() {
            invalidate(self.view_hwnd, None);
        }
        // The view window covers the rest of the area, which clips it.
        invalidate(self.area, None);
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
        // The highlighted menu item's description, as the user is
        // reading the menu, comes before the busy file operation's.
        let message = if let Some(m) = self.menu_status {
            m.to_string()
        } else if let Some(m) = files::busy_message() {
            m
        } else if let Some(i) = self.hover_button {
            match i {
                chrome::TOOLS => chrome::FIT_DESCRIPTION,
                chrome::NORMAL_SIZE => chrome::NORMAL_SIZE_DESCRIPTION,
                _ => ToolId::ALL[i].description(),
            }
            .to_string()
        } else if let Some(k) = self.hover_alpha {
            let c = ed.colors();
            let (button, sw) = if k == 0 { ("left", c.primary) } else { ("right", c.secondary) };
            format!("Opacity of {button} mouse button's color: {}%", (u32::from(sw.alpha()) * 100 + 127) / 255)
        } else if self.over_view {
            ed.status().to_string()
        } else {
            // Paint 98's idle text sends the reader to the Help menu,
            // which this program does not have. The presenter and its
            // present mode go to `--timing-log`.
            String::new()
        };
        let under = self.cursor.filter(|_| !ed.resizing_canvas());
        let position = under.map_or(String::new(), |(x, y)| format!("{x},{y}"));
        let color = under.and_then(|(x, y)| ed.doc().get(x, y)).map_or(String::new(), chrome::hex);
        let size = {
            let (w, h) = ed.shown_size();
            format!("{w}x{h}")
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
            color,
            size,
            zoom,
            primary: c.primary,
            secondary: c.secondary,
            palette: ed.palette().to_vec(),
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
    sync_ime();
    compress_history();
}

/// Gives the main window its input method while a text box is open, and
/// keeps a composition under way at the caret.
fn sync_ime() {
    let changed = with_app(|a| {
        let open = a.shared.editor.lock().unwrap().has_text_box();
        (std::mem::replace(&mut a.ime_allowed, open) != open).then_some((a.main, open))
    })
    .flatten();
    if let Some((main, open)) = changed {
        ime::allow(main, open);
    }
    place_ime();
}

/// Puts the text an input method is still composing into the text box.
/// Called before anything that may close the box or move its caret: a
/// click, a command, a dropped picture. The text would be lost with the
/// box otherwise.
pub(crate) fn finish_composition() {
    let Some(main) = with_app(|a| a.composing.then_some(a.main)).flatten() else { return };
    let text = ime::take(main);
    if !text.is_empty() {
        editor_do(|ed, _| ed.text_input(&text));
    }
}

/// Puts the composition window at the text box's caret, if an input
/// method is composing: in the text's font as large as it shows, but
/// readable where a low zoom makes the text tiny.
fn place_ime() {
    let Some((main, view, spot, font)) = with_app(|a| {
        if !a.composing {
            return None;
        }
        let ed = a.shared.editor.lock().unwrap();
        let (caret, text_box) = ed.text_caret()?;
        let font = ed.font();
        let spot = ime::Spot::new(
            a.view.image_rect_on_screen(caret),
            a.view.image_rect_on_screen(text_box),
            (a.view.viewport_w, a.view.viewport_h),
            font.vertical,
        );
        let height = (font.size_px() as i64 * i64::from(a.view.zoom_pct) / 100) as i32;
        let font = crate::text::composition_font(font, height.max(8 * a.scale));
        Some((a.main, a.view_hwnd, spot, font))
    })
    .flatten() else {
        return;
    };
    let mut origin = [POINT::default()];
    // SAFETY: windows of ours, and a local.
    unsafe { MapWindowPoints(Some(view), Some(main), &mut origin) };
    ime::place(main, &spot.offset(origin[0].x, origin[0].y), &font);
}

/// Hands the history's uncompressed deltas to a worker, one job at a
/// time, so past steps are held as LZ4 blocks rather than raw pixels
/// (`History::take_compress_job`). Each finished job starts the next.
fn compress_history() {
    if COMPRESSING.get() {
        return;
    }
    let Some(shared) = SHARED.get().cloned() else { return };
    let Some(job) = shared.editor.lock().unwrap().history_mut().take_compress_job(COMPRESS_JOB_BYTES) else {
        return;
    };
    COMPRESSING.set(true);
    jobs::spawn(
        jobs::Com::No,
        move || job.run(),
        move |done| {
            COMPRESSING.set(false);
            shared.editor.lock().unwrap().history_mut().finish_compress_job(done);
            compress_history();
        },
    );
}

/// Lays out the chrome and moves the canvas area into it.
fn layout() {
    let Some((area, r)) = with_app(|a| {
        let mut c = RECT::default();
        // SAFETY: `c` is a local; a failure leaves it empty.
        let _ = unsafe { GetClientRect(a.main, &mut c) };
        a.layout = Layout::new(c.right, c.bottom, a.scale, menu::bar_h(), &a.parts);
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
    with_app(|a| {
        let mut c = RECT::default();
        // SAFETY: `c` is a local; a failure leaves it empty.
        let _ = unsafe { GetClientRect(a.area, &mut c) };
        (a.scroll.area_w, a.scroll.area_h) = (c.right, c.bottom);
    });
    sync_scrollbars();
    with_app(App::view_changed);
    place_ime();
}

/// Shows the scroll bars the content needs and sizes the view window to
/// the room between them. The content's size does not depend on the
/// viewport, so one pass settles both bars.
fn sync_scrollbars() {
    let Some((view, w, h)) = with_app(|a| {
        let (w, h) = a.scroll.fit(a.view.content_w(), a.view.content_h(), a.scale);
        a.view.set_viewport(w, h);
        invalidate(a.area, None);
        (a.view_hwnd, w, h)
    }) else {
        return;
    };
    // SAFETY: a child window of ours; its WM_SIZE needs no app state.
    let _ = unsafe { SetWindowPos(view, None, 0, 0, w, h, SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOCOPYBITS) };
}

fn scroll_by(dx: i32, dy: i32) {
    with_app(|a| {
        a.view.scroll_by(dx, dy);
        a.view_changed();
    });
    place_ime();
}

/// Scrolls one axis to `pos`, as a scroll bar asks.
fn scroll_to(axis: Axis, pos: i32) {
    with_app(|a| {
        match axis {
            Axis::Horizontal => a.view.scroll_x = pos,
            Axis::Vertical => a.view.scroll_y = pos,
        }
        a.view.clamp_scroll();
        a.view_changed();
    });
    place_ime();
}

fn paint_area(hwnd: HWND) {
    let mut ps = PAINTSTRUCT::default();
    // SAFETY: `ps` is a local; EndPaint is called on every path.
    let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
    with_app(|a| {
        a.area_buf.reserve(a.scroll.area_w, a.scroll.area_h);
        if let Some(mut canvas) = a.area_buf.canvas() {
            let mut p = Painter::new(&mut canvas, a.scale, a.shared.theme());
            a.scroll.paint(&mut p, &a.view, a.scale);
        }
        a.area_buf.blit(hdc, ps.rcPaint);
    });
    // SAFETY: pairs the BeginPaint above.
    let _ = unsafe { EndPaint(hwnd, &ps) };
}

/// A press on the canvas area, which only the scroll bars show: an arrow
/// or the track steps at once and again while held, the thumb follows
/// the pointer.
fn on_area_press(hwnd: HWND, x: i32, y: i32) {
    let Some((step, pressing)) = with_app(|a| {
        let step = a.scroll.press(&a.view, a.scale, x, y);
        invalidate(a.area, None);
        (step, a.scroll.pressing())
    }) else {
        return;
    };
    if pressing {
        // SAFETY: our own window; the WM_CAPTURECHANGED this may send to
        // another window is handled between borrows.
        unsafe { SetCapture(hwnd) };
        if step.is_some() {
            // SAFETY: a timer on our own window; it posts WM_TIMER.
            unsafe { SetTimer(Some(hwnd), SCROLL_TIMER, scrollbar::FIRST_DELAY_MS, None) };
        }
    }
    if let Some((axis, pos)) = step {
        scroll_to(axis, pos);
    }
}

fn on_area_move(x: i32, y: i32) {
    let Some(step) = with_app(|a| {
        if !a.scroll.pressing() {
            return None;
        }
        // Over the pressed arrow or not: it shows pressed or not.
        invalidate(a.area, None);
        a.scroll.drag(&a.view, a.scale, x, y)
    }) else {
        return;
    };
    if let Some((axis, pos)) = step {
        scroll_to(axis, pos);
    }
}

fn on_area_timer(hwnd: HWND) {
    let step = with_app(|a| a.scroll.repeat(&a.view, a.scale)).flatten();
    // SAFETY: re-arms our own window's timer at the repeat rate.
    unsafe { SetTimer(Some(hwnd), SCROLL_TIMER, scrollbar::REPEAT_MS, None) };
    if let Some((axis, pos)) = step {
        scroll_to(axis, pos);
    }
}

/// The button came up (`button_up`), or the capture went elsewhere: the
/// press ends.
fn on_area_release(hwnd: HWND, button_up: bool) {
    if with_app(|a| a.scroll.release()) != Some(true) {
        return;
    }
    // SAFETY: our own window's timer; failing when none is set is
    // harmless.
    let _ = unsafe { KillTimer(Some(hwnd), SCROLL_TIMER) };
    invalidate(hwnd, None);
    if button_up {
        // SAFETY: no arguments; the WM_CAPTURECHANGED it sends finds the
        // press already ended.
        let _ = unsafe { ReleaseCapture() };
    }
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

/// Pixels one wheel notch scrolls along x (Shift+wheel, the tilt wheel)
/// or y, at UI scale `scale` in a view `viewport` pixels long that way:
/// the lines or characters Windows' mouse settings give, or the whole
/// viewport for their "one screen at a time".
pub(crate) fn notch_px(along_x: bool, viewport: i32, scale: i32) -> i32 {
    let mut per_notch = 3u32;
    let action = if along_x { SPI_GETWHEELSCROLLCHARS } else { SPI_GETWHEELSCROLLLINES };
    // SAFETY: the call writes one u32 into `per_notch`.
    let _ = unsafe {
        SystemParametersInfoW(action, 0, Some((&raw mut per_notch).cast()), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0))
    };
    // "One screen per notch" is reported as u32::MAX.
    if per_notch == u32::MAX { viewport } else { per_notch as i32 * WHEEL_LINE * scale }
}

/// The UI scale of the main window.
pub(crate) fn scale() -> i32 {
    with_app(|a| a.scale).unwrap_or(1)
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
    let Some((dx, dy)) = with_app(|a| {
        let px = notch_px(along_x, if along_x { a.view.viewport_w } else { a.view.viewport_h }, a.scale);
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
    menu::cancel();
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
        let t = a.shared.theme();
        chrome::paint(&mut a.chrome_buf, &a.layout, t, a.font, a.font_h, &state, ps.rcPaint);
        menu::paint_bar(&mut a.chrome_buf, a.layout.menu_bar, t, ps.rcPaint);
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
        a.gdi.draw(hdc, &*ed, &a.view, to_rect(ps.rcPaint), a.shared.theme().view_colors());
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
    /// As `Apply`, and the main window takes the capture: a drag of an
    /// opacity slider began.
    Hold(Response),
    /// Edit Colors on swatch `.0` for slot `.1` (`edit_swatch`).
    EditSwatch(usize, ColorSlot),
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
        Some(Then::Hold(r)) => {
            // SAFETY: our own window, outside any borrow of the app; the
            // WM_CAPTURECHANGED this may send to another window is handled
            // between borrows.
            unsafe { SetCapture(main_window()) };
            apply(r);
        }
        Some(Then::EditSwatch(i, slot)) => edit_swatch(i, slot),
        None => {}
    }
}

/// A swatch pressed twice with the same button within the system's
/// double-click time: Edit Colors on it, and OK sets it and the slot the
/// press chooses, as jspaint's colour box does (`$ColorBox.js`).
fn edit_swatch(i: usize, slot: ColorSlot) {
    let Some(Some(initial)) = with_editor(|ed, _| ed.palette().get(i).map(Swatch::color)) else { return };
    if let Some(c) = dialogs::edit_colors(main_window(), initial) {
        editor_do(|ed, _| ed.edit_color(i, slot, c));
    }
}

/// Whether a press on swatch `i` with the right button or not repeats
/// the last press on the colour box soon enough to be a double click;
/// records it as the last press either way, and a double click as none.
fn swatch_double_click(i: usize, right: bool) -> bool {
    // SAFETY: no arguments.
    let limit = std::time::Duration::from_millis(u64::from(unsafe { GetDoubleClickTime() }));
    let now = Instant::now();
    let double = LAST_SWATCH.get().is_some_and(|(j, r, t)| j == i && r == right && now - t <= limit);
    LAST_SWATCH.set(if double { None } else { Some((i, right, now)) });
    double
}

fn on_chrome_click(x: i32, y: i32, right: bool, wp: WPARAM) {
    finish_composition();
    let ctrl = wp.0 & MK_CONTROL != 0;
    let then = with_app(|a| match a.layout.hit(x, y, a.chooser()) {
        Hit::Option(i) => {
            a.option_glide = !right;
            choose_option(a, a.chooser(), i)
        }
        Hit::Swatch(i) => {
            // The first press already chose the colour; Edit Colors, like
            // the menu's, waits while a file is read or written.
            if swatch_double_click(i, right) && !files::busy() {
                let slot = match (ctrl, right) {
                    (true, _) => ColorSlot::Ternary,
                    (false, false) => ColorSlot::Primary,
                    (false, true) => ColorSlot::Secondary,
                };
                return Some(Then::EditSwatch(i, slot));
            }
            let mut ed = a.shared.editor.lock().unwrap();
            let button = if right { Button::Right } else { Button::Left };
            Some(Then::Apply(ed.pick_swatch(i, button, ctrl)))
        }
        Hit::Alpha(k) => {
            a.alpha_drag = Some(k);
            a.hover_alpha = Some(k);
            let alpha = a.layout.alpha_at(k, x, y);
            Some(Then::Hold(a.shared.editor.lock().unwrap().set_alpha(alpha_slot(k), alpha)))
        }
        Hit::Colors => {
            let mut ed = a.shared.editor.lock().unwrap();
            let c = ed.colors();
            Some(Then::Apply(ed.set_colors(Colors { primary: c.secondary, secondary: c.primary, ..c })))
        }
        Hit::Tool(i) => Some(Then::Apply(a.shared.editor.lock().unwrap().select_tool(ToolId::ALL[i]))),
        Hit::Fit => {
            fit(&mut a.view, &a.scroll);
            Some(Then::Zoomed)
        }
        // As View > Zoom > Normal Size does (`set_zoom`).
        Hit::NormalSize => {
            a.view.zoom_at(100, 0, 0);
            Some(Then::Zoomed)
        }
        Hit::Nothing => None,
    })
    .flatten();
    after_chrome(then);
}

/// The colour opacity slider `k` sets: 0 the primary, 1 the secondary.
fn alpha_slot(k: usize) -> ColorSlot {
    if k == 0 { ColorSlot::Primary } else { ColorSlot::Secondary }
}

/// The pointer moved over the chrome, or anywhere while an opacity
/// slider is held: the status bar describes the tool button or slider
/// under it, a press held in the options box chooses what it glides
/// over, and a held slider follows the pointer.
fn on_chrome_move(hwnd: HWND, x: i32, y: i32, wp: WPARAM) {
    let then = with_app(|a| {
        if let Some(k) = a.alpha_drag {
            let alpha = a.layout.alpha_at(k, x, y);
            let r = a.shared.editor.lock().unwrap().set_alpha(alpha_slot(k), alpha);
            a.refresh_status();
            return Some(Then::Apply(r));
        }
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
            Hit::NormalSize => Some(chrome::NORMAL_SIZE),
            _ => None,
        };
        a.hover_alpha = match hit {
            Hit::Alpha(k) => Some(k),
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
        if a.alpha_drag.is_none() {
            a.hover_alpha = None;
        }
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
                VK_OEM_PLUS => Key::Plus,
                VK_OEM_MINUS => Key::Minus,
                // The keypad's + and - zoom (`commands::accelerator`),
                // but a text box takes them, so the characters they type
                // arrive.
                VK_ADD if ed.has_text_box() => Key::Plus,
                VK_SUBTRACT if ed.has_text_box() => Key::Minus,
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

/// View > Zoom > Zoom To Window: the zoom that fits the picture in the
/// whole canvas area, which then needs no scroll bars; the caller fits
/// the bars and the viewport again.
fn fit(v: &mut View, area: &ScrollBars) {
    v.set_viewport(area.area_w, area.area_h);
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

/// Ctrl+= and Ctrl+-: `steps` along Ctrl+wheel's ladder about the
/// middle of the view, where no pointer says where to zoom.
fn zoom_step(steps: i32) {
    with_app(|a| {
        let (cx, cy) = (a.view.viewport_w / 2, a.view.viewport_h / 2);
        a.view.zoom_at(View::ladder_step(a.view.zoom_pct, steps), cx, cy);
    });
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

/// Extras > Low-Latency Drawing.
pub(crate) fn low_latency() -> bool {
    with_app(|a| a.shared.low_latency.load(Ordering::Relaxed)).unwrap_or(true)
}

/// Shows or hides parts of the window, enters or leaves fullscreen, and
/// lays the window out again.
pub(crate) fn set_parts(p: Parts) {
    let Some((main, was)) = with_app(|a| (a.main, std::mem::replace(&mut a.parts, p).fullscreen)) else { return };
    if p.fullscreen != was {
        menu::cancel();
        screen::set_fullscreen(main, p.fullscreen);
    }
    layout();
    crate::toolwin::sync();
}

/// What the status bar shows while the menus are active; `None` gives it
/// back.
pub(crate) fn set_menu_status(m: Option<&'static str>) {
    with_app(|a| {
        a.menu_status = m;
        a.refresh_status();
    });
}

/// Extras > Themes: repaints the chrome and the canvas in the new theme.
/// The colour of a blank picture: the theme's (white, black, pure red)
/// with Extras > Themes > Blank Image in Theme Color on, else white.
pub(crate) fn blank_color(theme: ThemeId, on: bool) -> u32 {
    match (on, theme) {
        (true, ThemeId::ClassicDark) => 0xFF00_0000,
        (true, ThemeId::Occult) => 0xFFFF_0000,
        _ => 0xFFFF_FFFF,
    }
}

pub(crate) fn theme_blank() -> bool {
    with_app(|a| a.shared.theme_blank.load(Ordering::Relaxed)).unwrap_or(true)
}

/// After the theme or the option changed from a blank colour of `old`:
/// Clear Image takes the new one, and a picture from no file that is
/// still its untouched blank turns that colour.
fn blank_changed(old: u32) {
    let on = theme_blank();
    let new = blank_color(theme(), on);
    let recolor = crate::files::has_no_file();
    editor_do(|ed, _| ed.set_blank(on.then_some(new)));
    if recolor {
        editor_do(|ed, _| ed.recolor_blank(old, new).1);
    }
}

pub(crate) fn set_theme(id: ThemeId) {
    let old = blank_color(theme(), theme_blank());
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
    blank_changed(old);
}

/// Whether a menu item is greyed or checked.
pub(crate) fn command_state(c: Command) -> commands::State {
    let on = |enabled: bool| commands::State { enabled, checked: false };
    let check = |checked: bool| commands::State { enabled: true, checked };
    let Some((has_sel, can_undo, can_redo, (opaque, blend), zoom, grid, parts, theme, low_latency)) = with_app(|a| {
        let ed = a.shared.editor.lock().unwrap();
        (
            ed.has_selection(),
            ed.history().can_undo(),
            ed.history().can_redo(),
            (ed.options().draw_opaque, ed.options().blend),
            a.view.zoom_pct,
            a.view.grid,
            a.parts,
            a.shared.theme_id(),
            a.shared.low_latency.load(Ordering::Relaxed),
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
        Command::ColorBoxInToolBox => {
            commands::State { enabled: parts.color_box, checked: parts.color_box_in_tool_box }
        }
        Command::StatusBar => check(parts.status_bar),
        Command::TextToolbar => check(parts.text_toolbar),
        Command::ShowThumbnail => check(parts.thumbnail),
        Command::Fullscreen => check(parts.fullscreen),
        // Paint shows the grid from 400%; the item is greyed below it.
        Command::ShowGrid => commands::State { enabled: zoom >= paint_core::view::GRID_MIN_ZOOM, checked: grid },
        Command::DrawOpaque => check(opaque),
        Command::BlendTransparency => check(blend),
        Command::Theme(t) => check(t == theme),
        Command::LowLatency => check(low_latency),
        Command::ThemeBlank => check(theme_blank()),
        Command::Integration => check(integration::is_installed()),
        Command::HidePaintEdit => check(integration::paint_edit_hidden()),
        _ => on(true),
    }
}

/// Runs a menu command, from the menu bar, a shortcut or a button.
pub(crate) fn run_command(c: Command) {
    if files::busy() && !files::allowed_while_busy(c) {
        return;
    }
    finish_composition();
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
        Command::ColorBoxInToolBox if parts().color_box => {
            set_parts(Parts { color_box_in_tool_box: !parts().color_box_in_tool_box, ..parts() })
        }
        Command::ColorBoxInToolBox => {}
        Command::StatusBar => set_parts(Parts { status_bar: !parts().status_bar, ..parts() }),
        Command::TextToolbar => set_parts(Parts { text_toolbar: !parts().text_toolbar, ..parts() }),
        Command::ShowThumbnail => set_parts(Parts { thumbnail: !parts().thumbnail, ..parts() }),
        Command::Fullscreen => set_parts(Parts { fullscreen: !parts().fullscreen, ..parts() }),
        Command::ZoomNormal => set_zoom(100),
        Command::ZoomLarge => set_zoom(400),
        Command::ZoomIn => zoom_step(1),
        Command::ZoomOut => zoom_step(-1),
        Command::ZoomToWindow => {
            with_app(|a| fit(&mut a.view, &a.scroll));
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
        Command::ViewBitmap => {
            let Some(background) = with_app(|a| a.shared.theme().background) else { return };
            screen::view_bitmap(owner, background);
        }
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
        Command::BlendTransparency => editor_do(|ed, _| {
            let o = ed.options();
            ed.set_options(paint_core::editor::Options { blend: !o.blend, ..o })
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
        Command::LowLatency => {
            with_app(|a| a.shared.low_latency.fetch_xor(true, Ordering::Relaxed));
        }
        Command::ThemeBlank => {
            let old = blank_color(theme(), theme_blank());
            with_app(|a| a.shared.theme_blank.fetch_xor(true, Ordering::Relaxed));
            blank_changed(old);
        }
        Command::Integration => integration::toggle(owner),
        Command::HidePaintEdit => integration::toggle_paint_edit(owner),
        Command::CheckForUpdates => files::check_for_updates(),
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
    // SAFETY: the default handler, with the message as received.
    let default = || unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    match msg {
        WM_SIZE => layout(),
        WM_PAINT => paint_main(hwnd),
        WM_ERASEBKGND => return LRESULT(1),
        WM_LBUTTONDOWN | WM_RBUTTONDOWN => {
            if !screen::bitmap_input(msg, wp, lp) && !menu::mouse(hwnd, msg, lp) {
                let (x, y) = point_from(lp);
                on_chrome_click(x, y, msg == WM_RBUTTONDOWN, wp);
            }
        }
        WM_LBUTTONUP | WM_RBUTTONUP => {
            if !menu::mouse(hwnd, msg, lp) {
                let held = with_app(|a| {
                    a.option_glide = false;
                    a.alpha_drag.take().is_some()
                });
                if held == Some(true) {
                    // SAFETY: no arguments; the WM_CAPTURECHANGED it sends
                    // finds the drag already ended.
                    let _ = unsafe { ReleaseCapture() };
                }
            }
        }
        WM_MOUSEMOVE => {
            if !menu::mouse(hwnd, msg, lp) {
                let (x, y) = point_from(lp);
                on_chrome_move(hwnd, x, y, wp);
            }
        }
        WM_MOUSELEAVE => {
            menu::leave();
            on_chrome_leave();
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let vk = VIRTUAL_KEY(wp.0 as u16);
            if screen::bitmap_input(msg, wp, lp) || menu::key_down(vk.0, lp) {
                return LRESULT(0);
            }
            match msg {
                WM_KEYDOWN if vk == VK_SPACE && on_space(true) => {}
                WM_KEYDOWN if on_key(wp, false) => {}
                // Alt+Backspace undoes, as in Windows edit controls and
                // jspaint.
                WM_SYSKEYDOWN if vk == VK_BACK => {
                    on_key(wp, true);
                }
                _ => return default(),
            }
        }
        // The default handler would start the system's menu loop on
        // Alt's and F10's release.
        WM_KEYUP | WM_SYSKEYUP if screen::bitmap_input(msg, wp, lp) => {}
        WM_KEYUP | WM_SYSKEYUP => {
            if msg == WM_KEYUP && VIRTUAL_KEY(wp.0 as u16) == VK_SPACE {
                on_space(false);
            }
            if !menu::key_up(wp.0 as u16) {
                return default();
            }
        }
        WM_CHAR => {
            if !menu::char(wp.0 as u16, false) {
                on_char(wp.0 as u16);
            }
        }
        // The default handler then opens the composition window, where
        // this puts it.
        WM_IME_STARTCOMPOSITION => {
            with_app(|a| a.composing = true);
            place_ime();
            return default();
        }
        WM_IME_ENDCOMPOSITION => {
            with_app(|a| a.composing = false);
            return default();
        }
        // Alt+letter opens the menu it is the mnemonic of. Any other
        // character with Alt, Alt+Backspace's included, is swallowed, or
        // the default handler beeps; Alt+Space goes on to the system menu.
        WM_SYSCHAR => {
            if wp.0 == 0x20 {
                return default();
            }
            if wp.0 != 0x08 {
                menu::char(wp.0 as u16, true);
            }
        }
        WM_SYSCOMMAND if (wp.0 & 0xFFF0) as u32 == SC_KEYMENU => {
            if !menu::keymenu(lp) {
                return default();
            }
        }
        WM_TIMER if wp.0 == menu::TIMER_ID => menu::timer(),
        WM_CAPTURECHANGED => {
            with_app(|a| a.alpha_drag = None);
            menu::capture_changed(HWND(lp.0 as *mut _));
        }
        WM_ACTIVATEAPP => {
            if wp.0 == 0 {
                menu::cancel();
                // Space's release goes to the window that has the focus.
                with_app(|a| a.space_held = false);
            }
            return default();
        }
        WM_CANCELMODE => {
            menu::cancel();
            return default();
        }
        WM_MOUSEWHEEL | WM_MOUSEHWHEEL if screen::bitmap_wheel(wp, lp, msg == WM_MOUSEHWHEEL) => {}
        WM_MOUSEWHEEL => on_wheel(wp, lp, false),
        WM_MOUSEHWHEEL => on_wheel(wp, lp, true),
        WM_DPICHANGED => on_dpi_changed(wp, lp),
        WM_APP_FLIP_READY => on_flip_done(None),
        WM_APP_FLIP_FAILED => on_flip_done(Some(wp.0 as u32 as i32)),
        jobs::WM_APP_JOB_DONE => jobs::run_finished(),
        WM_TIMER if wp.0 == files::TIMER => files::on_timer(),
        // The close box, Alt+F4 and `--exit-after-first-frame`: `files::exit`,
        // which File > Exit runs too, asks to save
        // and destroys the window itself.
        WM_CLOSE => {
            finish_composition();
            files::exit();
        }
        WM_DROPFILES => {
            finish_composition();
            files::dropped(windows::Win32::UI::Shell::HDROP(wp.0 as *mut _));
        }
        WM_COPYDATA => return LRESULT(isize::from(files::test_command(lp))),
        WM_SETCURSOR if u32::from(loword(lp.0 as usize)) == HTCLIENT && files::busy() => {
            busy_cursor();
            return LRESULT(1);
        }
        WM_DESTROY => {
            crate::transfer::revoke(hwnd);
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
        _ => return default(),
    }
    LRESULT(0)
}

extern "system" fn area_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_SIZE => area_resized(),
        WM_PAINT => paint_area(hwnd),
        WM_ERASEBKGND => return LRESULT(1),
        WM_LBUTTONDOWN => {
            let (x, y) = point_from(lp);
            on_area_press(hwnd, x, y);
        }
        WM_MOUSEMOVE => {
            let (x, y) = point_from(lp);
            on_area_move(x, y);
        }
        WM_LBUTTONUP => on_area_release(hwnd, true),
        WM_CAPTURECHANGED => on_area_release(hwnd, false),
        WM_TIMER if wp.0 == SCROLL_TIMER => on_area_timer(hwnd),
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
    if down {
        finish_composition();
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
        // The same choice as WM_SETCURSOR's: setting the tool's pointer
        // here while Space is held would swap it with the pan pointer on
        // every move.
        if files::busy() {
            busy_cursor();
        } else if a.space_held {
            pan_cursor();
        } else {
            set_cursor(ed.cursor());
        }
        r
    });
    if let Some(r) = r {
        apply(r);
    }
}

/// The pointer while panning, or while Space is held ready to pan: the
/// system's four-way arrow, which follows the user's pointer settings.
pub(crate) fn pan_cursor() {
    // SAFETY: a shared system cursor, never freed.
    unsafe {
        if let Ok(c) = LoadCursorW(None, IDC_SIZEALL) {
            SetCursor(Some(c));
        }
    }
}

/// The pointer the view shows when no pan is held or ready.
fn view_cursor() {
    with_app(|a| {
        if a.over_view {
            set_cursor(a.shared.editor.lock().unwrap().cursor());
        }
    });
}

/// Middle-drag, and a left drag with Space held, pan the view: the
/// picture follows the pointer (PLAN.md, Added). Not while a press of the
/// editor's holds the capture, so a stroke is never cut short.
fn pan_start(hwnd: HWND, x: i32, y: i32, up: u32) -> bool {
    // SAFETY: a query with no side effects.
    if unsafe { GetCapture() } == hwnd {
        return false;
    }
    if with_app(|a| a.pan = Some(Pan { last: (x, y), up })).is_none() {
        return false;
    }
    // SAFETY: our own window; the WM_CAPTURECHANGED it may send goes to a
    // window that held no press.
    unsafe { SetCapture(hwnd) };
    pan_cursor();
    true
}

/// Moves a held pan to the pointer; false when no pan is held.
fn pan_move(x: i32, y: i32) -> bool {
    let Some((dx, dy)) = with_app(|a| {
        let p = a.pan.as_mut()?;
        let d = (p.last.0 - x, p.last.1 - y);
        p.last = (x, y);
        Some(d)
    })
    .flatten() else {
        return false;
    };
    if dx != 0 || dy != 0 {
        scroll_by(dx, dy);
    }
    pan_cursor();
    true
}

/// Ends a held pan on its own button's release; false when none ended.
fn pan_end(msg: u32) -> bool {
    let ended = with_app(|a| match a.pan {
        Some(p) if p.up == msg => {
            a.pan = None;
            Some(a.space_held)
        }
        _ => None,
    })
    .flatten();
    let Some(space_held) = ended else { return false };
    // SAFETY: no arguments; the WM_CAPTURECHANGED it sends finds the pan
    // already ended.
    let _ = unsafe { ReleaseCapture() };
    if space_held {
        pan_cursor()
    } else {
        view_cursor()
    }
    true
}

/// Space on the main window: held, a left press pans; released, the
/// tool's pointer comes back. A text box takes Space as a character.
/// Returns whether the key was taken.
fn on_space(down: bool) -> bool {
    let taken = with_app(|a| {
        if down && a.shared.editor.lock().unwrap().has_text_box() {
            return None;
        }
        a.space_held = down;
        Some((a.over_view, a.pan.is_some()))
    })
    .flatten();
    match taken {
        Some((over, panning)) => {
            if over && !panning {
                if down { pan_cursor() } else { view_cursor() }
            }
            true
        }
        None => false,
    }
}

extern "system" fn view_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => paint_view(hwnd),
        WM_ERASEBKGND => return LRESULT(1),
        WM_SETCURSOR if u32::from(loword(lp.0 as usize)) == HTCLIENT => {
            if files::busy() {
                busy_cursor();
            } else if with_app(|a| a.pan.is_some() || a.space_held) == Some(true) {
                pan_cursor();
            } else if with_app(|a| set_cursor(a.shared.editor.lock().unwrap().cursor())).is_none() {
                // SAFETY: the default handler, with the message as received.
                return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
            }
            return LRESULT(1);
        }
        WM_MBUTTONDOWN => {
            let (x, y) = point_from(lp);
            pan_start(hwnd, x, y, WM_MBUTTONUP);
        }
        WM_MBUTTONUP => {
            pan_end(msg);
        }
        WM_LBUTTONDOWN if with_app(|a| a.space_held) == Some(true) => {
            let (x, y) = point_from(lp);
            if !pan_start(hwnd, x, y, WM_LBUTTONUP) {
                on_button(msg, wp, lp);
            }
        }
        WM_LBUTTONUP if pan_end(msg) => {}
        WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONUP => on_button(msg, wp, lp),
        WM_MOUSEMOVE => {
            let (x, y) = point_from(lp);
            if !pan_move(x, y) {
                on_mouse_move(hwnd, wp, lp);
            }
        }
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
        // A pan lost to another window just ends.
        WM_CAPTURECHANGED if with_app(|a| a.pan.take().is_some()) == Some(true) => {}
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
    // WM_DROPFILES until the OLE drop target (transfer.rs) is registered,
    // which then takes them; appdrive's posted drops keep coming this way.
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
            WS_CHILD | WS_VISIBLE | WS_CLIPCHILDREN,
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
        alpha_drag: None,
        hover_alpha: None,
        shown_status: chrome::State::default(),
        start: Instant::now(),
        high_surrogate: None,
        zoom_acc: 0,
        scroll_acc: (0, 0),
        gdi_frames: 0,
        scroll: ScrollBars::default(),
        area_buf: Backbuffer::new(),
        menu_status: None,
        parts,
        pan: None,
        space_held: false,
        ime_allowed: false,
        composing: false,
    };
    ime::allow(main, false);
    menu::init(main, app.shared.clone());
    APP.with(|cell| *cell.borrow_mut() = Some(app));
    with_app(|a| {
        a.scale = scale_for(dpi);
        menu::set_font(a.font, a.font_h, a.scale);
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
