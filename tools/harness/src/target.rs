//! `psh target`: the simplest drawing program, the GDI baseline that
//! `psh latency` is validated against. On `WM_LBUTTONDOWN` it paints a
//! black Z x Z block at the clicked image pixel straight to the window
//! DC; the image origin follows paintSimple's convention, (4s, 4s) with
//! s = max(1, round(dpi / 96)).

use crate::args::{Args, parse_ints};
use crate::win::{self, wide};
use crate::{Ctx, Res};
use std::sync::atomic::{AtomicI32, Ordering};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BLACKNESS, GdiFlush, GetDC, GetStockObject, HBRUSH, PatBlt, ReleaseDC, WHITE_BRUSH,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, IDC_ARROW, LoadCursorW, MSG,
    PostQuitMessage, RegisterClassExW, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOZORDER, SetTimer, SetWindowPos,
    ShowWindow, TranslateMessage, WINDOW_EX_STYLE, WM_CLOSE, WM_DESTROY, WM_DPICHANGED, WM_LBUTTONDOWN, WM_TIMER,
    WNDCLASSEXW, WS_EX_TOPMOST, WS_OVERLAPPEDWINDOW,
};
use windows::core::{PCWSTR, w};

pub const CLASS: &str = "psh.Target";

static ZOOM: AtomicI32 = AtomicI32::new(1);

/// Paints the black block for a click at client point (x, y).
fn paint_block(hwnd: HWND, x: i32, y: i32) {
    // SAFETY: plain query on our own window.
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    let s = ((dpi as f64 / 96.0).round() as i32).max(1);
    let (ox, oy) = (4 * s, 4 * s);
    let z = ZOOM.load(Ordering::Relaxed);
    if x < ox || y < oy {
        return;
    }
    let (bx, by) = (ox + (x - ox) / z * z, oy + (y - oy) / z * z);
    // SAFETY: a DC of our own window, released right after; GdiFlush hands
    // the batched PatBlt to the system now rather than at the next wait.
    unsafe {
        let hdc = GetDC(Some(hwnd));
        let _ = PatBlt(hdc, bx, by, z, z, BLACKNESS);
        ReleaseDC(Some(hwnd), hdc);
        let _ = GdiFlush();
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_LBUTTONDOWN => {
            let x = (lp.0 & 0xFFFF) as u16 as i16 as i32;
            let y = ((lp.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
            paint_block(hwnd, x, y);
            LRESULT(0)
        }
        WM_TIMER => {
            // SAFETY: destroys our own window on its own thread.
            let _ = unsafe { DestroyWindow(hwnd) };
            LRESULT(0)
        }
        WM_DPICHANGED => {
            // SAFETY: for WM_DPICHANGED, lParam points to the suggested
            // window RECT, valid for the duration of the message.
            let r = unsafe { *(lp.0 as *const RECT) };
            // SAFETY: moves our own window; no pointers.
            let _ = unsafe {
                SetWindowPos(
                    hwnd,
                    None,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                )
            };
            LRESULT(0)
        }
        WM_DESTROY => {
            // SAFETY: plain call on the window's thread.
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        // SAFETY: forwards the message's own arguments unchanged.
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

pub fn run(argv: &[String]) -> Res<()> {
    let mut a = Args::new(argv);
    let pos = a.value("--pos")?.map(|s| parse_ints("--pos", &s, 4)).transpose()?;
    let zoom: i32 = a.num("--zoom", 1)?;
    let seconds: f64 = a.num("--seconds", 0.0)?;
    let close = a.flag("--close");
    let no_topmost = a.flag("--no-topmost");
    let no_transitions = a.flag("--no-transitions");
    a.finish()?;
    if close {
        let ws = win::top_level_by_class(CLASS);
        for &w in &ws {
            win::post(w, WM_CLOSE, 0, 0);
        }
        println!("asked {} {CLASS} window(s) to close", ws.len());
        return Ok(());
    }
    if zoom < 1 {
        return Err("--zoom must be at least 1".into());
    }
    ZOOM.store(zoom, Ordering::Relaxed);
    let (x, y, w, h) = pos.map_or((100, 100, 640, 480), |v| (v[0], v[1], v[2], v[3]));
    let class = wide(CLASS);
    // SAFETY: registers a class whose name buffer outlives the call and
    // whose window procedure lives for the whole program; creates and
    // shows a window of it on this thread.
    let hwnd = unsafe {
        let hinst = GetModuleHandleW(PCWSTR::null()).ctx("GetModuleHandleW")?;
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).ctx("LoadCursorW")?,
            hbrBackground: HBRUSH(GetStockObject(WHITE_BRUSH).0),
            lpszClassName: PCWSTR(class.as_ptr()),
            ..Default::default()
        };
        if RegisterClassExW(&wc) == 0 {
            return Err("RegisterClassExW failed".into());
        }
        let ex = if no_topmost { WINDOW_EX_STYLE(0) } else { WS_EX_TOPMOST };
        let hwnd = CreateWindowExW(
            ex,
            PCWSTR(class.as_ptr()),
            w!("psh target"),
            WS_OVERLAPPEDWINDOW,
            x,
            y,
            w,
            h,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .ctx("CreateWindowExW")?;
        if no_transitions {
            win::disable_transitions(hwnd.0 as win::Hwnd);
        }
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        if seconds > 0.0 {
            SetTimer(Some(hwnd), 1, (seconds * 1000.0) as u32, None);
        }
        hwnd
    };
    let hw = hwnd.0 as win::Hwnd;
    // SAFETY: plain query on our own window.
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    let s = ((dpi as f64 / 96.0).round() as i32).max(1);
    let (cw, ch) = win::client_size(hw).unwrap_or((0, 0));
    println!(
        "psh target: window {hw:#x} class {CLASS}, rect {:?}, client {cw}x{ch}, dpi {dpi} (ui scale {s}), image origin ({},{}), zoom {zoom}{}",
        win::window_rect(hw).unwrap_or_default(),
        4 * s,
        4 * s,
        if seconds > 0.0 { format!(", closes after {seconds} s") } else { String::new() }
    );
    let mut msg = MSG::default();
    // SAFETY: standard message loop on the thread that owns the window.
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}
