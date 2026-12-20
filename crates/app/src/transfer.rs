//! Pictures other programs hand over as an OLE data object: dropped on the
//! window, from Explorer or a browser, or put on the clipboard as files
//! (Explorer's Copy of a picture file). PLAN.md, Added.
//!
//! A data object offers the same thing in several formats; [`read`]
//! takes, in order: Explorer's file list (`CF_HDROP`), a file given as its
//! name and bytes (`FileGroupDescriptorW` with `FileContents`, which
//! browsers offer for a dragged picture), the "PNG" format, and a DIB.
//! The file's own bytes come first, since a browser's DIB of a picture has
//! lost its format and often its alpha. A link alone is not followed:
//! nothing here reads from the network.

use std::cell::Cell;
use std::path::PathBuf;

use windows::Win32::Foundation::{HGLOBAL, POINTL, S_OK};
use windows::Win32::System::Com::{DVASPECT_CONTENT, FORMATETC, IDataObject, STGMEDIUM, TYMED_HGLOBAL, TYMED_ISTREAM};
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::{
    CF_DIB, CF_DIBV5, CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_NONE, IDropTarget, IDropTarget_Impl,
    OleInitialize, RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};
use windows::core::{PCWSTR, Ref, implement, w};

/// What a data object held, in the form the caller decodes.
#[derive(Debug, PartialEq, Eq)]
pub enum Transfer {
    /// A file on disk.
    File(PathBuf),
    /// A file that exists only as bytes, with its name.
    Bytes { name: String, bytes: Vec<u8> },
    /// An encoded picture in the "PNG" format.
    Png(Vec<u8>),
    /// A packed DIB, `CF_DIBV5` or `CF_DIB`.
    Dib(Vec<u8>),
}

/// The largest file taken from a data object's bytes, as `codec`'s cap on
/// a file read from disk.
const MAX_BYTES: usize = 1 << 30;

fn registered(name: PCWSTR) -> u16 {
    // SAFETY: registers (or looks up) a format by a static name.
    unsafe { RegisterClipboardFormatW(name) as u16 }
}

fn formats() -> [(u16, i32); 6] {
    [
        (CF_HDROP.0, -1),
        (registered(w!("FileGroupDescriptorW")), -1),
        (registered(w!("PNG")), -1),
        (CF_DIBV5.0, -1),
        (CF_DIB.0, -1),
        // FileContents is asked for by item; `read` asks for the first.
        (registered(w!("FileContents")), 0),
    ]
}

fn format_etc(cf: u16, lindex: i32) -> FORMATETC {
    FORMATETC {
        cfFormat: cf,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex,
        tymed: (TYMED_HGLOBAL.0 | TYMED_ISTREAM.0) as u32,
    }
}

/// Whether `obj` offers something [`read`] can take.
pub fn offers(obj: &IDataObject) -> bool {
    // FileContents goes with FileGroupDescriptorW, which is asked for.
    formats()[..5].iter().any(|&(cf, l)| {
        // S_OK only: S_FALSE, which is_ok() would take, means no.
        // SAFETY: a query on a live data object with a local FORMATETC.
        let hr = unsafe { obj.QueryGetData(&format_etc(cf, l)) };
        hr == S_OK
    })
}

/// The bytes `obj` holds as `cf` (item `lindex`), from a global memory
/// block or a stream, at most `cap` of them.
fn bytes(obj: &IDataObject, cf: u16, lindex: i32, cap: usize) -> Option<Vec<u8>> {
    // SAFETY: GetData hands over a medium this function owns and frees
    // with ReleaseStgMedium on every path; the union member read is the
    // one `tymed` names.
    unsafe {
        let mut medium: STGMEDIUM = obj.GetData(&format_etc(cf, lindex)).ok()?;
        let out = if medium.tymed == TYMED_HGLOBAL.0 as u32 {
            global_bytes(medium.u.hGlobal, cap)
        } else if medium.tymed == TYMED_ISTREAM.0 as u32 {
            medium.u.pstm.as_ref().and_then(|s| {
                let mut v = Vec::new();
                let mut chunk = vec![0u8; 1 << 16];
                loop {
                    let mut read = 0u32;
                    let hr = s.Read(chunk.as_mut_ptr().cast(), chunk.len() as u32, Some(&mut read));
                    if hr.is_err() {
                        return None;
                    }
                    v.extend_from_slice(&chunk[..read as usize]);
                    if read == 0 || v.len() > cap {
                        break;
                    }
                }
                Some(v)
            })
        } else {
            None
        };
        ReleaseStgMedium(&mut medium);
        out.filter(|v| v.len() <= cap)
    }
}

/// A copy of a global memory block's bytes.
///
/// # Safety
/// `h` is a live global memory handle.
unsafe fn global_bytes(h: HGLOBAL, cap: usize) -> Option<Vec<u8>> {
    // SAFETY: read only between GlobalLock and GlobalUnlock, within the
    // block's size.
    unsafe {
        let size = GlobalSize(h);
        if size > cap {
            return None;
        }
        let p = GlobalLock(h) as *const u8;
        if p.is_null() {
            return None;
        }
        let v = std::slice::from_raw_parts(p, size).to_vec();
        let _ = GlobalUnlock(h);
        Some(v)
    }
}

/// The first file of a `CF_HDROP`.
fn first_file(obj: &IDataObject) -> Option<PathBuf> {
    // SAFETY: as in `bytes`; DragQueryFileW reads the HDROP block, which
    // is the medium's global memory, before it is released.
    unsafe {
        let mut medium: STGMEDIUM = obj.GetData(&format_etc(CF_HDROP.0, -1)).ok()?;
        let out = (medium.tymed == TYMED_HGLOBAL.0 as u32)
            .then(|| {
                let hdrop = HDROP(medium.u.hGlobal.0);
                if DragQueryFileW(hdrop, u32::MAX, None) == 0 {
                    return None;
                }
                let len = DragQueryFileW(hdrop, 0, None) as usize;
                let mut buf = vec![0u16; len + 1];
                DragQueryFileW(hdrop, 0, Some(&mut buf));
                Some(PathBuf::from(String::from_utf16_lossy(&buf[..len])))
            })
            .flatten();
        ReleaseStgMedium(&mut medium);
        out
    }
}

/// `FILEGROUPDESCRIPTORW`: a count, then 592-byte `FILEDESCRIPTORW`s whose
/// flags are at 0, attributes at 52, size at 64 (high) and 68 (low), and
/// name, 260 UTF-16 units, at 72.
fn first_descriptor(group: &[u8]) -> Option<(String, Option<usize>)> {
    const FD_ATTRIBUTES: u32 = 0x4;
    const FD_FILESIZE: u32 = 0x40;
    const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
    let u32_at = |o: usize| group.get(o..o + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()));
    if u32_at(0)? == 0 || group.len() < 4 + 592 {
        return None;
    }
    let d = 4;
    let flags = u32_at(d)?;
    if flags & FD_ATTRIBUTES != 0 && u32_at(d + 52)? & FILE_ATTRIBUTE_DIRECTORY != 0 {
        return None;
    }
    let size = (flags & FD_FILESIZE != 0)
        .then(|| (u64::from(u32_at(d + 64).unwrap_or(0)) << 32 | u64::from(u32_at(d + 68).unwrap_or(0))) as usize);
    let units: Vec<u16> =
        group[d + 72..d + 72 + 520].as_chunks::<2>().0.iter().map(|&c| u16::from_le_bytes(c)).collect();
    let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
    Some((String::from_utf16_lossy(&units[..end]), size))
}

/// The picture `obj` holds, in the first form it offers of those the
/// module names.
pub fn read(obj: &IDataObject) -> Option<Transfer> {
    let [hdrop, group, png, dibv5, dib, contents] = formats().map(|(cf, _)| cf);
    let _ = hdrop;
    if let Some(path) = first_file(obj) {
        return Some(Transfer::File(path));
    }
    if let Some((name, size)) = bytes(obj, group, -1, 1 << 20).as_deref().and_then(first_descriptor)
        && let Some(mut b) = bytes(obj, contents, 0, MAX_BYTES)
    {
        // A global block can be longer than the file it holds.
        if let Some(size) = size {
            b.truncate(size);
        }
        return Some(Transfer::Bytes { name, bytes: b });
    }
    if let Some(b) = bytes(obj, png, -1, MAX_BYTES) {
        return Some(Transfer::Png(b));
    }
    bytes(obj, dibv5, -1, MAX_BYTES).or_else(|| bytes(obj, dib, -1, MAX_BYTES)).map(Transfer::Dib)
}

/// The main window's drop target: it accepts what [`offers`] finds and
/// hands what [`read`] took to `files`.
#[implement(IDropTarget)]
struct DropTarget {
    accepting: Cell<bool>,
}

impl DropTarget {
    fn effect(&self) -> DROPEFFECT {
        if self.accepting.get() && !crate::files::busy() { DROPEFFECT_COPY } else { DROPEFFECT_NONE }
    }
}

impl IDropTarget_Impl for DropTarget_Impl {
    fn DragEnter(
        &self,
        obj: Ref<IDataObject>,
        _keys: MODIFIERKEYS_FLAGS,
        _pt: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        self.accepting.set(obj.as_ref().is_some_and(offers));
        // SAFETY: OLE passes a valid out pointer.
        unsafe { *effect = self.effect() };
        Ok(())
    }

    fn DragOver(&self, _keys: MODIFIERKEYS_FLAGS, _pt: &POINTL, effect: *mut DROPEFFECT) -> windows::core::Result<()> {
        // SAFETY: OLE passes a valid out pointer.
        unsafe { *effect = self.effect() };
        Ok(())
    }

    fn DragLeave(&self) -> windows::core::Result<()> {
        self.accepting.set(false);
        Ok(())
    }

    fn Drop(
        &self,
        obj: Ref<IDataObject>,
        _keys: MODIFIERKEYS_FLAGS,
        _pt: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        let accepted = self.effect() == DROPEFFECT_COPY;
        self.accepting.set(false);
        // The data object is read here, while the drop lasts; opening it
        // goes through jobs, so no message box holds up the program the
        // drag came from.
        let taken = if accepted { obj.as_ref().and_then(read) } else { None };
        // SAFETY: OLE passes a valid out pointer.
        unsafe { *effect = if taken.is_some() { DROPEFFECT_COPY } else { DROPEFFECT_NONE } };
        if let Some(t) = taken {
            crate::ui::finish_composition();
            crate::files::open_transfer(t);
        }
        Ok(())
    }
}

/// Makes `main` an OLE drop target, so a drag from a browser can drop a
/// picture; Explorer's drops come here too, as `CF_HDROP`. Run once the
/// window has painted: OLE's start-up is no part of the first frame.
pub fn register(main: windows::Win32::Foundation::HWND) {
    // SAFETY: on the UI thread, which is single-threaded for COM; the
    // target lives as long as OLE holds it, until `revoke`.
    unsafe {
        if OleInitialize(None).is_err() {
            return;
        }
        let target: IDropTarget = DropTarget { accepting: Cell::new(false) }.into();
        let _ = RegisterDragDrop(main, &target);
    }
}

/// Undoes [`register`] before the window goes.
pub fn revoke(main: windows::Win32::Foundation::HWND) {
    // SAFETY: on the thread that registered; harmless if none was.
    let _ = unsafe { RevokeDragDrop(main) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::GlobalFree;
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
    use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc};
    use windows::Win32::UI::Shell::SHCreateDataObject;

    /// An empty shell data object, which takes any format through SetData.
    fn data_object() -> IDataObject {
        // SAFETY: test set-up on the test's own thread.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            SHCreateDataObject(None, None, None).expect("shell data object")
        }
    }

    fn put(obj: &IDataObject, cf: u16, lindex: i32, bytes: &[u8]) {
        // SAFETY: a fresh block filled within bounds; SetData with
        // fRelease takes it, and it is freed here if SetData fails.
        unsafe {
            let h = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1)).unwrap();
            let p = GlobalLock(h) as *mut u8;
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
            let _ = GlobalUnlock(h);
            let mut fe = format_etc(cf, lindex);
            fe.tymed = TYMED_HGLOBAL.0 as u32;
            let medium = STGMEDIUM {
                tymed: TYMED_HGLOBAL.0 as u32,
                u: windows::Win32::System::Com::STGMEDIUM_0 { hGlobal: h },
                pUnkForRelease: std::mem::ManuallyDrop::new(None),
            };
            if obj.SetData(&fe, &medium, true).is_err() {
                let _ = GlobalFree(Some(h));
                panic!("SetData");
            }
        }
    }

    fn descriptor(name: &str, size: Option<u32>) -> Vec<u8> {
        let mut g = vec![0u8; 4 + 592];
        g[0..4].copy_from_slice(&1u32.to_le_bytes());
        let flags: u32 = if size.is_some() { 0x40 } else { 0 };
        g[4..8].copy_from_slice(&flags.to_le_bytes());
        g[4 + 68..4 + 72].copy_from_slice(&size.unwrap_or(0).to_le_bytes());
        for (i, u) in name.encode_utf16().enumerate() {
            g[4 + 72 + 2 * i..4 + 74 + 2 * i].copy_from_slice(&u.to_le_bytes());
        }
        g
    }

    fn hdrop(path: &str) -> Vec<u8> {
        let mut b = vec![0u8; 20];
        b[0..4].copy_from_slice(&20u32.to_le_bytes());
        b[16..20].copy_from_slice(&1u32.to_le_bytes());
        for u in path.encode_utf16().chain([0, 0]) {
            b.extend_from_slice(&u.to_le_bytes());
        }
        b
    }

    #[test]
    fn a_browsers_file_is_taken_by_name_and_size() {
        let obj = data_object();
        let [_, group, _, _, dib, contents] = formats().map(|(cf, _)| cf);
        put(&obj, dib, -1, b"dib");
        put(&obj, group, -1, &descriptor("cat.webp", Some(4)));
        put(&obj, contents, 0, b"RIFF and more");
        assert!(offers(&obj));
        assert_eq!(read(&obj), Some(Transfer::Bytes { name: "cat.webp".into(), bytes: b"RIFF".to_vec() }));
    }

    #[test]
    fn a_file_on_disk_comes_first() {
        let obj = data_object();
        let [hdrop_cf, group, png, _, _, contents] = formats().map(|(cf, _)| cf);
        put(&obj, png, -1, b"png");
        put(&obj, group, -1, &descriptor("cat.png", None));
        put(&obj, contents, 0, b"bytes");
        put(&obj, hdrop_cf, -1, &hdrop(r"C:\pictures\cat.png"));
        assert_eq!(read(&obj), Some(Transfer::File(PathBuf::from(r"C:\pictures\cat.png"))));
    }

    #[test]
    fn png_before_dib_and_text_alone_is_refused() {
        let obj = data_object();
        let [_, _, png, dibv5, _, _] = formats().map(|(cf, _)| cf);
        put(&obj, dibv5, -1, b"dib");
        put(&obj, png, -1, b"png");
        assert_eq!(read(&obj), Some(Transfer::Png(b"png".to_vec())));

        let text = data_object();
        put(&text, windows::Win32::System::Ole::CF_UNICODETEXT.0, -1, &[b'h', 0, 0, 0]);
        assert!(!offers(&text));
        assert_eq!(read(&text), None);
    }

    #[test]
    fn a_folder_in_a_descriptor_is_no_picture() {
        let mut g = descriptor("photos", None);
        g[4..8].copy_from_slice(&0x4u32.to_le_bytes());
        g[4 + 52..4 + 56].copy_from_slice(&0x10u32.to_le_bytes());
        assert_eq!(first_descriptor(&g), None);
        assert_eq!(first_descriptor(&descriptor("a.png", Some(9))), Some(("a.png".into(), Some(9))));
    }
}
