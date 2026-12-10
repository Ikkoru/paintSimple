//! Monitors: desktop rectangle, DPI, refresh rate; `psh monitors`.

use crate::args::Args;
use crate::win::{from_wide, wide};
use crate::{Res, dup};
use windows::Win32::Devices::Display::{
    DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL, DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_MODE_INFO,
    DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SDR_WHITE_LEVEL, DISPLAYCONFIG_SOURCE_DEVICE_NAME,
    DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, TRUE};
use windows::Win32::Graphics::Dwm::{DWM_TIMING_INFO, DwmGetCompositionTimingInfo};
use windows::Win32::Graphics::Gdi::{
    DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplayMonitors, EnumDisplaySettingsW, GetMonitorInfoW, HDC, HMONITOR,
    MONITORINFO, MONITORINFOEXW,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;
use windows::core::{BOOL, PCWSTR};

/// A rectangle in desktop coordinates, right and bottom exclusive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub l: i32,
    pub t: i32,
    pub r: i32,
    pub b: i32,
}

impl Rect {
    pub fn from_win(r: RECT) -> Self {
        Self { l: r.left, t: r.top, r: r.right, b: r.bottom }
    }
    pub fn w(&self) -> i32 {
        self.r - self.l
    }
    pub fn h(&self) -> i32 {
        self.b - self.t
    }
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.l && x < self.r && y >= self.t && y < self.b
    }
}

impl std::fmt::Display for Rect {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "({},{})-({},{}) {}x{}", self.l, self.t, self.r, self.b, self.w(), self.h())
    }
}

pub struct Monitor {
    /// GDI device name, `\\.\DISPLAYn`; DXGI outputs carry the same name.
    pub name: String,
    pub rect: Rect,
    pub work: Rect,
    pub dpi: u32,
    pub primary: bool,
    pub refresh_hz: Option<f64>,
}

unsafe extern "system" fn collect_monitor(hm: HMONITOR, _: HDC, _: *mut RECT, lp: LPARAM) -> BOOL {
    // SAFETY: `lp` is the address of the Vec that `monitors` passed in; it
    // outlives EnumDisplayMonitors, which calls back synchronously.
    let v = unsafe { &mut *(lp.0 as *mut Vec<HMONITOR>) };
    v.push(hm);
    TRUE
}

pub fn monitors() -> Vec<Monitor> {
    let mut handles: Vec<HMONITOR> = Vec::new();
    // SAFETY: the callback only pushes into `handles`, alive for the call.
    let _ = unsafe {
        EnumDisplayMonitors(None, None, Some(collect_monitor), LPARAM(&mut handles as *mut Vec<HMONITOR> as isize))
    };
    handles
        .into_iter()
        .filter_map(|hm| {
            let mut mi = MONITORINFOEXW::default();
            mi.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
            // SAFETY: `mi` is a MONITORINFOEXW whose cbSize says so; the call
            // fills at most that many bytes.
            let ok = unsafe { GetMonitorInfoW(hm, &mut mi as *mut MONITORINFOEXW as *mut MONITORINFO) };
            if !ok.as_bool() {
                return None;
            }
            let (mut dx, mut dy) = (0u32, 0u32);
            // SAFETY: two u32 out-pointers to valid locals.
            let _ = unsafe { GetDpiForMonitor(hm, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) };
            let name = from_wide(&mi.szDevice);
            Some(Monitor {
                refresh_hz: refresh_hz(&name),
                name,
                rect: Rect::from_win(mi.monitorInfo.rcMonitor),
                work: Rect::from_win(mi.monitorInfo.rcWork),
                dpi: dx,
                primary: mi.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
            })
        })
        .collect()
}

/// The refresh rate of the display path whose source is the GDI device
/// `gdi_name`, as the exact rational QueryDisplayConfig reports (e.g.
/// 59.94); falls back to EnumDisplaySettings' integer rate.
pub fn refresh_hz(gdi_name: &str) -> Option<f64> {
    exact_refresh_hz(gdi_name).or_else(|| {
        let mut dm = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
        let name = wide(gdi_name);
        // SAFETY: NUL-terminated name and a DEVMODEW whose dmSize is set.
        let ok = unsafe { EnumDisplaySettingsW(PCWSTR(name.as_ptr()), ENUM_CURRENT_SETTINGS, &mut dm) };
        (ok.as_bool() && dm.dmDisplayFrequency > 1).then_some(dm.dmDisplayFrequency as f64)
    })
}

fn exact_refresh_hz(gdi_name: &str) -> Option<f64> {
    let rr = display_path(gdi_name)?.targetInfo.refreshRate;
    (rr.Denominator != 0 && rr.Numerator != 0).then(|| rr.Numerator as f64 / rr.Denominator as f64)
}

/// SDR content brightness on an HDR (advanced colour) output, as a
/// multiple of 80 nits: DWM composes SDR content into the scRGB desktop
/// as linear sRGB times this factor.
pub fn sdr_white_scale(gdi_name: &str) -> Option<f64> {
    let p = display_path(gdi_name)?;
    let mut wl = DISPLAYCONFIG_SDR_WHITE_LEVEL::default();
    wl.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL;
    wl.header.size = size_of::<DISPLAYCONFIG_SDR_WHITE_LEVEL>() as u32;
    wl.header.adapterId = p.targetInfo.adapterId;
    wl.header.id = p.targetInfo.id;
    // SAFETY: the header starts a DISPLAYCONFIG_SDR_WHITE_LEVEL whose size
    // it states; the call fills that structure.
    if unsafe { DisplayConfigGetDeviceInfo(&mut wl.header) } != 0 || wl.SDRWhiteLevel == 0 {
        return None;
    }
    Some(wl.SDRWhiteLevel as f64 / 1000.0)
}

/// The active display path whose source is the GDI device `gdi_name`.
fn display_path(gdi_name: &str) -> Option<DISPLAYCONFIG_PATH_INFO> {
    let (mut np, mut nm) = (0u32, 0u32);
    // SAFETY: two u32 out-pointers to valid locals.
    if unsafe { GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut np, &mut nm) }.0 != 0 {
        return None;
    }
    let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); np as usize];
    let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); nm as usize];
    // SAFETY: the arrays hold `np` and `nm` elements, as the counts say;
    // the call writes back how many it filled.
    let r = unsafe {
        QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut np, paths.as_mut_ptr(), &mut nm, modes.as_mut_ptr(), None)
    };
    if r.0 != 0 {
        return None;
    }
    paths.truncate(np as usize);
    for p in &paths {
        let mut sn = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
        sn.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
        sn.header.size = size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32;
        sn.header.adapterId = p.sourceInfo.adapterId;
        sn.header.id = p.sourceInfo.id;
        // SAFETY: the header starts a DISPLAYCONFIG_SOURCE_DEVICE_NAME whose
        // size it states; the call fills that structure.
        if unsafe { DisplayConfigGetDeviceInfo(&mut sn.header) } != 0 {
            continue;
        }
        if from_wide(&sn.viewGdiDeviceName).eq_ignore_ascii_case(gdi_name) {
            return Some(*p);
        }
    }
    None
}

pub fn run(argv: &[String]) -> Res<()> {
    let mut a = Args::new(argv);
    let measure = a.flag("--measure");
    a.finish()?;
    let outputs = dup::list_outputs().unwrap_or_default();
    println!("monitors (desktop coordinates in physical pixels):");
    for (i, m) in monitors().iter().enumerate() {
        let out = outputs.iter().find(|o| o.name.eq_ignore_ascii_case(&m.name));
        let hdr = match out {
            Some(o) if o.hdr => format!(
                "  HDR{}",
                sdr_white_scale(&m.name).map_or(String::new(), |k| format!(" (SDR white {:.0} nits)", k * 80.0))
            ),
            _ => String::new(),
        };
        println!(
            "  {i}: {}  {}  work {}  dpi {} ({}%, ui scale {})  rotation {}  refresh {}{hdr}{}{}",
            m.name,
            m.rect,
            m.work,
            m.dpi,
            m.dpi * 100 / 96,
            (m.dpi as f64 / 96.0).round().max(1.0),
            out.map_or("?", |o| o.rotation.name()),
            m.refresh_hz.map_or("?".to_string(), |h| format!("{h:.3} Hz")),
            if m.primary { "  primary" } else { "" },
            out.map_or(String::new(), |o| format!("  [{}]", o.adapter_name)),
        );
    }
    if measure {
        println!("measured refresh (WaitForVBlank for 4 s on every output at once):");
        let handles: Vec<_> = outputs
            .iter()
            .cloned()
            .map(|o| std::thread::spawn(move || (o.name.clone(), dup::measure_vblank_ms(&o, 4.0))))
            .collect();
        for h in handles {
            match h.join() {
                Ok((name, Ok(ms))) => println!("  {name}: period {ms:.4} ms = {:.3} Hz", 1000.0 / ms),
                Ok((name, Err(e))) => println!("  {name}: {e}"),
                Err(_) => println!("  measurement thread panicked"),
            }
        }
        if let Some((period, compose)) = dwm_timing() {
            println!(
                "  DWM composition clock (DwmGetCompositionTimingInfo): period {period:.4} ms, compose rate {compose}"
            );
        }
    }
    Ok(())
}

/// DWM's own refresh period (ms) and composition rate.
fn dwm_timing() -> Option<(f64, String)> {
    let mut ti = DWM_TIMING_INFO { cbSize: size_of::<DWM_TIMING_INFO>() as u32, ..Default::default() };
    // SAFETY: a DWM_TIMING_INFO whose cbSize is set; a null window asks for
    // the desktop's composition timing (the only form Windows 8.1+ accepts).
    unsafe { DwmGetCompositionTimingInfo(HWND::default(), &mut ti) }.ok()?;
    let r = ti.rateCompose;
    Some((
        crate::clock::to_ms(ti.qpcRefreshPeriod as i64),
        if r.uiDenominator == 0 {
            "?".to_string()
        } else {
            format!("{:.3} Hz", r.uiNumerator as f64 / r.uiDenominator as f64)
        },
    ))
}
