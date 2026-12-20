//! Extras > Add To Explorer, which adds or removes the per-user Edit
//! verb on images and the Open With entry; and Extras > Hide "Edit with
//! Paint", which hides Windows 11 Paint's own entry (PLAN.md, Windows
//! integration).
//!
//! Under `HKCU\Software\Classes` (the "root" below):
//!
//! - `SystemFileAssociations\image\shell\edit`: "Edit with paintSimple"
//!   (`MUIVerb`), with the program's icon, on every file Windows perceives
//!   as an image, running this program with the file. An `edit` verb
//!   another program put there is left alone.
//! - `Applications\paintSimple.exe`: the program's name, its open command,
//!   and `SupportedTypes`, the extensions it reads.
//! - `paintSimple.Image`: a ProgID with the open command, listed in each
//!   readable extension's `OpenWithProgids`, which puts the program in
//!   that type's Open With list and lets the user make it the default
//!   there (Windows lets only the user choose defaults).
//!
//! Removing deletes exactly these: our value in each `OpenWithProgids`, the
//! two keys, the `edit` verb if its command runs a paintSimple.exe, and
//! then any key on those paths left empty. The `_at` functions take the
//! root as a parameter, so the tests run them on a scratch key;
//! `install`, `uninstall` and `is_installed` run them on HKCU, and so do
//! the installer's `--add-to-explorer` and `--remove-from-explorer`
//! ([`from_command_line`]).
//!
//! Paint's "Edit with Paint" is a packaged app's verb, which no `shell`
//! key holds; Explorer leaves out a shell extension whose CLSID is a value
//! under `HKCU\Software\Microsoft\Windows\CurrentVersion\Shell
//! Extensions\Blocked`. Hiding adds that one value, showing deletes it
//! (and the `Blocked` key if that leaves it empty).

use std::path::Path;

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, HWND, WIN32_ERROR};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_NONE, REG_OPTION_NON_VOLATILE, REG_SAM_FLAGS, REG_SZ,
    RRF_RT_REG_SZ, RegCloseKey, RegCreateKeyExW, RegDeleteKeyW, RegDeleteTreeW, RegDeleteValueW, RegEnumValueW,
    RegGetValueW, RegOpenKeyExW, RegQueryInfoKeyW, RegSetValueExW,
};
use windows::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify};
use windows::core::{HSTRING, PCWSTR, PWSTR};

use crate::args::ExplorerEntries;
use crate::dialogs::{Buttons, Icon};
use crate::{codec, files};

const CLASSES: &str = r"Software\Classes";
const EDIT: &str = r"SystemFileAssociations\image\shell\edit";
const APPLICATION: &str = r"Applications\paintSimple.exe";
const PROGID: &str = "paintSimple.Image";
const EXE: &str = "paintSimple.exe";
const NAME: &str = "paintSimple";
const CURRENT_VERSION: &str = r"Software\Microsoft\Windows\CurrentVersion";
const BLOCKED: &str = r"Shell Extensions\Blocked";
/// The CLSID of Windows 11 Paint's `EditInPaint` verb.
const PAINT_EDIT: &str = "{2430F218-B743-4FD6-97BF-5C76541B4AE9}";

/// An open registry key, closed when dropped.
pub(crate) struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: a key this wrapper opened, closed once.
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

fn check(e: WIN32_ERROR) -> Result<(), String> {
    if e == ERROR_SUCCESS { Ok(()) } else { Err(windows::core::Error::from(e.to_hresult()).message()) }
}

impl Key {
    pub(crate) fn raw(&self) -> HKEY {
        self.0
    }

    /// Creates or opens `parent\path`.
    pub(crate) fn create(parent: HKEY, path: &str) -> Result<Key, String> {
        let mut k = HKEY::default();
        // SAFETY: `k` is a local the call fills; the key is closed by
        // the wrapper.
        check(unsafe {
            RegCreateKeyExW(
                parent,
                &HSTRING::from(path),
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_READ | KEY_WRITE,
                None,
                &mut k,
                None,
            )
        })?;
        Ok(Key(k))
    }

    /// Opens `parent\path`; `None` when it does not exist.
    pub(crate) fn open(parent: HKEY, path: &str, access: REG_SAM_FLAGS) -> Option<Key> {
        let mut k = HKEY::default();
        // SAFETY: as in `create`.
        let e = unsafe { RegOpenKeyExW(parent, &HSTRING::from(path), None, access, &mut k) };
        (e == ERROR_SUCCESS).then_some(Key(k))
    }

    fn set(&self, name: &str, value: &str) -> Result<(), String> {
        let data: Vec<u8> = value.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
        // SAFETY: an open key; `data` is a NUL-terminated UTF-16 string.
        check(unsafe { RegSetValueExW(self.0, &HSTRING::from(name), None, REG_SZ, Some(&data)) })
    }

    /// An empty value of no type: how `OpenWithProgids` lists a ProgID.
    fn set_none(&self, name: &str) -> Result<(), String> {
        // SAFETY: an open key; no data.
        check(unsafe { RegSetValueExW(self.0, &HSTRING::from(name), None, REG_NONE, None) })
    }

    /// The string value `name` of the subkey `path` ("" for this key).
    fn get(&self, path: &str, name: &str) -> Option<String> {
        let mut buf = vec![0u16; 1024];
        let mut bytes = (buf.len() * 2) as u32;
        // SAFETY: `buf` holds `bytes` bytes; the call writes at most that.
        let e = unsafe {
            RegGetValueW(
                self.0,
                &HSTRING::from(path),
                &HSTRING::from(name),
                RRF_RT_REG_SZ,
                None,
                Some(buf.as_mut_ptr().cast()),
                Some(&mut bytes),
            )
        };
        (e == ERROR_SUCCESS).then(|| {
            let n = (bytes as usize / 2).min(buf.len());
            let end = buf[..n].iter().position(|&u| u == 0).unwrap_or(n);
            String::from_utf16_lossy(&buf[..end])
        })
    }

    /// The names of this key's values.
    fn value_names(&self) -> Vec<String> {
        let mut names = Vec::new();
        for i in 0.. {
            let mut buf = vec![0u16; 16384];
            let mut len = buf.len() as u32;
            // SAFETY: `buf` holds `len` characters; only the name is read.
            let e =
                unsafe { RegEnumValueW(self.0, i, Some(PWSTR(buf.as_mut_ptr())), &mut len, None, None, None, None) };
            if e != ERROR_SUCCESS {
                break;
            }
            names.push(String::from_utf16_lossy(&buf[..len as usize]));
        }
        names
    }

    fn is_empty(&self) -> bool {
        let (mut keys, mut values) = (0u32, 0u32);
        // SAFETY: an open key; the counts are locals.
        let e = unsafe {
            RegQueryInfoKeyW(
                self.0,
                None,
                None,
                None,
                Some(&mut keys),
                None,
                None,
                Some(&mut values),
                None,
                None,
                None,
                None,
            )
        };
        e == ERROR_SUCCESS && keys == 0 && values == 0
    }
}

/// Deletes `root\path` and everything under it; a missing key is fine.
fn delete_tree(root: HKEY, path: &str) -> Result<(), String> {
    // SAFETY: deletes below a key we hold open.
    let e = unsafe { RegDeleteTreeW(root, &HSTRING::from(path)) };
    if e == ERROR_FILE_NOT_FOUND { Ok(()) } else { check(e) }
}

/// Deletes `root\path` and each parent up to (not including) `root`
/// while it is empty.
fn prune(root: HKEY, path: &str) {
    let mut p = path.to_string();
    loop {
        let empty = Key::open(root, &p, KEY_READ).is_some_and(|k| k.is_empty());
        if empty {
            // SAFETY: deletes an empty key below `root`.
            let _ = unsafe { RegDeleteKeyW(root, &HSTRING::from(p.as_str())) };
        } else {
            return;
        }
        match p.rfind('\\') {
            Some(i) => p.truncate(i),
            None => return,
        }
    }
}

/// The command line that opens a file in `exe`.
fn command(exe: &Path) -> String {
    format!("\"{}\" \"%1\"", exe.display())
}

/// The program's icon, as registry values name it: the first icon in the
/// executable (app.rc's icon 1).
fn icon(exe: &Path) -> String {
    format!("{},0", exe.display())
}

/// Whether a command line runs some paintSimple.exe.
fn is_ours(cmd: &str) -> bool {
    cmd.to_ascii_lowercase().contains(&EXE.to_ascii_lowercase())
}

/// The extensions (with their dot, lower case) Open With lists the program
/// for: every readable format's.
pub(crate) fn extensions() -> Vec<String> {
    let mut v: Vec<String> = codec::open_types()
        .iter()
        .flat_map(|(_, p)| {
            p.split(';').map(|e| e.trim().trim_start_matches('*').to_ascii_lowercase()).collect::<Vec<_>>()
        })
        .filter(|e| e.starts_with('.') && e.len() > 1)
        .collect();
    v.sort();
    v.dedup();
    v
}

/// What [`install_at`] did.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Installed {
    /// The Edit verb was added; false when another program's was there.
    pub edit: bool,
    pub types: usize,
}

/// Adds the entries under `root` for `exe`, for the extensions `exts`.
pub(crate) fn install_at(root: HKEY, exe: &Path, exts: &[String]) -> Result<Installed, String> {
    let cmd = command(exe);
    let root_key = Key(root);
    let foreign_edit = root_key.get(&format!(r"{EDIT}\command"), "").is_some_and(|c| !is_ours(&c));
    std::mem::forget(root_key);
    if !foreign_edit {
        let verb = Key::create(root, EDIT)?;
        verb.set("MUIVerb", &format!("Edit with {NAME}"))?;
        verb.set("Icon", &icon(exe))?;
        Key::create(verb.raw(), "command")?.set("", &cmd)?;
    }

    let app = Key::create(root, APPLICATION)?;
    app.set("FriendlyAppName", NAME)?;
    Key::create(app.raw(), r"shell\open\command")?.set("", &cmd)?;
    let supported = Key::create(app.raw(), "SupportedTypes")?;
    for e in exts {
        supported.set(e, "")?;
    }

    let progid = Key::create(root, PROGID)?;
    progid.set("", &format!("{NAME} image"))?;
    Key::create(progid.raw(), "DefaultIcon")?.set("", &icon(exe))?;
    Key::create(progid.raw(), r"shell\open\command")?.set("", &cmd)?;
    for e in exts {
        Key::create(root, &format!(r"{e}\OpenWithProgids"))?.set_none(PROGID)?;
    }
    Ok(Installed { edit: !foreign_edit, types: exts.len() })
}

/// Removes what [`install_at`] added under `root`, for the extensions it
/// recorded and `exts`.
pub(crate) fn uninstall_at(root: HKEY, exts: &[String]) -> Result<(), String> {
    let mut all: Vec<String> = exts.to_vec();
    if let Some(k) = Key::open(root, &format!(r"{APPLICATION}\SupportedTypes"), KEY_READ) {
        all.extend(k.value_names());
    }
    all.sort();
    all.dedup();
    for e in &all {
        let path = format!(r"{e}\OpenWithProgids");
        if let Some(k) = Key::open(root, &path, KEY_READ | KEY_WRITE) {
            // SAFETY: an open key; a missing value is fine.
            let _ = unsafe { RegDeleteValueW(k.raw(), &HSTRING::from(PROGID)) };
        }
        prune(root, &path);
    }
    delete_tree(root, APPLICATION)?;
    prune(root, "Applications");
    delete_tree(root, PROGID)?;
    let root_key = Key(root);
    let ours = root_key.get(&format!(r"{EDIT}\command"), "").is_some_and(|c| is_ours(&c));
    std::mem::forget(root_key);
    if ours {
        delete_tree(root, EDIT)?;
        prune(root, r"SystemFileAssociations\image\shell");
    }
    Ok(())
}

/// Whether any of the entries is under `root`.
pub(crate) fn installed_at(root: HKEY) -> bool {
    let root_key = Key(root);
    let r = root_key.get(&format!(r"{APPLICATION}\shell\open\command"), "").is_some()
        || root_key.get(&format!(r"{EDIT}\command"), "").is_some_and(|c| is_ours(&c));
    std::mem::forget(root_key);
    r
}

/// The program a command line written by [`command`] runs.
fn program(cmd: &str) -> Option<&Path> {
    cmd.strip_prefix('"')?.split_once('"').map(|(p, _)| Path::new(p))
}

/// Whether the entries under `root` open pictures in a paintSimple.exe
/// other than `exe`, and that program is still there.
fn another_copy_at(root: HKEY, exe: &Path) -> bool {
    let root_key = Key(root);
    let cmds = [format!(r"{APPLICATION}\shell\open\command"), format!(r"{EDIT}\command")].map(|p| root_key.get(&p, ""));
    std::mem::forget(root_key);
    cmds.iter()
        .flatten()
        .filter(|c| is_ours(c))
        .filter_map(|c| program(c))
        .any(|p| !p.as_os_str().eq_ignore_ascii_case(exe.as_os_str()) && p.is_file())
}

/// `--remove-from-explorer`, which the uninstaller runs: removes the
/// entries and shows "Edit with Paint" again, since the menu items that do
/// so go with the program. While another copy (a portable one, say) owns
/// the entries, both are that copy's and stay.
fn remove_for_uninstall_at(classes: HKEY, current_version: HKEY, exe: &Path, exts: &[String]) -> Result<(), String> {
    if another_copy_at(classes, exe) {
        return Ok(());
    }
    uninstall_at(classes, exts)?;
    show_paint_edit_at(current_version)
}

/// Hides Paint's "Edit with Paint" under `root` (the `CurrentVersion` key).
pub(crate) fn hide_paint_edit_at(root: HKEY) -> Result<(), String> {
    Key::create(root, BLOCKED)?.set(PAINT_EDIT, &format!("Edit with Paint, hidden by {NAME}"))
}

/// Undoes [`hide_paint_edit_at`]; nothing else under `Blocked` changes.
pub(crate) fn show_paint_edit_at(root: HKEY) -> Result<(), String> {
    if let Some(k) = Key::open(root, BLOCKED, KEY_READ | KEY_WRITE) {
        // SAFETY: an open key; a missing value is fine.
        let e = unsafe { RegDeleteValueW(k.raw(), &HSTRING::from(PAINT_EDIT)) };
        if e != ERROR_FILE_NOT_FOUND {
            check(e)?;
        }
    }
    prune(root, BLOCKED);
    Ok(())
}

pub(crate) fn paint_edit_hidden_at(root: HKEY) -> bool {
    Key::open(root, BLOCKED, KEY_READ)
        .is_some_and(|k| k.value_names().iter().any(|n| n.eq_ignore_ascii_case(PAINT_EDIT)))
}

/// Whether Paint's "Edit with Paint" is hidden for this user.
pub fn paint_edit_hidden() -> bool {
    Key::open(HKEY_CURRENT_USER, CURRENT_VERSION, KEY_READ).is_some_and(|k| paint_edit_hidden_at(k.raw()))
}

/// File Explorer reads the Blocked list once, when it starts: a running
/// one keeps its menus until then.
const RESTART: &str = "File Explorer's menus change once File Explorer restarts (Task Manager, Windows Explorer, \
     Restart) or you sign in again.";

/// Extras > Hide "Edit with Paint": hides the entry, or shows it again
/// when it is hidden.
pub fn toggle_paint_edit(owner: HWND) {
    let _ = owner;
    let hide = !paint_edit_hidden();
    let r = Key::create(HKEY_CURRENT_USER, CURRENT_VERSION)
        .and_then(|root| if hide { hide_paint_edit_at(root.raw()) } else { show_paint_edit_at(root.raw()) });
    notify();
    let text = match (&r, hide) {
        (Ok(()), true) => format!(
            "Windows 11 Paint's \"Edit with Paint\" is hidden from File Explorer's menus for this user. \
             Choose this item again to show it.\n\n{RESTART}"
        ),
        (Ok(()), false) => {
            format!("Windows 11 Paint's \"Edit with Paint\" is shown in File Explorer's menus again.\n\n{RESTART}")
        }
        (Err(e), _) => format!("The change could not be made.\n\n{e}"),
    };
    files::ask(&text, Buttons::Ok, if r.is_ok() { Icon::Info } else { Icon::Error });
}

/// Tells Explorer the associations changed, so menus show the change.
fn notify() {
    // SAFETY: a broadcast with no items.
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}

/// Extras > Add To Explorer, a check item: adds the entries, or removes
/// them when they are there.
pub fn toggle(owner: HWND) {
    if is_installed() { uninstall(owner) } else { install(owner) }
}

/// `--add-to-explorer` and `--remove-from-explorer`: what the installer
/// runs. No message: the caller has the exit code. With `test_root`, the
/// keys `Classes` and `CurrentVersion` under that key of HKCU stand in for
/// the real ones.
pub fn from_command_line(entries: ExplorerEntries, test_root: Option<&str>) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let (classes, current_version) = match test_root {
        Some(t) => (format!(r"{t}\Classes"), format!(r"{t}\CurrentVersion")),
        None => (CLASSES.to_string(), CURRENT_VERSION.to_string()),
    };
    let classes = Key::create(HKEY_CURRENT_USER, &classes)?;
    let current_version = Key::create(HKEY_CURRENT_USER, &current_version)?;
    let r = match entries {
        ExplorerEntries::Add => install_at(classes.raw(), &exe, &extensions()).map(|_| ()),
        ExplorerEntries::Remove => remove_for_uninstall_at(classes.raw(), current_version.raw(), &exe, &extensions()),
    };
    notify();
    r
}

/// Adds the entries for this user and tells the user what was done.
fn install(owner: HWND) {
    let _ = owner;
    let r = std::env::current_exe().map_err(|e| e.to_string()).and_then(|exe| {
        let root = Key::create(HKEY_CURRENT_USER, CLASSES)?;
        install_at(root.raw(), &exe, &extensions())
    });
    notify();
    match r {
        Ok(done) => {
            let edit = if done.edit {
                "Edit on a picture's right-click menu opens it in paintSimple."
            } else {
                "Another program's Edit entry for pictures was left in place."
            };
            let text = format!(
                "paintSimple was added to File Explorer for this user.\n\n{edit}\nOpen With lists paintSimple for {} picture types.",
                done.types
            );
            files::ask(&text, Buttons::Ok, Icon::Info);
        }
        Err(e) => {
            files::ask(&format!("paintSimple could not be added to File Explorer.\n\n{e}"), Buttons::Ok, Icon::Error);
        }
    }
}

/// Removes what [`install`] added.
fn uninstall(owner: HWND) {
    let _ = owner;
    let r = match Key::open(HKEY_CURRENT_USER, CLASSES, KEY_READ | KEY_WRITE) {
        Some(root) => uninstall_at(root.raw(), &extensions()),
        None => Ok(()),
    };
    notify();
    match r {
        Ok(()) => files::ask("paintSimple was removed from File Explorer.", Buttons::Ok, Icon::Info),
        Err(e) => files::ask(
            &format!("paintSimple could not be removed from File Explorer.\n\n{e}"),
            Buttons::Ok,
            Icon::Error,
        ),
    };
}

/// Whether the entries are there.
pub fn is_installed() -> bool {
    Key::open(HKEY_CURRENT_USER, CLASSES, KEY_READ).is_some_and(|k| installed_at(k.raw()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A scratch key under HKCU\Software, deleted when dropped; the real
    /// `Software\Classes` is never touched.
    struct Scratch {
        name: String,
        key: Key,
    }

    impl Scratch {
        fn new() -> Scratch {
            let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
            let name = format!(r"Software\paintSimple-test-{}-{nanos}", std::process::id());
            let key = Key::create(HKEY_CURRENT_USER, &name).unwrap();
            Scratch { name, key }
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            delete_tree(HKEY_CURRENT_USER, &self.name).unwrap();
            assert!(Key::open(HKEY_CURRENT_USER, &self.name, KEY_READ).is_none());
        }
    }

    fn exts() -> Vec<String> {
        vec![".png".into(), ".gif".into()]
    }

    #[test]
    fn install_then_uninstall_leaves_nothing() {
        let s = Scratch::new();
        let root = s.key.raw();
        let exe = Path::new(r"C:\Program Files\paintSimple\paintSimple.exe");
        assert!(!installed_at(root));
        let done = install_at(root, exe, &exts()).unwrap();
        assert_eq!(done, Installed { edit: true, types: 2 });
        assert!(installed_at(root));
        let want = r#""C:\Program Files\paintSimple\paintSimple.exe" "%1""#;
        assert_eq!(s.key.get(&format!(r"{EDIT}\command"), "").as_deref(), Some(want));
        assert_eq!(s.key.get(&format!(r"{APPLICATION}\shell\open\command"), "").as_deref(), Some(want));
        assert_eq!(s.key.get(&format!(r"{PROGID}\shell\open\command"), "").as_deref(), Some(want));
        assert_eq!(s.key.get(APPLICATION, "FriendlyAppName").as_deref(), Some("paintSimple"));
        assert_eq!(s.key.get(EDIT, "MUIVerb").as_deref(), Some("Edit with paintSimple"));
        let icon = r"C:\Program Files\paintSimple\paintSimple.exe,0";
        assert_eq!(s.key.get(EDIT, "Icon").as_deref(), Some(icon));
        assert_eq!(s.key.get(&format!(r"{PROGID}\DefaultIcon"), "").as_deref(), Some(icon));
        let supported = Key::open(root, &format!(r"{APPLICATION}\SupportedTypes"), KEY_READ).unwrap();
        let mut names = supported.value_names();
        names.sort();
        assert_eq!(names, [".gif", ".png"]);
        let progids = Key::open(root, r".png\OpenWithProgids", KEY_READ).unwrap();
        assert_eq!(progids.value_names(), [PROGID]);
        drop((supported, progids));

        // Installing again changes nothing.
        install_at(root, exe, &exts()).unwrap();
        // Uninstall finds the types from SupportedTypes even when given
        // none.
        uninstall_at(root, &[]).unwrap();
        assert!(!installed_at(root));
        assert!(s.key.is_empty(), "every key it made is gone");
    }

    /// Other programs' entries on the same paths stay: another ProgID in
    /// OpenWithProgids, a default for the extension, another program's
    /// Edit verb (which install also leaves in place).
    #[test]
    fn others_entries_survive() {
        let s = Scratch::new();
        let root = s.key.raw();
        Key::create(root, r".png\OpenWithProgids").unwrap().set_none("Other.Image").unwrap();
        Key::create(root, ".gif").unwrap().set("", "giffile").unwrap();
        let theirs = r#""C:\Other\other.exe" "%1""#;
        Key::create(root, &format!(r"{EDIT}\command")).unwrap().set("", theirs).unwrap();

        let done = install_at(root, Path::new(r"C:\x\paintSimple.exe"), &exts()).unwrap();
        assert!(!done.edit);
        assert_eq!(s.key.get(&format!(r"{EDIT}\command"), "").as_deref(), Some(theirs));
        uninstall_at(root, &exts()).unwrap();

        assert_eq!(Key::open(root, r".png\OpenWithProgids", KEY_READ).unwrap().value_names(), ["Other.Image"]);
        assert_eq!(s.key.get(".gif", "").as_deref(), Some("giffile"));
        assert!(Key::open(root, r".gif\OpenWithProgids", KEY_READ).is_none());
        assert_eq!(s.key.get(&format!(r"{EDIT}\command"), "").as_deref(), Some(theirs));
        assert!(Key::open(root, APPLICATION, KEY_READ).is_none());
        assert!(Key::open(root, PROGID, KEY_READ).is_none());
    }

    /// Hiding adds one value under `Blocked`; showing removes only it, and
    /// the key when nothing else is there.
    #[test]
    fn paint_edit_hides_and_shows_again() {
        let s = Scratch::new();
        let root = s.key.raw();
        assert!(!paint_edit_hidden_at(root));
        hide_paint_edit_at(root).unwrap();
        assert!(paint_edit_hidden_at(root));
        assert_eq!(Key::open(root, BLOCKED, KEY_READ).unwrap().value_names(), [PAINT_EDIT]);
        show_paint_edit_at(root).unwrap();
        assert!(!paint_edit_hidden_at(root));
        assert!(Key::open(root, BLOCKED, KEY_READ).is_none(), "the empty Blocked key goes");
        show_paint_edit_at(root).unwrap();

        let other = "{00000000-1111-2222-3333-444444444444}";
        Key::create(root, BLOCKED).unwrap().set(other, "").unwrap();
        hide_paint_edit_at(root).unwrap();
        show_paint_edit_at(root).unwrap();
        assert_eq!(Key::open(root, BLOCKED, KEY_READ).unwrap().value_names(), [other]);
    }

    /// The uninstaller's removal takes this copy's entries, and those of a
    /// copy that is gone, but leaves another copy's that is still there,
    /// with the Paint entry that copy hid.
    #[test]
    fn uninstalling_leaves_another_copys_entries() {
        let dir = std::env::temp_dir().join(format!("paintSimple-copy-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let other = dir.join("paintSimple.exe");
        std::fs::write(&other, "").unwrap();
        let mine = Path::new(r"C:\Apps\paintSimple.exe");
        let left = |owner: &Path, mine: &Path| {
            let s = Scratch::new();
            let root = s.key.raw();
            install_at(root, owner, &exts()).unwrap();
            hide_paint_edit_at(root).unwrap();
            remove_for_uninstall_at(root, root, mine, &exts()).unwrap();
            (installed_at(root), paint_edit_hidden_at(root))
        };
        let others = left(&other, mine);
        // Paths differ only in case, and the file is there.
        let own = left(&other, &dir.join("PAINTSIMPLE.EXE"));
        std::fs::remove_dir_all(&dir).unwrap();
        let gone = left(&other, mine);
        assert_eq!((others, own, gone), ((true, true), (false, false), (false, false)));
    }

    #[test]
    fn extensions_come_from_the_readable_types() {
        let e = extensions();
        assert!(e.contains(&".png".to_string()) && e.contains(&".jpeg".to_string()));
        assert!(e.iter().all(|x| x.starts_with('.') && *x == x.to_ascii_lowercase()));
    }
}
