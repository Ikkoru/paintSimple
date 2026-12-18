//! Edit > Cut, Copy and Paste through the Windows clipboard (PLAN.md,
//! Services). Copy puts the selection there twice: as "PNG", which keeps
//! alpha everywhere it is read, and as `CF_DIBV5` with straight alpha,
//! from which Windows makes `CF_DIB` and `CF_BITMAP` for programs that ask
//! for those. Paste takes "PNG" first, then `CF_DIBV5`, then `CF_DIB`
//! (which Windows makes from a `CF_BITMAP`), then a picture file put there
//! as a file (Explorer's Copy), read through `transfer`. With a text box
//! open, Paste types the clipboard's text into it instead.
//!
//! Encoding and decoding run on a worker; the clipboard itself is opened
//! only on the UI thread, with the main window as its owner.

use std::sync::OnceLock;

use paint_core::dib;
use paint_core::editor::Pixels;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::{CF_BITMAP, CF_DIB, CF_DIBV5, CF_HDROP, CF_UNICODETEXT, OleGetClipboard};
use windows::core::w;

use crate::dialogs::{Answer, Buttons, Icon};
use crate::files;
use crate::jobs::{self, Com};
use crate::ui;

/// The registered "PNG" clipboard format.
fn png_format() -> u32 {
    static PNG: OnceLock<u32> = OnceLock::new();
    // SAFETY: registers (or looks up) a format by a static name.
    *PNG.get_or_init(|| unsafe { RegisterClipboardFormatW(w!("PNG")) })
}

/// Opens the clipboard for the main window. Another program may hold it
/// for a moment, so a few tries are made.
fn open() -> Result<Clipboard, String> {
    let owner = ui::main_window();
    for _ in 0..5 {
        // SAFETY: opens for our own window; closed by `Clipboard`'s drop.
        if unsafe { OpenClipboard(Some(owner)) }.is_ok() {
            return Ok(Clipboard);
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    Err("Another program is using the Clipboard.".to_string())
}

/// The clipboard, open until dropped.
struct Clipboard;

impl Drop for Clipboard {
    fn drop(&mut self) {
        // SAFETY: this thread opened the clipboard.
        let _ = unsafe { CloseClipboard() };
    }
}

impl Clipboard {
    /// A copy of the bytes the clipboard holds in `format`.
    fn bytes(&self, format: u32) -> Option<Vec<u8>> {
        // SAFETY: the clipboard is open; the handle belongs to the
        // clipboard and is only read, between GlobalLock and GlobalUnlock.
        unsafe {
            let h = HGLOBAL(GetClipboardData(format).ok()?.0);
            let size = GlobalSize(h);
            let p = GlobalLock(h) as *const u8;
            if p.is_null() {
                return None;
            }
            let v = std::slice::from_raw_parts(p, size).to_vec();
            let _ = GlobalUnlock(h);
            Some(v)
        }
    }

    fn text(&self) -> Option<String> {
        let b = self.bytes(u32::from(CF_UNICODETEXT.0))?;
        let units: Vec<u16> = b.as_chunks::<2>().0.iter().map(|&c| u16::from_le_bytes(c)).collect();
        let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
        Some(String::from_utf16_lossy(&units[..end]))
    }

    /// Puts `bytes` on the clipboard as `format`; the clipboard owns the
    /// memory from then on.
    fn put(&self, format: u32, bytes: &[u8]) -> Result<(), String> {
        // SAFETY: a fresh moveable block, filled within bounds while
        // locked; SetClipboardData takes ownership on success, and it is
        // freed here on failure.
        unsafe {
            let h = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1)).map_err(|e| e.message())?;
            let p = GlobalLock(h) as *mut u8;
            if p.is_null() {
                let _ = GlobalFree(Some(h));
                return Err("Out of memory.".to_string());
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
            let _ = GlobalUnlock(h);
            if let Err(e) = SetClipboardData(format, Some(HANDLE(h.0))) {
                let _ = GlobalFree(Some(h));
                return Err(e.message());
            }
        }
        Ok(())
    }
}

fn available(format: u32) -> bool {
    // SAFETY: a query with no side effects.
    unsafe { IsClipboardFormatAvailable(format) }.is_ok()
}

/// Edit > Cut.
pub fn cut() {
    if files::busy() {
        return;
    }
    let mut image = None;
    ui::editor_do(|ed, _| {
        let (p, r) = ed.cut();
        image = p;
        r
    });
    if let Some(image) = image {
        put_image(image);
    }
}

/// Edit > Copy.
pub fn copy() {
    if files::busy() {
        return;
    }
    if let Some(image) = ui::with_editor(|ed, _| ed.copy_selection()).flatten() {
        put_image(image);
    }
}

/// Encodes `image` on a worker, then puts it on the clipboard. Without a
/// PNG encoder the DIB goes alone.
fn put_image(image: Pixels) {
    jobs::spawn(
        Com::Yes,
        move || (crate::codec::encode_png_bytes(&image).ok(), dib::encode_v5(&image)),
        |(png, dib): (Option<Vec<u8>>, Vec<u8>)| {
            let r = open().and_then(|c| {
                // SAFETY: the clipboard is open; emptying makes our window
                // its owner.
                unsafe { EmptyClipboard() }.map_err(|e| e.message())?;
                if let Some(png) = &png {
                    c.put(png_format(), png)?;
                }
                c.put(u32::from(CF_DIBV5.0), &dib)
            });
            if let Err(e) = r {
                files::ask(&format!("Failed to copy to the Clipboard.\n\n{e}"), Buttons::Ok, Icon::Error);
            }
        },
    );
}

/// Edit > Paste.
pub fn paste() {
    if files::busy() {
        return;
    }
    let text_box = ui::with_editor(|ed, _| ed.has_text_box()).unwrap_or(false);
    let clip = match open() {
        Ok(c) => c,
        Err(e) => {
            files::ask(&format!("Error getting the Clipboard Data!\n\n{e}"), Buttons::Ok, Icon::Error);
            return;
        }
    };
    if text_box {
        if let Some(text) = clip.text() {
            drop(clip);
            ui::editor_do(|ed, _| ed.text_input(&text));
        }
        return;
    }
    let png = available(png_format()).then(|| clip.bytes(png_format())).flatten();
    let dib = clip.bytes(u32::from(CF_DIBV5.0)).or_else(|| clip.bytes(u32::from(CF_DIB.0)));
    drop(clip);
    if png.is_none() && dib.is_none() {
        // SAFETY: OLE was started on this thread with the window
        // (`transfer::register`); the data object is read and released here.
        let taken = unsafe { OleGetClipboard() }.ok().and_then(|o| crate::transfer::read(&o));
        match taken {
            Some(t) => paste_transfer(t),
            None => {
                files::ask(
                    "The information on the Clipboard can't be inserted into paintSimple.",
                    Buttons::Ok,
                    Icon::Error,
                );
            }
        }
        return;
    }
    jobs::spawn(
        Com::Yes,
        move || {
            let from_png = png.as_deref().map(crate::codec::decode_bytes);
            match (from_png, dib) {
                (Some(Ok(d)), _) => Ok(d.image),
                (_, Some(b)) => dib::decode(&b),
                (Some(Err(e)), None) => Err(e),
                (None, None) => Err("The Clipboard holds no picture.".to_string()),
            }
        },
        |r| match r {
            Ok(image) => paste_pixels(image),
            Err(e) => {
                files::ask(
                    &format!("The information on the Clipboard can't be inserted into paintSimple.\n\n{e}"),
                    Buttons::Ok,
                    Icon::Error,
                );
            }
        },
    );
}

/// Pastes a picture file, or a file's bytes, from the clipboard.
fn paste_transfer(t: crate::transfer::Transfer) {
    jobs::spawn(
        Com::Yes,
        move || files::decode_transfer(t),
        |r| match r {
            Ok(d) => paste_pixels(d.image),
            Err(e) => files::refuse(e),
        },
    );
}

/// Pastes `image` as a floating selection at the top-left of the view. One
/// larger than the picture asks first whether to enlarge the picture to
/// hold it, as Paint and jspaint do: Yes enlarges it (its own undo step)
/// and pastes, No pastes as it is, Cancel does nothing.
pub(crate) fn paste_pixels(image: Pixels) {
    if image.width == 0 || image.height == 0 || image.pixels.len() != image.width as usize * image.height as usize {
        return;
    }
    let Some(current) = ui::with_editor(|ed, _| ed.attributes()) else { return };
    if image.width > current.width || image.height > current.height {
        let text = "The image in the clipboard is larger than the bitmap.\nWould you like the bitmap enlarged?";
        match files::ask(text, Buttons::YesNoCancel, Icon::Question) {
            Answer::Yes => {
                ui::editor_do(|ed, _| ed.commit_pending());
                ui::editor_do(|ed, _| {
                    ed.set_attributes(paint_core::editor::Attributes {
                        width: current.width.max(image.width),
                        height: current.height.max(image.height),
                        ..current
                    })
                });
            }
            Answer::No => {}
            _ => return,
        }
    }
    let Pixels { width, height, pixels } = image;
    ui::editor_do(|ed, view| ed.paste(view, width, height, pixels));
}

/// Whether the clipboard holds something Paste can take: a picture, or
/// text while a text box is open.
pub fn can_paste() -> bool {
    let text_box = ui::with_editor(|ed, _| ed.has_text_box()).unwrap_or(false);
    if text_box {
        return available(u32::from(CF_UNICODETEXT.0));
    }
    // SAFETY: looks up a format by a static name.
    let files = unsafe { RegisterClipboardFormatW(w!("FileGroupDescriptorW")) };
    [png_format(), u32::from(CF_DIBV5.0), u32::from(CF_DIB.0), u32::from(CF_BITMAP.0), u32::from(CF_HDROP.0), files]
        .into_iter()
        .any(available)
}
