"""Run every menu item of paintSimple by mouse and by keyboard, check what
a capture or the window's geometry can show, and capture every menu open
in every theme.

    py -3 tools/appdrive/menus.py --exe target/release/paintSimple.exe --out <dir> --monitor 0 --monitor 2

For each monitor:

- `looks`, once per theme (chosen through Extras > Themes by keyboard):
  every menu opened by a click and captured with the window, every
  submenu opened by resting the pointer on it, and a greyed item
  highlighted. The theme's Menu colour must show on the bar and its
  ButtonFace in the tool box. Captures: m<monitor>-<theme>-<menu>.png.
- `mouse` and `keyboard`: every command of commands.rs's MENUS, found
  in the source by `appdrive.menu_tree`, chosen with posted clicks on
  the bar and the popup windows, then with Alt, F10, mnemonics, arrows
  and Enter. After each the menus must be closed. Where the effect shows,
  it is checked (`make_checks`): the parts of the window View hides, the zoom
  (by the scroll bars it brings), fullscreen, Fullscreen Image, undo, the
  selection, the image commands, check marks and the theme. A command
  whose effect is another module's (a dialog, a file, the clipboard)
  must at least run: a window it opens is closed again. Check for Updates
  asks a closed port of this PC, not GitHub. Commands that
  would change the machine outside the app (the clipboard, File
  Explorer's entries) are only highlighted (`HIGHLIGHT_ONLY`).
- `navigation`: the menu loop itself in the real window: Alt and F10
  give the bar the focus, arrows cross the bar and enter and leave
  submenus, Esc backs out a level at a time, a drag from a title chooses
  where the button comes up, moving along the bar switches menus, the
  status bar describes the highlighted item.
- `scrollbars`: at 400% the scroll bars appear; their arrows, track and
  thumb scroll the view.
- `recent`: with two recent files in the settings, File lists them (the
  newest first, its long path shortened) and opens the one chosen by
  mouse and by its number.

Each window runs with a data folder of its own (`--data-dir`), deleted
after it closes, so the owner's settings and recent files are untouched.

Exit status 1 when a check fails, with each failure printed. `--only`
limits the item runs to the commands named, to prove a check fails after
breaking what it guards.
"""
import argparse
import os
import re
import shutil
import sys
import tempfile
import time

from PIL import Image, ImageChops

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import appdrive  # noqa: E402
from appdrive import u32, wt, ctypes  # noqa: E402

SHARED_RS = os.path.join(os.path.dirname(appdrive.COMMANDS_RS), "shared.rs")
# A port of this PC where nothing listens: Check for Updates asks there, so
# that a test run leaves GitHub alone.
CLOSED_PORT = 9
THEMES = [("classic-light", "CLASSIC_LIGHT", "c"), ("classic-dark", "CLASSIC_DARK", "d"), ("occult", "OCCULT", "o")]
# Commands that would change the machine outside the test window: they
# are highlighted, never chosen.
HIGHLIGHT_ONLY = {"Cut", "Copy", "Integration", "HidePaintEdit"}
# crates/app/src/chrome.rs (SCROLL: scrollbar.rs's SIZE), at 100%.
TOOLBOX_W, COLORBOX_H, STATUS_H, SCROLL = 56, 38, 20, 16
# The submenu delay is the system's (SPI_GETMENUSHOWDELAY, 400 ms by
# default); resting this long opens one.
REST = 1.0
BITMAP_CLASS = "paintSimple.ViewBitmap"
PARTS = ["looks", "mouse", "keyboard", "navigation", "scrollbars", "recent"]


def theme_colours():
    """Each theme's colours from shared.rs, as RGB tuples by field."""
    src = open(SHARED_RS, encoding="utf-8").read()
    out = {}
    for name, body in re.findall(r"pub const (\w+): Theme = Theme \{(.*?)\n\};", src, re.S):
        out[name] = {
            f: ((int(v.replace("_", ""), 16) >> 16) & 255, (int(v.replace("_", ""), 16) >> 8) & 255, int(v.replace("_", ""), 16) & 255)
            for f, v in re.findall(r"(\w+): 0x([0-9A-Fa-f_]+)", body)
        }
    return out


def same(a, b):
    return ImageChops.difference(a, b).getbbox() is None


def count(img, colour):
    """How many of `img`'s pixels are `colour`."""
    return sum(n for n, c in img.getcolors(img.width * img.height) if c == colour)


def path_to(tree, command):
    """(title index, [(entries, k), ...]) leading to `command`."""

    def walk(entries):
        for k, e in enumerate(entries):
            if e["kind"] == "command" and e["command"] == command:
                return [(entries, k)]
            if e["kind"] == "submenu":
                sub = walk(e["items"])
                if sub:
                    return [(entries, k)] + sub
        return None

    for i, (_, entries) in enumerate(tree):
        p = walk(entries)
        if p:
            return i, p
    raise KeyError(command)


def all_commands(tree):
    out = []

    def walk(entries):
        for e in entries:
            if e["kind"] == "command":
                out.append(e["command"])
            elif e["kind"] == "submenu":
                walk(e["items"])

    for _, entries in tree:
        walk(entries)
    return out


def child_rect(app, hwnd):
    """A child window's rectangle in the main window's client pixels."""
    r = wt.RECT()
    u32.GetWindowRect(hwnd, ctypes.byref(r))
    p, q = wt.POINT(r.left, r.top), wt.POINT(r.right, r.bottom)
    u32.ScreenToClient(app.main, ctypes.byref(p))
    u32.ScreenToClient(app.main, ctypes.byref(q))
    return p.x, p.y, q.x, q.y


class Run:
    """One app window and the failures found in it."""

    def __init__(self, app, out, tag):
        self.app, self.out, self.tag = app, out, tag
        self.tree = appdrive.menu_tree()
        self.failed = []
        self.shots = 0

    def expect(self, ok, what):
        if not ok:
            self.failed.append(f"{self.tag}: {what}")
            print("FAIL", self.tag, what, flush=True)

    def save(self, img, name):
        img.save(os.path.join(self.out, f"{self.tag}-{self.shots:02}-{name}.png"))
        self.shots += 1

    def area(self):
        return u32.GetParent(self.app.view)

    def bars_shown(self):
        """Whether the view is smaller than the canvas area: scroll bars."""
        aw, ah = appdrive.client_size(self.area())
        vw, vh = appdrive.client_size(self.app.view)
        return (vw < aw, vh < ah)

    def others(self):
        """The app's visible top-level windows besides the main one and
        its menus."""
        return {h: c for h, c in appdrive.process_windows(self.app.proc.pid) if h != self.app.main and c != appdrive.MENU_CLASS}

    # ---- Choosing a command.

    def choose(self, command, how, settle=0.5):
        """Choose `command` by "mouse" or "keyboard"; returns the windows
        it opened, or None when the item is greyed: then the menus stay
        open, as in Windows, and are closed here."""
        before = set(self.others())
        title, path = path_to(self.tree, command)
        if how == "mouse":
            self.app.click_title(title, settle=0.2)
            for level, (entries, k) in enumerate(path):
                if level < len(path) - 1:
                    # A press on a submenu's item opens it at once.
                    self.app.click_item(entries, k, level, settle=0.2)
                else:
                    self.app.click_item(entries, k, level, settle=settle)
        else:
            mn = appdrive.mnemonic(self.tree[title][0])
            # Half the titles open with Alt+letter, half with a tap of Alt
            # and the letter; F10 is the navigation test's.
            if title % 2:
                self.app.key(ord(mn.upper()), alt=True, settle=0.2)
            else:
                self.app.alt_tap(settle=0.1)
                self.app.key(ord(mn.upper()), settle=0.2)
            for level, (entries, k) in enumerate(path):
                c = appdrive.mnemonic(entries[k]["label"])
                self.app.key(ord(c.upper()), settle=0.2 if level < len(path) - 1 else settle)
        popups = self.app.popups()
        if len(popups) == len(path) and self.greyed(path[-1], popups[-1]):
            print(f"  {how} {command}: greyed, stays open", flush=True)
            self.app.alt_tap(settle=0.3)
            self.expect(not self.app.popups(), f"{how} {command}: Alt closes the menus")
            return None
        self.expect(not popups, f"{how} {command}: the menus closed")
        return {h: c for h, c in self.others().items() if h not in before}

    def greyed(self, entry, popup):
        """Whether the highlighted entry (entries, k) in `popup` is greyed:
        on the highlight its text is GrayText, not HilightText."""
        entries, k = entry
        top, bottom = self.app.item_rect(entries, k, popup)
        img = appdrive.capture_window(popup)
        # Inside the frame, whose bevel has white of its own.
        f = appdrive.MENU_FRAME * self.app.scale
        return count(img.crop((f, top, img.width - f, bottom)), self.colours["selection_text"]) == 0

    def highlight(self, command, how):
        """Bring the highlight onto `command` without choosing it: the
        status bar then describes it. Leaves the menus closed."""
        title, path = path_to(self.tree, command)
        if how == "mouse":
            self.app.click_title(title, settle=0.2)
            for level, (entries, k) in enumerate(path):
                (self.app.click_item if level < len(path) - 1 else self.app.hover_item)(entries, k, level, settle=0.2)
        else:
            self.app.key(ord(appdrive.mnemonic(self.tree[title][0]).upper()), alt=True, settle=0.2)
            for level, (entries, k) in enumerate(path[:-1]):
                self.app.key(ord(appdrive.mnemonic(entries[k]["label"]).upper()), settle=0.2)
            entries, k = path[-1]
            # Down from the first item; separators are skipped.
            for _ in range(sum(1 for e in entries[1 : k + 1] if e["kind"] != "separator")):
                self.app.key(appdrive.VK_DOWN, settle=0.05)
            time.sleep(0.2)
        popups = self.app.popups()
        ok = len(popups) == len(path)
        if ok:
            entries, k = path[-1]
            img = appdrive.capture_window(popups[-1])
            top, bottom = self.app.item_rect(entries, k, popups[-1])
            # Left of the check-mark column, inside the frame: only the
            # highlight's colour.
            ok = img.getpixel((5 * self.app.scale, (top + bottom) // 2)) == self.colours["selection"]
        self.expect(ok, f"{how} {command}: highlighted")
        text = self.status_text()
        self.expect(text > 0, f"{how} {command}: the status bar describes it")
        self.app.alt_tap(settle=0.3)
        self.expect(not self.app.popups(), f"{how} {command}: Alt closes the menus")

    def status_text(self):
        """How many pixels of the status bar's message panel are in the
        text colour."""
        img = self.app.capture_client()
        s = self.app.scale
        w, h = img.size
        panel = img.crop((4 * s, h - (STATUS_H - 4) * s, w - 270 * s, h - 2 * s))
        return count(panel, self.colours["text"])

    def close_windows(self, opened, command):
        for h, c in opened.items():
            print(f"  {command} opened a {c} window; closing it", flush=True)
            u32.PostMessageW(h, appdrive.WM_CLOSE, 0, 0)
        if opened:
            time.sleep(0.5)
            self.expect(not (set(opened) & set(self.others())), f"{command}: its window closes")


def run_looks(app, run, theme, colours):
    """Every menu open, captured; the theme's colours on the chrome."""
    run.colours = colours
    s = app.scale
    img = app.capture_client()
    w, _ = img.size
    bar = img.getpixel((w - 5 * s, app.menu_bar_h() // 2))
    run.expect(bar == colours["menu"], f"{theme}: the menu bar is Menu {colours['menu']}, not {bar}")
    face = img.getpixel(((TOOLBOX_W - 2) * s, app.menu_bar_h() + 60 * s))
    run.expect(face == colours["face"], f"{theme}: the tool box is ButtonFace {colours['face']}, not {face}")
    for i, (title, entries) in enumerate(run.tree):
        name = title.replace("&", "").lower()
        app.click_title(i)
        run.expect(len(app.popups()) == 1, f"{theme} {name}: a click opens the menu")
        greyed = [k for k, e in enumerate(entries) if e.get("command") in ("Cut", "ShowGrid")]
        if greyed:
            app.hover_item(entries, greyed[0])
        run.save(app.capture_with_menus(), f"{theme}-{name}")
        for k, e in enumerate(entries):
            if e["kind"] != "submenu":
                continue
            app.hover_item(entries, k, settle=REST)
            run.expect(len(app.popups()) == 2, f"{theme} {name}: resting on {e['label']} opens it")
            sub = e["items"]
            if len(app.popups()) == 2:
                app.hover_item(sub, len(sub) - 1, level=1)
            run.save(app.capture_with_menus(), f"{theme}-{name}-{e['label'].replace('&', '').lower()}")
        app.click_title(i)
        run.expect(not app.popups(), f"{theme} {name}: a click on the open title closes it")


def set_theme(app, run, letter):
    app.key(ord("X"), alt=True, settle=0.2)
    app.key(ord("T"), settle=0.2)
    app.key(ord(letter.upper()), settle=0.5)


# ---- Checks of what a command does: (prepare, verify) by command, each
# given the Run; prepare returns what verify compares against.


def view_shot(run):
    return run.app.capture(view_only=True)


def parts_geometry(run):
    return child_rect(run.app, run.area())


def check_toolbox(run, before, how):
    after = parts_geometry(run)
    s = run.app.scale
    run.expect(abs(after[0] - before[0]) == TOOLBOX_W * s, f"{how} ToolBox: the canvas moves {TOOLBOX_W * s} px ({before} -> {after})")


def check_colorbox(run, before, how):
    after = parts_geometry(run)
    s = run.app.scale
    run.expect(abs(after[3] - before[3]) == COLORBOX_H * s, f"{how} ColorBox: the canvas's bottom moves {COLORBOX_H * s} px ({before} -> {after})")


def check_colorbox_in_toolbox(run, before, how):
    """The colour box moves between the window's foot and the tool box's
    column: the canvas's bottom moves by its height, its left stays."""
    after = parts_geometry(run)
    s = run.app.scale
    run.expect(
        abs(after[3] - before[3]) == COLORBOX_H * s and after[0] == before[0],
        f"{how} ColorBoxInToolBox: the canvas's bottom moves {COLORBOX_H * s} px, its left stays ({before} -> {after})",
    )


def check_statusbar(run, before, how):
    after = parts_geometry(run)
    s = run.app.scale
    run.expect(abs(after[3] - before[3]) == STATUS_H * s, f"{how} StatusBar: the canvas's bottom moves {STATUS_H * s} px ({before} -> {after})")


def check_mark_toggles(command):
    """The item's check mark changes: the menu's capture differs at its
    row, opened before and after."""

    def capture_row(run):
        title, path = path_to(run.tree, command)
        run.app.click_title(title, settle=0.2)
        for level, (entries, k) in enumerate(path[:-1]):
            run.app.click_item(entries, k, level, settle=0.2)
        entries, k = path[-1]
        popup = run.app.popups()[-1]
        top, bottom = run.app.item_rect(entries, k, popup)
        img = appdrive.capture_window(popup).crop((0, top, 21 * run.app.scale, bottom))
        run.app.alt_tap(settle=0.3)
        return img

    def verify(run, before, how):
        run.expect(not same(capture_row(run), before), f"{how} {command}: its check mark changes")

    return capture_row, verify


def check_view_changed(command):
    def verify(run, before, how):
        run.expect(not same(view_shot(run), before), f"{how} {command}: the canvas changes")

    return view_shot, verify


def check_view_blank(command, draw=False):
    """The canvas shows the blank picture after `command`; with `draw`, a
    stroke goes on it first, so a command that did nothing fails."""

    def prepare(run):
        if draw:
            run.app.pick_tool("pencil")
            run.app.stroke([(60, 200), (200, 220)])
            run.expect(not same(view_shot(run), run.blank), f"{command}: the stroke before it shows")

    def verify(run, before, how):
        run.expect(same(view_shot(run), run.blank), f"{how} {command}: the canvas is blank again")

    return prepare, verify


def check_view_is(name, command):
    def verify(run, before, how):
        run.expect(same(view_shot(run), run.marks[name]), f"{how} {command}: the canvas shows the {name} again")

    return lambda run: None, verify


def check_inverted(run, before, how):
    img = view_shot(run)
    x, y = run.app.image_to_view(run.app.image[0] // 2, run.app.image[1] // 2)
    run.expect(img.getpixel((x, y)) == (0, 0, 0), f"{how} InvertColors: white turns black, got {img.getpixel((x, y))}")


def check_zoom(command, bars):
    def verify(run, before, how):
        run.expect(run.bars_shown() == bars, f"{how} {command}: scroll bars {bars}, got {run.bars_shown()}")

    return lambda run: None, verify


def check_fullscreen(run, before, how):
    rect = appdrive.window_rect(run.app.main)
    if before is None:
        return
    if before[1]:
        run.expect(rect == before[0], f"{how} Fullscreen off: the window is back at {before[0]}, got {rect}")
    else:
        mon = run.monitor_rect
        run.expect(rect == mon, f"{how} Fullscreen: the window covers its monitor {mon}, got {rect}")


def prepare_fullscreen(run):
    rect = appdrive.window_rect(run.app.main)
    on = getattr(run, "fullscreen_from", None)
    if on is None:
        run.fullscreen_from = rect
        return (rect, False)
    run.fullscreen_from = None
    return (on, True)


def check_view_bitmap(run, before, how):
    shown = [h for h, c in run.others().items() if c == BITMAP_CLASS]
    run.expect(len(shown) == 1, f"{how} ViewBitmap: its window shows")
    if not shown:
        return
    rect = appdrive.window_rect(shown[0])
    run.expect(rect == run.monitor_rect, f"{how} ViewBitmap: it covers the monitor {run.monitor_rect}, got {rect}")
    img = appdrive.capture_window(shown[0])
    bg = run.colours["background"]
    run.expect(img.getpixel((2, 2)) == bg, f"{how} ViewBitmap: the desktop colour {bg} around the picture, got {img.getpixel((2, 2))}")
    cx, cy = img.width // 2, img.height // 2
    run.expect(img.getpixel((cx, cy)) == (255, 255, 255), f"{how} ViewBitmap: the picture in the middle")
    run.save(img.resize((img.width // 4, img.height // 4)), "view-bitmap")
    if how == "mouse":
        u32.PostMessageW(shown[0], appdrive.WM_LBUTTONDOWN, appdrive.MK_LBUTTON, 0)
        u32.PostMessageW(shown[0], appdrive.WM_LBUTTONUP, 0, 0)
    else:
        # The test window has no activation, so the key goes to the main
        # window, which hands it on.
        # Escape: Space and the modifiers leave it open.
        run.app.key(appdrive.VK_ESCAPE)
    time.sleep(0.4)
    run.expect(not [h for h, c in run.others().items() if c == BITMAP_CLASS], f"{how} ViewBitmap: a {'click' if how == 'mouse' else 'key'} closes it")


def check_theme(letter):
    def verify(run, before, how):
        name = {t[2]: t[1] for t in THEMES}[letter]
        img = run.app.capture_client()
        w, _ = img.size
        got = img.getpixel((w - 5 * run.app.scale, run.app.menu_bar_h() // 2))
        run.expect(got == run.all_colours[name]["menu"], f"{how} Theme {name}: the bar turns {run.all_colours[name]['menu']}, got {got}")

    return lambda run: None, verify


def check_updates(run, before, how):
    """Nothing listens on the port it asks, which it must report."""
    end = time.time() + 15
    while len(run.app.messages()) == before and time.time() < end:
        time.sleep(0.05)
    new = [m[0] for m in run.app.messages()[before:]]
    run.expect(len(new) == 1 and "could not reach GitHub" in new[0], f"{how} CheckForUpdates: says it got no answer: {new}")


def make_checks():
    return {
        "Undo": check_view_blank("Undo"),
        "Repeat": check_view_is("stroke", "Repeat"),
        "SelectAll": check_view_changed("SelectAll"),
        "ClearSelection": check_view_blank("ClearSelection"),
        "InvertColors": (lambda run: None, check_inverted),
        "ClearImage": check_view_blank("ClearImage", draw=True),
        "DrawOpaque": check_mark_toggles("DrawOpaque"),
        "BlendTransparency": check_mark_toggles("BlendTransparency"),
        "LowLatency": check_mark_toggles("LowLatency"),
        "ToolBox": (parts_geometry, check_toolbox),
        "ColorBox": (parts_geometry, check_colorbox),
        "ColorBoxInToolBox": (parts_geometry, check_colorbox_in_toolbox),
        "StatusBar": (parts_geometry, check_statusbar),
        "TextToolbar": check_mark_toggles("TextToolbar"),
        "ShowThumbnail": check_mark_toggles("ShowThumbnail"),
        "ZoomLarge": check_zoom("ZoomLarge", (True, True)),
        "ShowGrid": check_view_changed("ShowGrid"),
        "ZoomNormal": check_zoom("ZoomNormal", (False, False)),
        "ZoomToWindow": check_zoom("ZoomToWindow", (False, False)),
        "Fullscreen": (prepare_fullscreen, check_fullscreen),
        "CheckForUpdates": (lambda run: len(run.app.messages()), check_updates),
        "ViewBitmap": (lambda run: None, check_view_bitmap),
        "Theme(ThemeId::ClassicDark)": check_theme("d"),
        "Theme(ThemeId::Occult)": check_theme("o"),
        "Theme(ThemeId::ClassicLight)": check_theme("c"),
    }


# The order the item runs go in: each check's prepared state follows from
# the one before (a stroke to undo, a selection to clear, 400% for the
# grid). Toggles run twice, so the window ends as it started. Exit is
# last. Anything commands.rs adds that is not here fails the run.
ORDER = [
    "Undo", "Repeat", "SelectAll", "ClearSelection", "InvertColors", "ClearImage",
    "DrawOpaque", "DrawOpaque", "BlendTransparency", "BlendTransparency",
    "ToolBox", "ToolBox", "ColorBox", "ColorBox", "ColorBoxInToolBox", "ColorBoxInToolBox", "StatusBar", "StatusBar",
    "TextToolbar", "TextToolbar", "ShowThumbnail", "ShowThumbnail",
    "ZoomLarge", "ShowGrid", "ShowGrid", "ZoomNormal", "ZoomLarge", "ZoomToWindow", "ZoomNormal",
    "Fullscreen", "Fullscreen", "ViewBitmap",
    "Theme(ThemeId::ClassicDark)", "Theme(ThemeId::Occult)", "Theme(ThemeId::ClassicLight)",
    "ThemeBlank", "ThemeBlank", "LowLatency", "LowLatency",
    "New", "Open", "Save", "SaveAs", "History", "Paste", "CopyTo", "PasteFrom", "ZoomCustom",
    "FlipRotate", "StretchSkew", "Attributes", "EditColors", "GetColors", "SaveColors", "CheckForUpdates", "About",
    "Cut", "Copy", "Integration", "HidePaintEdit",
    "Exit",
]


def run_items(app, run, how, only):
    checks = make_checks()
    missing = set(all_commands(run.tree)) - set(ORDER)
    run.expect(not missing, f"commands with no place in ORDER: {sorted(missing)}")
    run.blank = view_shot(run)
    app.pick_tool("pencil")
    app.stroke([(50, 50), (150, 80), (250, 60)])
    run.marks = {"stroke": view_shot(run)}
    for command in ORDER:
        if only and command not in only:
            continue
        print(f"  {how} {command}", flush=True)
        if command in HIGHLIGHT_ONLY:
            run.highlight(command, how)
            continue
        prepare, verify = checks.get(command, (lambda run: None, None))
        before = prepare(run)
        opened = run.choose(command, how)
        if opened is None:
            run.expect(verify is None, f"{how} {command}: enabled")
            continue
        if command == "Exit":
            time.sleep(0.5)
            if app.proc.poll() is not None:
                print(f"  {how} Exit closed the app", flush=True)
                return
        if verify:
            verify(run, before, how)
        run.close_windows({h: c for h, c in opened.items() if c != BITMAP_CLASS}, command)


def run_navigation(app, run):
    s = app.scale
    tree = run.tree
    view = [i for i, (t, _) in enumerate(tree) if t == "&View"][0]
    # F10 focuses the bar: no menu, the status bar's message empty.
    app.f10()
    run.expect(not app.popups(), "F10: the bar takes the focus, no menu opens")
    run.expect(run.status_text() == 0, "F10: the status bar's message is empty")
    run.save(app.capture_client(), "nav-f10")
    app.key(appdrive.VK_LEFT, settle=0.1)
    app.key(appdrive.VK_DOWN, settle=0.3)
    pops = app.popups()
    run.expect(len(pops) == 1, "Left, Down: the last menu opens")
    if pops:
        origin = wt.POINT(0, 0)
        u32.ClientToScreen(app.main, ctypes.byref(origin))
        last = app.title_point(len(tree) - 1)[0]
        left = appdrive.window_rect(pops[0])[0] - origin.x
        run.expect(abs(left - last) < 40 * s, f"Left from the first title wraps to the last: menu at {left}, title at {last}")
    run.expect(run.status_text() > 0, "the first item highlighted: its description shows")
    first = run.status_text()
    app.key(appdrive.VK_RIGHT, settle=0.3)
    run.expect(len(app.popups()) == 2, "Right on a submenu item opens it")
    run.expect(run.status_text() != first, "the submenu's first item: another description")
    app.key(appdrive.VK_LEFT, settle=0.3)
    run.expect(len(app.popups()) == 1, "Left closes the submenu")
    app.key(appdrive.VK_ESCAPE, settle=0.3)
    run.expect(not app.popups(), "Esc closes the menu")
    app.key(appdrive.VK_ESCAPE, settle=0.3)
    # The bar no longer has the focus: a key reaches the editor again.
    # Ctrl+T (a shortcut) works only outside the menus.
    before = child_rect(app, run.area())
    app.key(ord("T"), ctrl=True, settle=0.4)
    after = child_rect(app, run.area())
    run.expect(before != after, "Esc twice leaves the menus: Ctrl+T reaches the window")
    app.key(ord("T"), ctrl=True, settle=0.4)
    # Alt+V opens View with its first item highlighted; Right on it opens
    # the next menu; Left comes back.
    app.key(ord("V"), alt=True, settle=0.3)
    pops = app.popups()
    run.expect(len(pops) == 1, "Alt+V opens View")
    view_left = appdrive.window_rect(pops[0])[0] if pops else None
    app.key(appdrive.VK_RIGHT, settle=0.3)
    pops = app.popups()
    run.expect(len(pops) == 1 and appdrive.window_rect(pops[0])[0] > view_left, "Right from an item without a submenu opens the next menu")
    app.key(appdrive.VK_LEFT, settle=0.3)
    pops = app.popups()
    run.expect(len(pops) == 1 and appdrive.window_rect(pops[0])[0] == view_left, "Left comes back to View")
    # Down to Zoom (past the separator, which Down skips), Enter opens it,
    # Esc backs out.
    rows = [e for e in tree[view][1] if e["kind"] != "separator"]
    for _ in range([e.get("label") for e in rows].index("&Zoom")):
        app.key(appdrive.VK_DOWN, settle=0.05)
    app.key(appdrive.VK_RETURN, settle=0.3)
    run.expect(len(app.popups()) == 2, "Enter on Zoom opens it")
    run.save(app.capture_with_menus(), "nav-zoom")
    app.key(appdrive.VK_ESCAPE, settle=0.3)
    run.expect(len(app.popups()) == 1, "Esc closes Zoom only")
    app.alt_tap()
    run.expect(not app.popups(), "Alt closes the menus")
    # The mouse: moving along the bar switches the open menu.
    app.click_title(0)
    # A layered menu window, its picture set before it shows, reaches
    # the screen a refresh sooner than one painted on WM_PAINT, which
    # only a timing shows (research/measurements.md, Menus).
    GWL_EXSTYLE, WS_EX_LAYERED = -20, 0x00080000
    u32.GetWindowLongW.argtypes = [wt.HWND, ctypes.c_int]
    run.expect(bool(u32.GetWindowLongW(app.popups()[0], GWL_EXSTYLE) & WS_EX_LAYERED), "a menu's window is layered")
    file_left = appdrive.window_rect(app.popups()[0])[0]
    app.hover_title(view)
    pops = app.popups()
    run.expect(len(pops) == 1 and appdrive.window_rect(pops[0])[0] > file_left, "moving along the bar opens View")
    # A click outside the menus closes them: on a tool button, then on
    # the canvas, which draws nothing.
    shot = view_shot(run)
    app.pick_tool("pencil")
    time.sleep(0.3)
    run.expect(not app.popups(), "a click outside the menus closes them")
    app.pick_tool("pencil")
    vx, vy = app.image_to_view(300, 200)
    p = wt.POINT(vx, vy)
    u32.MapWindowPoints(app.view, app.main, ctypes.byref(p), 1)
    app.click_title(view)
    u32.PostMessageW(app.main, appdrive.WM_LBUTTONDOWN, appdrive.MK_LBUTTON, appdrive.lparam(p.x, p.y))
    u32.PostMessageW(app.main, appdrive.WM_LBUTTONUP, 0, appdrive.lparam(p.x, p.y))
    time.sleep(0.3)
    run.expect(not app.popups() and same(view_shot(run), shot), "a click on the canvas closes the menus and draws nothing")
    # A drag from the title chooses where the button comes up.
    entries = tree[view][1]
    k = [i for i, e in enumerate(entries) if e.get("command") == "ToolBox"][0]
    before = child_rect(app, run.area())
    app.drag_to_item(view, entries, k)
    run.expect(child_rect(app, run.area()) != before and not app.popups(), "a drag from View onto Tool Box runs it")
    app.key(ord("T"), ctrl=True, settle=0.4)
    run.expect(child_rect(app, run.area()) == before, "Ctrl+T shows the tool box again")
    # A greyed item highlights but does not run.
    app.click_title(view)
    zoom = [i for i, e in enumerate(entries) if e["kind"] == "submenu"][0]
    app.click_item(entries, zoom, settle=0.3)
    sub = entries[zoom]["items"]
    grid = [i for i, e in enumerate(sub) if e.get("command") == "ShowGrid"][0]
    app.click_item(sub, grid, level=1)
    run.expect(len(app.popups()) == 2, "a click on greyed Show Grid keeps the menus open")
    app.alt_tap()
    del s


def run_scrollbars(app, run):
    s = app.scale
    # Lines across the picture, so every part of it at 400% shows some
    # and a scroll changes what the view shows.
    app.pick_tool("pencil")
    for y in range(0, app.image[1], 24):
        app.stroke([(0, y), (app.image[0] - 1, y + 12)], settle=0.05)
    for x in range(0, app.image[0], 40):
        app.stroke([(x, 0), (x + 20, app.image[1] - 1)], settle=0.05)
    time.sleep(0.3)
    app.key(appdrive.VK_NEXT, ctrl=True, settle=0.5)
    run.expect(run.bars_shown() == (True, True), "Ctrl+PgDn (400%): both scroll bars")
    aw, ah = appdrive.client_size(run.area())
    bar = SCROLL * s
    area = run.area()
    shot = view_shot(run)
    run.save(app.capture_client(), "scroll-400")

    def click(x, y, hold=0.0):
        u32.PostMessageW(area, appdrive.WM_LBUTTONDOWN, appdrive.MK_LBUTTON, appdrive.lparam(x, y))
        time.sleep(hold)
        u32.PostMessageW(area, appdrive.WM_LBUTTONUP, 0, appdrive.lparam(x, y))
        time.sleep(0.3)

    # The down arrow: one step.
    click(aw - bar // 2, ah - bar - bar // 2)
    one = view_shot(run)
    run.expect(not same(one, shot), "the down arrow scrolls")
    # Held, it repeats: further than one step.
    click(aw - bar // 2, ah - bar - bar // 2, hold=0.8)
    run.expect(not same(view_shot(run), one), "the held down arrow keeps scrolling")
    # The track below the thumb pages.
    click(aw - bar // 2, ah - 2 * bar - 2 * s)
    paged = view_shot(run)
    run.expect(not same(paged, one), "the track pages")
    # The thumb, dragged to the top, scrolls back to the start.
    img = app.capture_client()
    ax, ay, _, _ = child_rect(app, area)
    col = [img.getpixel((ax + aw - bar // 2, ay + y)) for y in range(bar, ah - 2 * bar)]
    face = run.colours["face"]
    # The thumb is the run of ButtonFace in the dithered track.
    ys = [i for i in range(1, len(col) - 1) if col[i] == face and col[i - 1] == face and col[i + 1] == face]
    run.expect(bool(ys), "the thumb shows in the track")
    if ys:
        ty = bar + ys[len(ys) // 2]
        u32.PostMessageW(area, appdrive.WM_LBUTTONDOWN, appdrive.MK_LBUTTON, appdrive.lparam(aw - bar // 2, ty))
        u32.PostMessageW(area, appdrive.WM_MOUSEMOVE, appdrive.MK_LBUTTON, appdrive.lparam(aw - bar // 2, ty - ah))
        u32.PostMessageW(area, appdrive.WM_LBUTTONUP, 0, appdrive.lparam(aw - bar // 2, ty - ah))
        time.sleep(0.4)
        run.expect(same(view_shot(run), shot), "the thumb dragged to the top: back at the start")
    # The horizontal bar's right arrow.
    click(aw - bar - bar // 2, ah - bar // 2)
    run.expect(not same(view_shot(run), shot), "the right arrow scrolls")
    run.save(app.capture_client(), "scroll-moved")
    app.key(appdrive.VK_PRIOR, ctrl=True, settle=0.5)
    run.expect(run.bars_shown() == (False, False), "Ctrl+PgUp (100%): no scroll bars")


def seed_recent(data_dir):
    """Two pictures in `data_dir` and a settings file naming them as the
    recent files, newest first: the newest deep enough in folders that
    the File menu shortens its path. Returns their paths."""
    newest = os.path.join(data_dir, "Pictures", "Holiday 2026", "menus-recent-newest.png")
    older = os.path.join(data_dir, "menus-recent-older.png")
    for path, colour in ((newest, (255, 0, 0)), (older, (0, 0, 255))):
        os.makedirs(os.path.dirname(path), exist_ok=True)
        Image.new("RGB", (40, 30), colour).save(path)
    with open(os.path.join(data_dir, "settings.ini"), "w", encoding="utf-8") as f:
        f.write(f"recent={newest}\nrecent={older}\n")
    return newest, older


def run_recent(app, run, paths):
    """The File menu lists the recent files the settings name and opens
    the one chosen: by mouse the older, which then moves to the top, then
    by keyboard (its number, now 2) the other."""
    file_menu = [i for i, (t, _) in enumerate(run.tree) if t == "&File"][0]
    entries = run.tree[file_menu][1]
    app.click_title(file_menu)
    pops = app.popups()
    shown = app.shown_entries(entries, pops[-1]) if pops else []
    recent = [e for e in shown if e.get("command", "").startswith("Recent(")]
    run.expect(len(recent) == len(paths), f"File lists {len(paths)} recent files, found {len(recent)}")
    if len(recent) != len(paths):
        run.save(app.capture_with_menus(), "recent-file")
        app.alt_tap()
        return
    app.hover_item(entries, "Recent(0)")
    run.expect(run.status_text() > 0, "the status bar describes a recent file")
    run.save(app.capture_with_menus(), "recent-file")

    def opened(path, before):
        """Whether the app opened `path`: the title names it and no
        message box showed."""
        return os.path.basename(path) in app.title() and len(app.messages()) == before

    before = len(app.messages())
    app.click_item(entries, "Recent(1)", settle=1.0)
    run.expect(not app.popups(), "mouse Recent(1): the menus closed")
    run.expect(opened(paths[1], before), f"mouse Recent(1): opens {paths[1]}")
    before = len(app.messages())
    app.key(ord("F"), alt=True, settle=0.2)
    app.key(ord("2"), settle=1.0)
    run.expect(not app.popups(), "keyboard Recent(1): the menus closed")
    run.expect(opened(paths[0], before), f"keyboard Recent(1): opens {paths[0]}")


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--exe", required=True)
    ap.add_argument("--out", required=True, help="folder for the captures")
    ap.add_argument("--monitor", type=int, action="append", help="monitor index; repeat for several (default 0)")
    ap.add_argument("--presenter", default="gdi")
    ap.add_argument("--only", nargs="*", help="item runs only for these commands (as in ORDER)")
    ap.add_argument("--skip", nargs="*", default=[], choices=PARTS)
    a = ap.parse_args()
    os.makedirs(a.out, exist_ok=True)
    colours = theme_colours()
    failed = []
    for mon in a.monitor or [0]:
        l, t, r, b, _ = appdrive.monitors()[mon]
        parts = [p for p in PARTS if p not in a.skip]
        if a.only:
            parts = [p for p in parts if p in ("mouse", "keyboard")]
        for part in parts:
            themes = THEMES if part == "looks" else THEMES[:1]
            for theme, const, letter in themes:
                data_dir = tempfile.mkdtemp(prefix="paintSimple-menus-")
                paths = seed_recent(data_dir) if part == "recent" else None
                app = appdrive.App(a.exe, presenter=a.presenter, monitor=mon, data_dir=data_dir,
                                   args=("--updates-port", str(CLOSED_PORT)))
                run = Run(app, a.out, f"m{mon}-{part}")
                run.monitor_rect = (l, t, r, b)
                run.all_colours = colours
                run.colours = colours["CLASSIC_LIGHT"]
                try:
                    print(f"monitor {mon}: {part} {theme if part == 'looks' else ''}", flush=True)
                    if letter != "c":
                        set_theme(app, run, letter)
                    if part == "looks":
                        run_looks(app, run, theme, colours[const])
                    elif part == "navigation":
                        run_navigation(app, run)
                    elif part == "scrollbars":
                        run_scrollbars(app, run)
                    elif part == "recent":
                        run_recent(app, run, paths)
                    else:
                        run_items(app, run, part, a.only)
                finally:
                    if app.proc.poll() is None:
                        app.close()
                    shutil.rmtree(data_dir, ignore_errors=True)
                failed += run.failed
    for f in failed:
        print("FAILED:", f)
    print("ok" if not failed else f"{len(failed)} failed")
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
