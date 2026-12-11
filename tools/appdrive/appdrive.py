"""Drive paintSimple without touching the real cursor or keyboard focus.

Opens the app unfocused (`--noactivate`) at a chosen place, posts mouse
messages to its windows, captures it with PrintWindow and closes it. The
capture uses PW_RENDERFULLCONTENT, which reads DWM's copy of the window,
so it is right even while other windows cover the app; a screen grab is
not.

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
crates/app/src/chrome.rs, and the image's offset
mirrors the view's pad in crates/app/src/ui.rs; change them here when
those change. Typing goes in as posted WM_CHAR, Enter as a posted
WM_KEYDOWN (`type_text`). Keys with Ctrl or Shift cannot be driven this
way: the app reads them with `GetKeyState`, which posted messages do not
change.
"""
import argparse
import ctypes
import ctypes.wintypes as wt
import os
import subprocess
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
gdi.CreateCompatibleDC.argtypes = [wt.HDC]
gdi.CreateCompatibleDC.restype = wt.HDC
gdi.CreateCompatibleBitmap.argtypes = [wt.HDC, ctypes.c_int, ctypes.c_int]
gdi.CreateCompatibleBitmap.restype = wt.HBITMAP
gdi.SelectObject.argtypes = [wt.HDC, wt.HGDIOBJ]
gdi.GetDIBits.argtypes = [wt.HDC, wt.HBITMAP, wt.UINT, wt.UINT, ctypes.c_void_p, ctypes.c_void_p, wt.UINT]
gdi.DeleteObject.argtypes = [wt.HGDIOBJ]
gdi.DeleteDC.argtypes = [wt.HDC]

WM_CLOSE, WM_MOUSEMOVE, WM_MOUSEWHEEL = 0x0010, 0x0200, 0x020A
WM_KEYDOWN, WM_KEYUP, WM_CHAR, VK_RETURN = 0x0100, 0x0101, 0x0102, 0x0D
WM_LBUTTONDOWN, WM_LBUTTONUP, WM_RBUTTONDOWN, WM_RBUTTONUP = 0x0201, 0x0202, 0x0204, 0x0205
MK_LBUTTON, MK_RBUTTON, MK_CONTROL = 0x0001, 0x0002, 0x0008
PW_RENDERFULLCONTENT = 2

# crates/app/src/chrome.rs, in pixels at 100%.
STATUS_H, COLORBOX_H, SWATCH, SWATCH_LEFT, SWATCH_TOP, SWATCH_COLUMNS = 20, 48, 16, 40, 8, 14
TOOL_BUTTON, TOOL_MARGIN = 25, 3
# The tool box's order: `ToolId::ALL` in crates/core/src/editor/mod.rs.
TOOLS = [
    "free-form-select", "select", "eraser", "fill", "pick-color", "magnifier", "pencil", "brush",
    "airbrush", "text", "line", "curve", "rectangle", "polygon", "ellipse", "rounded-rectangle",
]
# crates/app/src/ui.rs: the view's pad around the image, at 100%.
PAD = 4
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


def lparam(x, y):
    return ((y & 0xFFFF) << 16) | (x & 0xFFFF)


def client_size(hwnd):
    r = wt.RECT()
    u32.GetClientRect(hwnd, ctypes.byref(r))
    return r.right, r.bottom


class App:
    def __init__(self, exe, presenter="gdi", monitor=0, size=(900, 640), args=(), settle=0.8):
        l, t, _, _, dpi = monitors()[monitor]
        # The app's UI scale: max(1, round(dpi / 96)).
        self.scale = max(1, (dpi + 48) // 96)
        s = self.scale
        pos = f"{l + 60 * s},{t + 60 * s},{size[0] * s},{size[1] * s}"
        # CreateProcess does not resolve a relative path with forward slashes.
        cmd = [os.path.abspath(exe), "--presenter", presenter, "--noactivate", "--pos", pos, *args]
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
        top = ch - STATUS_H * s - COLORBOX_H * s
        x = (SWATCH_LEFT + (index % SWATCH_COLUMNS) * SWATCH + SWATCH // 2) * s
        y = top + (SWATCH_TOP + (index // SWATCH_COLUMNS) * SWATCH + SWATCH // 2) * s
        down, up = (WM_RBUTTONDOWN, WM_RBUTTONUP) if right else (WM_LBUTTONDOWN, WM_LBUTTONUP)
        u32.PostMessageW(self.main, down, MK_RBUTTON if right else MK_LBUTTON, lparam(x, y))
        u32.PostMessageW(self.main, up, 0, lparam(x, y))

    def pick_tool(self, tool):
        """Click a tool button, by name from TOOLS or by index."""
        i = TOOLS.index(tool) if isinstance(tool, str) else tool
        s = self.scale
        x = (TOOL_MARGIN + (i % 2) * TOOL_BUTTON + TOOL_BUTTON // 2) * s
        y = (TOOL_MARGIN + (i // 2) * TOOL_BUTTON + TOOL_BUTTON // 2) * s
        u32.PostMessageW(self.main, WM_LBUTTONDOWN, MK_LBUTTON, lparam(x, y))
        u32.PostMessageW(self.main, WM_LBUTTONUP, 0, lparam(x, y))

    def pick_option(self, chooser, index, settle=0.1):
        """Click item `index` of a chooser in the options box (a key of
        OPTION_ITEMS); the chosen tool must be one that shows it."""
        s = self.scale
        ix, iy, w, h = OPTION_ITEMS[chooser][index]
        x = (OPTIONS_INSIDE[0] + ix) * s + w * s // 2
        y = (OPTIONS_INSIDE[1] + iy) * s + h * s // 2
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
        pad = PAD * self.scale
        return pad + x, pad + y

    def stroke(self, points, right=False, settle=0.3):
        """Press at the first point, move through the rest, release."""
        down, up = (WM_RBUTTONDOWN, WM_RBUTTONUP) if right else (WM_LBUTTONDOWN, WM_LBUTTONUP)
        held = MK_RBUTTON if right else MK_LBUTTON
        vx, vy = self.image_to_view(*points[0])
        u32.PostMessageW(self.view, down, held, lparam(vx, vy))
        for p in points[1:]:
            vx, vy = self.image_to_view(*p)
            u32.PostMessageW(self.view, WM_MOUSEMOVE, held, lparam(vx, vy))
        u32.PostMessageW(self.view, up, 0, lparam(vx, vy))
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
        w, h = r.right - r.left, r.bottom - r.top
        sdc = u32.GetDC(None)
        mdc = gdi.CreateCompatibleDC(sdc)
        bmp = gdi.CreateCompatibleBitmap(sdc, w, h)
        gdi.SelectObject(mdc, bmp)
        try:
            if not u32.PrintWindow(self.main, mdc, PW_RENDERFULLCONTENT):
                raise RuntimeError("PrintWindow failed")
            # BITMAPINFOHEADER: 32 bpp, top-down (negative height).
            hdr = (ctypes.c_uint32 * 10)(40, w, (-h) & 0xFFFFFFFF, 1 | (32 << 16), 0, 0, 0, 0, 0, 0)
            buf = ctypes.create_string_buffer(w * h * 4)
            gdi.GetDIBits(mdc, bmp, 0, h, buf, hdr, 0)
        finally:
            gdi.DeleteObject(bmp)
            gdi.DeleteDC(mdc)
            u32.ReleaseDC(None, sdc)
        img = Image.frombuffer("RGB", (w, h), buf.raw, "raw", "BGRX", 0, 1)
        if not view_only:
            return img
        p = wt.POINT(0, 0)
        u32.ClientToScreen(self.view, ctypes.byref(p))
        vw, vh = client_size(self.view)
        x, y = p.x - r.left, p.y - r.top
        return img.crop((x, y, x + vw, y + vh))

    def close(self):
        u32.PostMessageW(self.main, WM_CLOSE, 0, 0)
        try:
            self.proc.wait(5)
        except subprocess.TimeoutExpired:
            self.proc.kill()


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
