//! The File menu's flows and the rest that touches files: New, Open,
//! Save, Save As, the recent files, Edit > Copy To and Paste From,
//! Colors > Get and Save Colors, the title bar's document name. Decoding and
//! encoding are `codec`'s.

/// File > New, after asking to save unsaved changes.
pub fn new_document() {}

/// File > Open.
pub fn open() {}

/// File > Save: saves to the document's file, or asks for one; returns
/// whether it was saved.
pub fn save() -> bool {
    false
}

/// File > Save As; returns whether it was saved.
pub fn save_as() -> bool {
    false
}

/// File > the recent file at `index`.
pub fn open_recent(index: usize) {
    let _ = index;
}

/// The recent files' names for the File menu, newest first.
#[expect(dead_code, reason = "the menu bar, dialogs and file flows call these as they are built")]
pub fn recent_files() -> Vec<String> {
    Vec::new()
}

/// File > Exit and the close box: asks to save unsaved changes, then
/// destroys the main window; returns false when the user cancelled.
pub fn exit() -> bool {
    true
}

/// Edit > Copy To.
pub fn copy_to() {}

/// Edit > Paste From.
pub fn paste_from() {}

/// Colors > Get Colors.
pub fn get_colors() {}

/// Colors > Save Colors.
pub fn save_colors() {}

/// The window title: the document's name and the program's.
#[expect(dead_code, reason = "the menu bar, dialogs and file flows call these as they are built")]
pub fn title() -> String {
    "untitled - paintSimple".to_string()
}
