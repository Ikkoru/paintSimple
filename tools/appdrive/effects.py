"""Check what the frame, the dialogs and the tool windows do to the
picture and the window, by driving paintSimple as appdrive.App does.

    py -3 tools/appdrive/effects.py --exe target/release/paintSimple.exe --monitor 0 --monitor 2

dialogs.py captures how they look; this checks their effects, from the
view's pixels and the window's rectangles:

- Flip and Rotate's default (flip horizontal) mirrors a stroke, and a
  typed 360 degrees closes the dialog and changes nothing; Stretch and
  Skew at 50% across halves it, and by Area Averaging mixes a line with
  what is beside it; Custom Zoom's 400% fills the view, and
  the tool box's Normal Size button brings it back to 100%.
- The thumbnail shows a selection's outline.
- A paste sizes the canvas with no message box: an empty one to the
  picture, larger or smaller, and any other grows to hold it. One undo
  brings back the canvas as it was, its size included, one redo the paste.
  Where the canvas would be larger than the program or the free memory
  holds, a warning asks:
  No pastes nothing, Yes pastes on the canvas as it is.
- Check for Updates, against a server on this PC: a newer release is
  offered and Yes opens the releases page, and an older one, an answer
  without a release and no connection each say so.
- History: choosing its first line shows the blank picture, its last
  line both strokes again.
- Attributes > Black and white asks for a threshold: the slider's right
  end turns white black, its left end keeps it white, Cancel restores
  the colours.
- Edit Colors: a basic colour chosen and OK becomes the colour drawn,
  from the menu and from a swatch pressed twice (for the slot the press
  sets); presses on two swatches open nothing.
- The caption: a double-click and the maximise button maximise, the
  close button closes.
- Fullscreen (F11) and back, from a normal and from a maximised window:
  no frame while fullscreen, and afterwards the same rectangles,
  maximised state, caption and HTMAXBUTTON over the maximise button.
- With a modal dialog open, Alt, F10 and Alt+letters go to the dialog
  and open no menu. (Only keys: a click posted to the disabled main
  window would still reach it, since PostMessage skips the enabled check
  that keeps real clicks out.)
- An input method composes at the caret: in a text box as typed,
  scrolled and vertical, and in a dialog's edit box; with no text
  box open the main window has none. Text still being composed is kept,
  once, when a click, another tool or a menu command closes the box. The
  composition's start is a sent
  message, so this shows where its window goes, not how it looks: posted
  keys never reach an input method.
- Panning: a middle-drag and a left drag with Space held move the
  stroke by the drag and draw nothing; with Space released a left drag
  draws.
- Fullscreen Image: the wheel, a middle-drag and Space with a left drag
  scroll a picture larger than the monitor and leave it open, a click
  closes it.
- Zooming by keys: Ctrl+=, Ctrl++ (Ctrl+Shift+=), Ctrl+- and the
  keypad's + and -, with Ctrl or without, step the canvas's zoom, except
  that a text box takes the keypad's keys; in Fullscreen Image they,
  Ctrl+PgDn, Ctrl+PgUp and Ctrl+wheel zoom the picture and leave it
  open, Ctrl+wheel keeping the pixel under the pointer, and another key
  closes it.

Prints PASS or FAIL per check and exits 1 on a failure.
"""
import argparse
import ctypes
import ctypes.wintypes as wt
import http.server
import os
import sys
import threading
import time

from PIL import Image

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from appdrive import (  # noqa: E402
    DIALOG, TOOL, TOOLS, VK_ESCAPE, VK_F11, VK_RETURN, App, capture_window, lparam, monitors, u32, window_rect,
)

WM_NCLBUTTONDOWN, WM_NCLBUTTONDBLCLK, WM_LBUTTONUP, WM_SYSCOMMAND = 0x00A1, 0x00A3, 0x0202, 0x0112
SC_MAXIMIZE, SC_RESTORE = 0xF030, 0xF120
HTCLIENT, HTCAPTION, HTMAXBUTTON, HTCLOSE = 1, 2, 9, 20
WHITE, BLACK = (255, 255, 255), (0, 0, 0)
VK_END, VK_F4 = 0x23, 0x73
# crates/app/src/frame.rs, at 100%: the border, the caption's height, a
# caption button's size, and the gaps right of Close and between
# Maximise and Close.
BORDER, CAPTION, BUTTON, EDGE, GAP = 4, 18, (16, 14), 2, 2
# crates/app/src/panel.rs (`Style`), at 100%: where a dialog's and a
# tool window's content starts, inside the border and below the caption.
DIALOG_ORIGIN, TOOL_ORIGIN = (3, 21), (4, 19)
# crates/app/src/toolwin.rs: History's list box, and a line's height.
HISTORY_LIST, HISTORY_LINE = (10, 40), 20
# crates/app/src/dialogs.rs: the threshold slider's left, top and width.
SLIDER = (16, 24, 220)
# crates/app/src/toolwin.rs (`open_fonts`): the middle of the Vertical
# toggle.
VERTICAL = (283 + 11, 3 + 11)
# crates/app/src/colorpick.rs: the basic colours' grid (`GRID_X`, its
# top) and `PITCH`.
BASIC_GRID, PITCH = (9, 26), (25, 22)


class Run:
    def __init__(self, exe, monitor):
        self.exe, self.monitor, self.failures = exe, monitor, 0

    def check(self, name, ok, detail=""):
        self.failures += not ok
        print(("PASS " if ok else "FAIL ") + f"m{self.monitor} {name}" + (f" ({detail})" if detail else ""), flush=True)

    def app(self):
        return App(self.exe, monitor=self.monitor)


def dialog_point(app, x, y):
    return (DIALOG_ORIGIN[0] + x) * app.scale, (DIALOG_ORIGIN[1] + y) * app.scale


def tool_point(app, x, y):
    return (TOOL_ORIGIN[0] + x) * app.scale, (TOOL_ORIGIN[1] + y) * app.scale


def pixel(app, x, y):
    """The view's pixel at image point x, y."""
    return app.capture(view_only=True).getpixel(app.image_to_view(x, y))


def close_dialog(app, d, vk):
    app.key(vk, hwnd=d)
    app.wait_closed(d)
    time.sleep(0.3)


def image_dialogs(run):
    app = run.app()
    try:
        w = app.image[0]
        app.pick_color(16)
        app.stroke([(10, 10), (40, 10)])
        before = (pixel(app, 20, 10), pixel(app, w - 1 - 20, 10))
        close_dialog(app, app.open_dialog("flip-rotate"), VK_RETURN)
        after = (pixel(app, 20, 10), pixel(app, w - 1 - 20, 10))
        run.check("Flip horizontal mirrors the picture", before[0] != WHITE and after == (WHITE, before[0]), f"{before} -> {after}")

        # A whole turn typed as the angle: OK closes, nothing changes and
        # no message box says the picture would be too large.
        shown = len(app.messages())
        d = app.open_dialog("flip-rotate")
        app.click(d, *dialog_point(app, 58 + 22, 136 + 10))  # ANGLE_FIELD
        app.char(d, "360")
        app.key(VK_RETURN, hwnd=d)
        try:
            app.wait_closed(d, timeout=2.0)
            closed = True
        except RuntimeError:
            closed = False
        time.sleep(0.3)
        # A dialog's own message shows even unattended, over the dialog;
        # one from the app is logged and answered at once.
        said = app.messages()[shown:] + [b for b in app.windows(DIALOG) if b != d]
        for b in said[len(app.messages()[shown:]) :]:
            close_dialog(app, b, VK_RETURN)
        if not closed:
            close_dialog(app, d, VK_ESCAPE)
        same = (pixel(app, 20, 10), pixel(app, w - 1 - 20, 10)) == after
        run.check("A 360-degree turn closes the dialog and changes nothing", closed and not said and same, f"closed {closed}, messages {said}, same {same}")

        d = app.open_dialog("stretch-skew")
        app.char(d, "50")
        close_dialog(app, d, VK_RETURN)
        app.image = ((w + 1) // 2, app.image[1])
        # The mirrored stroke, near the right edge, halves its distance
        # from the left edge.
        x = (w - 1 - 20) // 2
        run.check("Stretch 50% across halves the picture", pixel(app, x, 10) == before[0], f"{pixel(app, x, 10)} at {x}")

        def whites(img):
            return sum(1 for p in img.getdata() if p == WHITE)

        v = app.capture(view_only=True)
        n = whites(v)
        d = app.open_dialog("custom-zoom")
        app.mnemonic(d, "4")
        close_dialog(app, d, VK_RETURN)
        m = whites(app.capture(view_only=True))
        # 16 times the pixels, clipped by the view: at least 8 times, or
        # most of the view.
        run.check("Custom Zoom 400% zooms", m >= min(8 * n, 0.8 * v.size[0] * v.size[1]), f"white pixels {n} -> {m}")
        # The tool box's Normal Size button, right of Zoom To Window.
        app.pick_tool(len(TOOLS) + 1)
        time.sleep(0.3)
        k = whites(app.capture(view_only=True))
        run.check("The Normal Size button zooms back to 100%", k == n, f"white pixels {m} -> {k}, {n} at 100%")
    finally:
        app.close()


def stretch_method(run):
    """The Method list of Stretch and Skew, chosen from by keyboard."""
    app = App(run.exe, monitor=run.monitor, args=("--size", "200x120"))
    try:
        app.stroke([(20, 10), (20, 60)])
        line = pixel(app, 20, 30)
        d = app.open_dialog("stretch-skew")
        app.char(d, "50")
        app.mnemonic(d, "m")
        app.key(VK_F4, hwnd=d)
        app.key(VK_END, hwnd=d)
        app.key(VK_RETURN, hwnd=d)  # Takes Area Averaging, the last.
        close_dialog(app, d, VK_RETURN)
        app.image = (100, 120)
        got = pixel(app, 10, 30)
        run.check("Area Averaging at 50% mixes a line with the white beside it", line == BLACK and got == (128, 128, 128), f"{line} -> {got}")
    finally:
        app.close()


def paste_enlarges(run):
    """A paste sizes the canvas without asking, and undo and redo take the
    size with them."""
    INK = (200, 30, 60)
    # The canvas, a stroke on it or not, the picture, the canvas wanted.
    cases = (
        ("a larger picture on an empty canvas", (60, 40), False, (160, 90), (160, 90)),
        ("a smaller picture on an empty canvas", (160, 90), False, (60, 40), (60, 40)),
        ("a larger picture on a drawn canvas", (60, 40), True, (160, 90), (160, 90)),
        ("a wider, lower picture on a drawn canvas", (60, 90), True, (160, 40), (160, 90)),
        ("a smaller picture on a drawn canvas", (160, 90), True, (60, 40), (160, 90)),
    )
    same = lambda a, b: a.tobytes() == b.tobytes()  # noqa: E731
    for name, size, drawn, picture, want in cases:
        app = App(run.exe, monitor=run.monitor, args=("--size", "%dx%d" % size))
        path = os.path.join(app.data_dir, "pasted.png")
        Image.new("RGB", picture, INK).save(path)
        try:
            if drawn:
                app.stroke([(5, 5), (30, 5)])
            app.pick_tool("select")
            before = app.capture(view_only=True)
            app.file(path)
            app.command("paste-from")
            pasted = app.capture(view_only=True)
            run.check(f"Pasting {name} asks nothing", not app.messages(), f"{app.messages()}")
            app.key(ord("Z"), ctrl=True)
            undone = app.capture(view_only=True)
            app.key(ord("Y"), ctrl=True)
            redone = app.capture(view_only=True)
            run.check("One undo brings back the canvas and its size", not same(before, pasted) and same(before, undone))
            run.check("One redo brings the paste back", same(pasted, redone))
            # Put down by choosing another tool, the picture and the white
            # around it are the canvas. Along a row and a column a quarter
            # in, which miss the handles in the middle of the sides.
            app.pick_tool("pencil")
            img = app.capture(view_only=True).convert("RGB")
            x0, y0 = canvas_origin(img, want)
            canvas = (INK, WHITE)
            row = [img.getpixel((x0 + x, y0 + want[1] // 4)) in canvas for x in range(-1, want[0] + 1)]
            col = [img.getpixel((x0 + want[0] // 4, y0 + y)) in canvas for y in range(-1, want[1] + 1)]
            fits = all(not r[0] and not r[-1] and all(r[1:-1]) for r in (row, col))
            run.check(f"Pasting {name} gives a {want[0]}x{want[1]} canvas", fits)
        finally:
            app.close()


def paste_too_large(run):
    """A paste the canvas cannot grow to hold is asked about first: past
    the 2^28 pixels a canvas may have, and past what free memory allows."""
    too_large(run, 34000, (), "8,000 x 34,000 pixels", "paintSimple holds up to 268,435,456 pixels")
    # 100 MB at the 20 bytes a pixel that Editor::max_pixels asks for.
    too_large(run, 9000, ("--free-memory", "100"), "8,000 x 9,000 pixels",
              "the free memory is enough for up to 5,242,880 pixels")


def too_large(run, height, args, size, limit):
    app = App(run.exe, monitor=run.monitor, args=("--size", "8000x40", *args))
    path = os.path.join(app.data_dir, "tall.png")
    Image.new("RGB", (40, height), (200, 30, 60)).save(path)
    try:
        app.stroke([(5, 5), (30, 5)])
        app.pick_tool("select")
        before = app.capture(view_only=True)
        for answer, changes in (("no", False), ("yes", True)):
            shown = len(app.messages())
            app.file(path)
            app.answer(answer)
            app.command("paste-from")
            new = app.messages()[shown:]
            run.check(f"A paste needing {size} warns, answered {answer}",
                      len(new) == 1 and size in new[0][0] and limit in new[0][0], f"{new}")
            after = app.capture(view_only=True)
            run.check(f"Answered {answer}, it {'pastes' if changes else 'changes nothing'}",
                      (after.tobytes() != before.tobytes()) == changes)
    finally:
        app.close()


def updates(run):
    """Check for Updates, asking a server here that answers as GitHub does."""
    asked = []

    class GitHub(http.server.BaseHTTPRequestHandler):
        tag = ""

        def do_HEAD(self):
            asked.append((self.command, self.path))
            self.send_response(302)
            self.send_header("Location", "https://github.com/Ikkoru/paintSimple/releases" + self.tag)
            self.end_headers()

        def log_message(self, *args):
            pass

    server = http.server.HTTPServer(("127.0.0.1", 0), GitHub)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    app = App(run.exe, monitor=run.monitor, args=("--updates-port", str(server.server_port)))

    def check(tag, *answers):
        GitHub.tag = tag
        shown = len(app.messages())
        for a in answers:
            app.answer(a)
        app.command("check-for-updates", settle=0)
        end = time.time() + 15
        while len(app.messages()) == shown and time.time() < end:
            time.sleep(0.05)
        time.sleep(0.3)
        return [m[0] for m in app.messages()[shown:]]

    try:
        page = "https://github.com/Ikkoru/paintSimple/releases"
        got = check("/tag/v99.10.0", "yes")
        run.check("A newer release is offered, and Yes opens the releases page",
                  len(got) == 2 and "paintSimple 99.10.0 is available" in got[0] and got[1] == page, f"{got}")
        got = check("/tag/v99.10.0", "no")
        run.check("Answered No, it opens nothing", len(got) == 1 and "99.10.0" in got[0], f"{got}")
        got = check("/tag/v0.0.1")
        run.check("With no newer release it says so", len(got) == 1 and "You have the latest version" in got[0], f"{got}")
        got = check("")
        run.check("An answer without a release is a failure", len(got) == 1 and "could not reach" in got[0], f"{got}")
        run.check("Each check asks once for the latest release",
                  asked == [("HEAD", "/Ikkoru/paintSimple/releases/latest")] * 4, f"{asked}")
        server.shutdown()
        server.server_close()
        got = check("")
        run.check("Without a connection it says so", len(got) == 1 and "could not reach" in got[0], f"{got}")
    finally:
        app.close()


def canvas_origin(img, size):
    """Where the canvas's top left is in the view's capture `img`, for a
    canvas of `size` that fits it: centred (`View::origin`)."""
    return (img.width - size[0]) // 2, (img.height - size[1]) // 2


def palettes(run):
    """Get Colors and Save Colors: a palette written elsewhere replaces the
    colour box, and each extension writes its own format."""
    app = run.app()
    at = lambda name: os.path.join(app.data_dir, name)  # noqa: E731
    starts = {"pal": b"RIFF", "psppalette": b"JASC-PAL", "gpl": b"GIMP Palette", "txt": b"; Paint.NET", "hex": b"123456",
              "act": b"\x12\x34\x56", "aco": b"\x00\x01\x00\x02", "ase": b"ASEF"}
    try:
        with open(at("in.hex"), "w", encoding="ascii") as f:
            f.write("123456\nff8000\n")
        app.file(at("in.hex"))
        app.command("get-colors")
        app.pick_color(1)
        app.stroke([(100, 100), (160, 100)])
        got = pixel(app, 130, 100)
        run.check("Get Colors: the file's second colour draws", got == (0xFF, 0x80, 0), f"{got}")
        for ext, start in starts.items():
            app.file(at("out." + ext))
            app.command("save-colors", settle=0.3)
            try:
                with open(at("out." + ext), "rb") as f:
                    data = f.read()
            except OSError:
                data = b""
            run.check(f"Save Colors writes .{ext}", data.startswith(start), f"{data[:12]}")
        # The colour box changed, then read back from the last one.
        with open(at("in.hex"), "w", encoding="ascii") as f:
            f.write("00ff00\n00ff00\n")
        for path in (at("in.hex"), at("out.ase")):
            app.file(path)
            app.command("get-colors")
        app.pick_color(1)
        app.stroke([(100, 120), (160, 120)])
        got = pixel(app, 130, 120)
        run.check("Get Colors reads what Save Colors wrote", got == (0xFF, 0x80, 0), f"{got}")
    finally:
        app.close()


def vertical_text(run):
    """The Fonts toolbar's Vertical toggle: lines run down from the box's
    right edge, the second left of the first, and are written as shown."""
    app = run.app()
    box = (100, 60, 220, 200)

    def ink():
        """The dark pixels' extent in the box's right half and its left."""
        out = []
        img = app.capture(view_only=True)
        for x0, x1 in ((box[2] - 17, box[2] + 1), (box[2] - 34, box[2] - 17), (box[0] + 3, box[2] - 34)):
            ys = [y for y in range(box[1], box[3] - 4) for x in range(x0, x1)
                  if max(img.getpixel(app.image_to_view(x, y))) < 100]
            out.append((min(ys) - box[1], max(ys) - box[1]) if ys else None)
        return out

    try:
        app.pick_tool("text")
        app.stroke([box[:2], box[2:]])
        f = app.wait_window(TOOL)
        app.click(f, *tool_point(app, *VERTICAL))
        app.type_text("HHHHHHHH\nHH")
        # The caret shows as a dark line: out of the way, at the end of a
        # third line, which stays empty but for it.
        app.type_text("\n")
        first, second, rest = ink()
        run.check("Vertical text: the first line runs down the right edge", first is not None and first[0] < 6 and first[1] > 80, f"{first}")
        run.check("Vertical text: the second follows on its left", second is not None and 12 < second[1] < 40, f"{second}")
        app.key(VK_ESCAPE)
        run.check("Vertical text is written where it showed", ink() == [first, second, None], f"{ink()}, caret {rest}")
    finally:
        app.close()


class Composition:
    """An input method's composition in a window of the app's, as far as
    the app sees it: the message that starts one, and where Windows then
    has it (`ime::report` in crates/app/src/ime.rs)."""

    WM_IME_STARTCOMPOSITION, WM_IME_ENDCOMPOSITION = 0x010D, 0x010E

    def __init__(self, app, hwnd):
        self.app, self.hwnd = app, hwnd

    def start(self):
        u32.SendMessageW(self.hwnd, self.WM_IME_STARTCOMPOSITION, 0, 0)

    def end(self):
        u32.SendMessageW(self.hwnd, self.WM_IME_ENDCOMPOSITION, 0, 0)

    def report(self):
        if not self.app.send(f"composition {self.hwnd}", settle=0):
            raise RuntimeError("the app took no composition command")
        with open(os.path.join(self.app.data_dir, "composition.log"), encoding="utf-8") as f:
            return f.read().split("\t")

    def at(self):
        """The composition window's top-left and area, in the window's
        client pixels; None without an input method."""
        r = self.report()
        return None if r == [""] else ((int(r[0]), int(r[1])), tuple(map(int, r[2:6])))

    def font(self):
        """Its font's name, em height and the turn of its lines."""
        r = self.report()
        return None if r == [""] else (r[8], int(r[6]), int(r[7]))


def input_method(run):
    app = App(run.exe, monitor=run.monitor, args=("--size", "3000x2000"))
    try:
        app.pick_tool("text")
        c = Composition(app, app.main)
        c.start()
        run.check("Input method: none with no text box open", c.at() is None, f"{c.at()}")
        c.end()

        def place(x, y):
            """Image point x, y in the main window's client pixels."""
            p = wt.POINT(*app.image_to_view(x, y))
            u32.MapWindowPoints(app.view, app.main, ctypes.byref(p), 1)
            return p.x, p.y

        def near(got, want, slack):
            return got is not None and all(abs(g - w) <= slack for g, w in zip(got[0], want))

        left, top, right, bottom = 60, 60, 300, 220
        app.stroke([(left, top), (right, bottom)])
        c.start()
        got, want = c.at(), place(left, top)
        run.check("Input method: at an empty box's corner", near(got, want, 1), f"{got}, want {want}")
        run.check("Input method: the text's font", c.font() == ("Arial", 16, 0), f"{c.font()}")
        app.type_text("WWWW")
        got = c.at()
        run.check("Input method: follows the caret", got and 55 < got[0][0] - want[0] < 70 and got[0][1] == want[1], f"{got}, start {want}")
        run.check("Input method: wraps in the box", got and abs(got[1][0] - want[0]) <= 1 and abs(got[1][2] - place(right + 1, top)[0]) <= 1, f"{got}")

        before = got
        u32.PostMessageW(app.main, 0x020E, 120 << 16, 0)  # WM_MOUSEHWHEEL, one notch right
        time.sleep(0.3)
        after = c.at()
        run.check("Input method: scrolls with the picture", after and after[0][0] < before[0][0] and after[0][1] == before[0][1], f"{before} -> {after}")
        c.end()
    finally:
        app.close()

    app = run.app()
    try:
        app.pick_tool("text")
        app.stroke([(left, top), (right, bottom)])
        f = app.wait_window(TOOL)
        app.click(f, *tool_point(app, *VERTICAL))
        c = Composition(app, app.main)
        c.start()
        p = wt.POINT(*app.image_to_view(right + 1, top))
        u32.MapWindowPoints(app.view, app.main, ctypes.byref(p), 1)
        got, font = c.at(), c.font()
        # A line of 12-point Arial is 18 pixels high.
        run.check("Input method: vertical text's first column", got and abs(got[0][0] + 18 - p.x) <= 1 and abs(got[0][1] - p.y) <= 1, f"{got}, right edge {(p.x, p.y)}")
        run.check("Input method: vertical text's font", font == ("@Yu Gothic UI", 16, 2700), f"{font}")
        c.end()
        app.key(VK_ESCAPE)
        d = app.open_dialog("attributes")
        c = Composition(app, d)
        app.char(d, "1")
        c.start()
        one = c.at()
        c.end()
        app.char(d, "2")
        c.start()
        two = c.at()
        c.end()
        w, h = window_rect(d)[2] - window_rect(d)[0], window_rect(d)[3] - window_rect(d)[1]
        run.check("Input method: at a dialog's caret", one and two and 0 < one[0][0] < two[0][0] < w and 20 * app.scale < one[0][1] < h, f"{one}, {two}, window {(w, h)}")
        close_dialog(app, d, VK_ESCAPE)
    finally:
        app.close()


def composed_text_is_kept(run):
    """Text an input method still composes when the box closes is written
    as the same text typed is."""
    text, box = "かな", [(60, 60), (300, 220)]

    def written(close, compose):
        app = run.app()
        try:
            app.pick_tool("text")
            app.stroke(box)
            if compose:
                c = Composition(app, app.main)
                c.start()
                if not app.send(f"compose {text}"):
                    raise RuntimeError("the input method took no text")
            else:
                app.type_text(text)
            close(app)
            # Whatever the input method still sends has arrived.
            time.sleep(0.3)
            app.pick_tool("pencil")
            img = app.capture(view_only=True)
            (x0, y0), (x1, y1) = (app.image_to_view(*p) for p in box)
            return img.crop((x0, y0, x1, y1))
        finally:
            app.close()

    outside = lambda app: app.stroke([(400, 300), (401, 300)])
    typed = written(outside, compose=False)
    run.check("Input method: the typed text shows", min(typed.convert("L").getdata()) < 100)
    ways = {"a click outside": outside, "another tool": lambda app: app.pick_tool("pencil"), "a command": lambda app: app.command("select-all")}
    for name, close in ways.items():
        run.check(f"Input method: {name} keeps the composed text", written(close, compose=True).tobytes() == typed.tobytes())


def panning(run):
    """Middle-drag and Space+drag move the picture with the pointer and
    draw nothing; with Space released a left drag draws again."""
    WM_KEYDOWN, WM_KEYUP, WM_MOUSEMOVE, WM_LBUTTONDOWN = 0x0100, 0x0101, 0x0200, 0x0201
    WM_MBUTTONDOWN, WM_MBUTTONUP, MK_LBUTTON, MK_MBUTTON, VK_SPACE = 0x0207, 0x0208, 0x0001, 0x0010, 0x20
    app = App(run.exe, monitor=run.monitor, args=("--size", "3000x2000"))
    try:
        app.pick_color(16)
        app.stroke([(100, 100), (140, 100)])
        ink = pixel(app, 120, 100)

        def inked():
            v = app.capture(view_only=True)
            pts = [(x, y) for y in range(v.size[1]) for x in range(v.size[0]) if v.getpixel((x, y)) == ink]
            return (min(pts), len(pts)) if pts else (None, 0)

        def drag(down, up, held, a, b):
            u32.PostMessageW(app.view, down, held, lparam(*a))
            for t in (0.5, 1.0):
                p = (round(a[0] + (b[0] - a[0]) * t), round(a[1] + (b[1] - a[1]) * t))
                u32.PostMessageW(app.view, WM_MOUSEMOVE, held, lparam(*p))
            u32.PostMessageW(app.view, up, 0, lparam(*b))
            time.sleep(0.4)

        s = app.scale
        (p0, n0) = inked()
        run.check("A stroke shows before panning", ink != WHITE and n0 > 0, f"ink {ink}, {n0} pixels")
        drag(WM_MBUTTONDOWN, WM_MBUTTONUP, MK_MBUTTON, (400 * s, 300 * s), (350 * s, 260 * s))
        (p1, n1) = inked()
        want = None if p0 is None else (p0[0] - 50 * s, p0[1] - 40 * s)
        run.check("Middle-drag pans the view and draws nothing", p1 == want and n1 == n0, f"{p0} -> {p1}, want {want}; ink {n0} -> {n1}")

        u32.PostMessageW(app.main, WM_KEYDOWN, VK_SPACE, 1)
        time.sleep(0.2)
        drag(WM_LBUTTONDOWN, WM_LBUTTONUP, MK_LBUTTON, (350 * s, 260 * s), (380 * s, 290 * s))
        u32.PostMessageW(app.main, WM_KEYUP, VK_SPACE, 1 | (3 << 30))
        time.sleep(0.3)
        (p2, n2) = inked()
        want = None if p1 is None else (p1[0] + 30 * s, p1[1] + 30 * s)
        run.check("Space+drag pans the view and draws nothing", p2 == want and n2 == n0, f"{p1} -> {p2}, want {want}; ink {n0} -> {n2}")

        drag(WM_LBUTTONDOWN, WM_LBUTTONUP, MK_LBUTTON, (380 * s, 290 * s), (420 * s, 290 * s))
        (_, n3) = inked()
        run.check("With Space released a left drag draws", n3 > n2, f"ink {n2} -> {n3}")
    finally:
        app.close()


def view_bitmap_scrolls(run):
    """View Bitmap on a picture larger than the monitor: the wheel and
    Shift+wheel scroll it, a middle-drag and Space with a left drag pan it
    and leave it open, and a plain click closes it."""
    WM_KEYDOWN, WM_KEYUP, WM_MOUSEMOVE, WM_LBUTTONDOWN, WM_LBUTTONUP = 0x0100, 0x0101, 0x0200, 0x0201, 0x0202
    WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEWHEEL, VK_SPACE = 0x0207, 0x0208, 0x020A, 0x20
    MK_LBUTTON, MK_MBUTTON, MK_SHIFT = 0x0001, 0x0010, 0x0004
    BITMAP = "paintSimple.ViewBitmap"
    app = App(run.exe, monitor=run.monitor, args=("--size", "5000x3000"))
    try:
        app.pick_color(16)
        app.stroke([(100, 100), (140, 100)])
        ink = pixel(app, 120, 100)
        app.key(ord("F"), ctrl=True)
        bm = app.wait_window(BITMAP)

        # An axis the picture fits along does not scroll: it is centred.
        l, t, r, b = window_rect(bm)
        sw, sh = r - l, b - t
        fits = (5000 <= sw, 3000 <= sh)
        ox, oy = ((sw - 5000) // 2 if fits[0] else 0), ((sh - 3000) // 2 if fits[1] else 0)

        def at(dx, dy):
            # The stroke's first pixel once scrolled to the top left and
            # panned by (dx, dy) along the axes that scroll.
            return (100 + ox + (0 if fits[0] else dx), 100 + oy + (0 if fits[1] else dy))

        def first_ink():
            img = capture_window(bm).convert("RGB")
            w, h = img.size
            for y in range(0, min(h, oy + 400)):
                for x in range(0, min(w, ox + 400)):
                    if img.getpixel((x, y)) == ink:
                        return (x, y)
            return None

        def drag(down, held, a, b):
            u32.PostMessageW(bm, down, held, lparam(*a))
            for t in (0.5, 1.0):
                p = (round(a[0] + (b[0] - a[0]) * t), round(a[1] + (b[1] - a[1]) * t))
                u32.PostMessageW(bm, WM_MOUSEMOVE, held, lparam(*p))
            u32.PostMessageW(bm, down + 1, 0, lparam(*b))
            time.sleep(0.4)

        run.check("View Bitmap opens on the picture's middle", first_ink() is None, "the stroke at the top left is off screen")
        for _ in range(40):
            u32.PostMessageW(bm, WM_MOUSEWHEEL, 120 << 16, 0)
            u32.PostMessageW(bm, WM_MOUSEWHEEL, (120 << 16) | MK_SHIFT, 0)
        time.sleep(0.5)
        p = first_ink()
        run.check("The wheel and Shift+wheel scroll it to the top left", p == at(0, 0), f"stroke at {p}, want {at(0, 0)}")
        drag(WM_MBUTTONDOWN, MK_MBUTTON, (500, 500), (450, 460))
        p = first_ink()
        run.check("A middle-drag pans it", p == at(-50, -40), f"stroke at {p}, want {at(-50, -40)}")
        u32.PostMessageW(app.main, WM_KEYDOWN, VK_SPACE, 1)
        time.sleep(0.2)
        drag(WM_LBUTTONDOWN, MK_LBUTTON, (450, 460), (480, 490))
        u32.PostMessageW(app.main, WM_KEYUP, VK_SPACE, 1 | (3 << 30))
        time.sleep(0.3)
        p = first_ink()
        run.check("Space and a left drag pan it, and it stays open", p == at(-20, -10) and u32.IsWindow(bm), f"stroke at {p}, want {at(-20, -10)}")
        # Shift, Ctrl and Alt, as Shift+wheel needs, leave it open.
        WM_SYSKEYDOWN, WM_SYSKEYUP, VK_SHIFT, VK_CONTROL, VK_MENU = 0x0104, 0x0105, 0x10, 0x11, 0x12
        for down, up, vk in ((WM_KEYDOWN, WM_KEYUP, VK_SHIFT), (WM_KEYDOWN, WM_KEYUP, VK_CONTROL), (WM_SYSKEYDOWN, WM_SYSKEYUP, VK_MENU)):
            u32.PostMessageW(app.main, down, vk, 1)
            u32.PostMessageW(app.main, up, vk, 1 | (3 << 30))
        time.sleep(0.4)
        run.check("Shift, Ctrl and Alt leave it open", u32.IsWindow(bm))
        # What the Windows key and Alt+Tab bring: another window active.
        WM_ACTIVATE, WA_INACTIVE = 0x0006, 0
        u32.PostMessageW(bm, WM_ACTIVATE, WA_INACTIVE, 0)
        time.sleep(0.4)
        run.check("Losing the activation leaves it open", u32.IsWindow(bm))
        # Ctrl+wheel on the stroke's first pixel zooms in about it: the
        # pixel stays under the pointer.
        p = first_ink()
        l, t, _, _ = window_rect(bm)
        u32.PostMessageW(bm, WM_MOUSEWHEEL, (120 << 16) | 0x0008, lparam(l + p[0], t + p[1]))
        time.sleep(0.4)
        q = first_ink()
        run.check("Ctrl+wheel zooms it about the pointer", q == p, f"stroke at {p} -> {q}")
        u32.PostMessageW(bm, WM_LBUTTONDOWN, MK_LBUTTON, lparam(10, 10))
        u32.PostMessageW(bm, WM_LBUTTONUP, 0, lparam(10, 10))
        time.sleep(0.4)
        run.check("A click closes it", not u32.IsWindow(bm))
    finally:
        app.close()


def white_run(img):
    """The white picture's on-screen width and left edge: the longest run
    of white along the capture's middle row."""
    img = img.convert("RGB")
    w, h = img.size
    best, start, left = 0, None, None
    for x in range(w + 1):
        white = x < w and img.getpixel((x, h // 2)) == WHITE
        if white and start is None:
            start = x
        elif not white and start is not None:
            if x - start > best:
                best, left = x - start, start
            start = None
    return best, left


def zoom_keys(run):
    """Ctrl+=, Ctrl++ and Ctrl+- step the canvas's zoom along Ctrl+wheel's
    ladder; in Fullscreen Image the zoom keys and Ctrl+wheel zoom the
    picture and leave it open."""
    VK_OEM_PLUS, VK_OEM_MINUS, VK_ADD, VK_SUBTRACT, VK_PRIOR, VK_NEXT = 0xBB, 0xBD, 0x6B, 0x6D, 0x21, 0x22
    WM_MOUSEWHEEL, MK_CONTROL = 0x020A, 0x0008
    BITMAP = "paintSimple.ViewBitmap"
    W = 200
    app = App(run.exe, monitor=run.monitor, args=("--size", f"{W}x100"))
    try:
        s = app.scale

        def canvas():
            return white_run(app.capture(view_only=True))[0]

        # The ladder's steps around 100%: 83, 100, 119, 142 (paint-core's
        # view.rs). A width is round(W * pct / 100) at the UI scale.
        def at(pct):
            return round(W * s * pct / 100)

        run.check("The canvas starts at 100%", canvas() == at(100), f"{canvas()}, want {at(100)}")
        steps = (
            ("Ctrl+=", VK_OEM_PLUS, False, 119),
            ("Ctrl++", VK_OEM_PLUS, True, 142),
            ("Ctrl+-", VK_OEM_MINUS, False, 119),
            ("Ctrl+- on the keypad", VK_SUBTRACT, False, 100),
        )
        for name, vk, shift, pct in steps:
            app.key(vk, ctrl=True, shift=shift)
            run.check(f"{name} zooms the canvas to {pct}%", canvas() == at(pct), f"{canvas()}, want {at(pct)}")
        app.key(VK_ADD)
        run.check("The keypad's + zooms the canvas to 119%", canvas() == at(119), f"{canvas()}, want {at(119)}")
        app.key(VK_SUBTRACT)
        run.check("The keypad's - zooms the canvas to 100%", canvas() == at(100), f"{canvas()}, want {at(100)}")
        # In a text box the keypad's keys type: the zoom stays.
        app.pick_tool("text")
        app.stroke([(20, 20), (150, 70)])
        app.key(VK_ADD)
        run.check("In a text box the keypad's + does not zoom", canvas() == at(100), f"{canvas()}, want {at(100)}")
        app.key(VK_ESCAPE)
        app.pick_tool("pencil")

        app.key(ord("F"), ctrl=True)
        bm = app.wait_window(BITMAP)

        # Fullscreen Image shows the picture unscaled, at the screen's
        # pixels, whatever the UI scale.
        def picture():
            # A key that closed it reads as no picture.
            return white_run(capture_window(bm)) if u32.IsWindow(bm) else (0, None)

        def width():
            return picture()[0]

        def wide(pct):
            return round(W * pct / 100)

        run.check("Fullscreen Image starts at 100%", width() == wide(100), f"{width()}, want {wide(100)}")
        for name, vk, ctrl, pct in (("Ctrl+=", VK_OEM_PLUS, True, 119), ("Ctrl+-", VK_OEM_MINUS, True, 100),
                                    ("Ctrl+-", VK_OEM_MINUS, True, 83), ("the keypad's +", VK_ADD, False, 100),
                                    ("the keypad's -", VK_SUBTRACT, False, 83), ("Ctrl+PgDn", VK_NEXT, True, 400),
                                    ("Ctrl+PgUp", VK_PRIOR, True, 100)):
            app.key(vk, ctrl=ctrl)
            run.check(f"In Fullscreen Image {name} zooms to {pct}% and leaves it open",
                      width() == wide(pct) and bool(u32.IsWindow(bm)), f"{width()}, want {wide(pct)}")

        # A picture that fits stays centred, so where the pointer is does
        # not show here; view_bitmap_scrolls checks the anchor.
        l, t, r, b = window_rect(bm)
        middle = lparam((l + r) // 2, (t + b) // 2)
        u32.PostMessageW(bm, WM_MOUSEWHEEL, (120 << 16) | MK_CONTROL, middle)
        time.sleep(0.4)
        run.check("In Fullscreen Image Ctrl+wheel up zooms in", width() == wide(119), f"{width()}, want {wide(119)}")
        u32.PostMessageW(bm, WM_MOUSEWHEEL, (((-120) & 0xFFFF) << 16) | MK_CONTROL, middle)
        time.sleep(0.4)
        run.check("Ctrl+wheel down zooms out", width() == wide(100), f"{width()}, want {wide(100)}")
        app.key(ord("A"))
        run.check("Another key closes it", not u32.IsWindow(bm))
        run.check("The canvas keeps its own zoom", canvas() == at(100), f"{canvas()}, want {at(100)}")
    finally:
        app.close()


def thumbnail_outline(run):
    """The thumbnail shows a selection's outline, as jspaint's does."""
    # Larger than the thumbnail at any scale: a smaller picture is centred.
    app = App(run.exe, monitor=run.monitor, args=("--size", "1200x900"))
    try:
        app.pick_tool("select")
        app.stroke([(10, 10), (60, 40)])
        app.send("command show-thumbnail")
        t = app.wait_window(TOOL)
        img = capture_window(t).convert("RGB")
        # The thumbnail shows the picture's corner at 100%: one image
        # pixel to one screen pixel, from the content's origin.
        ox, oy = TOOL_ORIGIN[0] * app.scale, TOOL_ORIGIN[1] * app.scale
        edge = [img.getpixel((ox + 10, oy + y)) for y in range(12, 38)]
        inside = img.getpixel((ox + 35, oy + 25))
        run.check(
            "The thumbnail shows the selection's outline",
            any(p != WHITE for p in edge) and inside == WHITE,
            f"edge {sorted(set(edge))}, inside {inside}",
        )
    finally:
        app.close()


def history_and_threshold(run):
    app = run.app()
    try:
        app.pick_color(16)
        app.stroke([(30, 30), (90, 30)])
        app.pick_color(5)
        app.stroke([(30, 60), (90, 60)])
        app.command("history", settle=0.3)
        h = app.wait_window(TOOL)
        line = lambda k: tool_point(app, HISTORY_LIST[0] + 50, HISTORY_LIST[1] + 2 + HISTORY_LINE * k + HISTORY_LINE // 2)  # noqa: E731
        app.click(h, *line(0))
        time.sleep(0.4)
        got = (pixel(app, 50, 30), pixel(app, 50, 60))
        run.check("History: its first line shows the blank picture", got == (WHITE, WHITE), f"{got}")
        app.click(h, *line(2))
        time.sleep(0.4)
        got = (pixel(app, 50, 30), pixel(app, 50, 60))
        run.check("History: its last line shows both strokes", WHITE not in got, f"{got}")

        # Three colours with the white, so Black and white asks for a
        # threshold.
        d = app.open_dialog("attributes")
        app.mnemonic(d, "b")
        before = app.windows(DIALOG)
        app.key(VK_RETURN, hwnd=d)
        t = app.wait_window(DIALOG, before)
        x0, y0, width = SLIDER
        mid = pixel(app, 300, 200)
        app.click(t, *dialog_point(app, x0 + width - 3, y0 + 12))
        time.sleep(0.5)
        right = pixel(app, 300, 200)
        app.click(t, *dialog_point(app, x0 + 3, y0 + 12))
        time.sleep(0.5)
        left = pixel(app, 300, 200)
        run.check("Threshold: 1 turns white black, 0 keeps it white", (mid, right, left) == (WHITE, BLACK, WHITE),
                  f"0.5 {mid}, 1 {right}, 0 {left}")
        close_dialog(app, t, VK_ESCAPE)
        got = pixel(app, 50, 30)
        run.check("Threshold: Cancel restores the colours", got not in (BLACK, WHITE), f"{got}")
    finally:
        app.close()


def colors_and_caption(run):
    app = run.app()
    s = app.scale
    try:
        d = app.open_dialog("edit-colors")
        # Basic colour 8 (row 1, column 0) is red.
        app.click(d, *dialog_point(app, BASIC_GRID[0] + 10, BASIC_GRID[1] + PITCH[1] + 8))
        close_dialog(app, d, VK_RETURN)
        app.stroke([(100, 100), (160, 100)])
        run.check("Edit Colors: the chosen colour draws", pixel(app, 130, 100) == (255, 0, 0), f"{pixel(app, 130, 100)}")
        # A swatch pressed twice with the right button: Edit Colors on it,
        # whose OK sets the background colour, which the right button draws.
        app.pick_color(2, right=True)
        app.pick_color(2, right=True)
        try:
            d = app.wait_window(DIALOG, timeout=3.0)
        except RuntimeError:
            d = None
        run.check("A swatch pressed twice opens Edit Colors", d is not None)
        if d is not None:
            app.click(d, *dialog_point(app, BASIC_GRID[0] + 10, BASIC_GRID[1] + PITCH[1] + 8))
            close_dialog(app, d, VK_RETURN)
            app.stroke([(100, 120), (160, 120)], right=True)
            got = pixel(app, 130, 120)
            run.check("A swatch pressed twice: Edit Colors sets the slot", got == (255, 0, 0), f"{got}")
        app.pick_color(3)
        app.pick_color(4)
        time.sleep(0.6)
        run.check("Presses on two swatches open no dialog", not app.windows(DIALOG))

        r = wt.RECT()
        u32.GetWindowRect(app.main, ctypes.byref(r))
        u32.PostMessageW(app.main, WM_NCLBUTTONDBLCLK, HTCAPTION, lparam((r.left + r.right) // 2, r.top + (BORDER + CAPTION // 2) * s))
        time.sleep(0.6)
        run.check("A double-click on the caption maximises", bool(u32.IsZoomed(app.main)))
        u32.PostMessageW(app.main, WM_SYSCOMMAND, SC_RESTORE, 0)
        time.sleep(0.6)

        def press(button, hit):
            u32.GetWindowRect(app.main, ctypes.byref(r))
            close_left = r.right - (BORDER + EDGE + BUTTON[0]) * s
            left = close_left if button == "close" else close_left - (GAP + BUTTON[0]) * s
            pt = (left + BUTTON[0] * s // 2, r.top + (BORDER + EDGE + BUTTON[1] // 2) * s)
            u32.PostMessageW(app.main, WM_NCLBUTTONDOWN, hit, lparam(*pt))
            p = wt.POINT(*pt)
            u32.ScreenToClient(app.main, ctypes.byref(p))
            u32.PostMessageW(app.main, WM_LBUTTONUP, 0, lparam(p.x, p.y))
            time.sleep(0.6)

        press("max", HTMAXBUTTON)
        run.check("The maximise button maximises", bool(u32.IsZoomed(app.main)))
        u32.PostMessageW(app.main, WM_SYSCOMMAND, SC_RESTORE, 0)
        time.sleep(0.6)
        press("close", HTCLOSE)
        try:
            app.proc.wait(5)
            closed = True
        except Exception:
            closed = False
        run.check("The close button closes the program", closed)
    finally:
        app.close()


def rects(app):
    """The window's and the client area's screen rectangles."""
    r, c, p = wt.RECT(), wt.RECT(), wt.POINT(0, 0)
    u32.GetWindowRect(app.main, ctypes.byref(r))
    u32.GetClientRect(app.main, ctypes.byref(c))
    u32.ClientToScreen(app.main, ctypes.byref(p))
    return (r.left, r.top, r.right, r.bottom), (p.x, p.y, p.x + c.right, p.y + c.bottom)


def fullscreen_round_trip(run, app, label):
    s = app.scale

    def caption_colour():
        img = capture_window(app.main)
        return img.getpixel((img.size[0] // 2, (BORDER + CAPTION // 2) * s))

    before, zoomed, caption = rects(app), bool(u32.IsZoomed(app.main)), caption_colour()
    app.key(VK_F11, settle=0.8)
    win, client = rects(app)
    mon = tuple(monitors()[run.monitor][:4])
    run.check(f"{label}: fullscreen covers the monitor", win == mon, f"{win} vs {mon}")
    run.check(f"{label}: fullscreen has no frame", client == win, f"client {client}")
    hit = app.hit_test(win[0] + 10 * s, win[1] + 5 * s)
    run.check(f"{label}: fullscreen's corner is client", hit == HTCLIENT, f"{hit}")
    app.key(VK_F11, settle=0.8)
    after = rects(app)
    run.check(f"{label}: F11 again restores the rectangles", after == before, f"{after} vs {before}")
    run.check(f"{label}: and the maximised state", bool(u32.IsZoomed(app.main)) == zoomed)
    run.check(f"{label}: and the caption", caption_colour() == caption, f"{caption} -> {caption_colour()}")
    # The client's right edge is the caption's; its top the caption's
    # bottom (a maximised window overhangs its monitor, so its window
    # rectangle cannot place the buttons).
    _, client = after
    x = client[2] - (EDGE + BUTTON[0] + GAP + BUTTON[0] // 2) * s
    y = client[1] - (CAPTION - EDGE - BUTTON[1] // 2) * s
    hit = app.hit_test(x, y)
    run.check(f"{label}: HTMAXBUTTON over the maximise button", hit == HTMAXBUTTON, f"{hit}")


def fullscreen_and_menus(run):
    app = run.app()
    try:
        app.look_active(app.main)
        fullscreen_round_trip(run, app, "Normal")
        u32.PostMessageW(app.main, WM_SYSCOMMAND, SC_MAXIMIZE, 0)
        time.sleep(0.8)
        app.look_active(app.main)
        fullscreen_round_trip(run, app, "Maximised")
        u32.PostMessageW(app.main, WM_SYSCOMMAND, SC_RESTORE, 0)
        time.sleep(0.8)

        d = app.open_dialog("attributes")
        app.alt_tap(hwnd=d)
        app.f10(hwnd=d)
        app.key(ord("F"), alt=True, hwnd=d)
        app.key(ord("V"), alt=True, hwnd=d)
        run.check("Alt, F10, Alt+F and Alt+V in a dialog open no menu", not app.popups() and u32.IsWindowVisible(d),
                  f"menus {app.popups()}")
        close_dialog(app, d, VK_ESCAPE)
        run.check("The main window is enabled after the dialog", bool(u32.IsWindowEnabled(app.main)))
    finally:
        app.close()


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--exe", required=True)
    ap.add_argument("--monitor", type=int, action="append", help="monitor index; repeat for several (default 0)")
    a = ap.parse_args()
    failures = 0
    for m in a.monitor or [0]:
        run = Run(a.exe, m)
        for part in (image_dialogs, stretch_method, paste_enlarges, paste_too_large, updates, palettes, vertical_text, input_method, composed_text_is_kept, panning, view_bitmap_scrolls, zoom_keys, thumbnail_outline, history_and_threshold, colors_and_caption, fullscreen_and_menus):
            part(run)
        failures += run.failures
    print("ok" if not failures else f"{failures} failed")
    sys.exit(1 if failures else 0)


if __name__ == "__main__":
    main()
