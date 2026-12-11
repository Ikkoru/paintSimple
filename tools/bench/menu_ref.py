"""Reference windows for timing a menu's opening with psh action: a
bare window that opens a popup on a left click and closes it on Esc,
in the ways a program can show one. It is the evidence behind
paintSimple's layered menu popups (research/measurements.md, Menus).

    py -3 tools/bench/menu_ref.py X,Y,W,H <variant>

The window is topmost and black, at X,Y W,H in physical pixels, with
DWM's transitions off; it prints `hwnd <handle>` and runs until closed.
A left click opens a white 200x300 popup with its top left at client
(100,120); Esc closes it. psh times a click at client (60,60) to the
popup at client (150,200):

    psh action --hwnd <handle> --click 60,60 --probe 150,200 --after esc --runs 60 --settle-ms 500

Variants:
  create      CreateWindowEx on the click (WS_POPUP, WS_EX_TOOLWINDOW |
              WS_EX_NOACTIVATE), DWM transitions off, ShowWindow
              (SW_SHOWNOACTIVATE) and UpdateWindow, painted on WM_PAINT;
              DestroyWindow on Esc.
  create-anim `create` with DWM's transitions left on.
  shadow      `create` with a CS_DROPSHADOW class.
  reuse       one `create` popup made at start, hidden; the click moves
              and shows it, Esc hides it.
  layered     `create` as WS_EX_LAYERED, its picture set with
              UpdateLayeredWindow before it shows.
  alpha       a layered popup shown from the start at alpha 0; the click
              moves it and sets alpha 255, Esc sets alpha 0.
  offscreen   a popup shown from the start at -20000,-20000; the click
              moves it into place, Esc moves it back.
  native      TrackPopupMenu at the click: a native popup menu.
"""
import ctypes
import ctypes.wintypes as wt
import sys

u32 = ctypes.WinDLL("user32", use_last_error=True)
gdi = ctypes.WinDLL("gdi32")
dwm = ctypes.WinDLL("dwmapi")
u32.SetProcessDpiAwarenessContext(ctypes.c_void_p(-4))
WNDPROC = ctypes.WINFUNCTYPE(ctypes.c_ssize_t, wt.HWND, wt.UINT, wt.WPARAM, wt.LPARAM)


class WNDCLASSW(ctypes.Structure):
    _fields_ = [("style", wt.UINT), ("proc", WNDPROC), ("cls_extra", ctypes.c_int), ("wnd_extra", ctypes.c_int),
                ("instance", wt.HINSTANCE), ("icon", wt.HICON), ("cursor", wt.HANDLE), ("background", wt.HBRUSH),
                ("menu", wt.LPCWSTR), ("name", wt.LPCWSTR)]


class PAINTSTRUCT(ctypes.Structure):
    _fields_ = [("hdc", wt.HDC), ("erase", wt.BOOL), ("rc", wt.RECT), ("restore", wt.BOOL),
                ("inc_update", wt.BOOL), ("reserved", ctypes.c_byte * 32)]


class BLENDFUNCTION(ctypes.Structure):
    _fields_ = [("op", ctypes.c_ubyte), ("flags", ctypes.c_ubyte), ("alpha", ctypes.c_ubyte),
                ("format", ctypes.c_ubyte)]


u32.DefWindowProcW.argtypes = [wt.HWND, wt.UINT, wt.WPARAM, wt.LPARAM]
u32.DefWindowProcW.restype = ctypes.c_ssize_t
u32.CreateWindowExW.argtypes = [wt.DWORD, wt.LPCWSTR, wt.LPCWSTR, wt.DWORD, ctypes.c_int, ctypes.c_int,
                                ctypes.c_int, ctypes.c_int, wt.HWND, wt.HMENU, wt.HINSTANCE, wt.LPVOID]
u32.CreateWindowExW.restype = wt.HWND
u32.BeginPaint.argtypes = [wt.HWND, ctypes.POINTER(PAINTSTRUCT)]
u32.BeginPaint.restype = wt.HDC
u32.EndPaint.argtypes = [wt.HWND, ctypes.POINTER(PAINTSTRUCT)]
u32.FillRect.argtypes = [wt.HDC, ctypes.POINTER(wt.RECT), wt.HBRUSH]
u32.ShowWindow.argtypes = [wt.HWND, ctypes.c_int]
u32.UpdateWindow.argtypes = [wt.HWND]
u32.DestroyWindow.argtypes = [wt.HWND]
u32.SetWindowPos.argtypes = [wt.HWND, wt.HWND, ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_int, wt.UINT]
u32.ClientToScreen.argtypes = [wt.HWND, ctypes.POINTER(wt.POINT)]
u32.CreatePopupMenu.restype = wt.HMENU
u32.AppendMenuW.argtypes = [wt.HMENU, wt.UINT, ctypes.c_size_t, wt.LPCWSTR]
u32.TrackPopupMenu.argtypes = [wt.HMENU, wt.UINT, ctypes.c_int, ctypes.c_int, ctypes.c_int, wt.HWND, wt.LPVOID]
u32.UpdateLayeredWindow.argtypes = [wt.HWND, wt.HDC, ctypes.POINTER(wt.POINT), ctypes.POINTER(wt.SIZE), wt.HDC,
                                    ctypes.POINTER(wt.POINT), wt.COLORREF, ctypes.POINTER(BLENDFUNCTION), wt.DWORD]
u32.SetLayeredWindowAttributes.argtypes = [wt.HWND, wt.COLORREF, ctypes.c_ubyte, wt.DWORD]
u32.GetDC.argtypes = [wt.HWND]
u32.GetDC.restype = wt.HDC
u32.ReleaseDC.argtypes = [wt.HWND, wt.HDC]
gdi.GetStockObject.restype = wt.HGDIOBJ
gdi.CreateCompatibleDC.argtypes = [wt.HDC]
gdi.CreateCompatibleDC.restype = wt.HDC
gdi.CreateCompatibleBitmap.argtypes = [wt.HDC, ctypes.c_int, ctypes.c_int]
gdi.CreateCompatibleBitmap.restype = wt.HBITMAP
gdi.SelectObject.argtypes = [wt.HDC, wt.HGDIOBJ]
gdi.SelectObject.restype = wt.HGDIOBJ
gdi.DeleteObject.argtypes = [wt.HGDIOBJ]
gdi.DeleteDC.argtypes = [wt.HDC]
dwm.DwmSetWindowAttribute.argtypes = [wt.HWND, wt.DWORD, ctypes.c_void_p, wt.DWORD]

WM_DESTROY, WM_PAINT, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEACTIVATE = 0x0002, 0x000F, 0x0100, 0x0201, 0x0021
WS_POPUP, WS_OVERLAPPEDWINDOW = 0x80000000, 0x00CF0000
WS_EX_TOPMOST, WS_EX_TOOLWINDOW, WS_EX_LAYERED, WS_EX_NOACTIVATE = 0x8, 0x80, 0x00080000, 0x08000000
SW_HIDE, SW_SHOWNOACTIVATE = 0, 4
SWP_MOVE_ONLY = 0x0001 | 0x0004 | 0x0010  # NOSIZE | NOZORDER | NOACTIVATE
LWA_ALPHA, ULW_ALPHA = 2, 2
DWMWA_TRANSITIONS_FORCEDISABLED = 3
POPUP_W, POPUP_H, OFF = 200, 300, (-20000, -20000)

x, y, w, h = (int(v) for v in sys.argv[1].split(","))
variant = sys.argv[2]
state = {"main": None, "popup": None, "menu": None}


@WNDPROC
def popup_proc(hw, m, wp, lp):
    if m == WM_PAINT:
        ps = PAINTSTRUCT()
        dc = u32.BeginPaint(hw, ctypes.byref(ps))
        u32.FillRect(dc, ctypes.byref(ps.rc), gdi.GetStockObject(0))  # WHITE_BRUSH
        u32.EndPaint(hw, ctypes.byref(ps))
        return 0
    if m == WM_MOUSEACTIVATE:
        return 3  # MA_NOACTIVATE
    return u32.DefWindowProcW(hw, m, wp, lp)


def popup_place():
    p = wt.POINT(100, 120)
    u32.ClientToScreen(state["main"], ctypes.byref(p))
    return p.x, p.y


def transitions_off(hw):
    off = wt.BOOL(1)
    dwm.DwmSetWindowAttribute(hw, DWMWA_TRANSITIONS_FORCEDISABLED, ctypes.byref(off), 4)


def make_popup(cls="menu_ref.Popup", ex=0, at=None):
    px, py = at or popup_place()
    hw = u32.CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST | ex, cls, None, WS_POPUP,
                             px, py, POPUP_W, POPUP_H, state["main"], None, None, None)
    if variant != "create-anim":
        transitions_off(hw)
    return hw


def layered_picture(hw, px, py):
    """A layered popup's whole picture: white, opaque."""
    screen = u32.GetDC(None)
    mem = gdi.CreateCompatibleDC(screen)
    bmp = gdi.CreateCompatibleBitmap(screen, POPUP_W, POPUP_H)
    old = gdi.SelectObject(mem, bmp)
    r = wt.RECT(0, 0, POPUP_W, POPUP_H)
    u32.FillRect(mem, ctypes.byref(r), gdi.GetStockObject(0))
    blend = BLENDFUNCTION(0, 0, 255, 0)
    u32.UpdateLayeredWindow(hw, screen, ctypes.byref(wt.POINT(px, py)), ctypes.byref(wt.SIZE(POPUP_W, POPUP_H)),
                            mem, ctypes.byref(wt.POINT(0, 0)), 0, ctypes.byref(blend), ULW_ALPHA)
    gdi.SelectObject(mem, old)
    gdi.DeleteObject(bmp)
    gdi.DeleteDC(mem)
    u32.ReleaseDC(None, screen)


def open_popup():
    px, py = popup_place()
    if variant == "native":
        u32.TrackPopupMenu(state["menu"], 0, px, py, 0, state["main"], None)
    elif variant in ("reuse", "alpha", "offscreen"):
        u32.SetWindowPos(state["popup"], None, px, py, 0, 0, SWP_MOVE_ONLY)
        if variant == "reuse":
            u32.ShowWindow(state["popup"], SW_SHOWNOACTIVATE)
        u32.UpdateWindow(state["popup"])
        if variant == "alpha":
            u32.SetLayeredWindowAttributes(state["popup"], 0, 255, LWA_ALPHA)
    elif state["popup"] is None:
        if variant == "layered":
            state["popup"] = make_popup(ex=WS_EX_LAYERED)
            layered_picture(state["popup"], px, py)
            u32.ShowWindow(state["popup"], SW_SHOWNOACTIVATE)
        else:
            state["popup"] = make_popup("menu_ref.PopupShadow" if variant == "shadow" else "menu_ref.Popup")
            u32.ShowWindow(state["popup"], SW_SHOWNOACTIVATE)
            u32.UpdateWindow(state["popup"])


def close_popup():
    if variant == "reuse":
        u32.ShowWindow(state["popup"], SW_HIDE)
    elif variant == "alpha":
        u32.SetLayeredWindowAttributes(state["popup"], 0, 0, LWA_ALPHA)
    elif variant == "offscreen":
        u32.SetWindowPos(state["popup"], None, *OFF, 0, 0, SWP_MOVE_ONLY)
    elif state["popup"] is not None:
        u32.DestroyWindow(state["popup"])
        state["popup"] = None


@WNDPROC
def main_proc(hw, m, wp, lp):
    if m == WM_LBUTTONDOWN:
        open_popup()
        return 0
    if m == WM_KEYDOWN and wp == 0x1B:  # VK_ESCAPE
        close_popup()
        return 0
    if m == WM_DESTROY:
        u32.PostQuitMessage(0)
        return 0
    return u32.DefWindowProcW(hw, m, wp, lp)


def main():
    u32.RegisterClassW(ctypes.byref(WNDCLASSW(proc=main_proc, name="menu_ref.Main",
                                              background=gdi.GetStockObject(4))))  # BLACK_BRUSH
    u32.RegisterClassW(ctypes.byref(WNDCLASSW(proc=popup_proc, name="menu_ref.Popup")))
    u32.RegisterClassW(ctypes.byref(WNDCLASSW(style=0x00020000, proc=popup_proc,  # CS_DROPSHADOW
                                              name="menu_ref.PopupShadow")))
    state["main"] = u32.CreateWindowExW(WS_EX_TOPMOST, "menu_ref.Main", f"menu_ref {variant}",
                                        WS_OVERLAPPEDWINDOW, x, y, w, h, None, None, None, None)
    transitions_off(state["main"])
    if variant == "reuse":
        state["popup"] = make_popup()
    elif variant == "alpha":
        state["popup"] = make_popup(ex=WS_EX_LAYERED)
        u32.SetLayeredWindowAttributes(state["popup"], 0, 0, LWA_ALPHA)
        u32.ShowWindow(state["popup"], SW_SHOWNOACTIVATE)
    elif variant == "offscreen":
        state["popup"] = make_popup(at=OFF)
        u32.ShowWindow(state["popup"], SW_SHOWNOACTIVATE)
    elif variant == "native":
        state["menu"] = u32.CreatePopupMenu()
        for i in range(12):
            u32.AppendMenuW(state["menu"], 0, 100 + i, f"Item &{i}")
    u32.ShowWindow(state["main"], SW_SHOWNOACTIVATE)
    print(f"hwnd {state['main']}", flush=True)
    msg = wt.MSG()
    while u32.GetMessageW(ctypes.byref(msg), None, 0, 0) > 0:
        u32.TranslateMessage(ctypes.byref(msg))
        u32.DispatchMessageW(ctypes.byref(msg))


if __name__ == "__main__":
    main()
