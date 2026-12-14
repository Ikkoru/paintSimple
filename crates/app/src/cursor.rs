//! The pointer shapes over the canvas: the tools' cursors (`art`), each
//! enlarged to the UI scale with nearest-neighbour and made into a Win32
//! cursor the first time it is shown at that scale. The arrow, the I-beam
//! and the move and resize pointers are the system's, which follow the
//! user's pointer size and colour settings.
//!
//! The set lives in a thread-local of the UI thread, beside the app state,
//! so [`show`] can be called while the app state is borrowed.

use std::cell::RefCell;

use paint_core::editor::Cursor;
use windows::Win32::Foundation::FALSE;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS, DeleteObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, DestroyCursor, HCURSOR, ICONINFO, IDC_ARROW, IDC_IBEAM, IDC_SIZEALL, IDC_SIZENESW, IDC_SIZENS,
    IDC_SIZENWSE, IDC_SIZEWE, LoadCursorW, SetCursor,
};

use crate::art::{self, Sprite};

/// The tools' cursors and their hotspots, in the order of [`slot`]. The
/// hotspots are where tools/art/sprites.py's `CURSORS` puts each drawing's
/// point; a test reads that table, so the two cannot drift apart.
const ART: [(&Sprite, i32, i32); 7] = [
    (&art::CURSOR_PRECISE, 16, 16),
    (&art::CURSOR_PRECISE_DOTTED, 16, 16),
    (&art::CURSOR_PENCIL, 9, 24),
    (&art::CURSOR_FILL, 21, 25),
    (&art::CURSOR_PICKER, 9, 25),
    (&art::CURSOR_MAGNIFIER, 14, 14),
    (&art::CURSOR_AIRBRUSH, 10, 12),
];

/// The index in [`ART`] of a shape drawn from the app's art; `None` for
/// the system's.
fn slot(c: Cursor) -> Option<usize> {
    Some(match c {
        Cursor::Arrow
        | Cursor::IBeam
        | Cursor::Move
        | Cursor::SizeNS
        | Cursor::SizeWE
        | Cursor::SizeNWSE
        | Cursor::SizeNESW => return None,
        Cursor::Cross => 0,
        Cursor::DottedCross => 1,
        Cursor::Pencil => 2,
        Cursor::Fill => 3,
        Cursor::Picker => 4,
        Cursor::Magnifier => 5,
        Cursor::Airbrush => 6,
    })
}

#[derive(Default)]
struct Set {
    scale: i32,
    made: [Option<HCURSOR>; ART.len()],
    /// Cursors of a scale left behind, destroyed once another shape has
    /// replaced them on screen.
    stale: Vec<HCURSOR>,
}

thread_local! {
    static SET: RefCell<Set> = RefCell::new(Set { scale: 1, ..Default::default() });
}

/// The UI scale changed: cursors are made again at `s` as they are next
/// shown.
pub fn set_scale(s: i32) {
    SET.with_borrow_mut(|set| {
        if set.scale != s {
            set.scale = s;
            let old: Vec<HCURSOR> = set.made.iter_mut().filter_map(Option::take).collect();
            set.stale.extend(old);
        }
    });
}

/// Shows `c` as the pointer.
pub fn show(c: Cursor) {
    let h = SET.with_borrow_mut(|set| match slot(c) {
        Some(i) => {
            if set.made[i].is_none() {
                let (sprite, hx, hy) = ART[i];
                set.made[i] = make(sprite, hx, hy, set.scale);
            }
            set.made[i]
        }
        None => {
            let id = match c {
                Cursor::IBeam => IDC_IBEAM,
                Cursor::Move => IDC_SIZEALL,
                Cursor::SizeNS => IDC_SIZENS,
                Cursor::SizeWE => IDC_SIZEWE,
                Cursor::SizeNWSE => IDC_SIZENWSE,
                Cursor::SizeNESW => IDC_SIZENESW,
                _ => IDC_ARROW,
            };
            // SAFETY: a system cursor; shared, never freed.
            unsafe { LoadCursorW(None, id) }.ok()
        }
    });
    // SAFETY: `h` is a live cursor: a system one, or one of ours, which
    // stays alive until replaced on screen.
    unsafe { SetCursor(h) };
    SET.with_borrow_mut(|set| {
        for old in set.stale.drain(..) {
            // SAFETY: made by CreateIconIndirect, and no longer the one
            // shown: SetCursor above replaced it.
            let _ = unsafe { DestroyCursor(old) };
        }
    });
}

/// Destroys every cursor made; the arrow is shown first, so none of them
/// is on screen.
pub fn free_all() {
    show(Cursor::Arrow);
    set_scale(0);
    SET.with_borrow_mut(|set| {
        for old in set.stale.drain(..) {
            // SAFETY: made by CreateIconIndirect and not shown.
            let _ = unsafe { DestroyCursor(old) };
        }
    });
}

/// A cursor of `sprite` enlarged `s` times, hotspot at the centre of the
/// enlarged pixel `(hx, hy)`.
fn make(sprite: &Sprite, hx: i32, hy: i32, s: i32) -> Option<HCURSOR> {
    let (w, h) = (sprite.w * s, sprite.h * s);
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
    // The AND mask, one bit per pixel in rows padded to 16 bits: set
    // where the cursor is transparent. With a 32-bit colour bitmap
    // Windows draws from its alpha, but the mask must still be given.
    let row = (w as usize).div_ceil(16) * 2;
    let mut mask = vec![0u8; row * h as usize];
    let mut bits = std::ptr::null_mut();
    // SAFETY: `info` describes a top-down 32-bit DIB; `bits` receives its
    // pixel memory, which lives as long as the bitmap.
    let color = unsafe { CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0) }.ok()?;
    if bits.is_null() {
        // SAFETY: made above, not selected anywhere.
        let _ = unsafe { DeleteObject(color.into()) };
        return None;
    }
    // SAFETY: the DIB section holds w x h 32-bit pixels at `bits`, and
    // nothing else touches them until the bitmap is handed over below.
    let px = unsafe { std::slice::from_raw_parts_mut(bits.cast::<u32>(), (w * h) as usize) };
    for y in 0..h {
        for x in 0..w {
            let c = sprite.at(x / s, y / s);
            px[(y * w + x) as usize] = c;
            if c >> 24 == 0 {
                mask[y as usize * row + x as usize / 8] |= 0x80 >> (x % 8);
            }
        }
    }
    // SAFETY: `mask` holds h rows of `row` bytes, as a 1-bit bitmap of
    // w x h needs; CreateBitmap copies it.
    let and = unsafe { CreateBitmap(w, h, 1, 1, Some(mask.as_ptr().cast())) };
    let ii = ICONINFO {
        fIcon: FALSE,
        xHotspot: (hx * s + (s - 1) / 2) as u32,
        yHotspot: (hy * s + (s - 1) / 2) as u32,
        hbmMask: and,
        hbmColor: color,
    };
    // SAFETY: both bitmaps are valid; CreateIconIndirect copies them, so
    // they are deleted right after.
    let cursor = unsafe { CreateIconIndirect(&ii) };
    // SAFETY: ours, not selected into any DC.
    unsafe {
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(and.into());
    }
    cursor.ok().map(|i| HCURSOR(i.0))
}

#[cfg(test)]
mod tests {
    use windows::Win32::Graphics::Gdi::{
        BITMAP, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, GetDIBits, GetObjectW, HBITMAP, HGDIOBJ,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetIconInfo, HICON};

    use super::*;

    /// A bitmap's pixels as 32-bit top-down rows.
    fn read(bmp: HBITMAP) -> (i32, i32, Vec<u32>) {
        let mut b = BITMAP::default();
        // SAFETY: `b` is a local BITMAP of the size given.
        unsafe { GetObjectW(HGDIOBJ(bmp.0), size_of::<BITMAP>() as i32, Some((&raw mut b).cast())) };
        let (w, h) = (b.bmWidth, b.bmHeight);
        let mut info = BITMAPINFO {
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
        let mut px = vec![0u32; (w * h) as usize];
        // SAFETY: a memory DC for the call; `px` holds w x h pixels as
        // `info` describes, and the bitmap is not selected anywhere.
        unsafe {
            let dc = CreateCompatibleDC(None);
            GetDIBits(dc, bmp, 0, h as u32, Some(px.as_mut_ptr().cast()), &mut info, DIB_RGB_COLORS);
            let _ = DeleteDC(dc);
        }
        (w, h, px)
    }

    /// The hotspots are the points the drawings were made around, as
    /// tools/art/sprites.py's `CURSORS` gives them.
    #[test]
    fn hotspots_are_where_the_drawings_point() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/art/sprites.py");
        let src = std::fs::read_to_string(path).unwrap();
        let names = ["precise", "precise-dotted", "pencil", "fill-bucket", "eye-dropper", "magnifier", "airbrush"];
        for (name, &(_, hx, hy)) in names.iter().zip(&ART) {
            let key = format!("\"{name}\": ((");
            let at = src.find(&key).unwrap_or_else(|| panic!("{name} is not in CURSORS")) + key.len();
            let point: Vec<i32> =
                src[at..].split(')').next().unwrap().split(',').map(|n| n.trim().parse().unwrap()).collect();
            assert_eq!(point, [hx, hy], "{name}");
        }
    }

    /// Each cursor is its sprite enlarged pixel for pixel, with the
    /// hotspot on the enlarged hotspot pixel and the mask set exactly
    /// where the sprite is transparent.
    #[test]
    fn cursors_are_the_art_enlarged() {
        for s in [1, 2, 3] {
            for &(sprite, hx, hy) in &ART {
                let c = make(sprite, hx, hy, s).expect("cursor made");
                let mut ii = ICONINFO::default();
                // SAFETY: `c` is a live cursor; `ii` a local.
                unsafe { GetIconInfo(HICON(c.0), &mut ii) }.expect("icon info");
                assert_eq!((ii.xHotspot as i32 / s, ii.yHotspot as i32 / s), (hx, hy));
                let (w, h, color) = read(ii.hbmColor);
                assert_eq!((w, h), (32 * s, 32 * s));
                let (_, _, mask) = read(ii.hbmMask);
                for y in 0..h {
                    for x in 0..w {
                        let want = sprite.at(x / s, y / s);
                        let got = color[(y * w + x) as usize];
                        assert_eq!(got, want, "scale {s} at {x},{y}");
                        let masked = mask[(y * w + x) as usize] & 0xFF_FFFF != 0;
                        assert_eq!(masked, want == 0, "mask at scale {s}, {x},{y}");
                    }
                }
                // SAFETY: GetIconInfo's bitmaps are ours to delete; the
                // cursor was never shown.
                unsafe {
                    let _ = DeleteObject(ii.hbmColor.into());
                    let _ = DeleteObject(ii.hbmMask.into());
                    let _ = DestroyCursor(c);
                }
            }
        }
    }
}
