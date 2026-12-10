//! `psh selfcheck`: tests the desktop-to-texture mapping. For every
//! monitor, compares Desktop Duplication's image with a GDI copy of the
//! screen under each of the four rotation mappings; the output's own
//! rotation must give (nearly) no differences and the others many.

use crate::args::Args;
use crate::display::Rect;
use crate::dup::{self, Acquired, Duplicator, Rotation};
use crate::{Ctx, Res, clock};
use std::ffi::c_void;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
    DeleteDC, DeleteObject, GdiFlush, GetDC, ReleaseDC, SRCCOPY, SelectObject,
};

/// The rectangle of the screen as GDI sees it, 0xRRGGBB per pixel, rows
/// top to bottom.
fn gdi_capture(r: Rect) -> Res<Vec<u32>> {
    let (w, h) = (r.w(), r.h());
    let bi = BITMAPINFO {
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
    let mut bits: *mut c_void = std::ptr::null_mut();
    // SAFETY: a screen DC and a memory DC, a 32-bit top-down DIB section of
    // w x h selected into it, one BitBlt from the screen, then everything
    // released in reverse order; `bits` is read only while the DIB lives.
    unsafe {
        let screen = GetDC(None);
        let mem = CreateCompatibleDC(Some(screen));
        let dib = CreateDIBSection(Some(screen), &bi, DIB_RGB_COLORS, &mut bits, None, 0);
        let out = match dib {
            Ok(dib) => {
                let old = SelectObject(mem, dib.into());
                let blt = BitBlt(mem, 0, 0, w, h, Some(screen), r.l, r.t, SRCCOPY | CAPTUREBLT);
                let _ = GdiFlush();
                let px = blt.ctx("BitBlt").map(|()| {
                    std::slice::from_raw_parts(bits as *const u32, (w * h) as usize)
                        .iter()
                        .map(|v| v & 0x00FF_FFFF)
                        .collect()
                });
                SelectObject(mem, old);
                let _ = DeleteObject(dib.into());
                px
            }
            Err(e) => Err(format!("CreateDIBSection: {e}")),
        };
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        out
    }
}

/// Writes 0xRRGGBB pixels as raw little-endian u32 (B, G, R, 0 bytes).
fn dump(dir: &str, name: &str, w: u32, h: u32, px: &[u32]) -> Res<()> {
    let path = std::path::Path::new(dir).join(format!("{name}-{w}x{h}.bgrx"));
    let bytes: Vec<u8> = px.iter().flat_map(|v| v.to_le_bytes()).collect();
    std::fs::write(&path, bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    println!("    wrote {}", path.display());
    Ok(())
}

pub fn run(argv: &[String]) -> Res<()> {
    let mut a = Args::new(argv);
    let dump_dir = a.value("--dump")?;
    a.finish()?;
    let outputs = dup::list_outputs()?;
    println!("Desktop Duplication against a GDI screen copy, every second pixel in each direction:");
    let mut bad = 0;
    for o in &outputs {
        let mut d = Duplicator::new(o, 1)?;
        let deadline = clock::now() + clock::from_ms(3000.0);
        while !d.has_image() && clock::now() < deadline {
            d.acquire(500, 0)?;
        }
        if !d.has_image() {
            println!("  {}: no frame within 3 s", o.name);
            bad += 1;
            continue;
        }
        let gdi = gdi_capture(o.rect)?;
        // Bring the duplicated image up to the moment of the GDI copy.
        for _ in 0..20 {
            if matches!(d.acquire(50, 0)?, Acquired::Timeout) {
                break;
            }
        }
        let (tw, th, px) = d.snapshot(0)?;
        let (w, h) = (o.rect.w(), o.rect.h());
        println!("  {} {} rotation {} (texture {tw}x{th}, {}):", o.name, o.rect, o.rotation.name(), d.describe());
        if let Some(dir) = &dump_dir {
            let stem = o.name.trim_start_matches(['\\', '.']);
            dump(dir, &format!("{stem}-gdi"), o.rect.w() as u32, o.rect.h() as u32, &gdi)?;
            dump(dir, &format!("{stem}-dup"), tw, th, &px)?;
        }
        let mut best: Option<(Rotation, f64)> = None;
        for rot in Rotation::ALL {
            if rot.texture_size(w, h) != (tw as i32, th as i32) {
                println!("    mapping {:>8}: n/a, texture size does not fit", rot.name());
                continue;
            }
            let (mut n, mut differ, mut far) = (0u64, 0u64, 0u64);
            for dy in (0..h).step_by(2) {
                for dx in (0..w).step_by(2) {
                    let g = gdi[(dy * w + dx) as usize];
                    let (tx, ty) = rot.to_texture(dx, dy, w, h);
                    let v = px[(ty as u32 * tw + tx as u32) as usize];
                    n += 1;
                    if v != g {
                        differ += 1;
                        if !dup::color_close(v, g, 2) {
                            far += 1;
                        }
                    }
                }
            }
            let pct = 100.0 * differ as f64 / n as f64;
            println!(
                "    mapping {:>8}: {pct:6.2}% of {n} pixels differ ({:.2}% by more than 2 per channel)",
                rot.name(),
                100.0 * far as f64 / n as f64
            );
            if best.is_none_or(|(_, b)| pct < b) {
                best = Some((rot, pct));
            }
        }
        match best {
            Some((r, pct)) if r == o.rotation && pct < 5.0 => println!("    OK: the output's own rotation matches"),
            Some((r, pct)) => {
                bad += 1;
                println!("    FAIL: best mapping is {} ({pct:.2}%), output says {}", r.name(), o.rotation.name());
            }
            None => bad += 1,
        }
    }
    if bad == 0 { Ok(()) } else { Err(format!("{bad} output(s) failed the check")) }
}
