//! Edit > Cut, Copy and Paste through the Windows clipboard.

/// Edit > Cut.
pub fn cut() {}

/// Edit > Copy.
pub fn copy() {}

/// Edit > Paste.
pub fn paste() {}

/// Whether the clipboard holds an image Paste can take.
pub fn can_paste() -> bool {
    false
}
