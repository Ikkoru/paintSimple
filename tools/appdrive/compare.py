"""Run one scenario with the GDI and the GPU (flip) presenter and compare
the canvas view after each step, pixel for pixel.

The presenters must show identical pixels (PLAN.md, Presentation):
paint-core's render.rs defines them and both draw that definition. This
is the real-app side of crates/app/src/canvas_gpu.rs's test: the same
input posted to two windows, each captured with PrintWindow.

    py -3 tools/appdrive/compare.py --exe target/release/paintSimple.exe --out <dir> --monitor 0 --monitor 2

The scenario (`overlays`) shows every kind of mark the editor makes: a
shape and an open polygon, a floating selection moved and stamped, a
free-form trail held mid-drag, an open text box with its caret, a canvas
handle held mid-drag with its dotted outline, zooms with the pixel grid
and below 100%. It also checks, in each presenter, what only the window
shows: the current-colours click swaps the colours; Ctrl+A selects all
and Enter puts it down; Ctrl+PgDn / Ctrl+PgUp zoom and come back;
Alt+Backspace undoes and F4 redoes.

Captures go to --out as m<monitor>-<presenter>-<nn>-<step>.png. Exit
status 1 when a step differs between the presenters or a check fails.
"""
import argparse
import os
import sys
import time

from PIL import ImageChops

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import appdrive  # noqa: E402

# The image the scenario opens, in pixels: --size.
W, H = 400, 300
WM_SYSKEYDOWN, VK_BACK, VK_F4 = 0x0104, 0x08, 0x73


class Run:
    """One presenter's run: captures by step, and failed checks."""

    def __init__(self, app, out, tag):
        self.app, self.out, self.tag = app, out, tag
        self.shots, self.failed = {}, []

    def shot(self, name, settle=0.3):
        time.sleep(settle)
        img = self.app.capture(view_only=True)
        n = len(self.shots)
        img.save(os.path.join(self.out, f"{self.tag}-{n:02}-{name}.png"))
        self.shots[name] = img
        return img

    def expect(self, ok, what):
        if not ok:
            self.failed.append(what)

    def px(self, img, x, y):
        """The capture's pixel at image point x, y, at 100% and unscrolled."""
        return img.getpixel(self.app.image_to_view(x, y))


def same(a, b):
    return ImageChops.difference(a, b).getbbox() is None


def overlays(r):
    app = r.app
    s = app.scale
    app.pick_tool("brush")
    app.pick_color(16)
    app.stroke([(20, 30), (60, 45), (110, 40), (150, 90)])
    app.pick_tool("pencil")
    app.pick_color(4)
    app.pick_color(9, right=True)
    app.stroke([(10, 200), (100, 200)], right=True)
    app.swap_colors()
    app.stroke([(10, 210), (100, 210)])
    app.swap_colors()
    img = r.shot("strokes")
    r.expect(r.px(img, 50, 200) == r.px(img, 50, 210) != (255, 255, 255),
             "after the swap the left button draws what the right one did")

    app.pick_tool("rectangle")
    app.pick_option("fill-style", 1)
    app.stroke([(160, 30), (240, 100)])
    app.pick_tool("polygon")
    app.stroke([(260, 30), (320, 30)])
    app.stroke([(330, 90)])
    r.shot("polygon-open")
    app.pick_tool("pencil")
    r.shot("polygon-closed")

    before = r.shot("before-select-all")
    app.key(ord("A"), ctrl=True)
    r.expect(not same(r.shot("select-all"), before), "Ctrl+A shows a selection")
    app.key(appdrive.VK_RETURN)
    r.expect(same(r.shot("select-all-down"), before), "Enter puts the whole image down unchanged")

    app.pick_tool("select")
    app.stroke([(15, 20), (120, 100)])
    r.shot("selection")
    app.stroke([(60, 60), (90, 80)])
    r.shot("moved")
    app.stroke([(90, 80), (130, 80)], ctrl=True)
    r.shot("stamped")
    app.stroke([(390, 290)])
    r.shot("put-down")

    app.pick_tool("free-form-select")
    app.press(150, 150)
    app.move(210, 160)
    app.move(190, 230, settle=0.3)
    r.shot("free-form-trail")
    app.release(190, 230)
    r.shot("free-form")
    app.key(appdrive.VK_ESCAPE)

    app.pick_tool("text")
    app.stroke([(240, 140), (380, 220)])
    app.type_text("Hello\nworld")
    r.shot("text-open")
    app.stroke([(10, 290)])
    done = r.shot("text-down")

    # Alt+Backspace is a WM_SYSKEYDOWN with the Alt bit (29) in lParam.
    appdrive.u32.PostMessageW(app.main, WM_SYSKEYDOWN, VK_BACK, 1 | (1 << 29))
    # As App.key waits: a capture is a sent message, which overtakes a
    # posted key the window has not got to yet.
    time.sleep(0.3)
    r.expect(not same(r.shot("alt-backspace"), done), "Alt+Backspace undoes the text")
    app.key(VK_F4)
    r.expect(same(r.shot("f4"), done), "F4 redoes it")

    # The bottom-right canvas handle's square starts at the image's corner.
    hx, hy = W + s, H + s
    app.press(hx, hy)
    app.move(hx + 40, hy + 30, settle=0.3)
    r.shot("canvas-drag")
    app.release(hx + 40, hy + 30)
    app.image = (W + 40, H + 30)
    at100 = r.shot("canvas-resized")
    # The new area takes the background colour; beside the edges, away
    # from the handles at the corners and mid-edges, is the workspace's
    # grey.
    grey = (128, 128, 128)
    r.expect(r.px(at100, W + 39, H + 29) != grey and r.px(at100, W + 40, 100) == grey
             and r.px(at100, 0, 0) != grey and r.px(at100, 100, -1) == grey,
             "the canvas grew by the drag and stays centred")

    app.key(appdrive.VK_NEXT, ctrl=True)
    r.expect(not same(r.shot("ctrl-pgdn"), at100), "Ctrl+PgDn zooms in")
    app.key(appdrive.VK_PRIOR, ctrl=True)
    r.expect(same(r.shot("ctrl-pgup"), at100), "Ctrl+PgUp comes back to 100%")

    app.wheel(3, 100, 80)
    r.shot("170")
    app.wheel(5, 100, 80)
    r.shot("400")
    app.key(ord("G"), ctrl=True)
    r.shot("400-grid")
    app.wheel(-11, 100, 80)
    r.shot("58")
    app.wheel(-5, 100, 80)
    r.shot("23")


def run(exe, presenter, monitor, out):
    app = appdrive.App(exe, presenter=presenter, monitor=monitor, args=("--size", f"{W}x{H}"))
    r = Run(app, out, f"m{monitor}-{presenter}")
    try:
        overlays(r)
    finally:
        app.close()
    return r


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--exe", required=True)
    ap.add_argument("--out", required=True, help="folder for the captures")
    ap.add_argument("--monitor", type=int, action="append", help="index in Windows' monitor enumeration; repeatable")
    a = ap.parse_args()
    os.makedirs(a.out, exist_ok=True)
    bad = 0
    for m in a.monitor or [0]:
        gdi, flip = run(a.exe, "gdi", m, a.out), run(a.exe, "flip", m, a.out)
        for r in (gdi, flip):
            for what in r.failed:
                print(f"m{m} {r.tag}: FAILED {what}")
                bad += 1
        for name, g in gdi.shots.items():
            f = flip.shots[name]
            if g.size != f.size:
                print(f"m{m} {name}: sizes differ, {g.size} and {f.size}")
                bad += 1
                continue
            diff = ImageChops.difference(g, f)
            r_, g_, b_ = diff.split()
            changed = ImageChops.lighter(ImageChops.lighter(r_, g_), b_)
            n = diff.size[0] * diff.size[1] - changed.histogram()[0]
            colours = len(g.getcolors(1 << 20) or [])
            print(f"m{m} {name}: {g.size[0]}x{g.size[1]}, {colours} colours, "
                  + ("equal" if n == 0 else f"{n} pixels differ in {diff.getbbox()}"))
            bad += n > 0
    print("all equal, all checks passed" if not bad else f"{bad} problems")
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
