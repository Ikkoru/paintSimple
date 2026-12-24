//! The File menu's flows and the rest that touches files: New, Open,
//! Save, Save As, the recent files, Edit > Copy To and Paste From,
//! Colors > Get and Save Colors, files dropped on the window, the file
//! named on the command line, the title bar's document name, the settings
//! kept between runs and crash recovery. Decoding and encoding are
//! `codec`'s, run on workers (`jobs`).
//!
//! While a file is being read or written the program is busy: the status
//! bar says what it is doing, the canvas takes no input and the commands
//! that would change the picture or start another file operation do
//! nothing (`allowed_while_busy`), while scrolling, zooming, the View menu
//! and the tools stay live. A close asked for meanwhile waits for the
//! operation to end. Saving reads the picture when it starts, so nothing
//! may change it until the file is written and marked saved.
//!
//! Flows that may replace the picture first ask "Save changes to <name>?"
//! (Yes, No, Cancel; Paint's wording, its file's name as the title shows
//! it); Yes saves and goes on only once the save succeeded.
//!
//! With `--unattended`, no message box or file dialog shows, so tests and
//! measurements run on the owner's screen without waiting on anyone: each
//! message box is logged to `messages.log` in the `--data-dir` folder and
//! answered from a queue, with No (or OK, where there is no No) when it is
//! empty, so a close discards unsaved changes; file dialogs take their
//! paths from another queue, and are cancelled when it is empty. The main
//! window then takes `WM_COPYDATA` commands that fill the queues and run
//! menu commands (`test_command`).

use std::cell::RefCell;
use std::collections::VecDeque;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

use paint_core::Document;
use paint_core::editor::Pixels;
use paint_core::palette;
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromRect};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::UI::Shell::{DragFinish, DragQueryFileW, HDROP, ShellExecuteW};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyWindow, GetWindowPlacement, IsIconic, PostMessageW, SPI_GETWORKAREA, SW_SHOWMAXIMIZED, SW_SHOWNORMAL,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetTimer, SystemParametersInfoW, WINDOWPLACEMENT, WM_DROPFILES,
    WPF_RESTORETOMAXIMIZED,
};
use windows::core::{HSTRING, w};

use crate::args::Args;
use crate::codec::{self, Decoded, SaveFormat};
use crate::commands::Command;
use crate::dialogs::{self, Answer, Buttons, Icon};
use crate::filedialog::{self, FileType};
use crate::jobs::{self, Com};
use crate::recovery::{self, Action, Orphan, Schedule};
use crate::settings::{self, Placement, Settings};
use crate::shared::ThemeId;
use crate::transfer::Transfer;
use crate::updates::{self, Version};
use crate::{clipboard, ui};

/// The main window's timer for [`on_timer`]: crash recovery and offers.
pub const TIMER: usize = 0x7053;
const TIMER_MS: u32 = 1000;
/// `COPYDATASTRUCT::dwData` of a test command.
pub const TEST_COMMAND: usize = 0x7053_5443;
const APP: &str = "paintSimple";

/// The Save As types, in the order the dialog lists them; the first
/// extension is the one added to a name typed without one.
const SAVE_TYPES: [(SaveFormat, &str, &str, &str); 11] = [
    (SaveFormat::Png, "PNG", "PNG (*.png)", "*.png"),
    (SaveFormat::Bmp1, "Monochrome Bitmap", "Monochrome Bitmap (*.bmp;*.dib)", "*.bmp;*.dib"),
    (SaveFormat::Bmp4, "16 Color Bitmap", "16 Color Bitmap (*.bmp;*.dib)", "*.bmp;*.dib"),
    (SaveFormat::Bmp8, "256 Color Bitmap", "256 Color Bitmap (*.bmp;*.dib)", "*.bmp;*.dib"),
    (SaveFormat::Bmp24, "24-bit Bitmap", "24-bit Bitmap (*.bmp;*.dib)", "*.bmp;*.dib"),
    (SaveFormat::Bmp32, "32-bit Bitmap", "32-bit Bitmap (*.bmp;*.dib)", "*.bmp;*.dib"),
    (SaveFormat::Jpeg, "JPEG", "JPEG (*.jpg;*.jpeg;*.jpe;*.jfif)", "*.jpg;*.jpeg;*.jpe;*.jfif"),
    (SaveFormat::Gif, "GIF", "GIF (*.gif)", "*.gif"),
    (SaveFormat::Tiff, "TIFF", "TIFF (*.tif;*.tiff)", "*.tif;*.tiff"),
    (SaveFormat::Ico, "Icon", "Icon (*.ico)", "*.ico"),
    (SaveFormat::Cur, "Cursor", "Cursor (*.cur)", "*.cur"),
];

/// Colors > Save Colors' types, MS Paint's first; an extension two types
/// share means the first of them unless the other is chosen.
const PALETTE_TYPES: [(palette::Format, &str, &str); 8] = [
    (palette::Format::Riff, "Palette (*.pal)", "*.pal"),
    (palette::Format::PaintShopPro, "Paint Shop Pro Palette (*.pal;*.psppalette)", "*.pal;*.psppalette"),
    (palette::Format::Gimp, "GIMP Palette (*.gpl)", "*.gpl"),
    (palette::Format::PaintNet, "Paint.NET Palette (*.txt)", "*.txt"),
    (palette::Format::ColorTable, "Adobe Color Table (*.act)", "*.act"),
    (palette::Format::ColorSwatch, "Adobe Color Swatch (*.aco)", "*.aco"),
    (palette::Format::SwatchExchange, "Adobe Swatch Exchange (*.ase)", "*.ase"),
    (palette::Format::Hex, "Hex Color List (*.hex)", "*.hex"),
];

struct State {
    /// The picture's file; `None` while untitled.
    path: Option<PathBuf>,
    /// The format File > Save writes; `None` sends Save to Save As.
    format: Option<SaveFormat>,
    /// The picture came back from crash recovery: it has unsaved changes
    /// whatever its history says.
    recovered: bool,
    /// What the program is busy with, for the status bar.
    busy: Option<String>,
    /// A close was asked for while busy.
    close_pending: bool,
    /// Where settings live; `None` when neither `Args::data_dir` nor
    /// `%APPDATA%` gives a folder.
    settings_dir: Option<PathBuf>,
    recovery_dir: Option<PathBuf>,
    /// As loaded at start-up, with the recent files kept current.
    settings: Settings,
    /// `--pos` placed the window: its place is not kept.
    placed_by_args: bool,
    /// File > New's size: the start-up picture's.
    new_size: (u32, u32),
    /// This program's crash-recovery id, schedule and lock.
    recovery_id: String,
    schedule: Schedule,
    lock: Option<File>,
    /// A copy left by an earlier run, waiting to be offered.
    offer: Option<Orphan>,
    test: Option<Test>,
    /// `Args::updates_port`.
    updates_port: Option<u16>,
}

struct Test {
    answers: VecDeque<Answer>,
    /// `None` stands for Cancel.
    paths: VecDeque<Option<PathBuf>>,
    log: Option<PathBuf>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.borrow_mut().as_mut().map(f))
}

// ---- Start and the program's state.

/// Before the window exists: loads the settings and, for a file named on
/// the command line, starts decoding it, so that runs while the window is
/// created. Returns the settings for the caller to apply.
pub fn start(args: &Args) -> Settings {
    let settings_dir =
        args.data_dir.clone().or_else(|| std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join(APP)));
    let recovery_dir = args
        .data_dir
        .as_ref()
        .map(|d| d.join("recovery"))
        .or_else(|| std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join(APP).join("recovery")));
    let settings = settings_dir.as_deref().map(settings::load).unwrap_or_default();
    let test = args.unattended.then(|| Test {
        answers: VecDeque::new(),
        paths: VecDeque::new(),
        log: args.data_dir.as_ref().map(|d| d.join("messages.log")),
    });
    let state = State {
        path: None,
        format: None,
        recovered: false,
        busy: None,
        close_pending: false,
        settings_dir,
        recovery_dir,
        settings: settings.clone(),
        placed_by_args: args.pos.is_some(),
        new_size: args.size,
        recovery_id: recovery::new_id(),
        schedule: Schedule::default(),
        lock: None,
        offer: None,
        test,
        updates_port: args.updates_port,
    };
    STATE.with(|s| *s.borrow_mut() = Some(state));
    if let Some(path) = &args.file {
        let path = std::path::absolute(path).unwrap_or_else(|_| path.clone());
        // The title names the file from the first frame.
        with(|s| s.path = Some(path.clone()));
        open_path_now(path);
    }
    settings
}

/// Where the window opens and whether maximized: the place it had when
/// the program last closed, if that is still on a monitor.
pub fn placement() -> Option<Placement> {
    let p = with(|s| s.settings.window)??;
    let r = RECT { left: p.x, top: p.y, right: p.x + p.w, bottom: p.y + p.h };
    // SAFETY: reads the monitor layout; no handles are kept.
    let on_screen = !unsafe { MonitorFromRect(&r, MONITOR_DEFAULTTONULL) }.is_invalid();
    on_screen.then_some(p)
}

/// The window exists and has painted: results of jobs can come back to
/// it, it takes drops from other programs, the timer starts, and a worker looks for a crash-recovery copy
/// left by an earlier run, offered on the first tick after it is found
/// while no file operation runs.
pub fn window_started(main: HWND) {
    jobs::set_main_window(main);
    crate::transfer::register(main);
    // SAFETY: a timer on our own window; it posts WM_TIMER.
    unsafe { SetTimer(Some(main), TIMER, TIMER_MS, None) };
    let Some((dir, id)) = with(|s| s.recovery_dir.clone().map(|d| (d, s.recovery_id.clone()))).flatten() else {
        return;
    };
    jobs::spawn(Com::No, move || recovery::scan(&dir, &id), |found| _ = with(|s| s.offer = found));
}

/// The timer: writes or removes the crash-recovery copy, and makes a
/// waiting offer once the program is free.
pub fn on_timer() {
    if busy() {
        return;
    }
    offer_recovery();
    let Some((unsaved, node, open)) =
        ui::with_editor(|ed, _| (ed.is_modified(), ed.history().current(), ed.history().is_open()))
    else {
        return;
    };
    let unsaved = unsaved || with(|s| s.recovered).unwrap_or(false);
    let Some(action) = with(|s| {
        if s.recovery_dir.is_none() {
            return Action::Nothing;
        }
        s.schedule.decide(Instant::now(), unsaved, node, open)
    }) else {
        return;
    };
    match action {
        Action::Nothing => {}
        Action::Remove => {
            with(|s| {
                if let Some(dir) = &s.recovery_dir {
                    recovery::remove(dir, &s.recovery_id);
                }
                s.schedule.on_disk = false;
                s.schedule.written = None;
            });
        }
        Action::Write => write_recovery(node),
    }
}

fn write_recovery(node: paint_core::NodeId) {
    let Some((image, transparent)) = ui::with_editor(|ed, _| (snapshot(ed.doc()), ed.is_transparent())) else {
        return;
    };
    let Some(image) = image else {
        // As after a failed write: tried again after the next change.
        with(|s| s.schedule.failed = Some(node));
        return;
    };
    let Some((dir, id, lock, path, picture)) = with(|s| {
        let dir = s.recovery_dir.clone()?;
        s.schedule.writing = true;
        Some((dir, s.recovery_id.clone(), s.lock.take(), s.path.clone(), s.schedule.picture))
    })
    .flatten() else {
        return;
    };
    let meta = recovery::Meta { path, transparent };
    jobs::spawn(
        Com::Yes,
        move || recovery::write(&dir, &id, &image, &meta, lock),
        move |(lock, r): (Option<File>, Result<(), String>)| {
            with(|s| {
                let same = s.schedule.picture == picture;
                s.schedule.writing = false;
                s.lock = lock;
                match r {
                    Ok(()) => {
                        s.schedule.on_disk = true;
                        s.schedule.written = same.then_some(node);
                    }
                    // Tried again after the next change, not every tick.
                    Err(_) => s.schedule.failed = same.then_some(node),
                }
            });
        },
    );
}

/// Offers a copy an earlier run left, unless the program is busy (the
/// timer tries again).
fn offer_recovery() {
    if busy() {
        return;
    }
    let Some(orphan) = with(|s| s.offer.take()).flatten() else { return };
    let text = "paintSimple closed unexpectedly. Recover the picture?";
    if ask(text, Buttons::YesNo, Icon::Question) != Answer::Yes {
        orphan.remove();
        return;
    }
    confirm_discard(move || {
        let png = orphan.png();
        set_busy(Some("Recovering the picture...".to_string()));
        jobs::spawn(
            Com::Yes,
            move || decode_document(&png),
            move |r| {
                set_busy(None);
                match r {
                    Ok((doc, _)) => {
                        let transparent = orphan.meta.transparent;
                        install(doc, transparent, orphan.meta.path.clone(), false);
                        with(|s| s.recovered = true);
                    }
                    Err(e) => error(&format!("The picture could not be recovered.\n\n{e}")),
                }
                orphan.remove();
                after_busy();
            },
        );
    });
}

pub fn busy() -> bool {
    with(|s| s.busy.is_some()).unwrap_or(false)
}

/// What the status bar shows while busy.
pub fn busy_message() -> Option<String> {
    with(|s| s.busy.clone()).flatten()
}

fn set_busy(what: Option<String>) {
    with(|s| s.busy = what);
    ui::refresh_status();
}

/// Whether a command may run while a file is read or written: those that
/// neither change the picture nor start another file operation.
pub fn allowed_while_busy(c: Command) -> bool {
    matches!(
        c,
        Command::ToolBox
            | Command::ColorBox
            | Command::ColorBoxInToolBox
            | Command::StatusBar
            | Command::TextToolbar
            | Command::ZoomNormal
            | Command::ZoomLarge
            | Command::ZoomIn
            | Command::ZoomOut
            | Command::ZoomToWindow
            | Command::ZoomCustom
            | Command::ShowGrid
            | Command::ShowThumbnail
            | Command::ViewBitmap
            | Command::Fullscreen
            | Command::Theme(_)
            | Command::About
            | Command::Exit
    )
}

/// After a busy operation ends: a close asked for meanwhile goes ahead.
fn after_busy() {
    if !busy() && with(|s| std::mem::take(&mut s.close_pending)) == Some(true) {
        exit();
    }
}

/// Whether the picture has changes File > Save has not written, as the
/// save prompts ask it: steps that changed no pixel do not count.
fn unsaved() -> bool {
    ui::with_editor(|ed, _| ed.differs_from_saved()).unwrap_or(false) || with(|s| s.recovered).unwrap_or(false)
}

/// The document's name as the title and the save prompt show it.
fn name() -> String {
    with(|s| s.path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()))
        .flatten()
        .unwrap_or_else(|| "untitled".to_string())
}

/// The window title: the document's name and the program's, as Paint 98
/// shows them ("untitled - Paint").
pub fn title() -> String {
    format!("{} - {APP}", name())
}

fn folder() -> Option<PathBuf> {
    with(|s| s.path.as_ref().and_then(|p| p.parent()).map(Path::to_path_buf)).flatten()
}

// ---- Message boxes and dialogs.

/// A message box over the main window, titled with the program's name;
/// unattended, logged and answered from the queue instead.
pub fn ask(text: &str, buttons: Buttons, icon: Icon) -> Answer {
    let queued = with(|s| {
        s.test.as_mut().map(|t| {
            let answer = t.answers.pop_front().unwrap_or(match buttons {
                Buttons::Ok => Answer::Ok,
                Buttons::YesNo | Buttons::YesNoCancel => Answer::No,
            });
            if let Some(log) = &t.log
                && let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(log)
            {
                let _ = writeln!(f, "{}\t{:?}", text.replace('\n', "\\n"), answer);
            }
            answer
        })
    })
    .flatten();
    queued.unwrap_or_else(|| dialogs::message_box(ui::main_window(), APP, text, buttons, icon))
}

fn error(text: &str) {
    ask(text, Buttons::Ok, Icon::Error);
}

/// Says why a file could not be opened; where a Store extension would
/// open it, offers the extension's page in the Store.
pub(crate) fn refuse(f: codec::Failure) {
    let Some(extension) = f.extension else { return error(&f.text) };
    if ask(&f.text, Buttons::YesNo, Icon::Warning) == Answer::Yes {
        open_store(extension);
    }
}

/// Opens `extension`'s page in the Store app.
fn open_store(extension: codec::Extension) {
    let uri = format!("ms-windows-store://pdp/?ProductId={}", extension.product);
    open_address(&uri, "The Microsoft Store could not be opened.");
}

/// Extras > Check for Updates: asks GitHub for the latest release and says
/// whether it is newer than this program; for a newer one, offers its page
/// in the browser. Busy meanwhile, so that the answer does not come up in
/// the middle of a stroke.
pub fn check_for_updates() {
    set_busy(Some("Checking for updates...".to_string()));
    let port = with(|s| s.updates_port).flatten();
    jobs::spawn(
        Com::No,
        move || updates::latest(port),
        |latest| {
            set_busy(None);
            let own = Version::own();
            match latest {
                Some(new) if new > own => {
                    let text = format!(
                        "paintSimple {new} is available. You have {own}.\n\nOpen the releases page in your browser?"
                    );
                    if ask(&text, Buttons::YesNo, Icon::Question) == Answer::Yes {
                        open_address(updates::RELEASES, "The releases page could not be opened.");
                    }
                }
                Some(_) => {
                    ask(&format!("You have the latest version, {own}."), Buttons::Ok, Icon::Info);
                }
                None => error("paintSimple could not reach GitHub to check for updates."),
            }
            after_busy();
        },
    );
}

/// Opens `uri` in the program Windows has for it, or says `failed`;
/// unattended, logs it with the message boxes instead.
fn open_address(uri: &str, failed: &str) {
    let logged = with(|s| {
        s.test.as_ref().map(|t| {
            if let Some(log) = &t.log
                && let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(log)
            {
                let _ = writeln!(f, "{uri}\tOpened");
            }
        })
    })
    .flatten();
    if logged.is_some() {
        return;
    }
    // SAFETY: ShellExecuteW reads the two strings, which outlive the call.
    let r =
        unsafe { ShellExecuteW(Some(ui::main_window()), w!("open"), &HSTRING::from(uri), None, None, SW_SHOWNORMAL) };
    // A value above 32 is success.
    if r.0 as usize <= 32 {
        error(failed);
    }
}

/// Unattended, the next queued path stands for a file dialog's answer.
fn test_path() -> Option<Option<PathBuf>> {
    with(|s| s.test.as_mut().map(|t| t.paths.pop_front().flatten())).flatten()
}

fn open_dialog(title: &str, types: &[FileType]) -> Option<PathBuf> {
    if let Some(p) = test_path() {
        return p;
    }
    filedialog::open(ui::main_window(), title, types, folder().as_deref())
}

fn save_dialog(title: &str, types: &[FileType], index: usize, name: &str) -> Option<(PathBuf, usize)> {
    if let Some(p) = test_path() {
        // The type follows the typed extension, as `save_target` decides.
        return p.map(|p| (p, index));
    }
    filedialog::save(ui::main_window(), title, types, index, name, folder().as_deref())
}

/// File > Open's types: every readable picture, then each format, then
/// any file.
fn image_types() -> Vec<FileType> {
    let types = codec::open_types();
    let all = types.iter().map(|(_, p)| p.as_str()).collect::<Vec<_>>().join(";");
    let mut v = vec![("All Picture Files".to_string(), all)];
    v.extend(types);
    v.push(("All Files (*.*)".to_string(), "*.*".to_string()));
    v
}

fn save_types() -> Vec<FileType> {
    SAVE_TYPES.iter().map(|&(_, _, n, p)| (n.to_string(), p.to_string())).collect()
}

/// The 1-based Save As type of `format`.
fn save_index(format: SaveFormat) -> usize {
    SAVE_TYPES.iter().position(|t| t.0 == format).map_or(1, |i| i + 1)
}

fn format_name(format: SaveFormat) -> &'static str {
    SAVE_TYPES.iter().find(|t| t.0 == format).map_or("PNG", |t| t.1)
}

fn extensions(patterns: &str) -> impl Iterator<Item = &str> {
    patterns.split(';').map(|p| p.trim().trim_start_matches("*."))
}

/// The path and format Save As writes, from the dialog's path and its
/// 1-based type: the type, if the name's extension is one of its own; else
/// the format the extension names, as jspaint's dialog switches type when
/// a known extension is typed; else the type, with its first extension
/// added.
pub fn save_target(path: &Path, type_index: usize) -> (PathBuf, SaveFormat) {
    let (format, _, _, patterns) = SAVE_TYPES[type_index.clamp(1, SAVE_TYPES.len()) - 1];
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if !ext.is_empty() && extensions(patterns).any(|e| e == ext) {
        return (path.to_path_buf(), format);
    }
    if let Some(f) = codec::format_for_path(path) {
        return (path.to_path_buf(), f);
    }
    let first = extensions(patterns).next().unwrap_or("png");
    let mut p = path.as_os_str().to_owned();
    p.push(".");
    p.push(first);
    (PathBuf::from(p), format)
}

// ---- Asking before the picture is replaced.

/// What to do about unsaved changes before the picture is replaced or the
/// program closes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Proceed {
    /// Nothing to save, or No: go on.
    Now,
    /// Yes: save, and go on once it succeeded.
    AfterSave,
    /// Cancel: stop.
    Stop,
}

/// Decides from whether there are unsaved changes and, only if there are,
/// the answer to "Save changes to <name>?".
pub fn decide(unsaved: bool, ask: impl FnOnce() -> Answer) -> Proceed {
    if !unsaved {
        return Proceed::Now;
    }
    match ask() {
        Answer::Yes => Proceed::AfterSave,
        Answer::No => Proceed::Now,
        _ => Proceed::Stop,
    }
}

/// Runs `then` once the picture may be replaced: at once when nothing is
/// unsaved or on No, after a successful save on Yes, never on Cancel or
/// when the save fails or its dialog is cancelled.
fn confirm_discard(then: impl FnOnce() + 'static) {
    let text = format!("Save changes to {}?", name());
    match decide(unsaved(), || ask(&text, Buttons::YesNoCancel, Icon::Warning)) {
        Proceed::Now => then(),
        Proceed::AfterSave => {
            save_then(Some(Box::new(then)));
        }
        Proceed::Stop => {}
    }
}

// ---- New and Open.

/// File > New, after asking to save unsaved changes: a blank picture of
/// the size the program started with, white or the theme's colour
/// ([`ui::blank_color`]).
pub fn new_document() {
    confirm_discard(|| {
        let (w, h) = with(|s| s.new_size).unwrap_or((683, 384));
        install(Document::new(w, h, ui::blank_color(ui::theme(), ui::theme_blank())), false, None, true);
    });
}

/// Whether the picture came from no file: File > New or the start. A
/// picture dropped or pasted in from another program has no file either,
/// which [`Editor::recolor_blank`]'s own test of the pixels tells apart.
pub(crate) fn has_no_file() -> bool {
    with(|s| s.path.is_none() && !s.recovered).unwrap_or(false)
}

/// File > Open: asks to save unsaved changes, then for a file.
pub fn open() {
    confirm_discard(|| {
        if let Some(p) = open_dialog("Open", &image_types()) {
            open_path(p);
        }
    });
}

/// File > the recent file at `index`.
pub fn open_recent(index: usize) {
    let Some(path) = with(|s| s.settings.recent.get(index).cloned()).flatten() else { return };
    confirm_discard(move || open_path(path));
}

/// The recent files for the File menu, newest first, as full paths.
pub fn recent_files() -> Vec<String> {
    with(|s| s.settings.recent.iter().map(|p| p.to_string_lossy().into_owned()).collect()).unwrap_or_default()
}

/// Reads `path` and makes it the picture; the caller has asked about
/// unsaved changes.
fn open_path(path: PathBuf) {
    if busy() {
        return;
    }
    open_path_now(path);
}

fn open_path_now(path: PathBuf) {
    set_busy(Some(format!("Opening {}...", display(&path))));
    // Before the window exists only the file named on the command line
    // is opened.
    let start_up = ui::main_window().is_invalid();
    let p = path.clone();
    jobs::spawn(
        Com::Yes,
        move || decode_document(&p),
        move |r| {
            set_busy(None);
            match r {
                Ok((doc, transparent)) => install(doc, transparent, Some(path), true),
                Err(e) => {
                    // The title named the file from the start: untitled
                    // again.
                    if start_up {
                        with(|s| s.path = None);
                        ui::update_title();
                    }
                    if !path.exists() {
                        forget_recent(&path);
                    }
                    refuse(e);
                }
            }
            after_busy();
        },
    );
}

fn display(path: &Path) -> String {
    path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned()
}

/// A decoded file as a document, built on the worker so the UI thread only
/// swaps it in.
fn decode_document(path: &Path) -> Result<(Document, bool), codec::Failure> {
    let d = codec::decode_file(path)?;
    Ok(to_document(d)?)
}

fn to_document(d: Decoded) -> Result<(Document, bool), String> {
    let Pixels { width, height, pixels } = d.image;
    if width == 0 || height == 0 || pixels.len() != width as usize * height as usize {
        return Err("The picture has no pixels.".to_string());
    }
    let mut doc = Document::new(width, height, 0);
    doc.replace(width, height, pixels);
    Ok((doc, d.translucent))
}

/// Makes `doc` the picture: 100%, unscrolled, the title naming `path`;
/// `remember` adds the file to the recent ones.
fn install(doc: Document, transparent: bool, path: Option<PathBuf>, remember: bool) {
    ui::editor_do(|ed, _| ed.replace_document(doc, transparent));
    let format = path.as_deref().and_then(codec::format_for_path);
    with(|s| {
        s.path = path.clone();
        s.format = format;
        s.recovered = false;
        s.schedule.picture_replaced();
    });
    ui::document_replaced();
    if remember && let Some(p) = path {
        remember_recent(&p);
    }
}

// ---- Save.

/// File > Save: saves to the picture's file, or asks for one; returns
/// whether a save started (the picture is marked saved once it is
/// written).
pub fn save() -> bool {
    save_then(None)
}

/// File > Save As; returns whether a save started.
pub fn save_as() -> bool {
    save_as_then(None)
}

type Then = Option<Box<dyn FnOnce()>>;

fn save_then(then: Then) -> bool {
    if busy() {
        return false;
    }
    ui::editor_do(|ed, _| ed.commit_pending());
    match with(|s| s.path.clone().zip(s.format)).flatten() {
        Some((path, format)) => {
            start_save(path, format, then);
            true
        }
        None => save_as_then(then),
    }
}

fn save_as_then(then: Then) -> bool {
    if busy() {
        return false;
    }
    ui::editor_do(|ed, _| ed.commit_pending());
    let format = with(|s| s.format).flatten().unwrap_or(SaveFormat::Png);
    let stem = with(|s| s.path.as_ref().and_then(|p| p.file_stem()).map(|n| n.to_string_lossy().into_owned()))
        .flatten()
        .unwrap_or_else(|| "untitled".to_string());
    let Some((path, index)) = save_dialog("Save As", &save_types(), save_index(format), &stem) else {
        return false;
    };
    let (path, format) = save_target(&path, index);
    start_save(path, format, then);
    true
}

/// A copy of the picture for a worker; `None` when there is no memory for
/// it, where `to_vec` would abort the program and lose the picture.
fn snapshot(doc: &Document) -> Option<Pixels> {
    let mut pixels = Vec::new();
    pixels.try_reserve_exact(doc.pixels().len()).ok()?;
    pixels.extend_from_slice(doc.pixels());
    Some(Pixels { width: doc.width(), height: doc.height(), pixels })
}

/// Writes the picture to `path` as `format` on a worker, then reads the
/// file back where the format may have changed the pixels, so the picture
/// shows what was saved (jspaint's `update_from_saved_file`); then `then`.
fn start_save(path: PathBuf, format: SaveFormat, then: Then) {
    let Some(image) = ui::with_editor(|ed, _| snapshot(ed.doc())) else { return };
    let Some(image) = image else {
        error("There is not enough free memory to save the picture. Close other programs and try again.");
        return;
    };
    set_busy(Some(format!("Saving {}...", display(&path))));
    let p = path.clone();
    jobs::spawn(
        Com::Yes,
        move || -> Result<Option<Result<Pixels, String>>, String> {
            codec::encode_file(&p, format, &image)?;
            // PNG keeps every pixel as it is.
            Ok((format != SaveFormat::Png).then(|| codec::decode_file(&p).map(|d| d.image).map_err(|f| f.text)))
        },
        move |r| {
            set_busy(None);
            match r {
                Err(e) => error(&e),
                Ok(back) => {
                    match back {
                        Some(Ok(image)) => {
                            let step = format!("Save As {}", format_name(format));
                            ui::editor_do(|ed, _| ed.show_saved(image, &step));
                        }
                        Some(Err(e)) => {
                            error(&format!("The picture was saved, but paintSimple cannot read it back.\n\n{e}"))
                        }
                        None => {}
                    }
                    ui::with_editor(|ed, _| ed.mark_saved());
                    with(|s| {
                        s.path = Some(path.clone());
                        s.format = Some(format);
                        s.recovered = false;
                    });
                    ui::update_title();
                    remember_recent(&path);
                    if let Some(then) = then {
                        then();
                    }
                }
            }
            after_busy();
        },
    );
}

// ---- Exit.

/// File > Exit and the close box: asks to save unsaved changes, then
/// saves the settings, removes the crash-recovery copy and destroys the
/// main window. Returns false when the window stays: Cancel, or busy (the
/// close then waits for the file operation), or a Yes whose save has not
/// finished (the window closes when it succeeds).
pub fn exit() -> bool {
    if busy() {
        with(|s| s.close_pending = true);
        return false;
    }
    let text = format!("Save changes to {}?", name());
    match decide(unsaved(), || ask(&text, Buttons::YesNoCancel, Icon::Warning)) {
        Proceed::Now => {
            close_now();
            true
        }
        Proceed::AfterSave => {
            save_then(Some(Box::new(close_now)));
            false
        }
        Proceed::Stop => false,
    }
}

fn close_now() {
    save_settings();
    with(|s| {
        if let Some(dir) = &s.recovery_dir {
            recovery::shut_down(dir, &s.recovery_id);
        }
        s.lock = None;
    });
    let main = ui::main_window();
    // SAFETY: our own window, on its thread.
    let _ = unsafe { DestroyWindow(main) };
}

// ---- Settings.

/// The settings as the program stands: the file's (for keys this version
/// does not know, and the recent files other instances added), overlaid
/// with the theme, View, the window's place, the palette and the font.
fn current_settings() -> Option<(PathBuf, Settings)> {
    let (dir, placed_by_args) = with(|s| Some((s.settings_dir.clone()?, s.placed_by_args))).flatten()?;
    let mut s = settings::load(&dir);
    s.theme = ui::theme();
    s.low_latency = ui::low_latency();
    s.theme_blank = ui::theme_blank();
    let parts = ui::parts();
    s.parts = ui::Parts { fullscreen: false, ..parts };
    // From here on the file says where the colour box goes.
    s.color_box_placed = true;
    if !placed_by_args
        && !parts.fullscreen
        && let Some(p) = window_placement()
    {
        s.window = Some(p);
    }
    if let Some((palette, font)) =
        ui::with_editor(|ed, _| (Settings::palette_to_keep(&ed.palette_colors()), ed.font().clone()))
    {
        s.palette = palette;
        s.font = font;
    }
    Some((dir, s))
}

fn save_settings() {
    if let Some((dir, s)) = current_settings() {
        let _ = settings::save(&dir, &s);
    }
}

/// The main window's normal rectangle in screen coordinates, and whether
/// it is maximized (or was, before being minimized).
fn window_placement() -> Option<Placement> {
    let main = ui::main_window();
    let mut wp = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
    // SAFETY: `wp` is a local with its length set.
    unsafe { GetWindowPlacement(main, &mut wp) }.ok()?;
    // rcNormalPosition is in workspace coordinates: relative to the
    // primary monitor's work area, which differs from the screen's origin
    // when the taskbar is at the top or left.
    let mut work = RECT::default();
    // SAFETY: SPI_GETWORKAREA writes one RECT into `work`.
    let _ = unsafe {
        SystemParametersInfoW(SPI_GETWORKAREA, 0, Some((&raw mut work).cast()), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0))
    };
    let r = wp.rcNormalPosition;
    // SAFETY: our own window.
    let minimized = unsafe { IsIconic(main) }.as_bool();
    let maximized =
        if minimized { wp.flags.0 & WPF_RESTORETOMAXIMIZED.0 != 0 } else { wp.showCmd == SW_SHOWMAXIMIZED.0 as u32 };
    Some(Placement { x: r.left + work.left, y: r.top + work.top, w: r.right - r.left, h: r.bottom - r.top, maximized })
}

/// Puts `path` first among the recent files, in the settings file too
/// (written on a worker).
fn remember_recent(path: &Path) {
    update_recent(|l| settings::add_recent(l, path));
}

fn forget_recent(path: &Path) {
    update_recent(|l| settings::remove_recent(l, path));
}

fn update_recent(change: impl FnOnce(&mut Vec<PathBuf>)) {
    let Some((dir, mut s)) = current_settings() else {
        // No settings folder: the list lives for this run only.
        with(|st| change(&mut st.settings.recent));
        return;
    };
    change(&mut s.recent);
    with(|st| st.settings.recent = s.recent.clone());
    jobs::spawn(
        Com::No,
        move || {
            let _ = settings::save(&dir, &s);
        },
        |_| {},
    );
}

// ---- Edit > Copy To and Paste From.

/// Edit > Copy To: the selection to a file.
pub fn copy_to() {
    if busy() {
        return;
    }
    let Some(image) = ui::with_editor(|ed, _| ed.copy_selection()).flatten() else { return };
    let Some((path, index)) = save_dialog("Copy To", &save_types(), 1, "selection") else { return };
    let (path, format) = save_target(&path, index);
    jobs::spawn(
        Com::Yes,
        move || codec::encode_file(&path, format, &image),
        |r| {
            if let Err(e) = r {
                error(&e);
            }
        },
    );
}

/// Edit > Paste From: a file pasted as a selection.
pub fn paste_from() {
    if busy() {
        return;
    }
    let Some(path) = open_dialog("Paste From", &image_types()) else { return };
    set_busy(Some(format!("Opening {}...", display(&path))));
    jobs::spawn(
        Com::Yes,
        move || codec::decode_file(&path),
        |r| {
            set_busy(None);
            match r {
                Ok(d) => clipboard::paste_pixels(d.image),
                Err(e) => refuse(e),
            }
            after_busy();
        },
    );
}

// ---- Colors > Get Colors and Save Colors.

fn palette_types() -> Vec<FileType> {
    PALETTE_TYPES.iter().map(|&(_, n, p)| (n.to_string(), p.to_string())).collect()
}

/// Colors > Get Colors' types: every palette file, then each format, then
/// any file.
fn palette_open_types() -> Vec<FileType> {
    let types = palette_types();
    let mut all: Vec<&str> = types.iter().flat_map(|(_, p)| p.split(';')).collect();
    all.sort_unstable();
    all.dedup();
    let mut v = vec![("All Palette Files".to_string(), all.join(";"))];
    v.extend(types);
    v.push(("All Files (*.*)".to_string(), "*.*".to_string()));
    v
}

/// The format Save Colors writes, from the dialog's path and its 1-based
/// type: the type, if the name's extension is one of its own; else the
/// format the extension names; else the type.
fn palette_format(path: &Path, type_index: usize) -> palette::Format {
    let chosen = PALETTE_TYPES[type_index.clamp(1, PALETTE_TYPES.len()) - 1];
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    std::iter::once(&chosen).chain(&PALETTE_TYPES).find(|t| extensions(t.2).any(|e| e == ext)).unwrap_or(&chosen).0
}

fn read_palette(path: &Path) -> Result<Vec<u32>, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    palette::parse(&bytes, &path.extension().unwrap_or_default().to_string_lossy())
}

/// Colors > Get Colors: a palette file replaces the colour box.
pub fn get_colors() {
    if busy() {
        return;
    }
    if let Some(path) = open_dialog("Get Colors", &palette_open_types()) {
        load_palette(path);
    }
}

fn load_palette(path: PathBuf) {
    jobs::spawn(
        Com::No,
        move || read_palette(&path),
        |r| match r {
            Ok(colors) => ui::editor_do(|ed, _| ed.set_palette(colors)),
            Err(e) => error(&format!("paintSimple cannot read this palette.\n\n{e}")),
        },
    );
}

/// Colors > Save Colors: the colour box to a palette file.
pub fn save_colors() {
    if busy() {
        return;
    }
    let Some((path, index)) = save_dialog("Save Colors", &palette_types(), 1, "untitled") else { return };
    let format = palette_format(&path, index);
    let Some(colors) = ui::with_editor(|ed, _| ed.palette_colors()) else { return };
    jobs::spawn(
        Com::No,
        move || {
            // The colour box's rows are 14 swatches.
            let bytes = palette::write(&colors, format, APP, 14)?;
            settings::write_atomic(&path, &bytes).map_err(|e| e.to_string())
        },
        |r| {
            if let Err(e) = r {
                error(&e);
            }
        },
    );
}

// ---- Files dropped on the window.

/// `WM_DROPFILES`: the first file opens as [`open_dropped`] opens it.
pub fn dropped(hdrop: HDROP) {
    // SAFETY: `hdrop` came with WM_DROPFILES and is ours until DragFinish.
    let path = unsafe {
        let count = DragQueryFileW(hdrop, u32::MAX, None);
        let first = (count > 0).then(|| {
            let len = DragQueryFileW(hdrop, 0, None) as usize;
            let mut buf = vec![0u16; len + 1];
            DragQueryFileW(hdrop, 0, Some(&mut buf));
            PathBuf::from(String::from_utf16_lossy(&buf[..len]))
        });
        DragFinish(hdrop);
        first
    };
    if let Some(path) = path {
        open_dropped(path);
    }
}

/// A dropped file opens, if it is a picture, after asking to save unsaved
/// changes; a file that is no picture is tried as a palette, as jspaint
/// does.
fn open_dropped(path: PathBuf) {
    if busy() {
        return;
    }
    enum Dropped {
        Picture(Document, bool),
        Palette(Vec<u32>),
    }
    set_busy(Some(format!("Opening {}...", display(&path))));
    let p = path.clone();
    jobs::spawn(
        Com::Yes,
        move || match decode_document(&p) {
            Ok((doc, t)) => Ok(Dropped::Picture(doc, t)),
            Err(as_picture) => match read_palette(&p) {
                Ok(colors) => Ok(Dropped::Palette(colors)),
                Err(as_palette) => Err(format!(
                    "paintSimple cannot open this file.\n\nAs a picture: {as_picture}\nAs a palette: {as_palette}"
                )),
            },
        },
        move |r| {
            set_busy(None);
            match r {
                Ok(Dropped::Picture(doc, t)) => confirm_discard(move || install(doc, t, Some(path), true)),
                Ok(Dropped::Palette(colors)) => ui::editor_do(|ed, _| ed.set_palette(colors)),
                Err(e) => error(&e),
            }
            after_busy();
        },
    );
}

/// What another program dropped (`transfer`): a file opens as
/// [`open_dropped`] opens it; a picture given only as bytes opens as a new
/// picture with no file, after asking to save unsaved changes.
pub fn open_transfer(t: Transfer) {
    if busy() {
        return;
    }
    let name = match t {
        Transfer::File(path) => return open_dropped(path),
        Transfer::Bytes { ref name, .. } => name.clone(),
        Transfer::Png(_) | Transfer::Dib(_) => "the picture".to_string(),
    };
    set_busy(Some(format!("Opening {name}...")));
    jobs::spawn(
        Com::Yes,
        move || decode_transfer(t).and_then(|d| Ok(to_document(d)?)),
        |r| {
            set_busy(None);
            match r {
                Ok((doc, t)) => confirm_discard(move || install(doc, t, None, false)),
                Err(e) => refuse(e),
            }
            after_busy();
        },
    );
}

/// Decodes what a data object held; runs on a worker.
pub(crate) fn decode_transfer(t: Transfer) -> Result<Decoded, codec::Failure> {
    match t {
        Transfer::File(path) => codec::decode_file(&path),
        Transfer::Bytes { name, bytes } => codec::decode_named(&bytes, &name),
        Transfer::Png(bytes) => Ok(codec::decode_bytes(&bytes)?),
        Transfer::Dib(bytes) => Ok(codec::finish(paint_core::dib::decode(&bytes)?)),
    }
}

/// Posts `WM_DROPFILES` for `path` to `main`, with an HDROP built here as
/// the shell builds one: what a drop from Explorer delivers.
fn post_drop(main: HWND, path: &Path) -> bool {
    // DROPFILES: offset of the names, the point, fNC, fWide; then the
    // names, each NUL-terminated, and a final NUL.
    let names: Vec<u16> = path.as_os_str().to_string_lossy().encode_utf16().chain([0, 0]).collect();
    let header = 20usize;
    let size = header + names.len() * 2;
    // SAFETY: a fresh block of `size` bytes, written within bounds while
    // locked; ownership passes to the window with the message, which
    // frees it with DragFinish.
    unsafe {
        let Ok(h) = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, size) else { return false };
        let p = GlobalLock(h) as *mut u8;
        if p.is_null() {
            return false;
        }
        p.cast::<u32>().write_unaligned(header as u32);
        p.add(16).cast::<u32>().write_unaligned(1);
        std::ptr::copy_nonoverlapping(names.as_ptr().cast::<u8>(), p.add(header), names.len() * 2);
        let _ = GlobalUnlock(h);
        PostMessageW(Some(main), WM_DROPFILES, WPARAM(h.0 as usize), LPARAM(0)).is_ok()
    }
}

// ---- Test commands.

/// `WM_COPYDATA` with `--unattended`: a UTF-16 line `verb argument`.
/// Verbs: `answer yes|no|cancel|ok` queues a message box's answer; `file
/// <path>` queues a file dialog's (`file` alone queues a Cancel); `command
/// <name>` runs a menu command (new, open, save, save-as, exit, cut, copy,
/// paste, copy-to, paste-from, get-colors, save-colors, select-all, the
/// dialogs flip-rotate, stretch-skew, attributes, custom-zoom,
/// edit-colors and about, the tool windows history, text-toolbar and
/// show-thumbnail, and theme-<key> with a theme's settings key); `drop
/// <path>` drops a file on the window; `composition <hwnd>` writes
/// `ime::report` of a window of the app's to `composition.log` beside
/// `messages.log`; `compose <text>` has the input method compose a text
/// in the main window. Returns whether it was taken; a
/// command that opens a dialog returns once the dialog has closed.
pub fn test_command(lp: LPARAM) -> bool {
    if with(|s| s.test.is_some()) != Some(true) {
        return false;
    }
    // SAFETY: for WM_COPYDATA, lParam points at a COPYDATASTRUCT whose
    // data stays valid until the message returns; it is copied at once.
    let text = unsafe {
        let cds = &*(lp.0 as *const COPYDATASTRUCT);
        if cds.dwData != TEST_COMMAND || cds.lpData.is_null() {
            return false;
        }
        let units = std::slice::from_raw_parts(cds.lpData as *const u16, cds.cbData as usize / 2);
        String::from_utf16_lossy(units)
    };
    let text = text.trim_end_matches('\0');
    let (verb, arg) = text.split_once(' ').unwrap_or((text, ""));
    match verb {
        "answer" => {
            let a = match arg {
                "yes" => Answer::Yes,
                "no" => Answer::No,
                "ok" => Answer::Ok,
                _ => Answer::Cancel,
            };
            with(|s| s.test.as_mut().map(|t| t.answers.push_back(a)));
        }
        "file" => {
            let p = (!arg.is_empty()).then(|| PathBuf::from(arg));
            with(|s| s.test.as_mut().map(|t| t.paths.push_back(p)));
        }
        "command" => {
            let c = match arg {
                "new" => Command::New,
                "open" => Command::Open,
                "save" => Command::Save,
                "save-as" => Command::SaveAs,
                "exit" => Command::Exit,
                "cut" => Command::Cut,
                "copy" => Command::Copy,
                "paste" => Command::Paste,
                "copy-to" => Command::CopyTo,
                "paste-from" => Command::PasteFrom,
                "get-colors" => Command::GetColors,
                "save-colors" => Command::SaveColors,
                "select-all" => Command::SelectAll,
                "flip-rotate" => Command::FlipRotate,
                "stretch-skew" => Command::StretchSkew,
                "attributes" => Command::Attributes,
                "custom-zoom" => Command::ZoomCustom,
                "edit-colors" => Command::EditColors,
                "blend-transparency" => Command::BlendTransparency,
                "check-for-updates" => Command::CheckForUpdates,
                "about" => Command::About,
                "history" => Command::History,
                "text-toolbar" => Command::TextToolbar,
                "show-thumbnail" => Command::ShowThumbnail,
                _ => match arg.strip_prefix("theme-").and_then(ThemeId::from_key) {
                    Some(t) => Command::Theme(t),
                    None => return false,
                },
            };
            ui::run_command(c);
        }
        "composition" => {
            let Ok(hwnd) = arg.parse::<usize>() else { return false };
            let log = with(|s| s.test.as_ref().and_then(|t| t.log.clone())).flatten();
            let Some(log) = log else { return false };
            let report = crate::ime::report(HWND(hwnd as *mut _));
            return std::fs::write(log.with_file_name("composition.log"), report).is_ok();
        }
        "compose" => return crate::ime::compose(ui::main_window(), arg),
        "drop" => return post_drop(ui::main_window(), Path::new(arg)),
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_save_prompt_decides() {
        let never = || -> Answer { panic!("no unsaved changes: nothing to ask") };
        assert_eq!(decide(false, never), Proceed::Now);
        assert_eq!(decide(true, || Answer::Yes), Proceed::AfterSave);
        assert_eq!(decide(true, || Answer::No), Proceed::Now);
        assert_eq!(decide(true, || Answer::Cancel), Proceed::Stop);
    }

    #[test]
    fn save_colors_formats() {
        use palette::Format::{Gimp, PaintShopPro, Riff, SwatchExchange};
        let f = |p: &str, i| palette_format(Path::new(p), i);
        // ".pal" is whichever of its two types is chosen, MS Paint's
        // under any other.
        assert_eq!((f("a.pal", 1), f("a.PAL", 2), f("a.pal", 3)), (Riff, PaintShopPro, Riff));
        // A known extension wins over the type; otherwise the type holds.
        assert_eq!((f("a.ase", 1), f("a", 3), f("a.v2", 3)), (SwatchExchange, Gimp, Gimp));
        let open = palette_open_types();
        assert_eq!(open[0].1, "*.aco;*.act;*.ase;*.gpl;*.hex;*.pal;*.psppalette;*.txt");
        assert_eq!(open.len(), PALETTE_TYPES.len() + 2);
    }

    #[test]
    fn save_as_target() {
        let png = save_index(SaveFormat::Png);
        let bmp8 = save_index(SaveFormat::Bmp8);
        let t = |p: &str, i| {
            let (path, f) = save_target(Path::new(p), i);
            (path.to_string_lossy().into_owned(), f)
        };
        // The type's own extension, in any case.
        assert_eq!(t(r"C:\a.PNG", png), (r"C:\a.PNG".into(), SaveFormat::Png));
        // A BMP type keeps its depth for any of its extensions.
        assert_eq!(t(r"C:\a.dib", bmp8), (r"C:\a.dib".into(), SaveFormat::Bmp8));
        // Another known extension picks its format.
        assert_eq!(t(r"C:\a.jpg", png), (r"C:\a.jpg".into(), SaveFormat::Jpeg));
        // None, or an unknown one: the type's first extension is added.
        assert_eq!(t(r"C:\a", bmp8), (r"C:\a.bmp".into(), SaveFormat::Bmp8));
        assert_eq!(t(r"C:\a.v2", png), (r"C:\a.v2.png".into(), SaveFormat::Png));
    }

    #[test]
    fn save_types_cover_every_format_once() {
        let mut seen = std::collections::HashSet::new();
        for t in SAVE_TYPES {
            assert!(seen.insert(format!("{:?}", t.0)), "{:?} twice", t.0);
            assert!(t.2.starts_with(t.1), "{} names {}", t.2, t.1);
            assert!(t.2.ends_with(&format!("({})", t.3)), "{} lists {}", t.2, t.3);
        }
        assert_eq!(save_index(SaveFormat::Cur), SAVE_TYPES.len());
    }

    #[test]
    fn open_types_list_all_pictures_first_and_any_file_last() {
        let v = image_types();
        assert_eq!(v[0].0, "All Picture Files");
        assert!(v[0].1.contains("*.png") && v[0].1.contains("*.bmp"));
        assert_eq!(v.last().unwrap().1, "*.*");
    }
}
