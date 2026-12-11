//! The text tool's glyphs, measured and drawn by GDI.
//!
//! Glyphs go into a 32-bit DIB section, white on black, and the coverage
//! is read from its green channel: aliased text gives 0 or 255, grayscale
//! antialiased text the levels between. ClearType is never asked for, so
//! the three channels agree. Sizes are points at 96 pixels per inch, the
//! image's resolution, whatever the screen's DPI.
//!
//! The editor breaks lines from `advances` (`GetTextExtentExPointW`) and
//! `render` draws each character at the x those gave it (`ExtTextOutW`
//! with explicit advances), so the caret and the glyphs agree. The DC,
//! the font and the bitmap are kept between calls and freed on drop.
//!
//! Every measuring and drawing call holds one lock for the whole process
//! ([`one_at_a_time`]): with two threads using the same font at once, each
//! with its own DC, `GetTextExtentExPointW` returned other advances than
//! when alone (Arial at 16 pixels: 10 for an "A" that is 11 and draws
//! 11), so the layout's character positions disagreed with GDI's.

use std::sync::{Mutex, MutexGuard};

use paint_core::editor::{Font, TextImage, TextRenderer, TextRun};
use windows::Win32::Foundation::{COLORREF, RECT, SIZE};
use windows::Win32::Graphics::Gdi::{
    ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CLIP_DEFAULT_PRECIS, CreateCompatibleDC,
    CreateDIBSection, CreateFontIndirectW, DEFAULT_CHARSET, DIB_RGB_COLORS, DeleteDC, DeleteObject, ETO_CLIPPED,
    ExtTextOutW, FW_BOLD, FW_NORMAL, GdiFlush, GetTextExtentExPointW, GetTextMetricsW, HBITMAP, HDC, HFONT, HGDIOBJ,
    LOGFONTW, NONANTIALIASED_QUALITY, OUT_DEFAULT_PRECIS, SelectObject, SetBkMode, SetTextColor, TEXTMETRICW,
    TRANSPARENT,
};
use windows::core::PCWSTR;

/// Held around every GDI text call; see the module's notes. Without it,
/// `glyphs_sit_where_the_measurements_put_them` fails in most runs of the
/// tests in parallel.
fn one_at_a_time() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct GdiText {
    dc: HDC,
    /// The font selected into `dc`, made for this `Font`.
    font: Option<(Font, HFONT)>,
    /// The DC's own font and bitmap, put back before ours are deleted.
    first_font: HGDIOBJ,
    first_bmp: HGDIOBJ,
    line_height: i32,
    bmp: HBITMAP,
    /// The DIB section's pixels, `bw` x `bh`, top-down.
    bits: *mut u32,
    bw: i32,
    bh: i32,
    units: Vec<u16>,
    dx: Vec<i32>,
}

// SAFETY: the memory DC, font and DIB section are process-wide GDI objects
// with no tie to the thread that made them; GDI asks only that one thread
// use them at a time, which the editor's mutex ensures. `bits` points into
// the DIB section this struct owns.
unsafe impl Send for GdiText {}

impl GdiText {
    pub fn new() -> Self {
        // SAFETY: a memory DC compatible with the screen; deleted in drop.
        let dc = unsafe { CreateCompatibleDC(None) };
        // SAFETY: `dc` is live. White text with no background box, so the
        // bitmap's black stays wherever no glyph covers it.
        unsafe {
            SetTextColor(dc, COLORREF(0x00FF_FFFF));
            SetBkMode(dc, TRANSPARENT);
        }
        Self {
            dc,
            font: None,
            first_font: HGDIOBJ::default(),
            first_bmp: HGDIOBJ::default(),
            line_height: 1,
            bmp: HBITMAP::default(),
            bits: std::ptr::null_mut(),
            bw: 0,
            bh: 0,
            units: Vec::new(),
            dx: Vec::new(),
        }
    }

    /// Selects `font` into the DC, making it unless it is the one already
    /// there.
    fn select(&mut self, font: &Font) {
        if self.font.as_ref().is_some_and(|(f, _)| f == font) {
            return;
        }
        let mut lf = LOGFONTW {
            lfHeight: -font.size_px(),
            lfWeight: if font.bold { FW_BOLD.0 } else { FW_NORMAL.0 } as i32,
            lfItalic: u8::from(font.italic),
            lfUnderline: u8::from(font.underline),
            lfCharSet: DEFAULT_CHARSET,
            lfOutPrecision: OUT_DEFAULT_PRECIS,
            lfClipPrecision: CLIP_DEFAULT_PRECIS,
            lfQuality: if font.antialias { ANTIALIASED_QUALITY } else { NONANTIALIASED_QUALITY },
            ..Default::default()
        };
        for (d, s) in lf.lfFaceName.iter_mut().zip(font.family.encode_utf16().take(31)) {
            *d = s;
        }
        // SAFETY: `lf` is a complete LOGFONTW; the face name stays
        // null-terminated (at most 31 units of 32).
        let hf = unsafe { CreateFontIndirectW(&lf) };
        if hf.is_invalid() {
            return;
        }
        // SAFETY: both handles are live; the font this replaces is deleted
        // only once it is no longer selected.
        let prev = unsafe { SelectObject(self.dc, hf.into()) };
        match self.font.take() {
            Some((_, old)) => {
                // SAFETY: ours, deselected just above.
                let _ = unsafe { DeleteObject(old.into()) };
            }
            None => self.first_font = prev,
        }
        let mut tm = TEXTMETRICW::default();
        // SAFETY: `tm` is a local the call fills.
        let ok = unsafe { GetTextMetricsW(self.dc, &mut tm) };
        self.line_height = if ok.as_bool() { tm.tmHeight.max(1) } else { font.size_px().max(1) };
        self.font = Some((font.clone(), hf));
    }

    /// Makes the DIB section at least `w` x `h`; returns whether it is.
    /// It is kept between calls, and made in steps of 128 pixels so a box
    /// growing a line at a time does not make a new one each time.
    fn ensure_bitmap(&mut self, w: i32, h: i32) -> bool {
        let fits = w <= self.bw && h <= self.bh && !self.bits.is_null();
        // One far larger than needed is given back.
        let wasteful = self.bw as i64 * self.bh as i64 > 4 * (w as i64 * h as i64).max(256 * 256);
        if fits && !wasteful {
            return true;
        }
        self.free_bitmap();
        let (nw, nh) = ((w.max(1) + 127) / 128 * 128, (h.max(1) + 127) / 128 * 128);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: nw,
                biHeight: -nh, // top-down rows
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        // SAFETY: `bmi` describes an nw x nh 32-bit DIB; `bits` receives
        // the pixel pointer, valid until the bitmap is deleted.
        let bmp = unsafe { CreateDIBSection(Some(self.dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) };
        let Ok(bmp) = bmp else { return false };
        if bits.is_null() {
            // SAFETY: just made, never selected.
            let _ = unsafe { DeleteObject(bmp.into()) };
            return false;
        }
        // SAFETY: both handles are live; the DC's own bitmap goes back
        // before this one is deleted.
        self.first_bmp = unsafe { SelectObject(self.dc, bmp.into()) };
        self.bmp = bmp;
        self.bits = bits.cast();
        self.bw = nw;
        self.bh = nh;
        true
    }

    fn free_bitmap(&mut self) {
        if !self.bits.is_null() {
            // SAFETY: deselect, then delete the bitmap this struct made.
            unsafe {
                SelectObject(self.dc, self.first_bmp);
                let _ = DeleteObject(self.bmp.into());
            }
            self.bits = std::ptr::null_mut();
            self.bw = 0;
            self.bh = 0;
        }
    }

    /// Draws `runs` into a `w` x `h` coverage image; `placed` puts each
    /// character at the run's `xs`, otherwise GDI advances by itself
    /// (for the tests that compare the two).
    fn draw(&mut self, font: &Font, runs: &[TextRun<'_>], w: u32, h: u32, placed: bool) -> TextImage {
        let _one = one_at_a_time();
        let (wi, hi) = (w as i32, h as i32);
        if w == 0 || h == 0 || !self.ensure_bitmap(wi, hi) {
            return TextImage { w, h, coverage: vec![0; (w * h) as usize] };
        }
        self.select(font);
        let stride = self.bw as usize;
        {
            // SAFETY: `bits` points at bw * bh pixels of the DIB section,
            // which lives until free_bitmap; GDI is not drawing into it
            // while this slice lives.
            let buf = unsafe { std::slice::from_raw_parts_mut(self.bits, stride * self.bh as usize) };
            for row in buf.chunks_exact_mut(stride).take(h as usize) {
                row[..w as usize].fill(0);
            }
        }
        // Clipped to the box, so nothing lands in the part of the bitmap
        // that is not cleared.
        let clip = RECT { left: 0, top: 0, right: wi, bottom: hi };
        for run in runs {
            if run.text.is_empty() {
                continue;
            }
            self.units.clear();
            self.dx.clear();
            for (i, c) in run.text.chars().enumerate() {
                self.units.extend(c.encode_utf16(&mut [0; 2]).iter());
                // A character's advance goes on its first unit; a second
                // (surrogate) unit advances nothing.
                self.dx.push(run.xs.get(i + 1).zip(run.xs.get(i)).map_or(0, |(b, a)| b - a));
                self.dx.resize(self.units.len(), 0);
            }
            let x = run.xs.first().copied().unwrap_or(0);
            let dx = placed.then_some(self.dx.as_ptr());
            // SAFETY: `units` holds the string's units and `dx` one advance
            // per unit; `clip` is a local.
            let _ = unsafe {
                ExtTextOutW(
                    self.dc,
                    x,
                    run.y,
                    ETO_CLIPPED,
                    Some(&clip),
                    PCWSTR(self.units.as_ptr()),
                    self.units.len() as u32,
                    dx,
                )
            };
        }
        // SAFETY: no arguments; GDI finishes drawing before the pixels are
        // read.
        let _ = unsafe { GdiFlush() };
        // SAFETY: as above; GDI is done with the bitmap.
        let buf = unsafe { std::slice::from_raw_parts(self.bits, stride * self.bh as usize) };
        let mut coverage = Vec::with_capacity((w * h) as usize);
        for row in buf.chunks_exact(stride).take(h as usize) {
            coverage.extend(row[..w as usize].iter().map(|&p| (p >> 8) as u8));
        }
        TextImage { w, h, coverage }
    }
}

impl TextRenderer for GdiText {
    fn line_height(&mut self, font: &Font) -> i32 {
        let _one = one_at_a_time();
        self.select(font);
        self.line_height
    }

    fn advances(&mut self, font: &Font, text: &str, out: &mut Vec<i32>) {
        out.clear();
        if text.is_empty() {
            return;
        }
        let _one = one_at_a_time();
        self.select(font);
        self.units.clear();
        self.units.extend(text.encode_utf16());
        self.dx.clear();
        self.dx.resize(self.units.len(), 0);
        let mut size = SIZE::default();
        // SAFETY: `units` and `dx` hold units.len() elements each; GDI
        // writes one extent per unit into `dx`.
        let ok = unsafe {
            GetTextExtentExPointW(
                self.dc,
                PCWSTR(self.units.as_ptr()),
                self.units.len() as i32,
                0,
                None,
                Some(self.dx.as_mut_ptr()),
                &mut size,
            )
        };
        if !ok.as_bool() {
            self.dx.fill(0);
        }
        // The extent after a character is the one at its last unit.
        let mut u = 0;
        for c in text.chars() {
            u += c.len_utf16();
            out.push(self.dx[u - 1]);
        }
    }

    fn render(&mut self, font: &Font, runs: &[TextRun<'_>], w: u32, h: u32) -> TextImage {
        self.draw(font, runs, w, h, true)
    }
}

impl Drop for GdiText {
    fn drop(&mut self) {
        let _one = one_at_a_time();
        self.free_bitmap();
        if let Some((_, hf)) = self.font.take() {
            // SAFETY: the DC's own font goes back before ours is deleted.
            unsafe {
                SelectObject(self.dc, self.first_font);
                let _ = DeleteObject(hf.into());
            }
        }
        // SAFETY: made in new, deleted once.
        let _ = unsafe { DeleteDC(self.dc) };
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use paint_core::{Button, Document, Editor, Mods, Pointer, ToolId, View};

    use super::*;

    fn font(family: &str, size_pt: u32) -> Font {
        Font { family: family.into(), size_pt, ..Font::default() }
    }

    /// Where each character boundary of `text` is when it is drawn from
    /// x = 0, as the editor's layout takes them.
    fn bounds(g: &mut GdiText, font: &Font, text: &str) -> Vec<i32> {
        let mut adv = Vec::new();
        g.advances(font, text, &mut adv);
        std::iter::once(0).chain(adv).collect()
    }

    /// The smallest rectangle `(x0, y0, x1, y1)`, ends excluded, holding
    /// every covered pixel.
    fn ink_box(img: &TextImage) -> Option<(u32, u32, u32, u32)> {
        let mut b: Option<(u32, u32, u32, u32)> = None;
        for y in 0..img.h {
            for x in 0..img.w {
                if img.coverage[(y * img.w + x) as usize] > 0 {
                    b = Some(match b {
                        None => (x, y, x + 1, y + 1),
                        Some((x0, y0, x1, y1)) => (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1)),
                    });
                }
            }
        }
        b
    }

    #[test]
    fn a_known_string_inks_its_line_and_nothing_else() {
        let mut g = GdiText::new();
        let f = font("Arial", 12);
        let lh = g.line_height(&f);
        // Arial at 16 pixels to the em: GDI's cell is about 1.15 ems.
        assert!((17..=19).contains(&lh), "line height {lh}");
        let a = bounds(&mut g, &f, "Hello");
        let b = bounds(&mut g, &f, "World");
        assert!(a.windows(2).all(|p| p[1] > p[0]), "every glyph advances: {a:?}");
        let (w, h) = (100u32, 3 * lh as u32);
        let img = g.render(
            &f,
            &[TextRun { text: "Hello", y: 0, xs: &a }, TextRun { text: "World", y: 2 * lh, xs: &b }],
            w,
            h,
        );
        assert!(img.coverage.iter().all(|&c| c == 0 || c == 255), "aliased: no grey");
        let line = |y0: i32| TextImage {
            w,
            h: lh as u32,
            coverage: img.coverage[(y0 as u32 * w) as usize..((y0 + lh) as u32 * w) as usize].to_vec(),
        };
        let (x0, y0, x1, y1) = ink_box(&line(0)).expect("Hello is drawn");
        assert!(x0 <= 2 && x1 as i32 <= a[5] + 1 && x1 as i32 >= a[5] - 3, "Hello spans 0..{}: {x0}..{x1}", a[5]);
        // Cap height to baseline: well inside the line's cell.
        assert!(y0 >= 1 && y1 as i32 <= lh - 2, "rows {y0}..{y1} of {lh}");
        assert!(ink_box(&line(lh)).is_none(), "the empty line between");
        let (_, _, x1, _) = ink_box(&line(2 * lh)).expect("World is drawn");
        assert!(x1 as i32 <= b[5] + 1);
        // Each glyph alone lies in its cell, give or take a pixel.
        for i in 0..5 {
            let one = &"Hello"[i..=i];
            let img = g.render(&f, &[TextRun { text: one, y: 0, xs: &a[i..=i + 1] }], w, lh as u32);
            let (x0, _, x1, _) = ink_box(&img).expect("a glyph");
            assert!(
                x0 as i32 >= a[i] - 1 && x1 as i32 <= a[i + 1] + 1,
                "{one}: ink {x0}..{x1}, cell {:?}",
                &a[i..=i + 1]
            );
        }
    }

    #[test]
    fn glyphs_sit_where_the_measurements_put_them() {
        let mut g = GdiText::new();
        let fonts = [
            font("Arial", 12),
            Font { antialias: true, ..font("Arial", 12) },
            Font { bold: true, underline: true, ..font("Courier New", 10) },
            Font { italic: true, antialias: true, ..font("Times New Roman", 20) },
            font("Tahoma", 9),
        ];
        let text = "Hello, wavy World! AVA Wo 0123";
        for f in &fonts {
            let xs = bounds(&mut g, f, text);
            let w = (xs[xs.len() - 1] + 16) as u32;
            let h = g.line_height(f) as u32;
            let run = [TextRun { text, y: 0, xs: &xs }];
            let placed = g.render(f, &run, w, h);
            assert!(ink_box(&placed).is_some(), "{f:?}");
            // GDI advancing by itself puts every glyph where the measured
            // boundaries do.
            let natural = g.draw(f, &run, w, h, false);
            assert!(placed == natural, "{f:?}: measured and drawn positions differ: {xs:?}");
            if !f.italic {
                // Drawn in two pieces at the measured x, the line is the
                // same pixels.
                let (a, b) = text.split_at(12);
                let split = g.render(
                    f,
                    &[TextRun { text: a, y: 0, xs: &xs[..=12] }, TextRun { text: b, y: 0, xs: &xs[12..] }],
                    w,
                    h,
                );
                assert!(split == placed, "{f:?}: a line drawn in two pieces differs");
            }
        }
    }

    #[test]
    fn antialiasing_is_grey_and_never_coloured() {
        let mut g = GdiText::new();
        for antialias in [false, true] {
            let f = Font { antialias, ..font("Arial", 16) };
            let xs = bounds(&mut g, &f, "Rounded glyphs");
            let img = g.render(&f, &[TextRun { text: "Rounded glyphs", y: 0, xs: &xs }], 200, 40);
            let grey = img.coverage.iter().filter(|&&c| c > 0 && c < 255).count();
            if antialias {
                assert!(grey > 20, "{grey} grey pixels");
            } else {
                assert_eq!(grey, 0);
            }
        }
    }

    #[test]
    fn sizes_are_points_at_96_dpi() {
        let mut g = GdiText::new();
        let small = g.line_height(&font("Arial", 12));
        let big = g.line_height(&font("Arial", 24));
        assert!((2 * small - big).abs() <= 2, "12 pt: {small}, 24 pt: {big}");
        // 72 pt is an inch: 96 pixels to the em.
        let xs = bounds(&mut g, &font("Arial", 72), "M");
        assert!((70..=90).contains(&xs[1]), "an M at 72 pt advances {}", xs[1]);
    }

    fn at(view: &View, x: i32, y: i32) -> Pointer {
        Pointer::at(view, x, y, Mods::default(), Duration::ZERO)
    }

    #[test]
    fn the_editor_wraps_and_writes_gdi_text() {
        let mut ed = Editor::new(Document::new(200, 100, 0xFFFF_FFFF), Box::new(GdiText::new()));
        let mut view = View::new(200, 100, 0);
        // Exactly the image: centred with no room to spare, it sits at the
        // view's top-left corner, so screen and image points agree.
        view.set_viewport(200, 100);
        let _ = ed.select_tool(ToolId::Text);
        let p = at(&view, 10, 10);
        let _ = ed.pointer_down(&mut view, p, Button::Left);
        let p = at(&view, 70, 20);
        let _ = ed.pointer_move(&mut view, p);
        let _ = ed.pointer_up(&mut view, p, Button::Left);
        let _ = ed.text_input("word word word");
        let (_, h) = ed.status_size().expect("a box is open");
        let lh = GdiText::new().line_height(ed.font());
        assert_eq!(h, 3 * lh, "three lines of one word each");
        let _ = ed.commit_pending();
        assert_eq!(ed.history().name(ed.history().current()), "Finish Text");
        let doc = ed.doc();
        let black_in = |y0: i32, y1: i32| (y0..y1).any(|y| (10..71).any(|x| doc.get(x, y) == Some(0xFF00_0000)));
        for k in 0..3 {
            assert!(black_in(10 + k * lh, 10 + (k + 1) * lh), "line {k}");
        }
        assert!(!black_in(10 + 3 * lh, 100));
        assert!((0..200).all(|x| (0..10).all(|y| doc.get(x, y) == Some(0xFFFF_FFFF))), "nothing above the box");
    }
}
