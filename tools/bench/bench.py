"""Set-up steps for comparing paintSimple with Windows 11 Paint and jspaint.

psh (tools/harness) does the timing; this script does what comes before:
the test pictures, opening each program at a fixed place, the clicks and
keys that pick a tool or close a prompt, screen grabs to find a button or
read the colour a probe should end on, and a local server for jspaint.
README.md in this folder gives the whole comparison, row by row.

Every input goes through SendInput, which moves the real pointer and types
on the real keyboard: run it only when nobody is using the PC. A click is
sent only onto a window of the target's process, keys only while a window
of that process is in the foreground, and the pointer is put back after.

    bench.py pictures <dir>
    bench.py serve <port> <jspaint dir> <pictures dir>
    bench.py paint <grab.png> [--pos X,Y,W,H] [file]
    bench.py paint-leave X,Y,W,H
    bench.py jspaint <grab.png> <profile dir> <url> [--pos X,Y,W,H]
    bench.py click <window> X,Y[,right] [X,Y ...] [--grab out.png]
    bench.py keys <window> <chord> [<chord> ...] [--grab out.png]
    bench.py grab <out.png> (--window <window> | --box X0,Y0,X1,Y1) [--pixel X,Y]
    bench.py close <window>

<window> is a top-level window class (MSPaintApp, paintSimple.Main) or a
window handle written 0x...; points are screen pixels; a chord is keys
joined by + (ctrl+alt+r), with the names psh action takes.
"""

import ctypes
import ctypes.wintypes as wt
import functools
import http.server
import os
import subprocess
import sys
import time
import urllib.parse

u32 = ctypes.WinDLL("user32", use_last_error=True)
# Physical pixels everywhere, as psh uses.
u32.SetProcessDpiAwarenessContext(ctypes.c_void_p(-4))
u32.WindowFromPoint.argtypes = [wt.POINT]
u32.WindowFromPoint.restype = wt.HWND
u32.GetForegroundWindow.restype = wt.HWND
u32.FindWindowW.restype = wt.HWND

EDGE = r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"


class MOUSEINPUT(ctypes.Structure):
    _fields_ = [("dx", wt.LONG), ("dy", wt.LONG), ("mouseData", wt.DWORD), ("dwFlags", wt.DWORD),
                ("time", wt.DWORD), ("dwExtraInfo", ctypes.c_size_t)]


class KEYBDINPUT(ctypes.Structure):
    _fields_ = [("wVk", wt.WORD), ("wScan", wt.WORD), ("dwFlags", wt.DWORD), ("time", wt.DWORD),
                ("dwExtraInfo", ctypes.c_size_t)]


class _U(ctypes.Union):
    _fields_ = [("mi", MOUSEINPUT), ("ki", KEYBDINPUT)]


class INPUT(ctypes.Structure):
    _fields_ = [("type", wt.DWORD), ("u", _U)]


# SendInput rejects every input when the size it is given is wrong.
assert ctypes.sizeof(INPUT) == 40

# Virtual keys, with True where the key has a number-pad twin and needs
# the extended flag. The same names as psh action's.
KEYS = {
    "ctrl": (0x11, False), "shift": (0x10, False), "alt": (0x12, False),
    "pgup": (0x21, True), "pgdn": (0x22, True), "end": (0x23, True), "home": (0x24, True),
    "left": (0x25, True), "up": (0x26, True), "right": (0x27, True), "down": (0x28, True),
    "ins": (0x2D, True), "del": (0x2E, True), "enter": (0x0D, False), "esc": (0x1B, False),
    "space": (0x20, False), "tab": (0x09, False), "back": (0x08, False),
    "comma": (0xBC, False), "period": (0xBE, False), "plus": (0xBB, False), "minus": (0xBD, False),
}


def key(name):
    n = name.lower()
    if n in KEYS:
        return KEYS[n]
    if len(n) == 1 and n.isalnum():
        return ord(n.upper()), False
    if n[0] == "f" and n[1:].isdigit() and 1 <= int(n[1:]) <= 12:
        return 0x6F + int(n[1:]), False
    sys.exit(f"unknown key {name!r}")


def window(spec):
    h = int(spec, 16) if spec.lower().startswith("0x") else u32.FindWindowW(spec, None)
    if not h or not u32.IsWindow(h):
        sys.exit(f"no window {spec}")
    return h


def pid(h):
    p = wt.DWORD()
    u32.GetWindowThreadProcessId(h, ctypes.byref(p))
    return p.value


def title(h):
    b = ctypes.create_unicode_buffer(256)
    u32.GetWindowTextW(h, b, 256)
    return b.value


def class_name(h):
    b = ctypes.create_unicode_buffer(256)
    u32.GetClassNameW(h, b, 256)
    return b.value


def rect(h):
    r = wt.RECT()
    u32.GetWindowRect(h, ctypes.byref(r))
    return r.left, r.top, r.right, r.bottom


def top_windows():
    found = []
    proc = ctypes.WINFUNCTYPE(wt.BOOL, wt.HWND, wt.LPARAM)(lambda h, _: (found.append(h), True)[1])
    u32.EnumWindows(proc, 0)
    return found


def send(inputs):
    arr = (INPUT * len(inputs))(*inputs)
    if u32.SendInput(len(inputs), arr, ctypes.sizeof(INPUT)) != len(inputs):
        sys.exit(f"SendInput failed ({ctypes.get_last_error()})")


def mouse(x, y, flags):
    vx, vy, vw, vh = (u32.GetSystemMetrics(i) for i in (76, 77, 78, 79))
    nx = ((x - vx) * 65536 + 32768) // vw
    ny = ((y - vy) * 65536 + 32768) // vh
    # MOVE | ABSOLUTE | VIRTUALDESK
    i = INPUT(0, _U(mi=MOUSEINPUT(nx, ny, 0, flags | 0x0001 | 0x8000 | 0x4000, 0, 0)))
    send([i])


def chord(text):
    keys = [key(k) for k in text.split("+")]
    seq = [(vk, ext, False) for vk, ext in keys] + [(vk, ext, True) for vk, ext in reversed(keys)]
    send([INPUT(1, _U(ki=KEYBDINPUT(vk, 0, (1 if ext else 0) | (2 if up else 0), 0, 0))) for vk, ext, up in seq])


def grab(box, out):
    from PIL import ImageGrab

    img = ImageGrab.grab(bbox=box, all_screens=True)
    img.save(out)
    return img


def options(args, *names):
    """Pulls `--name value` pairs out of args; returns (rest, {name: value})."""
    rest, found = [], {}
    it = iter(args)
    for a in it:
        if a in names:
            found[a] = next(it, None)
        elif "=" in a and a.split("=", 1)[0] in names:
            k, v = a.split("=", 1)
            found[k] = v
        else:
            rest.append(a)
    return rest, found


def place(h, pos, topmost):
    # A window that crosses to a monitor of another scale resizes itself
    # for it, so the size is set again once it is there.
    after = ctypes.c_void_p(-1 if topmost else -2)
    for _ in range(2):
        u32.SetWindowPos(h, after, *pos, 0x0010)  # SWP_NOACTIVATE
        time.sleep(1.0)


# ---- Commands.


def cmd_pictures(out):
    import numpy as np
    from PIL import Image

    Image.MAX_IMAGE_PIXELS = None
    n = 10000
    made = {
        "white10k.png": lambda: np.full((n, n, 3), 255, np.uint8),
        "blue10k.png": lambda: np.broadcast_to(np.array([0x33, 0x66, 0xCC], np.uint8), (n, n, 3)),
        # A 90-degree turn changes the top-left corner from black to white.
        "half10k.png": lambda: np.concatenate(
            [np.zeros((n // 2, n, 3), np.uint8), np.full((n - n // 2, n, 3), 255, np.uint8)]),
        # Every point differs from its neighbours at 50% and 200%.
        "grad4k.png": lambda: np.stack(
            [(x := np.mgrid[0:4000, 0:4000])[1] % 256, x[0] % 256, ((x[1] // 256) * 16 + x[0] // 256) % 256],
            axis=-1).astype(np.uint8),
    }
    os.makedirs(out, exist_ok=True)
    for name, make in made.items():
        p = os.path.join(out, name)
        if not os.path.exists(p):
            Image.fromarray(np.ascontiguousarray(make()), "RGB").save(p)
        print(p, os.path.getsize(p))


def cmd_serve(port, site, pictures):
    """jspaint at / and the pictures at /bench/: one origin, so jspaint's
    #load: URL leaves the canvas readable."""

    class Handler(http.server.SimpleHTTPRequestHandler):
        def translate_path(self, path):
            p = urllib.parse.unquote(urllib.parse.urlsplit(path).path)
            if p.startswith("/bench/"):
                return os.path.join(pictures, os.path.basename(p))
            return super().translate_path(path)

        def log_message(self, *a):
            pass

    print(f"http://127.0.0.1:{port}/", flush=True)
    http.server.ThreadingHTTPServer(("127.0.0.1", int(port)),
                                    functools.partial(Handler, directory=site)).serve_forever()


def cmd_paint(args):
    args, o = options(args, "--pos")
    out, files = args[0], args[1:]
    pos = tuple(int(v) for v in (o.get("--pos") or "20,100,720,700").split(","))
    if not u32.FindWindowW("MSPaintApp", None):
        # mspaint.exe is the packaged app's execution alias.
        subprocess.Popen(["cmd", "/c", "start", "", "mspaint.exe"] + files)
        for _ in range(100):
            time.sleep(0.1)
            if u32.FindWindowW("MSPaintApp", None):
                break
        time.sleep(3)
    h = window("MSPaintApp")
    place(h, pos, topmost=True)
    c = wt.POINT(0, 0)
    u32.ClientToScreen(h, ctypes.byref(c))
    print(f"window {h:#x} {rect(h)} client origin ({c.x},{c.y}) dpi {u32.GetDpiForWindow(h)}")
    grab(rect(h), out)


def cmd_paint_leave(pos):
    """Paint opens where it was last closed: leave it somewhere ordinary."""
    h = window("MSPaintApp")
    place(h, tuple(int(v) for v in pos.split(",")), topmost=False)
    u32.PostMessageW(h, 0x0010, 0, 0)  # WM_CLOSE
    for _ in range(50):
        time.sleep(0.1)
        if not u32.IsWindow(h):
            print("closed at", pos)
            return
    sys.exit("still open: answer its save prompt (bench.py click), then run this again")


def cmd_jspaint(args):
    args, o = options(args, "--pos")
    out, profile, url = args
    x, y, w, h = (int(v) for v in (o.get("--pos") or "20,100,720,700").split(","))
    before = set(top_windows())
    # A profile of its own: no first-run pages, no extensions, and none of
    # the owner's browser windows share its process.
    subprocess.Popen([EDGE, f"--user-data-dir={profile}", "--no-first-run", "--no-default-browser-check",
                      f"--app={url}", f"--window-position={x},{y}", f"--window-size={w},{h}"])
    found = None
    for _ in range(150):
        time.sleep(0.2)
        new = [h for h in top_windows() if h not in before and u32.IsWindowVisible(h)
               and class_name(h) == "Chrome_WidgetWin_1" and title(h).endswith("Paint")]
        if new:
            found = new[0]
            break
    if not found:
        sys.exit("no jspaint window appeared")
    time.sleep(4)
    c = wt.POINT(0, 0)
    u32.ClientToScreen(found, ctypes.byref(c))
    print(f"window {found:#x} {rect(found)} client origin ({c.x},{c.y})")
    grab(rect(found), out)


def cmd_click(args):
    args, o = options(args, "--grab")
    target = window(args[0])
    saved = wt.POINT()
    u32.GetCursorPos(ctypes.byref(saved))
    try:
        for spec in args[1:]:
            parts = spec.split(",")
            x, y = int(parts[0]), int(parts[1])
            right = parts[2:] == ["right"]
            # A menu or flyout is a window of its own in the same process.
            if pid(u32.WindowFromPoint(wt.POINT(x, y))) != pid(target):
                sys.exit(f"({x},{y}) is not on a window of {args[0]}'s process; nothing clicked")
            mouse(x, y, 0)
            time.sleep(0.05)
            mouse(x, y, 0x0008 if right else 0x0002)
            mouse(x, y, 0x0010 if right else 0x0004)
            print("clicked", x, y, "right" if right else "left")
            time.sleep(0.8)
    finally:
        u32.SetCursorPos(saved.x, saved.y)
    if o.get("--grab") and u32.IsWindow(target):
        grab(rect(target), o["--grab"])


def cmd_keys(args):
    args, o = options(args, "--grab")
    target = window(args[0])
    for c in args[1:]:
        if pid(u32.GetForegroundWindow()) != pid(target):
            sys.exit(f"{args[0]} is not in the foreground; nothing sent")
        chord(c)
        print("sent", c)
        time.sleep(0.4)
    if o.get("--grab") and u32.IsWindow(target):
        grab(rect(target), o["--grab"])


def cmd_grab(args):
    args, o = options(args, "--window", "--box", "--pixel")
    if o.get("--window"):
        box = rect(window(o["--window"]))
    else:
        box = tuple(int(v) for v in o["--box"].split(","))
    img = grab(box, args[0]).convert("RGB")
    print("grabbed", args[0], box)
    if o.get("--pixel"):
        px, py = (int(v) for v in o["--pixel"].split(","))
        print("pixel %02X%02X%02X" % img.getpixel((px - box[0], py - box[1])))


def cmd_close(spec):
    h = window(spec)
    u32.PostMessageW(h, 0x0010, 0, 0)  # WM_CLOSE
    for _ in range(30):
        time.sleep(0.1)
        if not u32.IsWindow(h):
            print("closed")
            return
    print("still open (a save prompt?)")


def main():
    a = sys.argv[1:]
    if not a:
        sys.exit(__doc__)
    c, rest = a[0], a[1:]
    {
        "pictures": lambda: cmd_pictures(*rest),
        "serve": lambda: cmd_serve(*rest),
        "paint": lambda: cmd_paint(rest),
        "paint-leave": lambda: cmd_paint_leave(*rest),
        "jspaint": lambda: cmd_jspaint(rest),
        "click": lambda: cmd_click(rest),
        "keys": lambda: cmd_keys(rest),
        "grab": lambda: cmd_grab(rest),
        "close": lambda: cmd_close(*rest),
    }.get(c, lambda: sys.exit(__doc__))()


if __name__ == "__main__":
    main()
