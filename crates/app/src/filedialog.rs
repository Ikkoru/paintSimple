//! The system's Open and Save As dialogs (`IFileOpenDialog`,
//! `IFileSaveDialog`), modal to the main window. COM is initialised on the
//! UI thread the first time one opens, so start-up does not load it.

use std::cell::Cell;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_NOREADONLYRETURN, FOS_OVERWRITEPROMPT, FOS_PATHMUSTEXIST,
    FileOpenDialog, FileSaveDialog, IFileDialog, IFileOpenDialog, IFileSaveDialog, IShellItem,
    SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
};
use windows::core::{HSTRING, PCWSTR};

/// A file type a dialog lists: its name ("PNG (*.png)") and patterns
/// ("*.png", several joined by `;`).
pub type FileType = (String, String);

thread_local! {
    static COM: Cell<bool> = const { Cell::new(false) };
}

fn init_com() {
    if !COM.get() {
        // SAFETY: initialises COM on the UI thread for its life; the file
        // dialogs need a single-threaded apartment.
        let ok = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }.is_ok();
        COM.set(ok);
    }
}

/// Sets what both dialogs share; `specs` must outlive the call.
fn prepare(
    dlg: &IFileDialog,
    title: &str,
    types: &[FileType],
    specs: &mut Vec<(HSTRING, HSTRING)>,
    folder: Option<&Path>,
) -> windows::core::Result<()> {
    *specs = types.iter().map(|(n, p)| (HSTRING::from(n.as_str()), HSTRING::from(p.as_str()))).collect();
    let raw: Vec<COMDLG_FILTERSPEC> = specs
        .iter()
        .map(|(n, p)| COMDLG_FILTERSPEC { pszName: PCWSTR(n.as_ptr()), pszSpec: PCWSTR(p.as_ptr()) })
        .collect();
    // SAFETY: the strings `raw` points into live in `specs` until the
    // dialog is released; the dialog copies them anyway.
    unsafe {
        dlg.SetTitle(&HSTRING::from(title))?;
        if !raw.is_empty() {
            dlg.SetFileTypes(&raw)?;
        }
        if let Some(folder) = folder
            && let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(folder.as_os_str()), None)
        {
            dlg.SetFolder(&item)?;
        }
    }
    Ok(())
}

/// The chosen item's file-system path.
fn result_path(dlg: &IFileDialog) -> windows::core::Result<PathBuf> {
    // SAFETY: the dialog has a result after Show succeeded; the returned
    // string is the caller's to free, which happens before returning.
    unsafe {
        let item = dlg.GetResult()?;
        let p = item.GetDisplayName(SIGDN_FILESYSPATH)?;
        let s = p.to_string();
        CoTaskMemFree(Some(p.0 as *const _));
        Ok(PathBuf::from(s.map_err(|_| windows::core::Error::empty())?))
    }
}

/// The Open dialog: an existing file, `None` on Cancel. It starts in
/// `folder` when given, else where the dialog was last used.
pub fn open(owner: HWND, title: &str, types: &[FileType], folder: Option<&Path>) -> Option<PathBuf> {
    init_com();
    let mut specs = Vec::new();
    let mut run = || -> windows::core::Result<PathBuf> {
        // SAFETY: COM is initialised on this thread; the dialog is used
        // on it only, and modal to our own window.
        unsafe {
            let dlg: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            prepare(&dlg, title, types, &mut specs, folder)?;
            let o = dlg.GetOptions()?;
            dlg.SetOptions(o | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST | FOS_PATHMUSTEXIST)?;
            dlg.Show(Some(owner))?;
            result_path(&dlg)
        }
    };
    run().ok()
}

/// The Save As dialog: the chosen path and the 1-based index of the file
/// type chosen, `None` on Cancel. `type_index` (1-based) is chosen first;
/// `name` fills the name box; the dialog adds the chosen type's first
/// extension to a name typed without one, and asks before replacing a
/// file.
pub fn save(
    owner: HWND,
    title: &str,
    types: &[FileType],
    type_index: usize,
    name: &str,
    folder: Option<&Path>,
) -> Option<(PathBuf, usize)> {
    init_com();
    let mut specs = Vec::new();
    let default_ext = types
        .get(type_index.saturating_sub(1))
        .and_then(|(_, p)| p.split(';').next())
        .map(|p| p.trim_start_matches("*.").to_string())
        .unwrap_or_default();
    let mut run = || -> windows::core::Result<(PathBuf, usize)> {
        // SAFETY: COM is initialised on this thread; the dialog is used
        // on it only, and modal to our own window.
        unsafe {
            let dlg: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?;
            prepare(&dlg, title, types, &mut specs, folder)?;
            if !types.is_empty() {
                dlg.SetFileTypeIndex(type_index.clamp(1, types.len()) as u32)?;
            }
            // With a default extension set, the dialog keeps it in step
            // with the chosen type.
            if !default_ext.is_empty() {
                dlg.SetDefaultExtension(&HSTRING::from(default_ext.as_str()))?;
            }
            dlg.SetFileName(&HSTRING::from(name))?;
            let o = dlg.GetOptions()?;
            dlg.SetOptions(o | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_OVERWRITEPROMPT | FOS_NOREADONLYRETURN)?;
            dlg.Show(Some(owner))?;
            let index = dlg.GetFileTypeIndex()? as usize;
            Ok((result_path(&dlg)?, index))
        }
    };
    run().ok()
}
