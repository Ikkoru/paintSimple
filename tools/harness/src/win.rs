//! Windows, processes, WinEvents and injected input: the user32,
//! kernel32 and dwmapi calls, each behind a safe function.

use crate::{Ctx, Res, clock};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::path::Path;
use windows::Win32::Foundation::{
    CloseHandle, FILETIME, HANDLE, HWND, LPARAM, POINT, RECT, TRUE, WAIT_OBJECT_0, WPARAM,
};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_TRANSITIONS_FORCEDISABLED, DwmGetWindowAttribute, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::Media::timeBeginPeriod;
use windows::Win32::System::ProcessStatus::{
    K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
};
use windows::Win32::System::SystemInformation::GetSystemTimePreciseAsFileTime;
use windows::Win32::System::Threading::PROCESS_VM_READ;
use windows::Win32::System::Threading::{
    CreateProcessW, GetProcessTimes, OpenProcess, PROCESS_ACCESS_RIGHTS, PROCESS_CREATION_FLAGS, PROCESS_INFORMATION,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    QueryFullProcessImageNameW, STARTF_FORCEOFFFEEDBACK, STARTF_USEPOSITION, STARTF_USESHOWWINDOW, STARTUPINFOW,
    TerminateProcess, WaitForSingleObject,
};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, DPI_AWARENESS_PER_MONITOR_AWARE, GetAwarenessFromDpiAwarenessContext,
    GetDpiForWindow, GetThreadDpiAwarenessContext, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP,
    MOUSE_EVENT_FLAGS, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MOVE,
    MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK, MOUSEINPUT, SendInput, VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    ANIMATIONINFO, CHILDID_SELF, DispatchMessageW, EVENT_OBJECT_SHOW, EVENT_OBJECT_UNCLOAKED, EnumChildWindows,
    EnumWindows, GA_ROOT, GW_OWNER, GetAncestor, GetClassNameW, GetClientRect, GetCursorPos, GetForegroundWindow,
    GetSystemMetrics, GetWindow, GetWindowRect, GetWindowThreadProcessId, IsWindow, IsWindowVisible, MSG,
    MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, OBJID_WINDOW, PM_REMOVE, PeekMessageW, PostMessageW, QS_ALLINPUT,
    SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SPI_GETANIMATION, SW_SHOWNOACTIVATE,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetCursorPos, SystemParametersInfoW, TranslateMessage, WINEVENT_OUTOFCONTEXT,
    WINEVENT_SKIPOWNPROCESS, WindowFromPoint,
};
use windows::core::{BOOL, PCWSTR, PWSTR};

/// A window handle as a plain integer, so it can sit in sets and cross
/// threads. Window handles are system-wide values, not pointers into
/// this process.
pub type Hwnd = isize;

fn hw(w: Hwnd) -> HWND {
    HWND(w as *mut c_void)
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn from_wide(buf: &[u16]) -> String {
    let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..n])
}

/// Per-monitor-v2 awareness (the manifest already declares it; this
/// covers a build without the manifest) and a 1 ms timer period, which
/// since Windows 10 2004 affects only this process.
pub fn init_process() {
    // SAFETY: plain calls without pointers. SetProcessDpiAwarenessContext
    // fails harmlessly when the manifest has already set the awareness.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        timeBeginPeriod(1);
    }
    // SAFETY: reads the calling thread's awareness; no pointers.
    let aware = unsafe { GetAwarenessFromDpiAwarenessContext(GetThreadDpiAwarenessContext()) };
    if aware != DPI_AWARENESS_PER_MONITOR_AWARE {
        eprintln!("psh: warning: not per-monitor DPI aware; coordinates may be scaled");
    }
}

// ---------------------------------------------------------------- windows

unsafe extern "system" fn collect_hwnd(hwnd: HWND, lp: LPARAM) -> BOOL {
    // SAFETY: `lp` is the address of the Vec that `top_level_windows` or
    // `descendants` passed in; it outlives the enumeration call, which
    // invokes this callback synchronously on the same thread.
    let v = unsafe { &mut *(lp.0 as *mut Vec<Hwnd>) };
    v.push(hwnd.0 as Hwnd);
    TRUE
}

pub fn top_level_windows() -> Vec<Hwnd> {
    let mut v: Vec<Hwnd> = Vec::with_capacity(512);
    // SAFETY: the callback only pushes into `v`, alive for the call.
    let _ = unsafe { EnumWindows(Some(collect_hwnd), LPARAM(&mut v as *mut Vec<Hwnd> as isize)) };
    v
}

/// Every descendant of `parent`, depth first.
pub fn descendants(parent: Hwnd) -> Vec<Hwnd> {
    let mut v: Vec<Hwnd> = Vec::new();
    // SAFETY: as in `top_level_windows`.
    let _ =
        unsafe { EnumChildWindows(Some(hw(parent)), Some(collect_hwnd), LPARAM(&mut v as *mut Vec<Hwnd> as isize)) };
    v
}

pub fn class_name(w: Hwnd) -> String {
    let mut buf = [0u16; 256];
    // SAFETY: writes at most buf.len() units into the local buffer.
    let n = unsafe { GetClassNameW(hw(w), &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

pub fn window_pid(w: Hwnd) -> u32 {
    let mut pid = 0u32;
    // SAFETY: writes one u32 into a valid local.
    unsafe { GetWindowThreadProcessId(hw(w), Some(&mut pid)) };
    pid
}

pub fn is_window(w: Hwnd) -> bool {
    // SAFETY: plain query on a handle value; stale handles return FALSE.
    unsafe { IsWindow(Some(hw(w))) }.as_bool()
}

pub fn is_visible(w: Hwnd) -> bool {
    // SAFETY: plain query on a handle value.
    unsafe { IsWindowVisible(hw(w)) }.as_bool()
}

pub fn is_cloaked(w: Hwnd) -> bool {
    let mut c = 0u32;
    // SAFETY: DWMWA_CLOAKED writes one DWORD; we pass a local u32 and its size.
    let r = unsafe { DwmGetWindowAttribute(hw(w), DWMWA_CLOAKED, &mut c as *mut u32 as *mut c_void, 4) };
    r.is_ok() && c != 0
}

/// "Animate windows when minimizing and maximizing", which also governs
/// DWM's open and close animations.
pub fn window_animations_on() -> bool {
    let mut ai = ANIMATIONINFO { cbSize: size_of::<ANIMATIONINFO>() as u32, iMinAnimate: 0 };
    // SAFETY: SPI_GETANIMATION fills an ANIMATIONINFO whose cbSize is set;
    // uiParam must be that size.
    let r = unsafe {
        SystemParametersInfoW(
            SPI_GETANIMATION,
            size_of::<ANIMATIONINFO>() as u32,
            Some(&mut ai as *mut ANIMATIONINFO as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    r.is_ok() && ai.iMinAnimate != 0
}

/// Turns off DWM's open and close animations for a window of this
/// process. Called on another process's window it returns S_OK and
/// changes nothing (tested), so the launched program must do it itself.
pub fn disable_transitions(w: Hwnd) -> bool {
    let on: BOOL = TRUE;
    // SAFETY: the attribute takes one BOOL; we pass a local and its size.
    let r = unsafe {
        DwmSetWindowAttribute(
            hw(w),
            DWMWA_TRANSITIONS_FORCEDISABLED,
            &on as *const BOOL as *const c_void,
            size_of::<BOOL>() as u32,
        )
    };
    r.is_ok()
}

/// Visible and not cloaked by DWM: what a user can see, occlusion aside.
pub fn is_shown(w: Hwnd) -> bool {
    is_visible(w) && !is_cloaked(w)
}

pub fn is_top_level(w: Hwnd) -> bool {
    // SAFETY: plain query on a handle value.
    unsafe { GetAncestor(hw(w), GA_ROOT) }.0 as Hwnd == w
}

pub fn owner(w: Hwnd) -> Hwnd {
    // SAFETY: plain query; an error means no owner.
    unsafe { GetWindow(hw(w), GW_OWNER) }.map_or(0, |o| o.0 as Hwnd)
}

pub fn window_rect(w: Hwnd) -> Option<(i32, i32, i32, i32)> {
    let mut r = RECT::default();
    // SAFETY: writes one RECT into a valid local.
    unsafe { GetWindowRect(hw(w), &mut r) }.ok()?;
    Some((r.left, r.top, r.right, r.bottom))
}

pub fn client_size(w: Hwnd) -> Option<(i32, i32)> {
    let mut r = RECT::default();
    // SAFETY: writes one RECT into a valid local.
    unsafe { GetClientRect(hw(w), &mut r) }.ok()?;
    Some((r.right - r.left, r.bottom - r.top))
}

pub fn client_to_screen(w: Hwnd, x: i32, y: i32) -> Option<(i32, i32)> {
    let mut p = POINT { x, y };
    // SAFETY: reads and writes one POINT in a valid local.
    unsafe { ClientToScreen(hw(w), &mut p) }.as_bool().then_some((p.x, p.y))
}

pub fn dpi_for_window(w: Hwnd) -> u32 {
    // SAFETY: plain query on a handle value.
    unsafe { GetDpiForWindow(hw(w)) }
}

pub fn post(w: Hwnd, msg: u32, wparam: usize, lparam: isize) -> bool {
    // SAFETY: posting copies the values; no pointers are passed.
    unsafe { PostMessageW(Some(hw(w)), msg, WPARAM(wparam), LPARAM(lparam)) }.is_ok()
}

pub fn foreground() -> Hwnd {
    // SAFETY: plain query.
    unsafe { GetForegroundWindow() }.0 as Hwnd
}

pub fn window_from_point(x: i32, y: i32) -> Hwnd {
    // SAFETY: plain query.
    unsafe { WindowFromPoint(POINT { x, y }) }.0 as Hwnd
}

/// The top-level window `w` belongs to (itself if it is one). Windows 11
/// Paint and browsers put their content in child windows of their own
/// processes, so "is this point on the measured program" compares roots.
pub fn root(w: Hwnd) -> Hwnd {
    // SAFETY: plain query; a null result means `w` is no window.
    unsafe { GetAncestor(hw(w), GA_ROOT) }.0 as Hwnd
}

/// The window `--hwnd` names (decimal or 0x hex), or else the first of
/// class `class`. Browsers share one class across every window the
/// person has open, so input meant for a test window names it exactly.
pub fn resolve(hwnd: Option<&str>, class: Option<&str>) -> Res<Hwnd> {
    match (hwnd, class) {
        (Some(h), _) => {
            let v = match h.strip_prefix("0x").or_else(|| h.strip_prefix("0X")) {
                Some(hex) => isize::from_str_radix(hex, 16),
                None => h.parse(),
            }
            .map_err(|_| format!("--hwnd: cannot read '{h}'"))?;
            if is_window(v) { Ok(v) } else { Err(format!("--hwnd {h} is not a window")) }
        }
        (None, Some(c)) => find_by_class(c).ok_or_else(|| format!("no window of class {c}")),
        (None, None) => Err("give --class or --hwnd".into()),
    }
}

/// The first window of class `class`, top-level or child, preferring one
/// that is shown.
pub fn find_by_class(class: &str) -> Option<Hwnd> {
    let mut hidden = None;
    for top in top_level_windows() {
        let top_cloaked = is_cloaked(top);
        for w in std::iter::once(top).chain(descendants(top)) {
            if class_name(w).eq_ignore_ascii_case(class) {
                if is_visible(w) && !top_cloaked {
                    return Some(w);
                }
                hidden.get_or_insert(w);
            }
        }
    }
    hidden
}

pub fn find_descendant_by_class(parent: Hwnd, class: &str) -> Option<Hwnd> {
    descendants(parent).into_iter().find(|&w| class_name(w).eq_ignore_ascii_case(class))
}

/// Every top-level window of class `class`.
pub fn top_level_by_class(class: &str) -> Vec<Hwnd> {
    top_level_windows().into_iter().filter(|&w| class_name(w).eq_ignore_ascii_case(class)).collect()
}

// -------------------------------------------------------------- processes

fn filetime_u64(f: FILETIME) -> u64 {
    ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64
}

/// The system time as a FILETIME value (100 ns units), comparable with
/// process creation times.
pub fn filetime_now() -> u64 {
    // SAFETY: plain call returning a value.
    filetime_u64(unsafe { GetSystemTimePreciseAsFileTime() })
}

/// An owned process handle, closed on drop.
pub struct Process {
    handle: HANDLE,
    pub pid: u32,
}

impl Drop for Process {
    fn drop(&mut self) {
        // SAFETY: the handle is owned by this value and closed only here.
        let _ = unsafe { CloseHandle(self.handle) };
    }
}

impl Process {
    /// Opens `pid` for waiting, querying and (if allowed) terminating.
    pub fn open(pid: u32) -> Option<Process> {
        let full = PROCESS_SYNCHRONIZE | PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION;
        let less = PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION;
        [full, less]
            .into_iter()
            .find_map(|rights: PROCESS_ACCESS_RIGHTS| {
                // SAFETY: plain call; the returned handle is owned by the Process.
                unsafe { OpenProcess(rights, false, pid) }.ok()
            })
            .map(|handle| Process { handle, pid })
    }

    /// True once the process has exited, waiting up to `ms`.
    pub fn wait(&self, ms: u32) -> bool {
        // SAFETY: waits on a handle this value owns.
        let r = unsafe { WaitForSingleObject(self.handle, ms) };
        r == WAIT_OBJECT_0
    }

    pub fn kill(&self) -> bool {
        // SAFETY: terminates through a handle this value owns.
        unsafe { TerminateProcess(self.handle, 1) }.is_ok()
    }

    /// Creation time as a FILETIME value.
    pub fn creation_time(&self) -> Option<u64> {
        let (mut c, mut e, mut k, mut u) = Default::default();
        // SAFETY: four FILETIME out-pointers to valid locals.
        unsafe { GetProcessTimes(self.handle, &mut c, &mut e, &mut k, &mut u) }.ok()?;
        Some(filetime_u64(c))
    }

    /// The executable's file name, lower case.
    pub fn image_name(&self) -> Option<String> {
        let mut buf = vec![0u16; 1024];
        let mut len = buf.len() as u32;
        // SAFETY: `buf` holds `len` units; the call writes at most that many
        // and stores the count written in `len`.
        unsafe { QueryFullProcessImageNameW(self.handle, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len) }
            .ok()?;
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        Some(path.rsplit('\\').next().unwrap_or(&path).to_ascii_lowercase())
    }
}

/// Starts `exe` with `args`, asking for its first window to be shown
/// without activation, without the busy-cursor feedback, and (with
/// `startpos`) at that position if it creates it at `CW_USEDEFAULT`.
/// The working folder is the executable's when the path names one.
pub fn launch(exe: &str, args: &str, startpos: Option<(i32, i32)>) -> Res<Process> {
    let line = if args.is_empty() { format!("\"{exe}\"") } else { format!("\"{exe}\" {args}") };
    let mut cmd = wide(&line);
    let dir = Path::new(exe).parent().filter(|p| !p.as_os_str().is_empty()).map(|p| wide(&p.to_string_lossy()));
    let mut si = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        dwFlags: STARTF_USESHOWWINDOW | STARTF_FORCEOFFFEEDBACK,
        wShowWindow: SW_SHOWNOACTIVATE.0 as u16,
        ..Default::default()
    };
    if let Some((x, y)) = startpos {
        si.dwFlags |= STARTF_USEPOSITION;
        si.dwX = x as u32;
        si.dwY = y as u32;
    }
    let mut pi = PROCESS_INFORMATION::default();
    let dir_ptr = dir.as_ref().map_or(PCWSTR::null(), |d| PCWSTR(d.as_ptr()));
    // SAFETY: `cmd` is a writable NUL-terminated buffer (CreateProcessW may
    // write into it), `dir` is NUL-terminated or null, and `si`/`pi` are
    // valid locals; all outlive the call.
    unsafe {
        CreateProcessW(
            PCWSTR::null(),
            Some(PWSTR(cmd.as_mut_ptr())),
            None,
            None,
            false,
            PROCESS_CREATION_FLAGS(0),
            None,
            dir_ptr,
            &si,
            &mut pi,
        )
    }
    .ctx(&format!("CreateProcessW({line})"))?;
    // SAFETY: the thread handle was just returned to us and is not used again.
    let _ = unsafe { CloseHandle(pi.hThread) };
    Ok(Process { handle: pi.hProcess, pid: pi.dwProcessId })
}

// --------------------------------------------------------- window detection

/// Which new top-level windows count as the launched program's window.
pub struct Filter {
    pub before: HashSet<Hwnd>,
    pub pid: u32,
    pub image: Option<String>,
    pub class: Option<String>,
    names: RefCell<HashMap<u32, Option<String>>>,
}

impl Filter {
    pub fn new(before: HashSet<Hwnd>, pid: u32, image: Option<String>, class: Option<String>) -> Self {
        Self { before, pid, image, class, names: RefCell::new(HashMap::new()) }
    }

    /// A window that did not exist before the launch, is top-level and
    /// unowned, belongs to the launched process (or to any process with
    /// the given image name) and has the given class. Visibility is
    /// checked separately because it changes.
    pub fn matches(&self, w: Hwnd) -> bool {
        if self.before.contains(&w) || !is_top_level(w) || owner(w) != 0 {
            return false;
        }
        let pid = window_pid(w);
        let process_ok = pid == self.pid
            || self.image.as_ref().is_some_and(|want| {
                let mut names = self.names.borrow_mut();
                let name = names.entry(pid).or_insert_with(|| Process::open(pid).and_then(|p| p.image_name()));
                name.as_deref() == Some(want.as_str())
            });
        process_ok && self.class.as_ref().is_none_or(|c| class_name(w).eq_ignore_ascii_case(c))
    }
}

pub struct Found {
    pub hwnd: Hwnd,
    /// QPC time the window was first seen shown.
    pub t: i64,
    /// Found by the hook's slow fallback scan rather than by an event:
    /// the time is late by up to the scan interval.
    pub late: bool,
}

/// Tight `EnumWindows` poll: checks every new top-level window for
/// visibility about every 250 us.
pub fn poll_for_window(filter: &Filter, deadline: i64) -> Option<Found> {
    let mut rejected: HashSet<Hwnd> = HashSet::new();
    let gap = clock::from_ms(0.25);
    loop {
        let pass = clock::now();
        for w in top_level_windows() {
            if rejected.contains(&w) {
                continue;
            }
            if !filter.matches(w) {
                rejected.insert(w);
                continue;
            }
            if is_shown(w) {
                return Some(Found { hwnd: w, t: clock::now(), late: false });
            }
        }
        if clock::now() > deadline {
            return None;
        }
        clock::wait_until(pass + gap);
    }
}

thread_local! {
    /// (window, QPC time, event) per WinEvent received on this thread.
    static EVENTS: RefCell<Vec<(Hwnd, i64, u32)>> = const { RefCell::new(Vec::new()) };
}

unsafe extern "system" fn on_win_event(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _thread: u32,
    _ms: u32,
) {
    let t = clock::now();
    if id_object == OBJID_WINDOW.0 && id_child == CHILDID_SELF as i32 && !hwnd.is_invalid() {
        EVENTS.with_borrow_mut(|v| v.push((hwnd.0 as Hwnd, t, event)));
    }
}

/// Out-of-context `EVENT_OBJECT_SHOW` and `EVENT_OBJECT_UNCLOAKED` hooks
/// for the calling thread, removed on drop. Events arrive while the
/// thread pumps messages (`wait_for_window`).
pub struct WinEventHook {
    hooks: Vec<HWINEVENTHOOK>,
}

impl Drop for WinEventHook {
    fn drop(&mut self) {
        for &h in &self.hooks {
            // SAFETY: each hook was installed by `install` and is removed once.
            let _ = unsafe { UnhookWinEvent(h) };
        }
        EVENTS.with_borrow_mut(Vec::clear);
    }
}

impl WinEventHook {
    pub fn install() -> Res<Self> {
        EVENTS.with_borrow_mut(Vec::clear);
        let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
        let mut hooks = Vec::new();
        for ev in [EVENT_OBJECT_SHOW, EVENT_OBJECT_UNCLOAKED] {
            // SAFETY: out-of-context hook with a callback that lives for the
            // whole program; it runs on this thread during message retrieval.
            let h = unsafe { SetWinEventHook(ev, ev, None, Some(on_win_event), 0, 0, flags) };
            if h.is_invalid() {
                return Err(format!("SetWinEventHook({ev:#x}) failed"));
            }
            hooks.push(h);
        }
        Ok(Self { hooks })
    }

    /// Pumps messages until a window passing `filter` is visible and
    /// uncloaked. Its time is that of its latest show or uncloak event.
    /// A scan every 20 ms catches a window whose event never came
    /// (reported as `late`).
    pub fn wait_for_window(&self, filter: &Filter, deadline: i64) -> Option<Found> {
        // Per candidate: latest event time, and the time it was last
        // checked and found not yet shown.
        let mut event_t: HashMap<Hwnd, i64> = HashMap::new();
        let mut not_yet: HashMap<Hwnd, i64> = HashMap::new();
        let mut rejected: HashSet<Hwnd> = HashSet::new();
        let scan_gap = clock::from_ms(20.0);
        let mut next_scan = clock::now() + scan_gap;
        loop {
            pump_messages(1);
            for (w, t, _) in EVENTS.with_borrow_mut(std::mem::take) {
                if rejected.contains(&w) {
                    continue;
                }
                if !filter.matches(w) {
                    rejected.insert(w);
                    continue;
                }
                let e = event_t.entry(w).or_insert(t);
                *e = (*e).max(t);
            }
            let mut best: Option<Found> = None;
            for (&w, &t) in &event_t {
                let check_t = clock::now();
                if !is_shown(w) {
                    not_yet.insert(w, check_t);
                    continue;
                }
                // Shown now but seen hidden or cloaked after its last event:
                // the event for the change has not been pumped yet. Its time
                // lies between that check and now; take now (at most one
                // loop turn late) unless the event arrives first.
                let t = match not_yet.get(&w) {
                    Some(&hidden_at) if hidden_at > t => check_t,
                    _ => t,
                };
                if best.as_ref().is_none_or(|b| t < b.t) {
                    best = Some(Found { hwnd: w, t, late: false });
                }
            }
            if best.is_some() {
                return best;
            }
            let now = clock::now();
            if now >= next_scan {
                next_scan = now + scan_gap;
                for w in top_level_windows() {
                    if event_t.contains_key(&w) || rejected.contains(&w) {
                        continue;
                    }
                    if filter.matches(w) && is_shown(w) {
                        return Some(Found { hwnd: w, t: clock::now(), late: true });
                    }
                }
            }
            if clock::now() > deadline {
                return None;
            }
        }
    }
}

/// Waits up to `ms` for input or a WinEvent, then dispatches everything
/// queued for this thread.
pub fn pump_messages(ms: u32) {
    // SAFETY: waits with no handles; then standard retrieval and dispatch
    // of this thread's messages into a local MSG.
    unsafe {
        MsgWaitForMultipleObjectsEx(None, ms, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

// ------------------------------------------------------------ real input

pub fn cursor_pos() -> Option<(i32, i32)> {
    let mut p = POINT::default();
    // SAFETY: writes one POINT into a valid local.
    unsafe { GetCursorPos(&mut p) }.ok()?;
    Some((p.x, p.y))
}

pub fn set_cursor_pos(x: i32, y: i32) {
    // SAFETY: plain call.
    let _ = unsafe { SetCursorPos(x, y) };
}

/// One absolute mouse event at desktop pixel (x, y) through `SendInput`:
/// moves the real pointer, plus `extra` (button) flags. The normalised
/// coordinate addresses the pixel's centre on the virtual desktop.
pub fn send_mouse(x: i32, y: i32, extra: MOUSE_EVENT_FLAGS) -> Res<()> {
    // SAFETY: plain queries.
    let (vx, vy, vw, vh) = unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    };
    if vw <= 0 || vh <= 0 {
        return Err("virtual screen size unavailable".into());
    }
    let norm = |p: i32, origin: i32, size: i32| ((((p - origin) as i64) * 65536 + 32768) / size as i64) as i32;
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: norm(x, vx, vw),
                dy: norm(y, vy, vh),
                mouseData: 0,
                dwFlags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK | extra,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    // SAFETY: one fully initialised INPUT and its size.
    let n = unsafe { SendInput(&[input], size_of::<INPUT>() as i32) };
    if n == 1 { Ok(()) } else { Err("SendInput was blocked (UIPI, or another desktop is active)".into()) }
}

pub const LEFT_DOWN: MOUSE_EVENT_FLAGS = MOUSEEVENTF_LEFTDOWN;
pub const LEFT_UP: MOUSE_EVENT_FLAGS = MOUSEEVENTF_LEFTUP;
pub const RIGHT_DOWN: MOUSE_EVENT_FLAGS = MOUSEEVENTF_RIGHTDOWN;
pub const RIGHT_UP: MOUSE_EVENT_FLAGS = MOUSEEVENTF_RIGHTUP;
pub const NO_BUTTON: MOUSE_EVENT_FLAGS = MOUSE_EVENT_FLAGS(0);

/// Presses the keys of a chord in order and releases them in reverse,
/// in one `SendInput` call so nothing can come between them. Each key is
/// (virtual key, extended); the extended flag tells navigation keys
/// (Page Up, Insert, arrows) from their number-pad twins.
pub fn send_chord(keys: &[(u16, bool)]) -> Res<()> {
    let event = |vk: u16, ext: bool, up: bool| {
        let mut flags = KEYBD_EVENT_FLAGS(0);
        if ext {
            flags |= KEYEVENTF_EXTENDEDKEY;
        }
        if up {
            flags |= KEYEVENTF_KEYUP;
        }
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT { wVk: VIRTUAL_KEY(vk), wScan: 0, dwFlags: flags, time: 0, dwExtraInfo: 0 },
            },
        }
    };
    let mut inputs: Vec<INPUT> = keys.iter().map(|&(vk, ext)| event(vk, ext, false)).collect();
    inputs.extend(keys.iter().rev().map(|&(vk, ext)| event(vk, ext, true)));
    // SAFETY: fully initialised INPUTs and their size.
    let n = unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
    if n as usize == inputs.len() {
        Ok(())
    } else {
        Err("SendInput was blocked (UIPI, or another desktop is active)".into())
    }
}

/// A process's private bytes now and its peak, from
/// `GetProcessMemoryInfo`, in bytes.
pub fn process_memory(pid: u32) -> Option<(u64, u64)> {
    // SAFETY: plain call; the handle is closed below.
    let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, false, pid) }.ok()?;
    let mut c = PROCESS_MEMORY_COUNTERS_EX { cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32, ..Default::default() };
    // SAFETY: `c` is a PROCESS_MEMORY_COUNTERS_EX whose `cb` gives its
    // size; the call fills at most that many bytes.
    let ok = unsafe {
        K32GetProcessMemoryInfo(h, &mut c as *mut PROCESS_MEMORY_COUNTERS_EX as *mut PROCESS_MEMORY_COUNTERS, c.cb)
    }
    .as_bool();
    // SAFETY: the handle was opened above and is closed once.
    let _ = unsafe { CloseHandle(h) };
    ok.then_some((c.PrivateUsage as u64, c.PeakPagefileUsage as u64))
}
