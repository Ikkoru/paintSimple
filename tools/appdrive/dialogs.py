"""Capture paintSimple's window frame, every dialog and the tool windows.

Opens the app (as appdrive.App does: unfocused, unattended) on each
monitor given, and in each theme captures the main window with its
caption drawn active and inactive, each dialog with its caption active,
a message box, the tool windows and a combo box's open list. It also
checks the main window's hit test: the maximise button must answer
HTMAXBUTTON, which Windows 11's snap layouts need, and the caption,
the other buttons and the borders their own codes. Fails (exit 1) on a
wrong hit-test answer or a dialog that does not open or close.

    py -3 tools/appdrive/dialogs.py --exe target/release/paintSimple.exe \
        --out <folder> --monitor 0 --monitor 2

The captures are named `m<monitor>-<theme>-<what>.png`, for a person to
look at: nothing compares them with a reference.
"""
import argparse
import ctypes
import ctypes.wintypes as wt
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from appdrive import DIALOG, DROP_LIST, TOOL, App, capture_window, u32  # noqa: E402

THEMES = ["classic-light", "classic-dark", "occult"]
VK_RETURN, VK_ESCAPE, VK_F4 = 0x0D, 0x1B, 0x73
# crates/app/src/frame.rs, at 100%: the border, the caption's height,
# a caption button's size and the gap before the close button.
BORDER, CAPTION, BUTTON, GAP = 4, 18, (16, 14), 2
# The Fonts toolbar's font combo box's arrow, in its window at 100%:
# a tool window's content starts inside its border, below its caption
# (crates/app/src/panel.rs, `Style`), and the combo box's place is in
# `open_fonts` (crates/app/src/toolwin.rs).
FONT_ARROW = (4 + 4 + 160 - 2 - 8, 4 + 15 + 4 + 10)
HT = {"caption": 2, "sysmenu": 3, "min": 8, "max": 9, "close": 20, "left": 10, "right": 11, "top": 12,
      "topleft": 13, "topright": 14, "bottom": 15, "bottomleft": 16, "bottomright": 17, "client": 1}


def check_hits(app):
    """The main window's hit test at the frame's parts; returns failures."""
    s = app.scale
    r = wt.RECT()
    u32.GetWindowRect(app.main, ctypes.byref(r))
    top = r.top + BORDER * s
    bw, bh = BUTTON[0] * s, BUTTON[1] * s
    close_right = r.right - BORDER * s - 2 * s
    close = (close_right - bw, top + 2 * s)
    maxb = (close[0] - GAP * s - bw, close[1])
    minb = (maxb[0] - bw, close[1])
    mid = lambda p: (p[0] + bw // 2, p[1] + bh // 2)  # noqa: E731
    points = {
        "max": [mid(maxb), maxb, (maxb[0] + bw - 1, maxb[1] + bh - 1)],
        "min": [mid(minb)],
        "close": [mid(close)],
        "caption": [((r.left + r.right) // 2, top + CAPTION * s // 2)],
        "sysmenu": [(r.left + BORDER * s + 8 * s, top + CAPTION * s // 2)],
        "left": [(r.left + 1, (r.top + r.bottom) // 2)],
        "right": [(r.right - 2, (r.top + r.bottom) // 2)],
        "bottom": [((r.left + r.right) // 2, r.bottom - 2)],
        "topleft": [(r.left + 1, r.top + 1)],
        "bottomright": [(r.right - 2, r.bottom - 2)],
        "client": [((r.left + r.right) // 2, (r.top + r.bottom) // 2)],
    }
    failures = []
    for part, pts in points.items():
        for x, y in pts:
            got = app.hit_test(x, y)
            if got != HT[part]:
                failures.append(f"hit test at ({x}, {y}): expected {part} ({HT[part]}), got {got}")
    # Just outside the maximise button: not HTMAXBUTTON.
    for x, y in [(maxb[0] + bw, maxb[1] + bh // 2), (maxb[0] + bw // 2, maxb[1] + bh)]:
        if app.hit_test(x, y) == HT["max"]:
            failures.append(f"hit test at ({x}, {y}) is outside the maximise button but answered HTMAXBUTTON")
    return failures


def close_dialog(app, hwnd):
    app.key(VK_ESCAPE, hwnd=hwnd, settle=0.2)
    app.wait_closed(hwnd)


def shoot(app, hwnd, path):
    app.look_active(hwnd)
    capture_window(hwnd).save(path)
    print("saved", path)


def run(app, out, prefix):
    name = lambda what: os.path.join(out, f"{prefix}-{what}.png")  # noqa: E731
    # The frame, active and inactive.
    app.look_active(app.main, True)
    app.capture().save(name("main-active"))
    app.look_active(app.main, False)
    app.capture().save(name("main-inactive"))

    for command, what in [
        ("flip-rotate", "flip-rotate"),
        ("stretch-skew", "stretch-skew"),
        ("attributes", "attributes"),
        ("custom-zoom", "custom-zoom"),
        ("edit-colors", "edit-colors"),
        ("about", "about"),
    ]:
        d = app.open_dialog(command)
        shoot(app, d, name(what))
        if command == "flip-rotate":
            # Rotate by angle wakes its angles.
            app.mnemonic(d, "r")
            shoot(app, d, name("flip-rotate-angles"))
        if command == "stretch-skew":
            # The Method list, open.
            app.mnemonic(d, "m")
            app.key(VK_F4, hwnd=d)
            capture_window(app.wait_window(DROP_LIST)).save(name("stretch-skew-methods"))
            app.key(VK_ESCAPE, hwnd=d)
        if command == "edit-colors":
            app.mnemonic(d, "d")
            shoot(app, d, name("edit-colors-defined"))
        if command == "attributes":
            # A width of 0 is refused with a message box over the dialog.
            app.char(d, "0")
            app.key(VK_RETURN, hwnd=d, settle=0.2)
            box = app.wait_window(DIALOG, [d])
            shoot(app, box, name("message-box"))
            app.key(VK_RETURN, hwnd=box, settle=0.2)
            app.wait_closed(box)
        close_dialog(app, d)

    # Tool windows: the history, the thumbnail and, over a text box, the
    # Fonts toolbar with its font list open.
    # Two strokes: with the blank (white, black or red by theme), three
    # colours, so that Black and white asks for a threshold below. Yellow
    # and teal, since red is Occult's blank.
    app.pick_color(17)
    app.stroke([(30, 30), (90, 60), (150, 40)])
    app.pick_color(5)
    app.stroke([(30, 80), (150, 90)])
    app.send("command history")
    h = app.wait_window(TOOL)
    shoot(app, h, name("history"))
    app.send("command show-thumbnail")
    t = app.wait_window(TOOL, [h])
    shoot(app, t, name("thumbnail"))
    app.pick_tool("text")
    app.stroke([(200, 100), (330, 160)])
    f = app.wait_window(TOOL, [h, t])
    shoot(app, f, name("fonts"))
    app.click(f, FONT_ARROW[0] * app.scale, FONT_ARROW[1] * app.scale)
    drop = app.wait_window(DROP_LIST)
    capture_window(drop).save(name("fonts-list"))
    app.key(VK_ESCAPE, hwnd=f)
    app.key(VK_ESCAPE)

    # Black and white of a picture with colours asks for the threshold.
    d = app.open_dialog("attributes")
    app.mnemonic(d, "b")
    before = app.windows(DIALOG)
    app.key(VK_RETURN, hwnd=d, settle=0.2)
    th = app.wait_window(DIALOG, before)
    shoot(app, th, name("black-and-white"))
    close_dialog(app, th)


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--exe", required=True)
    ap.add_argument("--out", required=True, help="folder for the captures")
    ap.add_argument("--monitor", type=int, action="append", help="index in Windows' monitor enumeration; repeatable")
    ap.add_argument("--theme", action="append", choices=THEMES, help="repeatable; all three when not given")
    a = ap.parse_args()
    os.makedirs(a.out, exist_ok=True)
    failures = []
    for m in a.monitor or [0]:
        for theme in a.theme or THEMES:
            app = App(a.exe, monitor=m)
            try:
                app.send(f"command theme-{theme}")
                failures += check_hits(app)
                run(app, a.out, f"m{m}-{theme}")
            except RuntimeError as e:
                failures.append(f"monitor {m}, {theme}: {e}")
            finally:
                app.close()
    for f in failures:
        print("FAIL", f)
    sys.exit(1 if failures else 0)


if __name__ == "__main__":
    main()
