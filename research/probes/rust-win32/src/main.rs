//! Cold-start probe: raw Win32 window, GDI BitBlt from a DIB section.
//! Appends "<label> <first_paint_ms> <after_dwmflush_ms>" to the file named
//! by PROBE_OUT, measured from the process creation time, then exits.
#![windows_subsystem = "windows"]

use std::io::Write;
use std::mem::zeroed;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Dwm::DwmFlush;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::SystemInformation::GetSystemTimePreciseAsFileTime;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
use windows_sys::Win32::UI::HiDpi::{
    GetAwarenessFromDpiAwarenessContext, GetDpiForWindow, GetThreadDpiAwarenessContext,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const W: i32 = 800;
const H: i32 = 600;
static mut PAINTED: bool = false;

unsafe extern "C" {
    fn probe_c_add(a: i32, b: i32) -> i32;
}

fn ft(f: FILETIME) -> u64 {
    ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64
}

fn elapsed_ms() -> f64 {
    unsafe {
        let (mut c, mut e, mut k, mut u): (FILETIME, FILETIME, FILETIME, FILETIME) =
            (zeroed(), zeroed(), zeroed(), zeroed());
        GetProcessTimes(GetCurrentProcess(), &mut c, &mut e, &mut k, &mut u);
        let mut now: FILETIME = zeroed();
        GetSystemTimePreciseAsFileTime(&mut now);
        (ft(now) - ft(c)) as f64 / 10_000.0
    }
}

fn report(line: &str) {
    if let Ok(p) = std::env::var("PROBE_OUT") {
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(p).unwrap();
        writeln!(f, "{line}").unwrap();
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT => {
                let mut ps: PAINTSTRUCT = zeroed();
                let hdc = BeginPaint(hwnd, &mut ps);
                // A DIB section the size of the client area, filled by the CPU
                // the way a paint canvas would be, then blitted.
                let mut bi: BITMAPINFO = zeroed();
                bi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
                bi.bmiHeader.biWidth = W;
                bi.bmiHeader.biHeight = -H;
                bi.bmiHeader.biPlanes = 1;
                bi.bmiHeader.biBitCount = 32;
                bi.bmiHeader.biCompression = BI_RGB;
                let mut bits: *mut core::ffi::c_void = null_mut();
                let dib = CreateDIBSection(hdc, &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
                let px = std::slice::from_raw_parts_mut(bits as *mut u32, (W * H) as usize);
                for (i, p) in px.iter_mut().enumerate() {
                    let (x, y) = (i as u32 % W as u32, i as u32 / W as u32);
                    *p = if (x / 8 + y / 8) % 2 == 0 { 0x00C0C0C0 } else { 0x00FFFFFF };
                }
                let mem = CreateCompatibleDC(hdc);
                let old = SelectObject(mem, dib);
                BitBlt(hdc, 0, 0, W, H, mem, 0, 0, SRCCOPY);
                SelectObject(mem, old);
                DeleteDC(mem);
                DeleteObject(dib);
                EndPaint(hwnd, &ps);
                if !PAINTED {
                    PAINTED = true;
                    let t1 = elapsed_ms();
                    DwmFlush();
                    let t2 = elapsed_ms();
                    report(&format!(
                        "rust-win32 {t1:.2} {t2:.2} dpi={} c={} aware={}",
                        GetDpiForWindow(hwnd),
                        probe_c_add(1, 2),
                        GetAwarenessFromDpiAwarenessContext(GetThreadDpiAwarenessContext())
                    ));
                    PostMessageW(hwnd, WM_CLOSE, 0, 0);
                }
                0
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

fn main() {
    unsafe {
        let hinst = GetModuleHandleW(null());
        let class: Vec<u16> = "ProbeWin32\0".encode_utf16().collect();
        let title: Vec<u16> = "probe\0".encode_utf16().collect();
        let mut wc: WNDCLASSEXW = zeroed();
        wc.cbSize = size_of::<WNDCLASSEXW>() as u32;
        wc.lpfnWndProc = Some(wndproc);
        wc.hInstance = hinst;
        wc.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
        wc.lpszClassName = class.as_ptr();
        RegisterClassExW(&wc);
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            W + 16,
            H + 39,
            null_mut(),
            null_mut(),
            hinst,
            null(),
        );
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let mut msg: MSG = zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
