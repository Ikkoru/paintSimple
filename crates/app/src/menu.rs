//! The menu bar and its menus, drawn by the program in the Windows 98
//! style and driven by the mouse and the keyboard as Windows 98's are.
//!
//! The bar is part of the main window's chrome (`chrome::Layout::menu_bar`).
//! Each open menu is a popup window that never takes the activation, so
//! the keyboard focus stays in the main window, which hands its keys here
//! while the menus are active. While they are, the main window holds the
//! mouse capture: a click anywhere else closes them and does nothing
//! more, as in Windows.
//!
//! [`Menus`] is the menu loop's state, pure and tested below. It works in
//! the main window's client coordinates and asks an [`Env`] for item
//! states, text widths and the room on screen. The rest of the module is
//! the Win32 side: the popup windows, painting, the capture and the
//! submenu timer. Behaviour follows jspaint's os-gui `MenuBar.js` and
//! Windows 98 (research/jspaint-map.md section 1.5); sizes follow Paint
//! 98's menu bar, measured on jspaint's `images/mspaint-win98-reference.png`,
//! and os-gui's menu CSS.

use std::cell::RefCell;
use std::sync::Arc;

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_TRANSITIONS_FORCEDISABLED, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, ClientToScreen, CreateCompatibleDC, DT_CALCRECT, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER,
    DeleteDC, DrawTextW, EndPaint, GdiFlush, GetMonitorInfoW, HDC, HFONT, InvalidateRect, MONITOR_DEFAULTTONEAREST,
    MONITORINFO, MonitorFromWindow, PAINTSTRUCT, ScreenToClient, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, GetKeyState, ReleaseCapture, SetCapture, VK_DOWN, VK_ESCAPE, VK_F10, VK_LEFT, VK_MENU, VK_RETURN,
    VK_RIGHT, VK_SHIFT, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetCursorPos, IDC_ARROW, KillTimer, LoadCursorW,
    MA_NOACTIVATE, RegisterClassExW, SPI_GETMENUSHOWDELAY, SW_SHOWNOACTIVATE, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    SetCursor, SetTimer, ShowWindow, SystemParametersInfoW, ULW_OPAQUE, UpdateLayeredWindow, WM_ERASEBKGND,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETCURSOR,
    WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{PCWSTR, w};

use crate::chrome::{Backbuffer, Painter, contains, inset, intersects, rc};
use crate::commands::{self, Command, Item, MENUS};
use crate::shared::{Shared, Theme, colorref};
use crate::{files, ui};

// Sizes in pixels at 100%, times the UI scale.
/// The menu bar's height, without the line under it.
const BAR_H: i32 = 19;
/// Space either side of a title on the bar.
const TITLE_PAD: i32 = 6;
/// A menu's frame: a two-pixel bevel and a pixel of margin.
const FRAME: i32 = 3;
const ROW_H: i32 = 17;
const SEPARATOR_H: i32 = 9;
/// The column left of the labels that holds a check mark or radio dot.
const CHECK_W: i32 = 18;
/// Space between the longest label and the shortcuts.
const SHORTCUT_GAP: i32 = 12;
/// The column right of everything that holds a submenu's arrow.
const ARROW_W: i32 = 18;

/// The menu bar's height with the line under it, for UI scale `s` and a
/// font `font_h` pixels high.
pub fn bar_height(s: i32, font_h: i32) -> i32 {
    (BAR_H * s).max(font_h + 6 * s) + s
}

fn row_height(s: i32, font_h: i32) -> i32 {
    (ROW_H * s).max(font_h + 4 * s)
}

/// What an item shows left of its label.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    None,
    Check,
    /// The chosen theme: one of a group, as Windows marks radio items.
    Radio,
}

#[derive(Clone, Copy, Debug)]
pub enum Kind {
    Command(Command),
    Submenu(&'static [Item]),
    Separator,
}

/// Submenus are the same when they are the same list in `MENUS`.
impl PartialEq for Kind {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Kind::Command(a), Kind::Command(b)) => a == b,
            (Kind::Submenu(a), Kind::Submenu(b)) => std::ptr::eq(*a, *b),
            (Kind::Separator, Kind::Separator) => true,
            _ => false,
        }
    }
}

impl Eq for Kind {}

/// One row of an open menu: a `commands::Item` with its state at the
/// moment the menu opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub kind: Kind,
    /// With `&` before the mnemonic.
    pub label: String,
    pub shortcut: &'static str,
    pub description: &'static str,
    pub enabled: bool,
    pub mark: Mark,
}

impl Entry {
    fn separator() -> Self {
        Entry {
            kind: Kind::Separator,
            label: String::new(),
            shortcut: "",
            description: "",
            enabled: false,
            mark: Mark::None,
        }
    }

    /// Whether the highlight can rest on it: anything but a separator,
    /// greyed items included, as in Windows.
    fn selectable(&self) -> bool {
        self.kind != Kind::Separator
    }
}

/// The longest recent file's path the File menu shows whole, in
/// characters: MFC's default for the recent-file list, which Paint 98
/// used.
const RECENT_LEN: usize = 30;

/// How the File menu shows the recent file at `path`, as Windows 98's MFC
/// programs did: the whole path when it is at most `RECENT_LEN`
/// characters; else the root, "..." and as many of the innermost folders
/// as fit with the file name; else the file name alone, however long.
pub fn recent_label(path: &str) -> String {
    let len = |s: &str| s.chars().count();
    if len(path) <= RECENT_LEN {
        return path.to_string();
    }
    let parts: Vec<&str> = path.split('\\').collect();
    let name = parts[parts.len() - 1];
    // The root: a drive ("C:"), or a share ("\\server\share").
    let root = if path.starts_with("\\\\") { 4 } else { 1 };
    if parts.len() > root + 1 {
        let folders = &parts[root..parts.len() - 1];
        for keep in (0..folders.len()).rev() {
            let mut s = parts[..root].join("\\") + "\\...\\";
            for f in &folders[folders.len() - keep..] {
                s = s + f + "\\";
            }
            s += name;
            if len(&s) <= RECENT_LEN {
                return s;
            }
        }
    }
    name.to_string()
}

/// The entries `items` shows as it opens: each command's state from
/// `state`, and the recent files (newest first, `recent_label`) as
/// "&1 name" items with a separator after them, or nothing when there are
/// none.
pub fn entries(items: &[Item], recent: &[String], state: &dyn Fn(Command) -> commands::State) -> Vec<Entry> {
    let mut out = Vec::new();
    for &it in items {
        match it {
            Item::Command { label, shortcut, command, description } => {
                let st = state(command);
                let mark = match (st.checked, command) {
                    (false, _) => Mark::None,
                    (true, Command::Theme(_)) => Mark::Radio,
                    (true, _) => Mark::Check,
                };
                out.push(Entry {
                    kind: Kind::Command(command),
                    label: label.to_string(),
                    shortcut,
                    description,
                    enabled: st.enabled,
                    mark,
                });
            }
            Item::Submenu { label, items, description } => out.push(Entry {
                kind: Kind::Submenu(items),
                label: label.to_string(),
                shortcut: "",
                description,
                enabled: true,
                mark: Mark::None,
            }),
            Item::Separator => out.push(Entry::separator()),
            Item::RecentFiles => {
                for (i, path) in recent.iter().enumerate() {
                    // A `&` in a name is shown, not taken as a mnemonic.
                    let name = recent_label(path).replace('&', "&&");
                    let label = match i + 1 {
                        n @ 1..=9 => format!("&{n} {name}"),
                        10 => format!("1&0 {name}"),
                        n => format!("{n} {name}"),
                    };
                    out.push(Entry {
                        kind: Kind::Command(Command::Recent(i)),
                        label,
                        shortcut: "",
                        description: commands::RECENT_DESCRIPTION,
                        enabled: state(Command::Recent(i)).enabled,
                        mark: Mark::None,
                    });
                }
                if !recent.is_empty() {
                    out.push(Entry::separator());
                }
            }
        }
    }
    out
}

/// Where everything in an open menu goes, from its top-left corner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Geometry {
    pub w: i32,
    pub h: i32,
    /// Each entry's top and bottom.
    pub rows: Vec<(i32, i32)>,
    pub label_x: i32,
    pub shortcut_x: i32,
    pub arrow_x: i32,
}

/// Lays out a menu of `entries` at UI scale `s` with a font `font_h`
/// pixels high; `measure` gives a text's width, `&` prefixes left out.
/// Shortcuts share a column, left-aligned as Windows 98 draws text after
/// a tab, right of the longest label.
pub fn layout(entries: &[Entry], s: i32, font_h: i32, measure: &dyn Fn(&str) -> i32) -> Geometry {
    let row = row_height(s, font_h);
    let mut y = FRAME * s;
    let mut rows = Vec::with_capacity(entries.len());
    let (mut label_w, mut shortcut_w) = (0, 0);
    for e in entries {
        let h = if e.selectable() { row } else { SEPARATOR_H * s };
        rows.push((y, y + h));
        y += h;
        if e.selectable() {
            label_w = label_w.max(measure(&e.label));
            if !e.shortcut.is_empty() {
                shortcut_w = shortcut_w.max(measure(e.shortcut));
            }
        }
    }
    let label_x = (FRAME + CHECK_W) * s;
    let shortcut_x = label_x + label_w + if shortcut_w > 0 { SHORTCUT_GAP * s } else { 0 };
    let arrow_x = shortcut_x + shortcut_w;
    Geometry { w: arrow_x + (ARROW_W + FRAME) * s, h: y + FRAME * s, rows, label_x, shortcut_x, arrow_x }
}

/// An open menu.
#[derive(Clone, Debug)]
pub struct Popup {
    /// Tells this popup from one opened later at the same level.
    pub id: u64,
    pub entries: Vec<Entry>,
    pub geom: Geometry,
    /// The top-left corner, in main-window client coordinates.
    pub x: i32,
    pub y: i32,
    pub hot: Option<usize>,
    /// The entry of the menu one level up that this submenu belongs to.
    pub parent: Option<usize>,
}

impl Popup {
    pub fn rect(&self) -> RECT {
        rc(self.x, self.y, self.x + self.geom.w, self.y + self.geom.h)
    }

    /// The entry at client point `(x, y)`; none on the frame.
    fn row_at(&self, x: i32, y: i32, s: i32) -> Option<usize> {
        let (x, y) = (x - self.x, y - self.y);
        if x < FRAME * s || x >= self.geom.w - FRAME * s {
            return None;
        }
        self.geom.rows.iter().position(|&(top, bottom)| y >= top && y < bottom)
    }
}

/// What the main window asks of the world while the menus work.
pub trait Env {
    /// The entries a menu of `items` shows now.
    fn entries(&self, items: &'static [Item]) -> Vec<Entry>;
    /// A text's width in the menu font, `&` prefixes left out.
    fn measure(&self, text: &str) -> i32;
    /// The room menus may take on screen, in main-window client
    /// coordinates.
    fn work_area(&self) -> RECT;
}

/// What the main window carries out after an event.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Effects {
    /// The command chosen; the menus are closed already.
    pub run: Option<Command>,
    pub timer: Timer,
}

/// The submenu delay: Windows opens a hovered submenu, and closes one
/// the pointer has left, only after the pointer rests a moment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Timer {
    #[default]
    Keep,
    /// Start it, or start it again.
    Start,
    Stop,
}

impl Effects {
    fn stop() -> Self {
        Effects { run: None, timer: Timer::Stop }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Left,
    Right,
    Up,
    Down,
    Enter,
    Escape,
    /// A typed character: a mnemonic.
    Char(char),
}

/// How a title on the bar looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    Flat,
    /// Under the pointer, or holding the keyboard focus.
    Raised,
    /// Its menu is open.
    Sunken,
}

/// What lies under a client point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum At {
    Title(usize),
    /// Entry `.1` of the menu at level `.0`.
    Item(usize, usize),
    /// A menu's frame.
    Popup(usize),
    /// The bar beside the titles.
    Bar,
    Outside,
}

/// The menu loop's state.
#[derive(Clone, Debug, Default)]
pub struct Menus {
    s: i32,
    font_h: i32,
    bar_h: i32,
    /// Each title's left and right edges on the bar.
    titles: Vec<(i32, i32)>,
    /// The highlighted title: under the pointer while the menus are not
    /// active, else the one with the keyboard focus or the open menu.
    pub bar: Option<usize>,
    /// The open menus, the bar's first.
    pub popups: Vec<Popup>,
    /// The menus have the mouse and the keyboard: a menu is open, or the
    /// bar has the focus after Alt or F10.
    pub active: bool,
    /// A button went down on the menus and has not come up: releasing it
    /// over an item chooses the item.
    held: bool,
    /// Where the pointer last moved; a move to the same place (Windows
    /// sends one when the capture changes) is not a move.
    last: Option<(i32, i32)>,
    /// The menu the pointer is over, for the submenu delay.
    pointer_level: Option<usize>,
    next_id: u64,
}

fn title_label(i: usize) -> &'static str {
    MENUS[i].0
}

impl Menus {
    /// Sets the UI scale and font, which place the titles; closes the
    /// menus, whose sizes no longer hold.
    pub fn set_metrics(&mut self, s: i32, font_h: i32, measure: &dyn Fn(&str) -> i32) {
        self.close_all();
        self.s = s;
        self.font_h = font_h;
        self.bar_h = bar_height(s, font_h);
        let mut x = 0;
        self.titles = (0..MENUS.len())
            .map(|i| {
                let w = measure(title_label(i)) + 2 * TITLE_PAD * s;
                x += w;
                (x - w, x)
            })
            .collect();
    }

    pub fn scale(&self) -> i32 {
        self.s
    }

    pub fn bar_h(&self) -> i32 {
        self.bar_h
    }

    /// Title `i`'s box on the bar: where its bevel goes.
    pub fn title_box(&self, i: usize) -> RECT {
        let (l, r) = self.titles[i];
        rc(l, self.s, r, self.bar_h - self.s)
    }

    pub fn look(&self, i: usize) -> Look {
        match (self.bar == Some(i), self.popups.is_empty()) {
            (false, _) => Look::Flat,
            (true, true) => Look::Raised,
            (true, false) => Look::Sunken,
        }
    }

    /// The status bar's text while the menus are active: the description
    /// of the deepest highlighted item, or nothing.
    pub fn status(&self) -> Option<&'static str> {
        if !self.active {
            return None;
        }
        let hot = self.popups.iter().rev().find_map(|p| p.hot.map(|k| p.entries[k].description));
        Some(hot.unwrap_or(""))
    }

    fn at(&self, x: i32, y: i32) -> At {
        for (level, p) in self.popups.iter().enumerate().rev() {
            if contains(&p.rect(), x, y) {
                return match p.row_at(x, y, self.s) {
                    Some(k) => At::Item(level, k),
                    None => At::Popup(level),
                };
            }
        }
        if y >= 0 && y < self.bar_h && x >= 0 {
            return match self.titles.iter().position(|&(l, r)| x >= l && x < r) {
                Some(i) => At::Title(i),
                None => At::Bar,
            };
        }
        At::Outside
    }

    fn title_with(&self, c: char) -> Option<usize> {
        (0..MENUS.len()).find(|&i| commands::mnemonic(title_label(i)) == Some(c))
    }

    fn close_all(&mut self) {
        self.popups.clear();
        self.active = false;
        self.held = false;
        self.bar = None;
        self.pointer_level = None;
    }

    /// Closes the menus from outside: the capture or the activation went
    /// elsewhere.
    pub fn cancel(&mut self) {
        self.close_all();
    }

    fn push(&mut self, entries: Vec<Entry>, geom: Geometry, (x, y): (i32, i32), parent: Option<usize>, first: bool) {
        let hot = if first { entries.iter().position(Entry::selectable) } else { None };
        self.next_id += 1;
        self.popups.push(Popup { id: self.next_id, entries, geom, x, y, hot, parent });
    }

    /// Opens title `i`'s menu under it (over it where the screen has no
    /// room below), its first item highlighted when the keyboard opened
    /// it.
    fn open_title(&mut self, i: usize, first: bool, env: &dyn Env) {
        let s = self.s;
        self.popups.clear();
        self.active = true;
        self.bar = Some(i);
        self.pointer_level = None;
        let entries = env.entries(MENUS[i].1);
        let geom = layout(&entries, s, self.font_h, &|t| env.measure(t));
        let work = env.work_area();
        let b = self.title_box(i);
        let mut y = b.bottom;
        if y + geom.h > work.bottom && b.top - geom.h >= work.top {
            y = b.top - geom.h;
        }
        let x = b.left.min(work.right - geom.w).max(work.left);
        self.push(entries, geom, (x, y), None, first);
    }

    /// Opens the submenu of the highlighted entry of the menu at `level`
    /// beside it, its first row level with the entry; on the left where
    /// the screen has no room on the right.
    fn open_sub(&mut self, level: usize, first: bool, env: &dyn Env) -> bool {
        let s = self.s;
        let p = &self.popups[level];
        let Some(k) = p.hot else { return false };
        let (Kind::Submenu(items), true) = (p.entries[k].kind, p.entries[k].enabled) else { return false };
        let (px, py, pw, row_top) = (p.x, p.y, p.geom.w, p.geom.rows[k].0);
        self.popups.truncate(level + 1);
        let entries = env.entries(items);
        let geom = layout(&entries, s, self.font_h, &|t| env.measure(t));
        let work = env.work_area();
        let mut x = px + pw - FRAME * s;
        if x + geom.w > work.right {
            x = (px - geom.w + FRAME * s).max(work.left);
        }
        let y = (py + row_top - FRAME * s).min(work.bottom - geom.h).max(work.top);
        self.push(entries, geom, (x, y), Some(k), first);
        true
    }

    /// The menus above `level` keep the highlight on the entries that
    /// lead to it.
    fn highlight_path(&mut self, level: usize) {
        for l in 1..=level {
            let parent = self.popups[l].parent;
            self.popups[l - 1].hot = parent;
        }
    }

    /// Closes the menus below `level`, highlights its entry `k` and runs
    /// it: a command closes the menus and is returned, a
    /// submenu opens with its first item highlighted, a greyed item does
    /// nothing.
    fn choose(&mut self, level: usize, k: usize, env: &dyn Env) -> Effects {
        self.popups.truncate(level + 1);
        self.popups[level].hot = Some(k);
        let e = &self.popups[level].entries[k];
        match (e.kind, e.enabled) {
            (Kind::Command(c), true) => {
                self.close_all();
                return Effects { run: Some(c), timer: Timer::Stop };
            }
            (Kind::Submenu(_), true) => {
                self.open_sub(level, true, env);
            }
            _ => {}
        }
        Effects::stop()
    }

    /// The pointer moved to client point `(x, y)`, with or without a
    /// button held.
    pub fn hover(&mut self, x: i32, y: i32, env: &dyn Env) -> Effects {
        if self.last == Some((x, y)) {
            return Effects::default();
        }
        self.last = Some((x, y));
        let at = self.at(x, y);
        if !self.active {
            self.bar = match at {
                At::Title(i) => Some(i),
                _ => None,
            };
            return Effects::default();
        }
        match at {
            At::Title(i) => {
                self.pointer_level = None;
                if self.popups.is_empty() {
                    self.bar = Some(i);
                } else if self.bar != Some(i) {
                    // Along the bar, the open menu follows the pointer.
                    self.open_title(i, false, env);
                    return Effects::stop();
                }
                Effects::default()
            }
            At::Item(level, k) => {
                self.pointer_level = Some(level);
                self.highlight_path(level);
                let p = &mut self.popups[level];
                let hot = p.entries[k].selectable().then_some(k);
                if p.hot == hot {
                    return Effects::default();
                }
                p.hot = hot;
                // Open this item's submenu, or close another's, once the
                // pointer rests.
                Effects { run: None, timer: Timer::Start }
            }
            At::Popup(level) => {
                self.pointer_level = Some(level);
                self.highlight_path(level);
                Effects::default()
            }
            At::Bar | At::Outside => {
                self.pointer_level = None;
                // The last menu has no submenu open to keep a path to.
                if let Some(p) = self.popups.last_mut() {
                    p.hot = None;
                }
                Effects::default()
            }
        }
    }

    /// The pointer left the main window: the bar's hover highlight goes,
    /// unless the menus are active.
    pub fn leave(&mut self) {
        self.last = None;
        if !self.active {
            self.bar = None;
        }
    }

    /// The submenu delay ran out: the menu under the pointer closes a
    /// submenu that is not its highlighted entry's and opens the one that
    /// is.
    pub fn timer(&mut self, env: &dyn Env) -> Effects {
        let Some(level) = self.pointer_level.filter(|&l| l < self.popups.len()) else { return Effects::stop() };
        let hot = self.popups[level].hot;
        if self.popups.len() > level + 1 && self.popups[level + 1].parent != hot {
            self.popups.truncate(level + 1);
        }
        if self.popups.len() == level + 1 {
            self.open_sub(level, false, env);
        }
        Effects::stop()
    }

    /// The left button went down at client point `(x, y)`.
    pub fn press(&mut self, x: i32, y: i32, env: &dyn Env) -> Effects {
        self.last = Some((x, y));
        let at = self.at(x, y);
        if !self.active {
            if let At::Title(i) = at {
                self.open_title(i, false, env);
                self.held = true;
            }
            return Effects::stop();
        }
        match at {
            At::Title(i) if !self.popups.is_empty() && self.bar == Some(i) => {
                // A click on the open menu's title closes it.
                self.close_all();
                self.bar = Some(i);
            }
            At::Title(i) => {
                self.open_title(i, false, env);
                self.held = true;
            }
            At::Item(level, k) => {
                self.held = true;
                self.pointer_level = Some(level);
                self.highlight_path(level);
                self.popups[level].hot = self.popups[level].entries[k].selectable().then_some(k);
                let opened = self.popups.get(level + 1).is_some_and(|p| p.parent == Some(k));
                if !opened && self.popups[level].entries[k].selectable() {
                    self.popups.truncate(level + 1);
                    self.open_sub(level, false, env);
                }
            }
            At::Popup(_) => self.held = true,
            At::Bar | At::Outside => self.close_all(),
        }
        Effects::stop()
    }

    /// The left button came up at client point `(x, y)`: over an item,
    /// the end of a click or of a drag from the bar, it chooses it.
    pub fn release(&mut self, x: i32, y: i32, env: &dyn Env) -> Effects {
        if !std::mem::take(&mut self.held) || !self.active {
            return Effects::default();
        }
        match self.at(x, y) {
            At::Item(level, k) => match (self.popups[level].entries[k].kind, self.popups[level].entries[k].enabled) {
                (Kind::Command(_), true) => self.choose(level, k, env),
                (Kind::Submenu(_), true) if self.popups.len() == level + 1 => {
                    self.popups[level].hot = Some(k);
                    self.open_sub(level, false, env);
                    Effects::stop()
                }
                _ => Effects::default(),
            },
            At::Title(_) | At::Popup(_) => Effects::default(),
            At::Bar | At::Outside => {
                self.close_all();
                Effects::stop()
            }
        }
    }

    /// Alt or F10: gives the bar the keyboard focus, or takes the menus
    /// away.
    pub fn toggle(&mut self) {
        if self.active {
            self.close_all();
        } else {
            self.close_all();
            self.active = true;
            self.bar = Some(0);
        }
    }

    /// Alt and a title's mnemonic: opens its menu with the first item
    /// highlighted; false when no title has it.
    pub fn open_by_mnemonic(&mut self, c: char, env: &dyn Env) -> bool {
        match self.title_with(c.to_ascii_lowercase()) {
            Some(i) => {
                self.open_title(i, true, env);
                true
            }
            None => false,
        }
    }

    /// A key while the menus are active.
    pub fn key(&mut self, k: Key, env: &dyn Env) -> Effects {
        if !self.active {
            return Effects::default();
        }
        let n = MENUS.len();
        let title = self.bar.unwrap_or(0);
        let Some(top) = self.popups.len().checked_sub(1) else {
            match k {
                Key::Left => self.bar = Some((title + n - 1) % n),
                Key::Right => self.bar = Some((title + 1) % n),
                Key::Up | Key::Down | Key::Enter => self.open_title(title, true, env),
                Key::Escape => self.close_all(),
                Key::Char(c) => {
                    if let Some(i) = self.title_with(c.to_ascii_lowercase()) {
                        self.open_title(i, true, env);
                    }
                }
            }
            return Effects::stop();
        };
        match k {
            Key::Up | Key::Down => {
                let p = &mut self.popups[top];
                let len = p.entries.len() as isize;
                let d: isize = if k == Key::Down { 1 } else { -1 };
                let mut i = p.hot.map_or(if d > 0 { -1 } else { len }, |h| h as isize);
                for _ in 0..len {
                    i = (i + d).rem_euclid(len);
                    if p.entries[i as usize].selectable() {
                        p.hot = Some(i as usize);
                        break;
                    }
                }
            }
            Key::Right => {
                let p = &self.popups[top];
                let sub = p.hot.is_some_and(|h| matches!(p.entries[h].kind, Kind::Submenu(_)) && p.entries[h].enabled);
                if !sub || !self.open_sub(top, true, env) {
                    self.open_title((title + 1) % n, true, env);
                }
            }
            Key::Left => {
                if top > 0 {
                    self.popups.pop();
                } else {
                    self.open_title((title + n - 1) % n, true, env);
                }
            }
            Key::Enter => {
                if let Some(h) = self.popups[top].hot {
                    return self.choose(top, h, env);
                }
            }
            Key::Escape => {
                // Back out one level; from the bar's menu, back to the
                // bar with the title still focused.
                self.popups.pop();
            }
            Key::Char(c) => {
                let c = c.to_ascii_lowercase();
                let p = &self.popups[top];
                let hits: Vec<usize> =
                    (0..p.entries.len()).filter(|&i| commands::mnemonic(&p.entries[i].label) == Some(c)).collect();
                match hits[..] {
                    [] => {}
                    [only] => return self.choose(top, only, env),
                    _ => {
                        // Several share it: each press highlights the next.
                        let next = hits.iter().copied().find(|&i| p.hot.is_some_and(|h| i > h)).unwrap_or(hits[0]);
                        self.popups[top].hot = Some(next);
                    }
                }
            }
        }
        Effects::stop()
    }
}

// ---- Drawing.

const CHECK: [&str; 7] = ["......#", ".....##", "#...###", "##.###.", "#####..", ".###...", "..#...."];
const RADIO: [&str; 6] = ["..##..", ".####.", "######", "######", ".####.", "..##.."];
const ARROW: [&str; 7] = ["#...", "##..", "###.", "####", "###.", "##..", "#..."];

/// What an item's text and marks are drawn in: a greyed item is embossed
/// (ButtonHilight one pixel down and right under GrayText) except on the
/// highlight, as Windows 98 draws it.
fn item_colors(t: &Theme, enabled: bool, hot: bool) -> (u32, Option<u32>) {
    match (enabled, hot) {
        (true, true) => (t.selection_text, None),
        (true, false) => (t.menu_text, None),
        (false, true) => (t.gray_text, None),
        (false, false) => (t.gray_text, Some(t.hilight)),
    }
}

/// `text` at `r` in `dc`'s font, with `flags`.
fn draw_text(dc: HDC, text: &str, mut r: RECT, flags: windows::Win32::Graphics::Gdi::DRAW_TEXT_FORMAT) {
    // DrawTextW reads an empty slice's dangling pointer (draw.rs `text`).
    if text.is_empty() {
        return;
    }
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    // SAFETY: a memory DC of ours; the buffer and rectangle outlive the
    // call.
    unsafe {
        DrawTextW(dc, &mut wide, &mut r, flags);
    }
}

/// Draws an open menu into `buf` at its top-left.
fn draw_popup(buf: &mut Backbuffer, p: &Popup, t: &Theme, s: i32, font: HFONT) {
    let (w, h) = (p.geom.w, p.geom.h);
    let row_h = |i: usize| p.geom.rows[i].1 - p.geom.rows[i].0;
    if let Some(mut canvas) = buf.canvas() {
        let mut pt = Painter::new(&mut canvas, s, t);
        let r = rc(0, 0, w, h);
        pt.fill(r, t.menu);
        pt.ring(r, t.light, t.dk_shadow);
        pt.ring(inset(r, s), t.hilight, t.shadow);
        for (i, e) in p.entries.iter().enumerate() {
            let (top, bottom) = p.geom.rows[i];
            if !e.selectable() {
                let (l, r) = ((FRAME + 1) * s, w - (FRAME + 1) * s);
                let y = top + 3 * s;
                pt.fill(rc(l, y, r, y + s), t.shadow);
                pt.fill(rc(l, y + s, r, y + 2 * s), t.hilight);
                continue;
            }
            let hot = p.hot == Some(i);
            if hot {
                pt.fill(rc(FRAME * s, top, w - FRAME * s, bottom), t.selection);
            }
            let (fg, emboss) = item_colors(t, e.enabled, hot);
            let centre_y = |gh: i32| top + (row_h(i) / s - gh) / 2 * s;
            let mut glyphs: Vec<(&[&str], i32, i32)> = Vec::new();
            match e.mark {
                Mark::Check => glyphs.push((&CHECK, FRAME * s + (CHECK_W - 7) / 2 * s, centre_y(7))),
                Mark::Radio => glyphs.push((&RADIO, FRAME * s + (CHECK_W - 6) / 2 * s, centre_y(6))),
                Mark::None => {}
            }
            if matches!(e.kind, Kind::Submenu(_)) {
                glyphs.push((&ARROW, p.geom.arrow_x + (ARROW_W - 4) / 2 * s, centre_y(7)));
            }
            for (g, x, y) in glyphs {
                if let Some(e) = emboss {
                    pt.mask(g, x + s, y + s, e);
                }
                pt.mask(g, x, y, fg);
            }
        }
    }
    let dc = buf.dc();
    // SAFETY: our memory DC; the font outlives the paint.
    unsafe {
        SelectObject(dc, font.into());
        SetBkMode(dc, TRANSPARENT);
    }
    for (i, e) in p.entries.iter().enumerate() {
        if !e.selectable() {
            continue;
        }
        let (top, bottom) = p.geom.rows[i];
        let (fg, emboss) = item_colors(t, e.enabled, p.hot == Some(i));
        let label = rc(p.geom.label_x, top, p.geom.shortcut_x.max(p.geom.label_x + 1), bottom);
        let shortcut = rc(p.geom.shortcut_x, top, p.geom.arrow_x.max(p.geom.shortcut_x + 1) + s, bottom);
        let flags = DT_LEFT | DT_SINGLELINE | DT_VCENTER;
        for (c, d) in emboss.map(|e| (e, s)).into_iter().chain([(fg, 0)]) {
            // SAFETY: our memory DC.
            unsafe { SetTextColor(dc, colorref(c)) };
            let off = |r: RECT| rc(r.left + d, r.top + d, r.right + d, r.bottom + d);
            draw_text(dc, &e.label, off(label), flags);
            if !e.shortcut.is_empty() {
                draw_text(dc, e.shortcut, off(shortcut), flags | DT_NOPREFIX);
            }
        }
    }
}

// ---- The Win32 side.

const MENU_CLASS: PCWSTR = w!("paintSimple.Menu");
/// The main window's timer for the submenu delay.
pub const TIMER_ID: usize = 0x4D45;

/// The menus as the windows show them, to change only what changed.
#[derive(Default)]
struct Shown {
    active: bool,
    looks: Vec<Look>,
    status: Option<&'static str>,
    /// The popup windows, one per open menu, with the id each shows and
    /// the item it shows highlighted.
    windows: Vec<(u64, HWND, Option<usize>)>,
}

struct Glue {
    m: Menus,
    main: HWND,
    shared: Arc<Shared>,
    font: HFONT,
    /// A memory DC with the menu font selected, for measuring.
    dc: HDC,
    buf: Backbuffer,
    shown: Shown,
    /// Alt went down and no other key or button since: its release
    /// gives the bar the focus.
    alt_tap: bool,
}

impl Drop for Glue {
    fn drop(&mut self) {
        // SAFETY: created in `init`, deleted once; the font is the app's
        // and is only deselected by the DC's deletion.
        let _ = unsafe { DeleteDC(self.dc) };
    }
}

thread_local! {
    static GLUE: RefCell<Option<Glue>> = const { RefCell::new(None) };
}

/// Runs `f` on the menus' state; `None` before `init` and when re-entered
/// (a bug, caught in debug).
fn with<R>(f: impl FnOnce(&mut Glue) -> R) -> Option<R> {
    GLUE.with(|cell| match cell.try_borrow_mut() {
        Ok(mut g) => g.as_mut().map(f),
        Err(_) => {
            debug_assert!(false, "menu state borrowed re-entrantly");
            None
        }
    })
}

/// The live [`Env`]: item states from the app, widths from the menu
/// font, the room on the main window's monitor.
struct Live {
    dc: HDC,
    work: RECT,
}

impl Env for Live {
    fn entries(&self, items: &'static [Item]) -> Vec<Entry> {
        entries(items, &files::recent_files(), &ui::command_state)
    }

    fn measure(&self, text: &str) -> i32 {
        // DrawTextW reads an empty slice's dangling pointer (draw.rs `text`).
        if text.is_empty() {
            return 0;
        }
        let mut r = RECT::default();
        let mut wide: Vec<u16> = text.encode_utf16().collect();
        // SAFETY: our memory DC with the menu font; buffer and rectangle
        // outlive the call.
        unsafe { DrawTextW(self.dc, &mut wide, &mut r, DT_CALCRECT | DT_SINGLELINE | DT_LEFT) };
        r.right - r.left
    }

    fn work_area(&self) -> RECT {
        self.work
    }
}

/// The screen position of the main window's client origin.
fn client_origin(main: HWND) -> POINT {
    let mut p = POINT::default();
    // SAFETY: `p` is a local.
    let _ = unsafe { ClientToScreen(main, &mut p) };
    p
}

fn live(g: &Glue) -> Live {
    let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: `mi` is a local with its size set.
    let ok = unsafe { GetMonitorInfoW(MonitorFromWindow(g.main, MONITOR_DEFAULTTONEAREST), &mut mi) }.as_bool();
    let o = client_origin(g.main);
    let w = if ok { mi.rcWork } else { rc(-32768, -32768, 32767, 32767) };
    Live { dc: g.dc, work: rc(w.left - o.x, w.top - o.y, w.right - o.x, w.bottom - o.y) }
}

/// Sets the menus up for the main window `main`.
pub fn init(main: HWND, shared: Arc<Shared>) {
    // SAFETY: the class struct is a local; the name is a static string.
    unsafe {
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(popup_proc),
            hInstance: GetModuleHandleW(None).expect("module handle").into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: MENU_CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
    }
    // SAFETY: a screen-compatible memory DC, deleted when the state drops.
    let dc = unsafe { CreateCompatibleDC(None) };
    let g = Glue {
        m: Menus::default(),
        main,
        shared,
        font: HFONT::default(),
        dc,
        buf: Backbuffer::new(),
        shown: Shown::default(),
        alt_tap: false,
    };
    GLUE.with(|cell| *cell.borrow_mut() = Some(g));
}

/// The UI scale or the font changed. Sends no messages, so the app may
/// call it while its state is borrowed; the caller has closed the menus
/// with [`cancel`] first.
pub fn set_font(font: HFONT, font_h: i32, s: i32) {
    with(|g| {
        g.font = font;
        // SAFETY: our memory DC; the font is the app's and outlives it
        // being selected here, until the next call replaces it.
        unsafe { SelectObject(g.dc, font.into()) };
        let env = live(g);
        g.m.set_metrics(s, font_h, &|t| env.measure(t));
    });
}

/// The menu bar's height, line included.
pub fn bar_h() -> i32 {
    with(|g| g.m.bar_h()).unwrap_or(0)
}

/// Whether the menus have the mouse and keyboard.
pub fn active() -> bool {
    with(|g| g.m.active).unwrap_or(false)
}

/// Runs an event on the menus, then brings the windows in line with
/// them and runs the command chosen, if any.
fn event(f: impl FnOnce(&mut Menus, &dyn Env) -> Effects) {
    let Some(eff) = with(|g| {
        let env = live(g);
        f(&mut g.m, &env)
    }) else {
        return;
    };
    sync(eff);
}

/// What [`sync`] carries out once the state is released.
#[derive(Default)]
struct Plan {
    main: HWND,
    capture: Option<bool>,
    bar: bool,
    status: Option<Option<&'static str>>,
    destroy: Vec<HWND>,
    invalidate: Vec<HWND>,
    /// New popups: their id and screen rectangle.
    create: Vec<(u64, RECT)>,
}

/// Brings the windows in line with the menus' state: the capture, the
/// bar, the popup windows, the status bar and the timer; then runs the
/// chosen command, after every menu has closed.
fn sync(eff: Effects) {
    let Some(plan) = with(|g| {
        let m = &g.m;
        let sh = &mut g.shown;
        let mut plan = Plan { main: g.main, ..Default::default() };
        if m.active != sh.active {
            plan.capture = Some(m.active);
            sh.active = m.active;
        }
        let looks: Vec<Look> = (0..m.titles.len()).map(|i| m.look(i)).collect();
        plan.bar = looks != sh.looks;
        sh.looks = looks;
        let status = m.status();
        if status != sh.status {
            plan.status = Some(status);
            sh.status = status;
        }
        let keep = sh.windows.iter().zip(&m.popups).take_while(|(w, p)| w.0 == p.id).count();
        plan.destroy = sh.windows.drain(keep..).map(|w| w.1).collect();
        for (w, p) in sh.windows.iter_mut().zip(&m.popups) {
            if w.2 != p.hot {
                w.2 = p.hot;
                plan.invalidate.push(w.1);
            }
        }
        let o = client_origin(g.main);
        plan.create = m.popups[keep..]
            .iter()
            .map(|p| {
                let r = p.rect();
                (p.id, rc(r.left + o.x, r.top + o.y, r.right + o.x, r.bottom + o.y))
            })
            .collect();
        plan
    }) else {
        return;
    };
    for h in plan.destroy {
        // SAFETY: a popup of ours; its messages need no state.
        let _ = unsafe { DestroyWindow(h) };
    }
    for h in plan.invalidate {
        present_popup(h);
    }
    for (id, r) in plan.create {
        if let Some(h) = create_popup(plan.main, r) {
            with(|g| {
                let hot = g.m.popups.iter().find(|p| p.id == id).and_then(|p| p.hot);
                g.shown.windows.push((id, h, hot));
            });
            // Its picture first, from the state registered above: a
            // layered window shows nothing until it has one.
            present_popup(h);
            // SAFETY: our popup.
            let _ = unsafe { ShowWindow(h, SW_SHOWNOACTIVATE) };
        }
    }
    match plan.capture {
        Some(true) => {
            // SAFETY: our own window; the arrow is a system cursor.
            unsafe {
                SetCapture(plan.main);
                SetCursor(LoadCursorW(None, IDC_ARROW).ok());
            }
            let mut p = POINT::default();
            // SAFETY: `p` is a local.
            if unsafe { GetCursorPos(&mut p) }.is_ok() {
                // SAFETY: `p` is a local.
                let _ = unsafe { ScreenToClient(plan.main, &mut p) };
                with(|g| {
                    if g.m.last.is_none() {
                        g.m.last = Some((p.x, p.y));
                    }
                });
            }
        }
        Some(false) => {
            // SAFETY: no arguments; the capture changes only if it is ours,
            // and the WM_CAPTURECHANGED it sends finds the menus closed.
            unsafe {
                if GetCapture() == plan.main {
                    let _ = ReleaseCapture();
                }
            }
        }
        None => {}
    }
    if plan.bar {
        let mut r = RECT::default();
        // SAFETY: `r` is a local; GDI takes no rectangle wider than its
        // coordinate space, so the bar's is the client's width.
        let _ = unsafe { GetClientRect(plan.main, &mut r) };
        r.bottom = r.bottom.min(with(|g| g.m.bar_h()).unwrap_or(0));
        // SAFETY: only queues a paint.
        let _ = unsafe { InvalidateRect(Some(plan.main), Some(&r), false) };
    }
    if let Some(st) = plan.status {
        ui::set_menu_status(st);
    }
    match eff.timer {
        Timer::Start => {
            let mut delay = 400u32;
            // SAFETY: the call writes one u32 into `delay`.
            let _ = unsafe {
                SystemParametersInfoW(
                    SPI_GETMENUSHOWDELAY,
                    0,
                    Some((&raw mut delay).cast()),
                    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
                )
            };
            // SAFETY: a timer on our own window; it posts WM_TIMER.
            unsafe { SetTimer(Some(plan.main), TIMER_ID, delay.max(1), None) };
        }
        Timer::Stop => {
            // SAFETY: our own window's timer; failing when none is set is
            // harmless.
            let _ = unsafe { KillTimer(Some(plan.main), TIMER_ID) };
        }
        Timer::Keep => {}
    }
    if let Some(c) = eff.run {
        ui::run_command(c);
    }
}

/// A menu's window, hidden until shown. It is layered, its picture set
/// whole with UpdateLayeredWindow ([`present_popup`]): a newly shown
/// window that paints on WM_PAINT reaches the screen one refresh later
/// than a layered one, which opens as soon as a native menu does
/// (research/measurements.md, Menus).
fn create_popup(owner: HWND, r: RECT) -> Option<HWND> {
    // SAFETY: a registered class; the owner is our main window, which
    // keeps the popup above it. The popup never activates, so the focus
    // stays with the owner.
    let h = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED,
            MENU_CLASS,
            None,
            WS_POPUP,
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top,
            Some(owner),
            None,
            GetModuleHandleW(None).ok().map(Into::into),
            None,
        )
    }
    .ok()?;
    let off = windows::core::BOOL(1);
    let square = DWMWCP_DONOTROUND;
    // SAFETY: a live window of ours; the values are locals of the sizes
    // given. Square corners and no fade, as Windows 98 menus.
    unsafe {
        let _ = DwmSetWindowAttribute(
            h,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            (&raw const off).cast(),
            size_of::<windows::core::BOOL>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            h,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&raw const square).cast(),
            size_of_val(&square) as u32,
        );
    }
    Some(h)
}

/// A mouse message's point, from window `hwnd`'s client coordinates to
/// the main window's.
fn to_main(g: &Glue, hwnd: HWND, lp: LPARAM) -> (i32, i32) {
    let (x, y) = ((lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32);
    if hwnd == g.main {
        return (x, y);
    }
    let mut p = POINT { x, y };
    // SAFETY: `p` is a local; both windows are ours.
    unsafe {
        let _ = ClientToScreen(hwnd, &mut p);
        let _ = ScreenToClient(g.main, &mut p);
    }
    (p.x, p.y)
}

/// A mouse message for the main window or a popup. Returns whether the
/// menus took it: while they are active they take every one, and a press
/// on a title opens its menu.
pub fn mouse(hwnd: HWND, msg: u32, lp: LPARAM) -> bool {
    let Some((x, y, active, on_title)) = with(|g| {
        let (x, y) = to_main(g, hwnd, lp);
        if msg != WM_MOUSEMOVE {
            g.alt_tap = false;
        }
        (x, y, g.m.active, matches!(g.m.at(x, y), At::Title(_)))
    }) else {
        return false;
    };
    match msg {
        WM_MOUSEMOVE => {
            event(|m, env| m.hover(x, y, env));
            active
        }
        WM_LBUTTONDOWN if active || on_title => {
            event(|m, env| m.press(x, y, env));
            true
        }
        WM_LBUTTONUP if active => {
            event(|m, env| m.release(x, y, env));
            true
        }
        // The right button closes the menus from outside them.
        WM_RBUTTONDOWN if active => {
            if with(|g| matches!(g.m.at(x, y), At::Bar | At::Outside)) == Some(true) {
                cancel();
            }
            true
        }
        WM_RBUTTONUP => active,
        _ => false,
    }
}

/// The pointer left the main window.
pub fn leave() {
    event(|m, _| {
        m.leave();
        Effects::default()
    });
}

/// Closes the menus: the capture or the activation went elsewhere, or
/// the window is about to change under them.
pub fn cancel() {
    event(|m, _| {
        if m.active {
            m.cancel();
        }
        Effects::stop()
    });
}

/// The main window lost the mouse capture to `to`.
pub fn capture_changed(to: HWND) {
    if with(|g| g.m.active && to != g.main) == Some(true) {
        cancel();
    }
}

/// The submenu delay's timer fired.
pub fn timer() {
    event(|m, env| m.timer(env));
}

/// `WM_KEYDOWN` or `WM_SYSKEYDOWN` in the main window. Returns whether
/// the menus took it: F10 without Shift always, and every key while the
/// menus are active. Otherwise Alt's press goes on to the default
/// handler, and its release ([`key_up`]) gives the bar the focus.
pub fn key_down(vk: u16, lp: LPARAM) -> bool {
    let repeat = lp.0 & (1 << 30) != 0;
    let Some(active) = with(|g| {
        if vk != VK_MENU.0 {
            g.alt_tap = false;
        } else if !repeat {
            g.alt_tap = true;
        }
        g.m.active
    }) else {
        return false;
    };
    if vk == VK_MENU.0 {
        return active;
    }
    // Shift+F10 is the context menu's key.
    // SAFETY: reads this thread's keyboard state.
    let shift = unsafe { GetKeyState(i32::from(VK_SHIFT.0)) } < 0;
    if vk == VK_F10.0 && !shift {
        if !repeat && (active || !busy()) {
            event(|m, _| {
                m.toggle();
                Effects::stop()
            });
        }
        return true;
    }
    if !active {
        return false;
    }
    let k = match vk {
        _ if vk == VK_LEFT.0 => Key::Left,
        _ if vk == VK_RIGHT.0 => Key::Right,
        _ if vk == VK_UP.0 => Key::Up,
        _ if vk == VK_DOWN.0 => Key::Down,
        _ if vk == VK_RETURN.0 => Key::Enter,
        _ if vk == VK_ESCAPE.0 => Key::Escape,
        // Letters arrive again as characters.
        _ => return true,
    };
    event(|m, env| m.key(k, env));
    true
}

/// `WM_KEYUP` or `WM_SYSKEYUP` in the main window: Alt let go with no
/// other key or button since gives the bar the focus, or takes it away.
/// Returns whether the menus took it; they take Alt's and F10's releases,
/// so the default handler does not start its own menu loop.
pub fn key_up(vk: u16) -> bool {
    if vk == VK_F10.0 {
        return true;
    }
    if vk != VK_MENU.0 {
        return false;
    }
    if with(|g| std::mem::take(&mut g.alt_tap)) == Some(true) && (active() || !busy()) {
        event(|m, _| {
            m.toggle();
            Effects::stop()
        });
    }
    true
}

/// `WM_CHAR` (`sys` false) or `WM_SYSCHAR` (Alt held) in the main window.
/// Returns whether the menus took it: while they are active every
/// character is a mnemonic; with Alt, a title's mnemonic opens its menu.
/// Alt+Space is left to the system menu.
pub fn char(unit: u16, sys: bool) -> bool {
    let Some(c) = char::from_u32(u32::from(unit)) else { return false };
    if active() {
        event(|m, env| m.key(Key::Char(c), env));
        return true;
    }
    if !sys || c == ' ' || unit < 0x20 || busy() {
        return false;
    }
    let mut opened = false;
    event(|m, env| {
        opened = m.open_by_mnemonic(c, env);
        Effects::stop()
    });
    opened
}

/// Another window of ours holds the mouse: a stroke or a scroll-bar
/// press is under way, which the menus would cut short.
fn busy() -> bool {
    let Some(main) = with(|g| g.main) else { return true };
    // SAFETY: no arguments.
    let c = unsafe { GetCapture() };
    !c.is_invalid() && c != main
}

/// `WM_SYSCOMMAND` with `SC_KEYMENU`, which Windows sends for Alt, F10 and
/// Alt+letter when they reach the default handler. Returns whether the
/// menus took it; Alt+Space (the system menu) they leave.
pub fn keymenu(lp: LPARAM) -> bool {
    match lp.0 {
        0 => {
            event(|m, _| {
                m.toggle();
                Effects::stop()
            });
            true
        }
        0x20 => false,
        c => char(c as u16, true),
    }
}

/// Draws the menu bar into `buf`, over `r`, when `dirty` touches it.
pub fn paint_bar(buf: &mut Backbuffer, r: RECT, t: &Theme, dirty: RECT) {
    if !intersects(&r, &dirty) {
        return;
    }
    with(|g| {
        let m = &g.m;
        let s = m.scale().max(1);
        if let Some(mut canvas) = buf.canvas() {
            let mut p = Painter::new(&mut canvas, s, t);
            p.fill(r, t.menu);
            for i in 0..m.titles.len() {
                let b = m.title_box(i);
                match m.look(i) {
                    Look::Flat => {}
                    Look::Raised => p.ring(b, t.hilight, t.shadow),
                    Look::Sunken => p.ring(b, t.shadow, t.hilight),
                }
            }
        }
        let dc = buf.dc();
        // SAFETY: our memory DC; the font outlives the paint.
        unsafe {
            SelectObject(dc, g.font.into());
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, colorref(t.menu_text));
        }
        for i in 0..m.titles.len() {
            let b = m.title_box(i);
            // An open menu's title moves down and right with its bevel.
            let d = if m.look(i) == Look::Sunken { s } else { 0 };
            let text = rc(b.left + TITLE_PAD * s + d, b.top + d, b.right + d, b.bottom + d);
            draw_text(dc, title_label(i), text, DT_LEFT | DT_SINGLELINE | DT_VCENTER);
        }
    });
}

/// Draws popup `hwnd` from the menu state and hands the whole picture to
/// DWM: a layered window keeps the last one it was given, so this runs
/// whenever the popup changes, in place of a WM_PAINT.
fn present_popup(hwnd: HWND) {
    with(|g| {
        let Some(&(id, _, _)) = g.shown.windows.iter().find(|w| w.1 == hwnd) else { return };
        let Some(p) = g.m.popups.iter().find(|p| p.id == id) else { return };
        let t = g.shared.theme();
        g.buf.reserve(p.geom.w, p.geom.h);
        draw_popup(&mut g.buf, p, t, g.m.scale().max(1), g.font);
        let size = SIZE { cx: p.geom.w, cy: p.geom.h };
        let from = POINT::default();
        // SAFETY: our layered popup. GdiFlush finishes the text GDI drew
        // into the buffer, whose bitmap is at least `size` and is read
        // from its top left; ULW_OPAQUE takes no blend, and leaving the
        // destination out keeps the window where it is.
        unsafe {
            let _ = GdiFlush();
            let _ = UpdateLayeredWindow(
                hwnd,
                None,
                None,
                Some(&size),
                Some(g.buf.dc()),
                Some(&from),
                COLORREF(0),
                None,
                ULW_OPAQUE,
            );
        }
    });
}

extern "system" fn popup_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        // A layered window's picture comes from present_popup; a paint
        // request is only validated.
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            // SAFETY: `ps` is a local; EndPaint pairs BeginPaint.
            unsafe {
                let _ = BeginPaint(hwnd, &mut ps);
                let _ = EndPaint(hwnd, &ps);
            }
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONDOWN | WM_RBUTTONUP => {
            mouse(hwnd, msg, lp);
        }
        WM_SETCURSOR => {
            // SAFETY: a system cursor.
            unsafe { SetCursor(LoadCursorW(None, IDC_ARROW).ok()) };
            return LRESULT(1);
        }
        // SAFETY: the default handler, with the message as received.
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::ThemeId;

    /// Six pixels a character, `&` not counted; a roomy screen.
    struct Fake {
        work: RECT,
        recent: Vec<String>,
    }

    impl Env for Fake {
        fn entries(&self, items: &'static [Item]) -> Vec<Entry> {
            let state = |c: Command| commands::State {
                enabled: !matches!(c, Command::Cut | Command::Copy | Command::Repeat),
                checked: matches!(c, Command::ToolBox | Command::Theme(ThemeId::ClassicLight)),
            };
            entries(items, &self.recent, &state)
        }

        fn measure(&self, text: &str) -> i32 {
            6 * text.chars().filter(|&c| c != '&').count() as i32
        }

        fn work_area(&self) -> RECT {
            self.work
        }
    }

    fn fake() -> Fake {
        Fake { work: rc(-100, -100, 2000, 1500), recent: Vec::new() }
    }

    fn menus(env: &Fake) -> Menus {
        let mut m = Menus::default();
        m.set_metrics(1, 13, &|t| env.measure(t));
        m
    }

    fn title(i: usize) -> usize {
        MENUS
            .iter()
            .position(|(n, _)| n.replace('&', "") == ["File", "Edit", "View", "Image", "Colors", "Extras"][i])
            .unwrap()
    }

    /// A client point inside entry `label` of the menu at `level`.
    fn item(m: &Menus, level: usize, label: &str) -> (i32, i32) {
        let p = &m.popups[level];
        let k = p.entries.iter().position(|e| e.label.replace('&', "") == label).unwrap_or_else(|| panic!("{label}"));
        (p.x + p.geom.w / 2, p.y + (p.geom.rows[k].0 + p.geom.rows[k].1) / 2)
    }

    fn title_point(m: &Menus, i: usize) -> (i32, i32) {
        let b = m.title_box(i);
        ((b.left + b.right) / 2, (b.top + b.bottom) / 2)
    }

    fn hot_label(m: &Menus, level: usize) -> Option<String> {
        let p = &m.popups[level];
        p.hot.map(|k| p.entries[k].label.replace('&', ""))
    }

    #[test]
    fn titles_sit_side_by_side_with_their_padding() {
        let env = fake();
        let m = menus(&env);
        assert_eq!(m.bar_h(), 20, "19 and the line under it");
        assert_eq!(m.title_box(0), rc(0, 1, 6 * 4 + 12, 19), "File: four characters and 6 either side");
        for i in 1..MENUS.len() {
            assert_eq!(m.title_box(i).left, m.title_box(i - 1).right);
        }
        assert_eq!(m.at(5, 10), At::Title(0));
        assert_eq!(m.at(m.title_box(MENUS.len() - 1).right + 5, 10), At::Bar);
        assert_eq!(m.at(5, 25), At::Outside);
        assert_eq!(bar_height(2, 26), 40);
        assert_eq!(bar_height(1, 19), 26, "a font too tall for the bar makes it taller");
    }

    #[test]
    fn layout_stacks_rows_and_columns() {
        let env = fake();
        let e = env.entries(MENUS[title(1)].1);
        let g = layout(&e, 1, 13, &|t| env.measure(t));
        assert_eq!(g.rows[0], (3, 20));
        // Undo, Repeat, History, then a separator of 9.
        assert_eq!(g.rows[3], (54, 63));
        assert_eq!(g.rows[4].0, 63);
        assert_eq!(g.h, g.rows.last().unwrap().1 + 3);
        assert_eq!(g.label_x, 21);
        let longest = 6 * "Clear Selection".len() as i32;
        assert_eq!(g.shortcut_x, 21 + longest + 12);
        assert_eq!(g.arrow_x, g.shortcut_x + 6 * "Ctrl+Shift+Y".len() as i32);
        assert_eq!(g.w, g.arrow_x + 18 + 3);
        // Twice the scale: twice the frame, rows and columns.
        let g2 = layout(&e, 2, 26, &|t| 2 * env.measure(t));
        assert_eq!((g2.w, g2.h), (2 * g.w, 2 * g.h));
    }

    #[test]
    fn recent_files_expand_with_a_separator_after() {
        let state = |_| commands::State { enabled: true, checked: false };
        let file = MENUS[title(0)].1;
        let none = entries(file, &[], &state);
        let two = entries(file, &["a.png".into(), "R&D.bmp".into()], &state);
        assert_eq!(two.len(), none.len() + 3);
        let k = none.iter().position(|e| e.kind == Kind::Command(Command::Exit)).unwrap();
        assert_eq!(two[k].label, "&1 a.png");
        assert_eq!(two[k + 1].label, "&2 R&&D.bmp", "an & in a name is shown, not a mnemonic");
        assert_eq!(two[k + 1].kind, Kind::Command(Command::Recent(1)));
        assert_eq!(two[k + 2].kind, Kind::Separator);
        assert_eq!(two[k + 3].kind, Kind::Command(Command::Exit));
        assert_eq!(commands::mnemonic(&two[k].label), Some('1'));
    }

    #[test]
    fn long_recent_paths_lose_their_outer_folders() {
        assert_eq!(recent_label(r"C:\Pictures\cat.png"), r"C:\Pictures\cat.png");
        let at_limit = r"C:\abcdefghijklmnopqrstu\x.png";
        assert_eq!(at_limit.len(), RECENT_LEN);
        assert_eq!(recent_label(at_limit), at_limit);
        // As many inner folders as fit: two here, one, none.
        assert_eq!(recent_label(r"C:\Users\someone\Pics\Holiday\cat.png"), r"C:\...\Pics\Holiday\cat.png");
        assert_eq!(recent_label(r"C:\Users\someone\Pictures\Holiday 2026\cat.png"), r"C:\...\Holiday 2026\cat.png");
        assert_eq!(recent_label(r"C:\Users\someone\Pictures\a very long folder name\cat.png"), r"C:\...\cat.png");
        assert_eq!(
            recent_label(r"C:\Users\a picture with a very long name.png"),
            "a picture with a very long name.png"
        );
        assert_eq!(recent_label(r"\\srv\pub\Users\someone\Pictures\cat.png"), r"\\srv\pub\...\Pictures\cat.png");
    }

    #[test]
    fn states_become_marks_and_greyed_items() {
        let env = fake();
        let view = env.entries(MENUS[title(2)].1);
        assert_eq!(view[0].mark, Mark::Check, "Tool Box is shown");
        assert_eq!(view[1].mark, Mark::None);
        let themes = match env.entries(MENUS[title(5)].1)[0].kind {
            Kind::Submenu(items) => env.entries(items),
            k => panic!("{k:?}"),
        };
        assert_eq!(themes[0].mark, Mark::Radio, "the chosen theme has a dot");
        assert!(!env.entries(MENUS[title(1)].1).iter().find(|e| e.label == "Cu&t").unwrap().enabled);
    }

    #[test]
    fn a_click_opens_a_menu_and_a_click_on_an_item_runs_it() {
        let env = fake();
        let mut m = menus(&env);
        let (x, y) = title_point(&m, 0);
        assert_eq!(m.hover(x, y, &env), Effects::default());
        assert_eq!(m.look(0), Look::Raised, "hot under the pointer");
        assert!(!m.active);
        m.press(x, y, &env);
        assert!(m.active);
        assert_eq!(m.look(0), Look::Sunken);
        assert_eq!(m.popups.len(), 1);
        assert_eq!(m.popups[0].hot, None, "a click highlights nothing");
        assert_eq!(m.popups[0].y, m.title_box(0).bottom, "the menu hangs from the title");
        assert_eq!(m.release(x, y, &env).run, None, "releasing on the title keeps it open");
        assert!(m.active);
        let (sx, sy) = item(&m, 0, "Save");
        assert_eq!(m.hover(sx, sy, &env).timer, Timer::Start);
        assert_eq!(hot_label(&m, 0).as_deref(), Some("Save"));
        assert_eq!(m.status(), Some("Saves the active document."));
        m.press(sx, sy, &env);
        assert_eq!(m.release(sx, sy, &env).run, Some(Command::Save));
        assert!(!m.active && m.popups.is_empty() && m.status().is_none());
    }

    #[test]
    fn dragging_from_the_title_chooses_where_the_button_comes_up() {
        let env = fake();
        let mut m = menus(&env);
        let (x, y) = title_point(&m, title(1));
        m.press(x, y, &env);
        let (ax, ay) = item(&m, 0, "Select All");
        m.hover(ax, ay - 30, &env);
        m.hover(ax, ay, &env);
        assert_eq!(m.release(ax, ay, &env).run, Some(Command::SelectAll));
        // A drag that ends outside every menu closes them.
        m.press(x, y, &env);
        m.hover(x, 900, &env);
        assert_eq!(m.release(x, 900, &env), Effects::stop());
        assert!(!m.active);
    }

    #[test]
    fn greyed_items_highlight_but_do_not_run() {
        let env = fake();
        let mut m = menus(&env);
        let (x, y) = title_point(&m, title(1));
        m.press(x, y, &env);
        m.release(x, y, &env);
        let (cx, cy) = item(&m, 0, "Cut");
        m.hover(cx, cy, &env);
        assert_eq!(hot_label(&m, 0).as_deref(), Some("Cut"));
        m.press(cx, cy, &env);
        assert_eq!(m.release(cx, cy, &env).run, None);
        assert!(m.active, "still open");
        assert_eq!(m.key(Key::Enter, &env).run, None);
        assert!(m.active);
    }

    #[test]
    fn the_open_menu_follows_the_pointer_along_the_bar() {
        let env = fake();
        let mut m = menus(&env);
        let (x, y) = title_point(&m, 0);
        m.press(x, y, &env);
        m.release(x, y, &env);
        let (ix, iy) = title_point(&m, title(3));
        m.hover(ix, iy, &env);
        assert_eq!(m.bar, Some(title(3)));
        assert_eq!(m.popups.len(), 1);
        assert_eq!(m.popups[0].entries[0].kind, Kind::Command(Command::FlipRotate));
        // A click on the open title closes it; the title stays hot.
        m.press(ix, iy, &env);
        assert!(!m.active && m.popups.is_empty());
        assert_eq!(m.look(title(3)), Look::Raised);
        assert_eq!(m.release(ix, iy, &env), Effects::default());
    }

    #[test]
    fn a_click_outside_closes_without_running_anything() {
        let env = fake();
        let mut m = menus(&env);
        let (x, y) = title_point(&m, 0);
        m.press(x, y, &env);
        m.release(x, y, &env);
        assert_eq!(m.press(900, 900, &env), Effects::stop());
        assert!(!m.active && m.popups.is_empty() && m.bar.is_none());
        assert_eq!(m.release(900, 900, &env), Effects::default());
        // A click on the bar beside the titles closes too.
        m.press(x, y, &env);
        let beside = m.title_box(MENUS.len() - 1).right + 10;
        m.press(beside, y, &env);
        assert!(!m.active);
    }

    #[test]
    fn a_rested_pointer_opens_a_submenu_and_closes_it_elsewhere() {
        let env = fake();
        let mut m = menus(&env);
        let (x, y) = title_point(&m, title(2));
        m.press(x, y, &env);
        m.release(x, y, &env);
        let (zx, zy) = item(&m, 0, "Zoom");
        assert_eq!(m.hover(zx, zy, &env).timer, Timer::Start);
        assert_eq!(m.popups.len(), 1, "not before the delay");
        m.timer(&env);
        assert_eq!(m.popups.len(), 2);
        assert_eq!(m.popups[1].hot, None);
        let parent = m.popups[0].rect();
        assert_eq!(m.popups[1].x, parent.right - FRAME, "beside the menu, over its frame");
        assert_eq!(m.popups[1].y + FRAME, m.popups[0].y + m.popups[0].geom.rows[m.popups[1].parent.unwrap()].0);
        // Across another item and on into the submenu: it stays open and
        // its item stays highlighted.
        let (vx, vy) = item(&m, 0, "View Bitmap");
        m.hover(vx, vy, &env);
        let (gx, gy) = item(&m, 1, "Show Grid");
        m.hover(gx, gy, &env);
        assert_eq!(hot_label(&m, 0).as_deref(), Some("Zoom"));
        m.timer(&env);
        assert_eq!(m.popups.len(), 2);
        assert_eq!(m.status(), Some("Shows or hides the grid."));
        // Resting on another item closes it.
        m.hover(vx, vy, &env);
        m.timer(&env);
        assert_eq!(m.popups.len(), 1);
        assert_eq!(hot_label(&m, 0).as_deref(), Some("View Bitmap"));
        // A click on a submenu item opens it at once.
        m.press(zx, zy, &env);
        assert_eq!(m.popups.len(), 2);
        m.release(zx, zy, &env);
        assert_eq!(m.popups.len(), 2);
        let (nx, ny) = item(&m, 1, "Normal Size");
        m.hover(nx, ny, &env);
        m.press(nx, ny, &env);
        assert_eq!(m.release(nx, ny, &env).run, Some(Command::ZoomNormal));
    }

    #[test]
    fn leaving_the_menus_clears_the_last_highlight_only() {
        let env = fake();
        let mut m = menus(&env);
        let (x, y) = title_point(&m, title(2));
        m.press(x, y, &env);
        m.release(x, y, &env);
        let (zx, zy) = item(&m, 0, "Zoom");
        m.hover(zx, zy, &env);
        m.timer(&env);
        let (gx, gy) = item(&m, 1, "Show Grid");
        m.hover(gx, gy, &env);
        m.hover(1500, 1200, &env);
        assert_eq!(hot_label(&m, 0).as_deref(), Some("Zoom"), "the path to the open submenu stays");
        assert_eq!(m.popups[1].hot, None);
        assert_eq!(m.status(), Some("Zooms the picture."));
    }

    #[test]
    fn a_move_that_does_not_move_keeps_the_keyboards_highlight() {
        let env = fake();
        let mut m = menus(&env);
        m.hover(1500, 1200, &env);
        assert!(m.open_by_mnemonic('E', &env));
        assert_eq!(hot_label(&m, 0).as_deref(), Some("Undo"));
        m.hover(1500, 1200, &env);
        assert_eq!(hot_label(&m, 0).as_deref(), Some("Undo"));
    }

    #[test]
    fn alt_then_arrows_walk_the_bar_and_the_menus() {
        let env = fake();
        let mut m = menus(&env);
        m.toggle();
        assert!(m.active && m.popups.is_empty());
        assert_eq!(m.look(0), Look::Raised, "File has the focus");
        assert_eq!(m.status(), Some(""));
        m.key(Key::Left, &env);
        assert_eq!(m.bar, Some(MENUS.len() - 1), "wraps to Extras");
        m.key(Key::Right, &env);
        m.key(Key::Right, &env);
        assert_eq!(m.bar, Some(title(1)));
        m.key(Key::Down, &env);
        assert_eq!(hot_label(&m, 0).as_deref(), Some("Undo"));
        for _ in 0..3 {
            m.key(Key::Down, &env);
        }
        assert_eq!(hot_label(&m, 0).as_deref(), Some("Cut"), "the separator is skipped");
        m.key(Key::Up, &env);
        m.key(Key::Up, &env);
        m.key(Key::Up, &env);
        m.key(Key::Up, &env);
        assert_eq!(hot_label(&m, 0).as_deref(), Some("Paste From..."), "wraps to the last");
        // Right from an item without a submenu: the next menu, opened.
        m.key(Key::Right, &env);
        assert_eq!(m.bar, Some(title(2)));
        assert_eq!(hot_label(&m, 0).as_deref(), Some("Tool Box"));
        // Down to Zoom, Right into it, Left out of it.
        for _ in 0..4 {
            m.key(Key::Down, &env);
        }
        assert_eq!(hot_label(&m, 0).as_deref(), Some("Zoom"));
        m.key(Key::Right, &env);
        assert_eq!(m.popups.len(), 2);
        assert_eq!(hot_label(&m, 1).as_deref(), Some("Normal Size"));
        m.key(Key::Left, &env);
        assert_eq!(m.popups.len(), 1);
        assert_eq!(hot_label(&m, 0).as_deref(), Some("Zoom"));
        // Left from the bar's menu: the previous menu.
        m.key(Key::Left, &env);
        assert_eq!(m.bar, Some(title(1)));
        // Esc backs out a level at a time.
        m.key(Key::Escape, &env);
        assert!(m.active && m.popups.is_empty());
        assert_eq!(m.look(title(1)), Look::Raised);
        m.key(Key::Escape, &env);
        assert!(!m.active);
    }

    #[test]
    fn enter_and_mnemonics_run_items() {
        let env = fake();
        let mut m = menus(&env);
        m.toggle();
        assert_eq!(m.key(Key::Char('i'), &env).run, None);
        assert_eq!(m.bar, Some(title(3)), "a title's mnemonic opens it");
        assert_eq!(m.key(Key::Char('I'), &env).run, Some(Command::InvertColors));
        assert!(!m.active);
        m.open_by_mnemonic('v', &env);
        m.key(Key::Char('z'), &env);
        assert_eq!(m.popups.len(), 2, "a submenu's mnemonic opens it");
        assert_eq!(m.key(Key::Char('g'), &env).run, Some(Command::ShowGrid));
        m.open_by_mnemonic('x', &env);
        m.key(Key::Enter, &env);
        assert_eq!(m.popups.len(), 2, "Enter on Themes opens it");
        m.key(Key::Down, &env);
        assert_eq!(m.key(Key::Enter, &env).run, Some(Command::Theme(ThemeId::ClassicDark)));
        assert!(!m.open_by_mnemonic('q', &env));
        assert!(!m.active);
        // Alt again leaves the menus.
        m.open_by_mnemonic('f', &env);
        m.toggle();
        assert!(!m.active && m.popups.is_empty());
    }

    #[test]
    fn menus_stay_on_the_screen() {
        let env = fake();
        let mut m = menus(&env);
        // A screen that ends just right of Extras and a little below the
        // bar.
        let right = m.title_box(MENUS.len() - 1).right;
        let tight = Fake { work: rc(-500, -400, right + 20, 60), recent: Vec::new() };
        m.open_by_mnemonic('x', &tight);
        let p = &m.popups[0];
        assert_eq!(p.x + p.geom.w, right + 20, "pushed left to fit");
        assert_eq!(p.y + p.geom.h, m.title_box(MENUS.len() - 1).top, "over the bar where below has no room");
        m.key(Key::Enter, &tight);
        let (parent, sub) = (&m.popups[0], &m.popups[1]);
        assert_eq!(sub.x + sub.geom.w, parent.x + FRAME, "the submenu goes left of its menu");
    }
}
