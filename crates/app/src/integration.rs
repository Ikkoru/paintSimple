//! Extras > Add To Explorer and Remove From Explorer: the per-user Edit
//! verb on images and the Open With entry (PLAN.md, Windows integration).

use windows::Win32::Foundation::HWND;

/// Adds the entries for this user and tells the user what was done.
pub fn install(owner: HWND) {
    let _ = owner;
}

/// Removes what [`install`] added.
pub fn uninstall(owner: HWND) {
    let _ = owner;
}

/// Whether the entries are there.
#[expect(dead_code, reason = "the menu bar, dialogs and file flows call these as they are built")]
pub fn is_installed() -> bool {
    false
}
