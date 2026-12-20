//! Where an input method (Japanese, Chinese, Korean) composes: at the
//! caret, in the text's font.
//!
//! The app draws its own carets, so Windows knows of none, and a
//! composition window nobody has placed opens in a corner of the screen.
//! The windows that take text place it on `WM_IME_STARTCOMPOSITION`; the
//! main one also while the composition lasts, as the caret moves with the
//! view and with text already accepted.
//!
//! The main window has no input method while no text box is open
//! ([`allow`]): it would take the keys that mean something else then, and
//! compose text that goes nowhere.
//!
//! These calls send messages, so they run between borrows of the app's
//! state (`ui`).

use paint_core::Rect;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::LOGFONTW;
use windows::Win32::UI::Input::Ime::{
    CFS_RECT, COMPOSITIONFORM, CPS_CANCEL, GCS_COMPSTR, HIMC, IACE_DEFAULT, ImmAssociateContextEx,
    ImmGetCompositionFontW, ImmGetCompositionStringW, ImmGetCompositionWindow, ImmGetContext, ImmNotifyIME,
    ImmReleaseContext, ImmSetCompositionFontW, ImmSetCompositionStringW, ImmSetCompositionWindow, NI_COMPOSITIONSTR,
    SCS_SETSTR,
};

/// Where a composition goes, in its window's client pixels.
#[derive(Clone, Copy, Debug)]
pub struct Spot {
    /// Its top-left corner.
    pub at: POINT,
    /// The room it has: text too long for one line goes on from the
    /// area's start.
    pub area: RECT,
}

impl Spot {
    /// The spot at `caret` in text that wraps within `text`, both in
    /// client pixels of a window of `size`; a caret out of view gets the
    /// nearest place in it. Beyond the text's last line the area reaches
    /// the window's edge, since a text box grows only as text arrives; so
    /// it does along a line too narrow to compose in.
    pub fn new(caret: Rect, text: Rect, (w, h): (i32, i32), vertical: bool) -> Self {
        let x = caret.x.min(w - caret.w).max(0);
        let y = caret.y.min(h - caret.h).max(0);
        // Along the line, from the text's start to its end.
        let along = |start: i32, end: i32, at: i32, edge: i32, line: i32| {
            let start = start.clamp(0, at);
            let end = end.min(edge);
            (start, if end - start < 4 * line || end <= at { edge } else { end })
        };
        let area = if vertical {
            let (top, bottom) = along(text.y, text.bottom(), y, h, caret.w);
            RECT { left: 0, top, right: x + caret.w, bottom }
        } else {
            let (left, right) = along(text.x, text.right(), x, w, caret.h);
            RECT { left, top: y, right, bottom: h }
        };
        Self { at: POINT { x, y }, area }
    }

    pub fn offset(self, dx: i32, dy: i32) -> Self {
        let Self { at, area: r } = self;
        Self {
            at: POINT { x: at.x + dx, y: at.y + dy },
            area: RECT { left: r.left + dx, top: r.top + dy, right: r.right + dx, bottom: r.bottom + dy },
        }
    }
}

/// Puts `hwnd`'s composition window at `spot`, in `font`.
pub fn place(hwnd: HWND, spot: &Spot, font: &LOGFONTW) {
    // SAFETY: our own window; the context is given back below.
    let himc = unsafe { ImmGetContext(hwnd) };
    if himc.is_invalid() {
        return;
    }
    let form = COMPOSITIONFORM { dwStyle: CFS_RECT, ptCurrentPos: spot.at, rcArea: spot.area };
    // SAFETY: a live context; the structures are complete and copied.
    unsafe {
        let _ = ImmSetCompositionFontW(himc, font);
        let _ = ImmSetCompositionWindow(himc, &form);
        let _ = ImmReleaseContext(hwnd, himc);
    }
}

/// Ends `hwnd`'s composition and returns its text as it stands, not yet
/// accepted. The text is read and the composition cancelled, rather than
/// completed, since an input method asked to complete one may deliver the
/// text only once the click or command that ended it is done.
pub fn take(hwnd: HWND) -> String {
    // SAFETY: our own window; the context is given back below.
    let himc = unsafe { ImmGetContext(hwnd) };
    if himc.is_invalid() {
        return String::new();
    }
    // SAFETY: a live context; without a buffer the call returns the
    // text's size in bytes, or a negative error.
    let bytes = unsafe { ImmGetCompositionStringW(himc, GCS_COMPSTR, None, 0) };
    let mut units = vec![0u16; bytes.max(0) as usize / 2];
    // SAFETY: the buffer holds the size passed.
    let got = unsafe {
        ImmGetCompositionStringW(himc, GCS_COMPSTR, Some(units.as_mut_ptr().cast()), (units.len() * 2) as u32)
    };
    units.truncate(got.max(0) as usize / 2);
    // SAFETY: the live context, given back after its last use.
    unsafe {
        let _ = ImmNotifyIME(himc, NI_COMPOSITIONSTR, CPS_CANCEL, 0);
        let _ = ImmReleaseContext(hwnd, himc);
    }
    String::from_utf16_lossy(&units)
}

/// Makes `text` the composition in `hwnd`, for the tests that drive the
/// app; returns whether the input method took it.
pub fn compose(hwnd: HWND, text: &str) -> bool {
    let units: Vec<u16> = text.encode_utf16().collect();
    // SAFETY: our own window and its context, and a buffer of the size
    // passed.
    unsafe {
        let himc = ImmGetContext(hwnd);
        if himc.is_invalid() {
            return false;
        }
        let size = (units.len() * 2) as u32;
        let ok = ImmSetCompositionStringW(himc, SCS_SETSTR, Some(units.as_ptr().cast()), size, None, 0);
        let _ = ImmReleaseContext(hwnd, himc);
        ok.as_bool()
    }
}

/// Gives `hwnd` its input method, or takes it away.
pub fn allow(hwnd: HWND, on: bool) {
    // SAFETY: our own window; with IACE_DEFAULT the context passed is
    // ignored and the thread's own comes back.
    let _ = unsafe { ImmAssociateContextEx(hwnd, HIMC::default(), if on { IACE_DEFAULT } else { 0 }) };
}

/// Where Windows has `hwnd`'s composition and in which font, for the
/// tests that drive the app: the position, the area, the font's em height,
/// the turn of its lines and its name, with tabs between; empty when the
/// window has no input method. Only its own process can ask.
pub fn report(hwnd: HWND) -> String {
    // SAFETY: our own window; the context is given back below.
    let himc = unsafe { ImmGetContext(hwnd) };
    if himc.is_invalid() {
        return String::new();
    }
    let (mut form, mut font) = (COMPOSITIONFORM::default(), LOGFONTW::default());
    // SAFETY: a live context and two locals to fill.
    unsafe {
        let _ = ImmGetCompositionWindow(himc, &mut form);
        let _ = ImmGetCompositionFontW(himc, &mut font);
        let _ = ImmReleaseContext(hwnd, himc);
    }
    let (p, r) = (form.ptCurrentPos, form.rcArea);
    let len = font.lfFaceName.iter().position(|&c| c == 0).unwrap_or(font.lfFaceName.len());
    let name = String::from_utf16_lossy(&font.lfFaceName[..len]);
    let numbers = [p.x, p.y, r.left, r.top, r.right, r.bottom, -font.lfHeight, font.lfEscapement];
    numbers.map(|n| n.to_string()).join("\t") + "\t" + &name
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEW: (i32, i32) = (800, 600);

    fn spot(caret: Rect, text: Rect, vertical: bool) -> ((i32, i32), (i32, i32, i32, i32)) {
        let s = Spot::new(caret, text, VIEW, vertical);
        ((s.at.x, s.at.y), (s.area.left, s.area.top, s.area.right, s.area.bottom))
    }

    #[test]
    fn composes_at_the_caret_and_wraps_in_the_box() {
        let text = Rect::new(100, 50, 300, 200);
        assert_eq!(spot(Rect::new(180, 70, 1, 20), text, false), ((180, 70), (100, 70, 400, 600)));
        // Vertical: the column of the caret, going on to its left.
        assert_eq!(spot(Rect::new(360, 90, 20, 1), text, true), ((360, 90), (0, 50, 380, 250)));
    }

    #[test]
    fn a_box_too_narrow_to_compose_in_gives_up_its_edge() {
        let text = Rect::new(100, 50, 30, 30);
        assert_eq!(spot(Rect::new(110, 50, 1, 20), text, false).1, (100, 50, 800, 600));
        assert_eq!(spot(Rect::new(110, 60, 20, 1), text, true).1, (0, 50, 130, 600));
    }

    #[test]
    fn a_caret_out_of_view_composes_at_its_nearest_place() {
        // Scrolled off to the top left, then off to the bottom right.
        let (at, area) = spot(Rect::new(-40, -80, 1, 20), Rect::new(-300, -100, 280, 60), false);
        assert_eq!((at, area), ((0, 0), (0, 0, 800, 600)));
        let (at, area) = spot(Rect::new(900, 700, 1, 20), Rect::new(850, 690, 300, 60), false);
        assert_eq!((at, area), ((799, 580), (799, 580, 800, 600)));
    }
}
