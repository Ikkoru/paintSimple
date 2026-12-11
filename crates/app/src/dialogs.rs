//! Dialogs: Windows 98-style dialog windows the program draws itself,
//! modal to the main window, and message boxes.
//!
//! Each dialog function runs its own modal loop and returns what the
//! user chose, `None` on Cancel; the caller applies it. Until the dialog
//! framework exists, message boxes are the system's and the dialogs
//! return `None`.

#![expect(dead_code, reason = "the menu bar, dialogs and file flows call these as they are built")]

use paint_core::editor::{Attributes, FlipRotate, StretchSkew};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    IDNO, IDOK, IDYES, MB_ICONERROR, MB_ICONINFORMATION, MB_ICONQUESTION, MB_ICONWARNING, MB_OK, MB_OKCANCEL, MB_YESNO,
    MB_YESNOCANCEL, MESSAGEBOX_STYLE, MessageBoxW,
};
use windows::core::HSTRING;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Buttons {
    Ok,
    OkCancel,
    YesNo,
    YesNoCancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Info,
    Warning,
    Error,
    Question,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Ok,
    Cancel,
    Yes,
    No,
}

/// A message box over `owner`, titled `title`.
pub fn message_box(owner: HWND, title: &str, text: &str, buttons: Buttons, icon: Icon) -> Answer {
    let b = match buttons {
        Buttons::Ok => MB_OK,
        Buttons::OkCancel => MB_OKCANCEL,
        Buttons::YesNo => MB_YESNO,
        Buttons::YesNoCancel => MB_YESNOCANCEL,
    };
    let i: MESSAGEBOX_STYLE = match icon {
        Icon::Info => MB_ICONINFORMATION,
        Icon::Warning => MB_ICONWARNING,
        Icon::Error => MB_ICONERROR,
        Icon::Question => MB_ICONQUESTION,
    };
    // SAFETY: the strings live until the call returns; the owner is ours
    // or null.
    let r = unsafe { MessageBoxW(Some(owner), &HSTRING::from(text), &HSTRING::from(title), b | i) };
    match r {
        IDOK => Answer::Ok,
        IDYES => Answer::Yes,
        IDNO => Answer::No,
        _ => Answer::Cancel,
    }
}

/// Image > Flip/Rotate.
pub fn flip_rotate(owner: HWND) -> Option<FlipRotate> {
    let _ = owner;
    None
}

/// Image > Stretch/Skew.
pub fn stretch_skew(owner: HWND) -> Option<StretchSkew> {
    let _ = owner;
    None
}

/// Image > Attributes, starting from `current`.
pub fn attributes(owner: HWND, current: Attributes) -> Option<Attributes> {
    let _ = (owner, current);
    None
}

/// View > Zoom > Custom: a zoom in percent.
pub fn custom_zoom(owner: HWND, current: u32) -> Option<u32> {
    let _ = (owner, current);
    None
}

/// Colors > Edit Colors, starting from `initial`: the chosen colour.
pub fn edit_colors(owner: HWND, initial: u32) -> Option<u32> {
    let _ = (owner, initial);
    None
}

/// Extras > About paintSimple.
pub fn about(owner: HWND) {
    let _ = owner;
}

/// Edit > History: the document history window (modeless).
pub fn history(owner: HWND) {
    let _ = owner;
}
