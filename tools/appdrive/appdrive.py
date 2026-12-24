"""Drive paintSimple without touching the real cursor or keyboard focus.

Opens the app unfocused (`--noactivate`) at a chosen place, posts mouse
messages to its windows, captures it with PrintWindow and closes it. The
capture uses PW_RENDERFULLCONTENT, which reads DWM's copy of the window,
so it is right even while other windows cover the app; a screen grab is
not. The window opens on the monitor asked for, in a corner the real
cursor is not over (`window_corner` says why). `App` wakes the
displays when Windows has turned them off, with a mouse move of zero
pixels through SendInput, the one real input appdrive sends, and fails
when the monitor asked for is not connected (`wake_displays`).

    py -3 tools/appdrive/appdrive.py --exe target/release/paintSimple.exe \
        --color 16 --stroke "20,20 26,23 32,26" --out stroke.png

As a module (run with `py -3`; needs Pillow):

    app = App(exe, presenter="gdi", monitor=0)
    app.pick_color(16)
    app.stroke([(20, 20), (26, 23)])
    app.capture(view_only=True).save("out.png")
    app.close()

Stroke points are image pixels as the app opens: 100% zoom, not
scrolled. The colour box, tool box and options box positions mirror
`Layout::swatch`, `Layout::tool` and `Layout::option` in
crates/app/src/chrome.rs, and the image's place in the view mirrors
`View::origin` in crates/core/src/view.rs (centred on an axis where it
fits with the pad of crates/app/src/ui.rs, else pad in from the edge);
change them here when those change. The image's size is the app's
default or the `--size` passed, and `App.image` must be set after a
step that changes it. Typing goes in as posted WM_CHAR, Enter as a posted
WM_KEYDOWN (`type_text`). Mouse modifiers travel in the messages'
wParam; for keys the app reads Ctrl and Shift with `GetKeyState`, which
`key` sets in the app's own input state for the moment of the key.
`compare.py` beside this file runs one scenario in both presenters and
compares the captures.

The menus: the app's chrome starts below its menu bar (`menu_bar_h`).
`menu_tree` reads the bar's menus from crates/app/src/commands.rs;
`click_title`, `hover_title`, `click_item`, `hover_item` and
`drag_to_item` work them with posted mouse messages, finding each row
from the menu metrics of crates/app/src/menu.rs (`MENU_*` here; change
them when those change). `key` with `alt=True` posts an Alt+key as
Windows does (WM_SYSKEYDOWN, WM_SYSKEYUP), `alt_tap` and `f10` give the
bar the focus. `popups` lists the open menus' windows and
`capture_with_menus` captures the window with them over it.

The app runs `--unattended` with a `--data-dir` of its own (a fresh
temporary folder unless one is given), so the owner's settings and crash
recovery are not touched and no message box or file dialog shows: each
message box is logged (`messages`) and answered from a queue (`answer`),
No or OK when it is empty, so `close` discards unsaved changes; file
dialogs take paths queued with `file`. `command` runs a menu command and
`drop` drops a file on the window, both through `WM_COPYDATA`
(`files::test_command` in crates/app/src/files.rs).

Dialogs and tool windows are the app's own top-level windows, found by
class (`windows`, `wait_window`): `open_dialog` runs a command that
opens a modal dialog without waiting for it to close; `key`, `char`,
`mnemonic` and `click` drive it (`key` takes the window as `hwnd`);
`capture_window` captures it;
`look_active` draws a caption active, which `--noactivate` otherwise
leaves inactive. `dialogs.py` beside this file captures the frame and
every dialog in each theme.
"""
import argparse
import ctypes
import ctypes.wintypes as wt
import os
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time

from PIL import Image

u32 = ctypes.WinDLL("user32", use_last_error=True)
gdi = ctypes.WinDLL("gdi32")
shcore = ctypes.WinDLL("shcore")
# Per-monitor-v2, as the app is, so coordinates are physical pixels.
u32.SetProcessDpiAwarenessContext(ctypes.c_void_p(-4))

MONITORENUMPROC = ctypes.WINFUNCTYPE(wt.BOOL, wt.HMONITOR, wt.HDC, ctypes.POINTER(wt.RECT), wt.LPARAM)
WNDENUMPROC = ctypes.WINFUNCTYPE(wt.BOOL, wt.HWND, wt.LPARAM)
u32.PostMessageW.argtypes = [wt.HWND, wt.UINT, wt.WPARAM, wt.LPARAM]
u32.FindWindowExW.argtypes = [wt.HWND, wt.HWND, wt.LPCWSTR, wt.LPCWSTR]
u32.FindWindowExW.restype = wt.HWND
u32.GetDC.argtypes = [wt.HWND]
u32.GetDC.restype = wt.HDC
u32.ReleaseDC.argtypes = [wt.HWND, wt.HDC]
u32.PrintWindow.argtypes = [wt.HWND, wt.HDC, wt.UINT]
u32.MapWindowPoints.argtypes = [wt.HWND, wt.HWND, ctypes.c_void_p, wt.UINT]
u32.DrawTextW.argtypes = [wt.HDC, wt.LPCWSTR, ctypes.c_int, ctypes.POINTER(wt.RECT), wt.UINT]
u32.GetParent.argtypes = [wt.HWND]
u32.GetParent.restype = wt.HWND
u32.IsWindowVisible.argtypes = [wt.HWND]
u32.GetDpiForWindow.argtypes = [wt.HWND]
u32.IsWindow.argtypes = [wt.HWND]
u32.GetWindowRect.argtypes = [wt.HWND, ctypes.POINTER(wt.RECT)]
u32.GetClientRect.argtypes = [wt.HWND, ctypes.POINTER(wt.RECT)]
u32.ClientToScreen.argtypes = [wt.HWND, ctypes.POINTER(wt.POINT)]
u32.ScreenToClient.argtypes = [wt.HWND, ctypes.POINTER(wt.POINT)]
u32.GetClassNameW.argtypes = [wt.HWND, wt.LPWSTR, ctypes.c_int]
u32.GetWindowThreadProcessId.argtypes = [wt.HWND, ctypes.POINTER(wt.DWORD)]
gdi.CreateCompatibleDC.argtypes = [wt.HDC]
gdi.CreateCompatibleDC.restype = wt.HDC
gdi.CreateCompatibleBitmap.argtypes = [wt.HDC, ctypes.c_int, ctypes.c_int]
gdi.CreateCompatibleBitmap.restype = wt.HBITMAP
gdi.SelectObject.argtypes = [wt.HDC, wt.HGDIOBJ]
gdi.SelectObject.restype = wt.HGDIOBJ
gdi.CreateFontW.argtypes = [ctypes.c_int] * 5 + [wt.DWORD] * 8 + [wt.LPCWSTR]
gdi.CreateFontW.restype = wt.HFONT
gdi.GetDIBits.argtypes = [wt.HDC, wt.HBITMAP, wt.UINT, wt.UINT, ctypes.c_void_p, ctypes.c_void_p, wt.UINT]
gdi.DeleteObject.argtypes = [wt.HGDIOBJ]
gdi.DeleteDC.argtypes = [wt.HDC]
k32 = ctypes.WinDLL("kernel32")
u32.AttachThreadInput.argtypes = [wt.DWORD, wt.DWORD, wt.BOOL]

u32.SendMessageW.argtypes = [wt.HWND, wt.UINT, wt.WPARAM, wt.LPARAM]
u32.SendMessageW.restype = ctypes.c_ssize_t
u32.GetWindowTextW.argtypes = [wt.HWND, wt.LPWSTR, ctypes.c_int]

WM_CLOSE, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_COPYDATA = 0x0010, 0x0200, 0x020A, 0x004A
# `files::TEST_COMMAND` in crates/app/src/files.rs.
TEST_COMMAND = 0x7053_5443


class COPYDATASTRUCT(ctypes.Structure):
    _fields_ = [("dwData", ctypes.c_size_t), ("cbData", wt.DWORD), ("lpData", ctypes.c_void_p)]
WM_KEYDOWN, WM_KEYUP, WM_CHAR, VK_RETURN = 0x0100, 0x0101, 0x0102, 0x0D
WM_SYSKEYDOWN, WM_SYSKEYUP = 0x0104, 0x0105
VK_SHIFT, VK_CONTROL, VK_MENU, VK_ESCAPE, VK_PRIOR, VK_NEXT = 0x10, 0x11, 0x12, 0x1B, 0x21, 0x22
VK_LEFT, VK_UP, VK_RIGHT, VK_DOWN, VK_F10, VK_F11 = 0x25, 0x26, 0x27, 0x28, 0x79, 0x7A
WM_LBUTTONDOWN, WM_LBUTTONUP, WM_RBUTTONDOWN, WM_RBUTTONUP = 0x0201, 0x0202, 0x0204, 0x0205
MK_LBUTTON, MK_RBUTTON, MK_SHIFT, MK_CONTROL = 0x0001, 0x0002, 0x0004, 0x0008
PW_RENDERFULLCONTENT = 2
WM_LBUTTONDBLCLK, WM_SYSCHAR, WM_NCHITTEST, WM_NCACTIVATE = 0x0203, 0x0106, 0x0084, 0x0086
# The window classes of crates/app/src/panel.rs.
DIALOG, TOOL, DROP_LIST = "paintSimple.Dialog", "paintSimple.Tool", "paintSimple.DropList"

# crates/app/src/chrome.rs, in pixels at 100%.
STATUS_H, COLORBOX_H, SWATCH, SWATCH_LEFT, SWATCH_TOP, SWATCH_COLUMNS = 20, 38, 16, 40, 4, 14
# `Layout::current_colors`: 32 x 32 at (4, SWATCH_TOP) in the colour box.
CURRENT_COLORS_CENTRE = (4 + 16, SWATCH_TOP + 16)
# `Layout::alpha_bar`: the opacity sliders right of the palette, level
# with its rows; inside a one-pixel frame, a step a pixel, step 0
# transparent and step 128 opaque.
ALPHA_LEFT, ALPHA_ROW_H, ALPHA_STEPS = SWATCH_LEFT + SWATCH_COLUMNS * SWATCH + 4, 16, 129
# View > Color Box in Tool Box (`Layout` with `vertical`): the colour box
# at the foot of the tool box's column, turned a quarter anticlockwise and
# centred across the column's width; from its foot, 4 pixels, the current
# colours (32), 4, the palette's 14 rows of V_SWATCH, 4, the sliders.
TOOLBOX_COLUMN_W, V_SWATCH = 56, 16
TOOL_BUTTON, TOOL_MARGIN = 25, 3
# The tool box's order: `ToolId::ALL` in crates/core/src/editor/mod.rs.
TOOLS = [
    "free-form-select", "select", "eraser", "fill", "pick-color", "magnifier", "pencil", "brush",
    "airbrush", "text", "line", "curve", "rectangle", "polygon", "ellipse", "rounded-rectangle",
]
# crates/app/src/ui.rs: the view's pad around the image, at 100%.
PAD = 4
# crates/app/src/args.rs: the image's size when no --size is given.
DEFAULT_IMAGE = (683, 384)
# crates/app/src/chrome.rs: the options box's inside top-left corner
# (`Layout::options_box` plus its border), and each chooser's items as
# (x, y, w, h) from that corner (`*_ITEMS`), at 100%.
OPTIONS_INSIDE = (TOOL_MARGIN + 4 + 1, TOOL_MARGIN + 9 * TOOL_BUTTON + 3 + 1)
OPTION_ITEMS = {
    "transparency": [(0, 3, 39, 27), (0, 35, 39, 27)],
    "eraser": [(0, 0, 39, 16), (0, 16, 39, 16), (0, 32, 39, 16), (0, 48, 39, 16)],
    "magnifier": [(0, 2, 39, 13), (0, 18, 39, 13), (0, 34, 39, 13), (0, 50, 39, 13), (0, 64, 39, 2)],
    "brush": [(x, y, 10, 10) for y in (3, 19, 35, 51) for x in (1, 14, 27)],
    "airbrush": [(1, 5, 16, 23), (21, 5, 16, 23), (7, 37, 24, 23)],
    "stroke": [(0, 0, 39, 12), (0, 13, 39, 12), (0, 26, 39, 12), (0, 39, 39, 12), (0, 52, 39, 12)],
    "fill-style": [(0, 0, 39, 21), (0, 21, 39, 21), (0, 42, 39, 21)],
}
# crates/app/src/menu.rs, in pixels at 100%: space either side of a title
# on the bar, a menu's frame, an item's and a separator's height.
MENU_TITLE_PAD, MENU_FRAME, MENU_ROW_H, MENU_SEPARATOR_H = 6, 3, 17, 9
MENU_CLASS = "paintSimple.Menu"
COMMANDS_RS = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "crates", "app", "src", "commands.rs")


def menu_tree():
    """The menu bar as crates/app/src/commands.rs defines it: a list of
    (title, entries), each entry a dict with `kind` ("command",
    "submenu", "separator" or "recent"), `label` (with its `&`),
    `shortcut`, `command` (the `Command` variant's text) and, for a
    submenu, `items`. Read from the source, so it never goes stale."""
    src = open(COMMANDS_RS, encoding="utf-8").read()
    blocks = dict(re.findall(r"const (\w+): &\[Item\] = &\[(.*?)\n\];", src, re.S))
    token = re.compile(
        r'cmd\(\s*"((?:[^"\\]|\\.)*)",\s*"([^"]*)",\s*Command::(\w+(?:\(ThemeId::\w+\))?)'
        r'|Item::Submenu \{ label: "([^"]*)", items: (\w+)'
        r"|Item::(Separator|RecentFiles)"
    )

    def entries(name):
        out = []
        for m in token.finditer(blocks[name]):
            if m.group(1) is not None:
                # A label's quotes are escaped in the Rust source.
                label = m.group(1).replace('\\"', '"')
                out.append({"kind": "command", "label": label, "shortcut": m.group(2), "command": m.group(3)})
            elif m.group(4) is not None:
                out.append({"kind": "submenu", "label": m.group(4), "items": entries(m.group(5))})
            else:
                out.append({"kind": "separator" if m.group(6) == "Separator" else "recent"})
        return out

    bar = re.search(r"pub const MENUS: &\[\(&str, &\[Item\]\)\] =\s*&\[(.*?)\];", src, re.S).group(1)
    return [(t, entries(n)) for t, n in re.findall(r'\("([^"]*)", (\w+)\)', bar)]


def mnemonic(label):
    """The character after a label's `&`, lower-cased, as `commands::mnemonic`."""
    i = label.find("&")
    return label[i + 1].lower() if 0 <= i < len(label) - 1 and label[i + 1] != "&" else None


def text_width(text, dpi):
    """`text`'s width in the app's menu and status font at `dpi`, `&`
    prefixes left out, as the app measures it (`make_font` in ui.rs,
    DrawTextW with DT_CALCRECT)."""
    font = gdi.CreateFontW(-((8 * dpi + 36) // 72), 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3, 0, "Microsoft Sans Serif")
    dc = gdi.CreateCompatibleDC(None)
    old = gdi.SelectObject(dc, font)
    r = wt.RECT()
    u32.DrawTextW(dc, text, -1, ctypes.byref(r), 0x400 | 0x20)  # DT_CALCRECT | DT_SINGLELINE
    gdi.SelectObject(dc, old)
    gdi.DeleteDC(dc)
    gdi.DeleteObject(font)
    return r.right - r.left


def process_windows(pid):
    """The process's visible top-level windows, top of the z-order first,
    as (hwnd, class name)."""
    found = []

    def cb(h, lp):
        p = wt.DWORD()
        u32.GetWindowThreadProcessId(h, ctypes.byref(p))
        if p.value == pid and u32.IsWindowVisible(h):
            buf = ctypes.create_unicode_buffer(64)
            u32.GetClassNameW(h, buf, 64)
            found.append((h, buf.value))
        return True

    u32.EnumWindows(WNDENUMPROC(cb), 0)
    return found


def window_rect(hwnd):
    r = wt.RECT()
    u32.GetWindowRect(hwnd, ctypes.byref(r))
    return r.left, r.top, r.right, r.bottom


def capture_window(hwnd):
    """A window as DWM composes it (PrintWindow, PW_RENDERFULLCONTENT)."""
    l, t, r, b = window_rect(hwnd)
    w, h = r - l, b - t
    sdc = u32.GetDC(None)
    mdc = gdi.CreateCompatibleDC(sdc)
    bmp = gdi.CreateCompatibleBitmap(sdc, w, h)
    gdi.SelectObject(mdc, bmp)
    try:
        if not u32.PrintWindow(hwnd, mdc, PW_RENDERFULLCONTENT):
            raise RuntimeError("PrintWindow failed")
        # BITMAPINFOHEADER: 32 bpp, top-down (negative height).
        hdr = (ctypes.c_uint32 * 10)(40, w, (-h) & 0xFFFFFFFF, 1 | (32 << 16), 0, 0, 0, 0, 0, 0)
        buf = ctypes.create_string_buffer(w * h * 4)
        gdi.GetDIBits(mdc, bmp, 0, h, buf, hdr, 0)
    finally:
        gdi.DeleteObject(bmp)
        gdi.DeleteDC(mdc)
        u32.ReleaseDC(None, sdc)
    return Image.frombuffer("RGB", (w, h), buf.raw, "raw", "BGRX", 0, 1)


def monitors():
    """(left, top, right, bottom, dpi) of each monitor, in enumeration order."""
    out = []

    def cb(h, dc, r, lp):
        dx, dy = ctypes.c_uint(), ctypes.c_uint()
        shcore.GetDpiForMonitor(h, 0, ctypes.byref(dx), ctypes.byref(dy))
        rr = r.contents
        out.append((rr.left, rr.top, rr.right, rr.bottom, dx.value))
        return True

    u32.EnumDisplayMonitors(None, None, MONITORENUMPROC(cb), 0)
    return out


class _GUID(ctypes.Structure):
    _fields_ = [("d1", wt.DWORD), ("d2", wt.WORD), ("d3", wt.WORD), ("d4", ctypes.c_ubyte * 8)]


class _PowerSetting(ctypes.Structure):
    """POWERBROADCAST_SETTING with a DWORD of data."""

    _fields_ = [("guid", _GUID), ("length", wt.DWORD), ("data", wt.DWORD)]


_WNDPROC = ctypes.WINFUNCTYPE(ctypes.c_ssize_t, wt.HWND, wt.UINT, wt.WPARAM, wt.LPARAM)


class _WNDCLASSW(ctypes.Structure):
    _fields_ = [("style", wt.UINT), ("proc", _WNDPROC), ("cls_extra", ctypes.c_int), ("wnd_extra", ctypes.c_int),
                ("instance", wt.HINSTANCE), ("icon", wt.HICON), ("cursor", wt.HANDLE), ("background", wt.HBRUSH),
                ("menu", wt.LPCWSTR), ("name", wt.LPCWSTR)]


u32.DefWindowProcW.argtypes = [wt.HWND, wt.UINT, wt.WPARAM, wt.LPARAM]
u32.DefWindowProcW.restype = ctypes.c_ssize_t
u32.CreateWindowExW.argtypes = [wt.DWORD, wt.LPCWSTR, wt.LPCWSTR, wt.DWORD, ctypes.c_int, ctypes.c_int,
                                ctypes.c_int, ctypes.c_int, wt.HWND, wt.HMENU, wt.HINSTANCE, wt.LPVOID]
u32.CreateWindowExW.restype = wt.HWND
u32.RegisterPowerSettingNotification.argtypes = [wt.HANDLE, ctypes.POINTER(_GUID), wt.DWORD]
u32.RegisterPowerSettingNotification.restype = wt.HANDLE
u32.UnregisterPowerSettingNotification.argtypes = [wt.HANDLE]
u32.PeekMessageW.argtypes = [ctypes.POINTER(wt.MSG), wt.HWND, wt.UINT, wt.UINT, wt.UINT]
u32.DispatchMessageW.argtypes = [ctypes.POINTER(wt.MSG)]
u32.DestroyWindow.argtypes = [wt.HWND]
k32.SetThreadExecutionState.argtypes = [wt.DWORD]

_CONSOLE_DISPLAY_STATE = _GUID(0x6FE69556, 0x704A, 0x47A0, (ctypes.c_ubyte * 8)(0x8F, 0x24, 0xC2, 0x8D, 0x93, 0x6F, 0xDA, 0x47))
_display = []


@_WNDPROC
def _display_proc(h, m, w, lp):
    WM_POWERBROADCAST, PBT_POWERSETTINGCHANGE = 0x0218, 0x8013
    if m == WM_POWERBROADCAST and w == PBT_POWERSETTINGCHANGE:
        _display.append(ctypes.cast(lp, ctypes.POINTER(_PowerSetting)).contents.data)
        return 1
    return u32.DefWindowProcW(h, m, w, lp)


def display_state():
    """The console display's power state: 0 off, 1 on, 2 dimmed, None
    when Windows sent none within 2 s. Registering for
    GUID_CONSOLE_DISPLAY_STATE makes Windows send the current state to
    the window registered, a message-only one here."""
    name = "appdrive.DisplayState"
    u32.RegisterClassW(ctypes.byref(_WNDCLASSW(proc=_display_proc, name=name)))
    hwnd = u32.CreateWindowExW(0, name, None, 0, 0, 0, 0, 0, wt.HWND(-3), None, None, None)
    _display.clear()
    reg = u32.RegisterPowerSettingNotification(hwnd, ctypes.byref(_CONSOLE_DISPLAY_STATE), 0)
    msg = wt.MSG()
    end = time.perf_counter() + 2
    while not _display and time.perf_counter() < end:
        while u32.PeekMessageW(ctypes.byref(msg), hwnd, 0, 0, 1):
            u32.DispatchMessageW(ctypes.byref(msg))
        time.sleep(0.005)
    u32.UnregisterPowerSettingNotification(reg)
    u32.DestroyWindow(hwnd)
    return _display[0] if _display else None


class _MOUSEINPUT(ctypes.Structure):
    _fields_ = [("dx", wt.LONG), ("dy", wt.LONG), ("data", wt.DWORD), ("flags", wt.DWORD), ("time", wt.DWORD),
                ("extra", ctypes.c_size_t)]


class _INPUT(ctypes.Structure):
    _fields_ = [("type", wt.DWORD), ("mi", _MOUSEINPUT)]


u32.SendInput.argtypes = [wt.UINT, ctypes.POINTER(_INPUT), ctypes.c_int]


def wake_displays():
    """Wake the displays if Windows has turned them off or dimmed them,
    keep them on until this process ends, and wait for the monitors to
    settle.

    With the displays off DWM composes late: a window that has just
    appeared captures black with PrintWindow for hundreds of
    milliseconds, so checks on menus and dialogs fail at random. Holding
    them on (ES_DISPLAY_REQUIRED) does not wake them; input does, and a
    mouse move of zero pixels is input that leaves the pointer where it
    is. A DisplayPort monitor may leave the desktop while it sleeps
    (whether and when is the monitor's choice) and come back seconds
    after the wake, moving windows as it does, so the monitor list must
    stop changing before a window is placed. A
    monitor switched off at its own button is not woken: Windows keeps
    composing for one that stays connected, and `App` reports one that
    left (DisplayPort ones do)."""
    state = display_state()
    if state in (0, 2):
        assert ctypes.sizeof(_INPUT) == 40, "INPUT's x64 layout"
        move = _INPUT(type=0, mi=_MOUSEINPUT(flags=0x0001))  # INPUT_MOUSE, MOUSEEVENTF_MOVE
        if u32.SendInput(1, ctypes.byref(move), ctypes.sizeof(_INPUT)) != 1:
            raise RuntimeError(f"SendInput failed ({ctypes.get_last_error()}), so the displays stay off: "
                               "wake them with any mouse or key input and run again")
        end = time.perf_counter() + 10
        while display_state() != 1:
            if time.perf_counter() > end:
                raise RuntimeError("the displays did not wake within 10 s: wake them and run again")
            time.sleep(0.2)
        steady_monitors(2.0)
        print("appdrive: woke the displays", file=sys.stderr)
    ES_CONTINUOUS, ES_DISPLAY_REQUIRED = 0x80000000, 0x00000002
    k32.SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED)


def steady_monitors(quiet, timeout=15.0):
    """`monitors()` once it has not changed for `quiet` seconds, or after
    `timeout` with the latest list."""
    last, since = monitors(), time.perf_counter()
    end = since + timeout
    while time.perf_counter() - since < quiet and time.perf_counter() < end:
        time.sleep(0.1)
        now = monitors()
        if now != last:
            last, since = now, time.perf_counter()
    return last


def monitor_at(index):
    """Monitor `index` of `monitors()`, failing with the list when there
    are fewer, as there are while a DisplayPort monitor is off."""
    found = monitors()
    if index >= len(found):
        shown = "; ".join(f"{i}: {r - l}x{b - t} at {l},{t}, {dpi} dpi" for i, (l, t, r, b, dpi) in enumerate(found))
        raise RuntimeError(f"monitor {index} is not connected; there are {len(found)}: {shown}. "
                           "A DisplayPort monitor that is switched off or asleep leaves the desktop.")
    return found[index]


def cursor_pos():
    """The real cursor's screen point."""
    p = wt.POINT()
    u32.GetCursorPos(ctypes.byref(p))
    return p.x, p.y


def window_corner(monitor, w, h, margin, cursor):
    """Where a `w` x `h` test window goes on `monitor` (left, top, right,
    bottom): `margin` in from its top-left corner, or from another corner
    when the real cursor would be over the window there.

    A window that appears under the real cursor gets a mouse move at the
    cursor from Windows. A menu that opens there takes it as the pointer
    moving onto the item under the cursor, which overrides the posted
    moves of a test: menus.py's highlight checks fail on whichever items
    lie under the cursor. With no corner clear, the first is used."""
    l, t, r, b = monitor
    corners = [(l + margin, t + margin), (r - margin - w, t + margin), (l + margin, b - margin - h), (r - margin - w, b - margin - h)]
    cx, cy = cursor
    for x, y in corners:
        if not (x <= cx < x + w and y <= cy < y + h):
            return x, y
    print(f"appdrive: the cursor at {cursor} is over every place for the window", file=sys.stderr)
    return corners[0]


def lparam(x, y):
    return ((y & 0xFFFF) << 16) | (x & 0xFFFF)


def client_size(hwnd):
    r = wt.RECT()
    u32.GetClientRect(hwnd, ctypes.byref(r))
    return r.right, r.bottom


class App:
    def __init__(
        self, exe, presenter="gdi", monitor=0, size=(900, 640), args=(), settle=0.8, data_dir=None,
        color_box_in_tool_box=False,
    ):
        wake_displays()
        l, t, r, b, dpi = monitor_at(monitor)
        self.monitors = monitors()
        # The app's UI scale: max(1, round(dpi / 96)).
        self.scale = max(1, (dpi + 48) // 96)
        s = self.scale
        x, y = window_corner((l, t, r, b), size[0] * s, size[1] * s, 60 * s, cursor_pos())
        pos = f"{x},{y},{size[0] * s},{size[1] * s}"
        self.own_data_dir = data_dir is None
        self.data_dir = tempfile.mkdtemp(prefix="paintSimple-appdrive-") if data_dir is None else data_dir
        # Without the key the program chooses where the colour box goes
        # from the main screen's height, which would make every capture
        # depend on the PC. A data folder whose settings already say is
        # left as it is: a test reopening it sees what it last chose.
        self.vertical = color_box_in_tool_box
        ini = os.path.join(self.data_dir, "settings.ini")
        text = open(ini, encoding="utf-8").read() if os.path.exists(ini) else ""
        found = re.search(r"^color-box-in-tool-box=(\d)", text, re.M)
        if found:
            self.vertical = found.group(1) == "1"
        else:
            with open(ini, "a", encoding="utf-8", newline="") as f:
                f.write(f"{'' if not text or text.endswith(chr(10)) else chr(10)}color-box-in-tool-box={int(color_box_in_tool_box)}\n")
        # CreateProcess does not resolve a relative path with forward slashes.
        cmd = [os.path.abspath(exe), "--presenter", presenter, "--noactivate", "--pos", pos]
        cmd += ["--unattended", "--data-dir", self.data_dir, *args]
        self.image = DEFAULT_IMAGE
        if "--size" in args:
            w, h = args[list(args).index("--size") + 1].split("x")
            self.image = (int(w), int(h))
        self.proc = subprocess.Popen(cmd)
        self.main = None
        for _ in range(500):
            self.main = self._find_main()
            if self.main:
                break
            time.sleep(0.01)
        if not self.main:
            self.proc.kill()
            raise RuntimeError("paintSimple.Main did not appear")
        area = u32.FindWindowExW(self.main, None, "paintSimple.CanvasArea", None)
        self.view = u32.FindWindowExW(area, None, "paintSimple.View", None)
        time.sleep(settle)

    def _find_main(self):
        found = []

        def cb(h, lp):
            p = wt.DWORD()
            u32.GetWindowThreadProcessId(h, ctypes.byref(p))
            buf = ctypes.create_unicode_buffer(64)
            u32.GetClassNameW(h, buf, 64)
            if p.value == self.proc.pid and buf.value == "paintSimple.Main":
                found.append(h)
            return True

        u32.EnumWindows(WNDENUMPROC(cb), 0)
        return found[0] if found else None

    def pick_color(self, index, right=False):
        """Click palette swatch `index` (14 to a row), left or right button."""
        s = self.scale
        _, ch = client_size(self.main)
        if self.vertical:
            x = ((TOOLBOX_COLUMN_W - 2 * V_SWATCH) // 2 + (index // SWATCH_COLUMNS) * V_SWATCH + V_SWATCH // 2) * s
            y = ch - (STATUS_H + 4 + 32 + 4 + (index % SWATCH_COLUMNS) * V_SWATCH + V_SWATCH // 2) * s
        else:
            top = ch - STATUS_H * s - COLORBOX_H * s
            x = (SWATCH_LEFT + (index % SWATCH_COLUMNS) * SWATCH + SWATCH // 2) * s
            y = top + (SWATCH_TOP + (index // SWATCH_COLUMNS) * SWATCH + SWATCH // 2) * s
        down, up = (WM_RBUTTONDOWN, WM_RBUTTONUP) if right else (WM_LBUTTONDOWN, WM_LBUTTONUP)
        u32.PostMessageW(self.main, down, MK_RBUTTON if right else MK_LBUTTON, lparam(x, y))
        u32.PostMessageW(self.main, up, 0, lparam(x, y))

    def menu_bar_h(self):
        """The menu bar's height, the line under it included: the tool box
        and the canvas frame start below it, and the canvas area sits
        inside the frame's 2-pixel bevel (`Layout::new`)."""
        area = u32.GetParent(self.view)
        p = wt.POINT(0, 0)
        u32.MapWindowPoints(area, self.main, ctypes.byref(p), 1)
        return p.y - 2 * self.scale

    def pick_tool(self, tool):
        """Click a tool button, by name from TOOLS or by index."""
        i = TOOLS.index(tool) if isinstance(tool, str) else tool
        s = self.scale
        x = (TOOL_MARGIN + (i % 2) * TOOL_BUTTON + TOOL_BUTTON // 2) * s
        y = self.menu_bar_h() + (TOOL_MARGIN + (i // 2) * TOOL_BUTTON + TOOL_BUTTON // 2) * s
        u32.PostMessageW(self.main, WM_LBUTTONDOWN, MK_LBUTTON, lparam(x, y))
        u32.PostMessageW(self.main, WM_LBUTTONUP, 0, lparam(x, y))

    def pick_option(self, chooser, index, settle=0.1):
        """Click item `index` of a chooser in the options box (a key of
        OPTION_ITEMS); the chosen tool must be one that shows it."""
        s = self.scale
        ix, iy, w, h = OPTION_ITEMS[chooser][index]
        x = (OPTIONS_INSIDE[0] + ix) * s + w * s // 2
        y = self.menu_bar_h() + (OPTIONS_INSIDE[1] + iy) * s + h * s // 2
        u32.PostMessageW(self.main, WM_LBUTTONDOWN, MK_LBUTTON, lparam(x, y))
        u32.PostMessageW(self.main, WM_LBUTTONUP, 0, lparam(x, y))
        time.sleep(settle)

    def hover_chrome(self, x, y, settle=0.1):
        """Move the pointer over main-window client point x, y (physical
        pixels) with no button held, as over a tool button.

        The status bar's tool description is gone before a capture runs,
        for the reason `hover` gives: Windows answers the app's
        WM_MOUSELEAVE request at once while the real pointer is elsewhere.
        """
        u32.PostMessageW(self.main, WM_MOUSEMOVE, 0, lparam(x, y))
        time.sleep(settle)

    def capture_client(self):
        """The main window's client area, as DWM composes it."""
        img = self.capture()
        r = wt.RECT()
        u32.GetWindowRect(self.main, ctypes.byref(r))
        p = wt.POINT(0, 0)
        u32.ClientToScreen(self.main, ctypes.byref(p))
        w, h = client_size(self.main)
        x, y = p.x - r.left, p.y - r.top
        return img.crop((x, y, x + w, y + h))

    def hover(self, x, y, settle=0.2):
        """Move the pointer over image point x, y with no button held.

        What a hover shows (the eraser's frame, a brush's tip) is gone by
        the time a capture runs: the app asks for WM_MOUSELEAVE on the
        first move, and Windows posts it at once while the real pointer is
        elsewhere. Test hover previews in paint-core's editor tests.
        """
        u32.PostMessageW(self.view, WM_MOUSEMOVE, 0, lparam(*self.image_to_view(x, y)))
        time.sleep(settle)

    def image_to_view(self, x, y):
        """The view-client point of image point x, y at 100%, unscrolled."""
        pad = PAD * self.scale
        vw, vh = client_size(self.view)

        def origin(view, image):
            return (view - image) // 2 if image + 2 * pad <= view else pad

        return origin(vw, self.image[0]) + x, origin(vh, self.image[1]) + y

    def stroke(self, points, right=False, ctrl=False, shift=False, settle=0.3):
        """Press at the first point, move through the rest, release; Ctrl
        and Shift held throughout as the messages report them."""
        self.press(*points[0], right=right, ctrl=ctrl, shift=shift)
        for p in points[1:]:
            self.move(*p)
        self.release(*points[-1], settle=settle)

    def press(self, x, y, right=False, ctrl=False, shift=False, settle=0.0):
        """Press at image point x, y and keep the button held, so a capture
        can show a drag in progress; `move` and `release` go on from it."""
        held = (MK_RBUTTON if right else MK_LBUTTON) | (MK_CONTROL if ctrl else 0) | (MK_SHIFT if shift else 0)
        self._held = (right, held)
        u32.PostMessageW(self.view, WM_RBUTTONDOWN if right else WM_LBUTTONDOWN, held, lparam(*self.image_to_view(x, y)))
        time.sleep(settle)

    def move(self, x, y, settle=0.0):
        """Move the pointer to image point x, y with the pressed button held."""
        u32.PostMessageW(self.view, WM_MOUSEMOVE, self._held[1], lparam(*self.image_to_view(x, y)))
        time.sleep(settle)

    def release(self, x, y, settle=0.3):
        right, held = self._held
        # The release's wParam no longer has the button, but has the keys.
        keys = held & (MK_CONTROL | MK_SHIFT)
        u32.PostMessageW(self.view, WM_RBUTTONUP if right else WM_LBUTTONUP, keys, lparam(*self.image_to_view(x, y)))
        time.sleep(settle)

    def key(self, vk, ctrl=False, shift=False, alt=False, settle=0.3, hwnd=None):
        """Press and release virtual key `vk` in the main window (or in
        window `hwnd`, a dialog's), with Ctrl, Shift and Alt down as the
        app's GetKeyState sees them. With Alt, the keys are system keys,
        Alt's own press and release around them, as Windows sends Alt+F.

        This thread joins the app's input state (AttachThreadInput), marks
        the modifiers down there (SetKeyboardState), posts the key, waits
        for the app to take it, and puts the state back. The real keyboard,
        the cursor and the focus are left alone. The app's message loop
        turns a posted key into its character (TranslateMessage), as it
        does a real one.
        """
        if alt:
            # lParam bit 29: Alt is down; bits 30 and 31 mark a release.
            sys_down, sys_up = 1 | (1 << 29), 1 | (1 << 29) | (3 << 30)
            msgs = [(WM_SYSKEYDOWN, VK_MENU, sys_down), (WM_SYSKEYDOWN, vk, sys_down), (WM_SYSKEYUP, vk, sys_up)]
            msgs.append((WM_KEYUP, VK_MENU, 1 | (3 << 30)))
        else:
            msgs = [(WM_KEYDOWN, vk, 1), (WM_KEYUP, vk, 1 | (3 << 30))]
        self.post_keys(msgs, ctrl=ctrl, shift=shift, alt=alt, settle=settle, hwnd=hwnd)

    def alt_tap(self, settle=0.3, hwnd=None):
        """Press and release Alt alone, which gives the menu bar the
        keyboard focus or takes it away."""
        down, up = 1 | (1 << 29), 1 | (1 << 29) | (3 << 30)
        msgs = [(WM_SYSKEYDOWN, VK_MENU, down), (WM_SYSKEYUP, VK_MENU, up)]
        self.post_keys(msgs, alt=True, settle=settle, hwnd=hwnd)

    def f10(self, settle=0.3, hwnd=None):
        """F10, which Windows sends as a system key: as Alt alone."""
        msgs = [(WM_SYSKEYDOWN, VK_F10, 1), (WM_SYSKEYUP, VK_F10, 1 | (3 << 30))]
        self.post_keys(msgs, settle=settle, hwnd=hwnd)

    def post_keys(self, msgs, ctrl=False, shift=False, alt=False, settle=0.3, hwnd=None):
        """Post key messages (msg, vk, lParam) to the main window (or to
        window `hwnd`) with the modifiers down in the app's input state,
        as `key` describes."""
        tid = u32.GetWindowThreadProcessId(self.main, None)
        me = k32.GetCurrentThreadId()
        if not u32.AttachThreadInput(me, tid, True):
            raise RuntimeError("AttachThreadInput failed")
        try:
            state = (ctypes.c_ubyte * 256)()
            u32.GetKeyboardState(state)
            saved = bytes(state)
            state[VK_CONTROL] = 0x80 if ctrl else 0
            state[VK_SHIFT] = 0x80 if shift else 0
            state[VK_MENU] = 0x80 if alt else 0
            u32.SetKeyboardState(state)
            for msg, vk, lp in msgs:
                u32.PostMessageW(hwnd or self.main, msg, vk, lp)
            # The app reads the state when it takes the message, so the
            # state stays until then.
            time.sleep(settle)
            u32.SetKeyboardState((ctypes.c_ubyte * 256).from_buffer_copy(saved))
        finally:
            u32.AttachThreadInput(me, tid, False)

    # ---- Menus. Titles sit side by side from the bar's left edge, each
    # its text's width plus MENU_TITLE_PAD either side; a menu's rows
    # follow its entries from MENU_FRAME down (`menu::layout`). The
    # popups are windows of MENU_CLASS, so clicks on items are posted to
    # them, in their own client coordinates.

    def title_point(self, i):
        """The middle of title `i` on the menu bar, in main-window client
        pixels."""
        dpi = u32.GetDpiForWindow(self.main)
        pad = MENU_TITLE_PAD * self.scale
        left = 0
        for title, _ in menu_tree()[:i]:
            left += text_width(title, dpi) + 2 * pad
        return left + (text_width(menu_tree()[i][0], dpi) + 2 * pad) // 2, self.menu_bar_h() // 2

    def popups(self):
        """The open menus' windows, the bar's menu first."""
        return [h for h, c in reversed(process_windows(self.proc.pid)) if c == MENU_CLASS]

    def shown_entries(self, entries, popup):
        """`entries` as `popup` shows them, the recent files expanded into
        items and a separator. The source does not list them, so their
        number comes from the popup's height."""
        s = self.scale
        row, sep = MENU_ROW_H * s, MENU_SEPARATOR_H * s
        fixed = sum(sep if e["kind"] == "separator" else row for e in entries if e["kind"] != "recent")
        _, t, _, b = window_rect(popup)
        extra = (b - t) - 2 * MENU_FRAME * s - fixed
        recent = (extra - sep) // row if extra > 0 else 0
        out = []
        for e in entries:
            if e["kind"] != "recent":
                out.append(e)
                continue
            out += [{"kind": "command", "label": f"&{i + 1} ", "command": f"Recent({i})"} for i in range(recent)]
            if recent:
                out.append({"kind": "separator"})
        return out

    def item_rect(self, entries, k, popup):
        """Entry `k` as (top, bottom) in `popup`'s client pixels: `k`
        indexes `entries` (the source's list), or names a shown command,
        "Recent(0)" for the newest recent file."""
        s = self.scale
        target = entries[k] if isinstance(k, int) else None
        y = MENU_FRAME * s
        for e in self.shown_entries(entries, popup):
            h = (MENU_SEPARATOR_H if e["kind"] == "separator" else MENU_ROW_H) * s
            if e is target or (target is None and e.get("command") == k):
                return y, y + h
            y += h
        raise IndexError(k)

    def item_point(self, entries, k, level=-1):
        """The popup window at `level` (the last open by default) and the
        middle of its entry `k`, in its client pixels."""
        popup = self.popups()[level]
        top, bottom = self.item_rect(entries, k, popup)
        l, _, r, _ = window_rect(popup)
        return popup, (r - l) // 2, (top + bottom) // 2

    def click_title(self, i, settle=0.3):
        """Click title `i` on the menu bar: opens its menu, or closes it if
        it is open. With a menu open, `hover_title` switches menus: a
        click after it closes the one it opened, as in Windows."""
        x, y = self.title_point(i)
        u32.PostMessageW(self.main, WM_LBUTTONDOWN, MK_LBUTTON, lparam(x, y))
        u32.PostMessageW(self.main, WM_LBUTTONUP, 0, lparam(x, y))
        time.sleep(settle)

    def hover_title(self, i, settle=0.3):
        """Move the pointer onto title `i`: it is highlighted, and while a
        menu is open, its menu opens instead."""
        x, y = self.title_point(i)
        u32.PostMessageW(self.main, WM_MOUSEMOVE, 0, lparam(x, y))
        time.sleep(settle)

    def hover_item(self, entries, k, level=-1, settle=0.2):
        """Move the pointer onto entry `k` of the menu at `level`."""
        popup, x, y = self.item_point(entries, k, level)
        u32.PostMessageW(popup, WM_MOUSEMOVE, 0, lparam(x, y))
        time.sleep(settle)

    def click_item(self, entries, k, level=-1, settle=0.4):
        """Move onto entry `k` of the menu at `level` and click it."""
        popup, x, y = self.item_point(entries, k, level)
        u32.PostMessageW(popup, WM_MOUSEMOVE, 0, lparam(x, y))
        u32.PostMessageW(popup, WM_LBUTTONDOWN, MK_LBUTTON, lparam(x, y))
        u32.PostMessageW(popup, WM_LBUTTONUP, 0, lparam(x, y))
        time.sleep(settle)

    def drag_to_item(self, title, entries, k, settle=0.4):
        """Press on title `title`, move down onto entry `k` of its menu and
        release there, as one drag."""
        x, y = self.title_point(title)
        u32.PostMessageW(self.main, WM_MOUSEMOVE, 0, lparam(x, y))
        u32.PostMessageW(self.main, WM_LBUTTONDOWN, MK_LBUTTON, lparam(x, y))
        time.sleep(0.2)
        popup, px, py = self.item_point(entries, k)
        u32.PostMessageW(popup, WM_MOUSEMOVE, MK_LBUTTON, lparam(px, py))
        u32.PostMessageW(popup, WM_LBUTTONUP, 0, lparam(px, py))
        time.sleep(settle)

    def capture_with_menus(self):
        """The window with its open menus over it, as on screen."""
        boxes = [(self.main, window_rect(self.main))] + [(h, window_rect(h)) for h in self.popups()]
        left, top = min(b[1][0] for b in boxes), min(b[1][1] for b in boxes)
        right, bottom = max(b[1][2] for b in boxes), max(b[1][3] for b in boxes)
        img = Image.new("RGB", (right - left, bottom - top), (255, 0, 255))
        for h, (l, t, _, _) in boxes:
            img.paste(capture_window(h), (l - left, t - top))
        return img

    def drag_alpha(self, k, steps, settle=0.2):
        """Drag opacity slider `k` (0 the left button's colour, 1 the
        right's) with the left button: pressed at the first of `steps`,
        moved through the rest, released at the last. A step past either
        end (below 0, above 128) holds the slider there."""
        s = self.scale
        _, ch = client_size(self.main)
        if self.vertical:
            x = ((TOOLBOX_COLUMN_W - 2 * ALPHA_ROW_H) // 2 + k * ALPHA_ROW_H + 4) * s
            bar_bottom = ch - (STATUS_H + 4 + 32 + 4 + SWATCH_COLUMNS * V_SWATCH + 4) * s
            pts = [(x, bar_bottom - (2 + i) * s) for i in steps]
        else:
            y = ch - STATUS_H * s - COLORBOX_H * s + (SWATCH_TOP + k * ALPHA_ROW_H + 4) * s
            pts = [((ALPHA_LEFT + 1 + i) * s, y) for i in steps]
        u32.PostMessageW(self.main, WM_LBUTTONDOWN, MK_LBUTTON, lparam(*pts[0]))
        for p in pts[1:]:
            u32.PostMessageW(self.main, WM_MOUSEMOVE, MK_LBUTTON, lparam(*p))
        u32.PostMessageW(self.main, WM_LBUTTONUP, 0, lparam(*pts[-1]))
        time.sleep(settle)

    def swap_colors(self, settle=0.1):
        """Click the current-colours area left of the palette, which swaps
        the foreground and background colours."""
        s = self.scale
        _, ch = client_size(self.main)
        if self.vertical:
            x, y = TOOLBOX_COLUMN_W // 2 * s, ch - (STATUS_H + 4 + 16) * s
        else:
            top = ch - STATUS_H * s - COLORBOX_H * s
            x, y = CURRENT_COLORS_CENTRE[0] * s, top + CURRENT_COLORS_CENTRE[1] * s
        u32.PostMessageW(self.main, WM_LBUTTONDOWN, MK_LBUTTON, lparam(x, y))
        u32.PostMessageW(self.main, WM_LBUTTONUP, 0, lparam(x, y))
        time.sleep(settle)

    def type_text(self, text, settle=0.3):
        """Type `text` into the main window, which passes it to the text
        tool: WM_CHAR for each UTF-16 unit, a posted Enter for "\\n"."""
        for ch in text:
            if ch == "\n":
                u32.PostMessageW(self.main, WM_KEYDOWN, VK_RETURN, 1)
                u32.PostMessageW(self.main, WM_KEYUP, VK_RETURN, 1 | (3 << 30))
                continue
            units = ch.encode("utf-16-le")
            for i in range(0, len(units), 2):
                u32.PostMessageW(self.main, WM_CHAR, int.from_bytes(units[i : i + 2], "little"), 1)
        time.sleep(settle)

    def wheel(self, notches, x, y, ctrl=True, settle=0.3):
        """Wheel notches (positive away from the user) at image point x, y."""
        p = wt.POINT(*self.image_to_view(x, y))
        u32.ClientToScreen(self.view, ctypes.byref(p))
        delta = (120 if notches > 0 else -120) & 0xFFFF
        keys = MK_CONTROL if ctrl else 0
        for _ in range(abs(notches)):
            u32.PostMessageW(self.main, WM_MOUSEWHEEL, (delta << 16) | keys, lparam(p.x, p.y))
        time.sleep(settle)

    def capture(self, view_only=False):
        """The window as DWM composes it; with view_only, the view's client area."""
        r = wt.RECT()
        u32.GetWindowRect(self.main, ctypes.byref(r))
        img = capture_window(self.main)
        if not view_only:
            return img
        p = wt.POINT(0, 0)
        u32.ClientToScreen(self.view, ctypes.byref(p))
        vw, vh = client_size(self.view)
        x, y = p.x - r.left, p.y - r.top
        return img.crop((x, y, x + vw, y + vh))

    def send(self, line, settle=0.3):
        """Sends a test command line (`verb argument`) through WM_COPYDATA;
        returns whether the app took it."""
        data = ctypes.create_unicode_buffer(line)
        cds = COPYDATASTRUCT(TEST_COMMAND, len(line) * 2, ctypes.cast(data, ctypes.c_void_p))
        taken = u32.SendMessageW(self.main, WM_COPYDATA, 0, ctypes.addressof(cds))
        time.sleep(settle)
        return bool(taken)

    def answer(self, a):
        """Queues the answer to the next message box: yes, no, cancel or ok."""
        return self.send(f"answer {a}", settle=0)

    def file(self, path=None):
        """Queues the path the next file dialog returns; None cancels it."""
        return self.send(f"file {path or ''}".rstrip(), settle=0)

    def command(self, name, settle=0.8):
        """Runs a command by a name `files::test_command` takes: new, open,
        save, save-as, exit, cut, copy, paste, copy-to, paste-from,
        get-colors, save-colors, select-all, check-for-updates (start the
        app with --updates-port, or it asks GitHub); the dialogs flip-rotate,
        stretch-skew, attributes, custom-zoom, edit-colors and about (use
        `open_dialog` for these: this call returns only once the dialog
        closes); the tool windows history, text-toolbar and show-thumbnail;
        and theme-<key>."""
        return self.send(f"command {name}", settle=settle)

    def drop(self, path, settle=0.8):
        """Drops a file on the window, as Explorer does."""
        return self.send(f"drop {os.path.abspath(path)}", settle=settle)

    def messages(self):
        """The message boxes shown so far: (text, answer) pairs."""
        try:
            with open(os.path.join(self.data_dir, "messages.log"), encoding="utf-8") as f:
                return [tuple(line.rstrip("\n").split("\t")) for line in f]
        except FileNotFoundError:
            return []

    # ---- Dialogs and tool windows.

    def windows(self, cls):
        """The app's visible top-level windows of class `cls` (DIALOG,
        TOOL or DROP_LIST), topmost first."""
        return [h for h, c in process_windows(self.proc.pid) if c == cls]

    def wait_window(self, cls, before=(), timeout=5.0, settle=0.3):
        """The first window of class `cls` not in `before` to appear."""
        end = time.time() + timeout
        while time.time() < end:
            new = [w for w in self.windows(cls) if w not in before]
            if new:
                time.sleep(settle)
                return new[0]
            time.sleep(0.02)
        raise RuntimeError(f"no new {cls} window appeared")

    def wait_closed(self, hwnd, timeout=5.0):
        end = time.time() + timeout
        while time.time() < end:
            if not u32.IsWindow(hwnd) or not u32.IsWindowVisible(hwnd):
                return
            time.sleep(0.02)
        raise RuntimeError("the window did not close")

    def open_dialog(self, name, settle=0.3):
        """Runs menu command `name` (`command`'s names) that opens a modal
        dialog, and returns the dialog's window. The app answers the
        WM_COPYDATA only once the command returns, when the dialog has
        closed, so it goes from a thread of its own."""
        before = self.windows(DIALOG)
        t = threading.Thread(target=self.send, args=(f"command {name}",), kwargs={"settle": 0}, daemon=True)
        t.start()
        return self.wait_window(DIALOG, before, settle=settle)

    def window_title(self, hwnd):
        buf = ctypes.create_unicode_buffer(256)
        u32.GetWindowTextW(hwnd, buf, 256)
        return buf.value

    def look_active(self, hwnd, active=True, settle=0.2):
        """Draws `hwnd`'s caption active (or inactive) without activating
        it: the app runs `--noactivate`, so its captions are otherwise
        drawn inactive."""
        u32.PostMessageW(hwnd, WM_NCACTIVATE, 1 if active else 0, 0)
        time.sleep(settle)

    def char(self, hwnd, text, settle=0.2):
        """Types `text` into window `hwnd` as posted WM_CHAR."""
        for ch in text:
            units = ch.encode("utf-16-le")
            for i in range(0, len(units), 2):
                u32.PostMessageW(hwnd, WM_CHAR, int.from_bytes(units[i : i + 2], "little"), 1)
        time.sleep(settle)

    def mnemonic(self, hwnd, ch, settle=0.2):
        """Alt+`ch` in window `hwnd`: the WM_SYSCHAR a dialog's mnemonic
        takes."""
        u32.PostMessageW(hwnd, WM_SYSCHAR, ord(ch), 1 | (1 << 29))
        time.sleep(settle)

    def click(self, hwnd, x, y, double=False, settle=0.2):
        """A left click at client point x, y of window `hwnd`."""
        u32.PostMessageW(hwnd, WM_MOUSEMOVE, 0, lparam(x, y))
        u32.PostMessageW(hwnd, WM_LBUTTONDOWN, MK_LBUTTON, lparam(x, y))
        u32.PostMessageW(hwnd, WM_LBUTTONUP, 0, lparam(x, y))
        if double:
            u32.PostMessageW(hwnd, WM_LBUTTONDBLCLK, MK_LBUTTON, lparam(x, y))
            u32.PostMessageW(hwnd, WM_LBUTTONUP, 0, lparam(x, y))
        time.sleep(settle)

    def drag(self, hwnd, points, settle=0.2):
        """Press at the first client point of window `hwnd`, move through
        the rest, release at the last."""
        u32.PostMessageW(hwnd, WM_LBUTTONDOWN, MK_LBUTTON, lparam(*points[0]))
        for p in points[1:]:
            u32.PostMessageW(hwnd, WM_MOUSEMOVE, MK_LBUTTON, lparam(*p))
        u32.PostMessageW(hwnd, WM_LBUTTONUP, 0, lparam(*points[-1]))
        time.sleep(settle)

    def hit_test(self, x, y):
        """What the main window's WM_NCHITTEST answers for screen point
        x, y: HTCAPTION, HTMAXBUTTON and the others."""
        return u32.SendMessageW(self.main, WM_NCHITTEST, 0, lparam(x, y))

    def title(self):
        buf = ctypes.create_unicode_buffer(512)
        u32.GetWindowTextW(self.main, buf, 512)
        return buf.value

    def close(self):
        if monitors() != self.monitors:
            print("appdrive: the monitors changed while the app was open, so its window may have moved "
                  "or changed scale: results of this run may be wrong", file=sys.stderr)
        u32.PostMessageW(self.main, WM_CLOSE, 0, 0)
        try:
            self.proc.wait(5)
        except subprocess.TimeoutExpired:
            self.proc.kill()
        if self.own_data_dir:
            shutil.rmtree(self.data_dir, ignore_errors=True)


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--exe", required=True)
    ap.add_argument("--presenter", default="gdi")
    ap.add_argument("--monitor", type=int, default=0, help="index in Windows' monitor enumeration")
    ap.add_argument("--tool", choices=TOOLS, help="tool to choose first")
    ap.add_argument("--color", type=int, help="palette swatch to pick first")
    ap.add_argument("--stroke", help='image points "x,y x,y ...", drawn as one stroke')
    ap.add_argument("--type", help="text to type after the stroke (with --tool text, into the box it drags out)")
    ap.add_argument("--out", required=True, help="PNG of the capture")
    ap.add_argument("--view-only", action="store_true", help="capture only the canvas view")
    a = ap.parse_args()
    app = App(a.exe, presenter=a.presenter, monitor=a.monitor)
    try:
        if a.tool:
            app.pick_tool(a.tool)
        if a.color is not None:
            app.pick_color(a.color)
        if a.stroke:
            app.stroke([tuple(int(v) for v in p.split(",")) for p in a.stroke.split()])
        if a.type:
            app.type_text(a.type)
        app.capture(view_only=a.view_only).save(a.out)
        print("saved", a.out)
    finally:
        app.close()


if __name__ == "__main__":
    main()
