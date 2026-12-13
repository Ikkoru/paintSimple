//! The GDI presenter: the visible part of the canvas rendered by the CPU
//! into a view-sized 32-bit DIB section, then blitted. It draws the first
//! frame while the GPU device is still being created, and everything when
//! there is no GPU.

use paint_core::render::{Scene, ViewColors, render_region};
use paint_core::{Rect, View};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC,
    DeleteObject, HBITMAP, HDC, HGDIOBJ, SRCCOPY, SelectObject,
};

pub struct GdiPresenter {
    memdc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u32,
    w: i32,
    h: i32,
}

impl GdiPresenter {
    pub fn new() -> Self {
        // SAFETY: a memory DC compatible with the screen; freed in drop.
        let memdc = unsafe { CreateCompatibleDC(None) };
        Self { memdc, bmp: HBITMAP::default(), old: HGDIOBJ::default(), bits: std::ptr::null_mut(), w: 0, h: 0 }
    }

    fn ensure_size(&mut self, w: i32, h: i32) -> bool {
        if w <= 0 || h <= 0 {
            return false;
        }
        if w == self.w && h == self.h && !self.bits.is_null() {
            return true;
        }
        self.free_bitmap();
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // top-down rows, like the document
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        // SAFETY: bmi describes a w x h 32-bit DIB; `bits` receives the
        // pixel pointer, valid until the bitmap is deleted.
        let bmp = unsafe { CreateDIBSection(Some(self.memdc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) };
        let Ok(bmp) = bmp else { return false };
        self.bmp = bmp;
        self.bits = bits.cast();
        // SAFETY: both handles are live; the previous object is restored
        // before the bitmap is deleted.
        self.old = unsafe { SelectObject(self.memdc, bmp.into()) };
        self.w = w;
        self.h = h;
        true
    }

    fn free_bitmap(&mut self) {
        if !self.bits.is_null() {
            // SAFETY: deselect, then delete the bitmap this struct created.
            unsafe {
                SelectObject(self.memdc, self.old);
                let _ = DeleteObject(self.bmp.into());
            }
            self.bits = std::ptr::null_mut();
        }
    }

    /// Renders the view-client rectangle `r` and blits it to `hdc`.
    pub fn draw(&mut self, hdc: HDC, scene: &impl Scene, view: &View, r: Rect, colors: ViewColors) {
        let r = r.intersect(&Rect::new(0, 0, view.viewport_w, view.viewport_h));
        if r.is_empty() || !self.ensure_size(view.viewport_w, view.viewport_h) {
            return;
        }
        // SAFETY: `bits` points at w*h pixels owned by the DIB section,
        // which lives until free_bitmap; nothing else aliases it here.
        let buf = unsafe { std::slice::from_raw_parts_mut(self.bits, (self.w * self.h) as usize) };
        render_region(scene, view, r, colors, buf, self.w as usize);
        // SAFETY: both DCs are valid for the duration of the call.
        let _ = unsafe { BitBlt(hdc, r.x, r.y, r.w, r.h, Some(self.memdc), r.x, r.y, SRCCOPY) };
    }
}

impl Drop for GdiPresenter {
    fn drop(&mut self) {
        self.free_bitmap();
        // SAFETY: created in new, deleted once.
        let _ = unsafe { DeleteDC(self.memdc) };
    }
}
