"""Draws a picture with paintSimple's own tools and captures the window
for the README.

    py -3 tools/appdrive/readme_shot.py --exe target/release/paintSimple.exe

writes .github/screenshot.png, at 100% on monitor 0. Run it again when
the window's look changes, and look at the result before committing it.
"""
import argparse
import math
import os
import random
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from appdrive import App  # noqa: E402

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
# Swatches of the default palette (paint-core's DEFAULT_PALETTE): the top
# row, then the bottom one.
BLACK, MAROON, GREEN, OLIVE, BLUE, BROWN = 0, 2, 4, 8, 10, 13
WHITE, RED, YELLOW, PALE_YELLOW, PALE_CYAN, ORANGE = 14, 16, 17, 22, 24, 27
# The fill styles: an outline around a fill, and the fill alone.
FILLED, SOLID = 1, 2
# Draw Opaque's second picture: no background behind the text.
TRANSPARENT = 1
IMAGE = (600, 400)


def draw(app):
    rnd = random.Random(4)

    def pen(tool, primary, secondary=None, option=None):
        app.pick_tool(tool)
        if option:
            app.pick_option(*option)
        app.pick_color(primary)
        if secondary is not None:
            app.pick_color(secondary, right=True)

    def click(x, y):
        app.stroke([(x, y)], settle=0.05)

    def line(points, settle=0.05):
        app.stroke(points, settle=settle)

    # The sky, with a sun in it.
    pen("fill", PALE_CYAN)
    click(10, 10)
    pen("ellipse", ORANGE, YELLOW, ("fill-style", FILLED))
    line([(470, 40), (530, 100)])
    pen("line", ORANGE, option=("stroke", 1))
    for k in range(12):
        a = k * math.pi / 6
        line([(round(500 + r * math.cos(a)), round(70 + r * math.sin(a))) for r in (40, 54)])
    # Clouds.
    pen("ellipse", WHITE, WHITE, ("fill-style", SOLID))
    for cx, cy in ((90, 66), (330, 48)):
        for x, y, w, h in ((-50, -6, 56, 30), (-28, -24, 54, 46), (4, -12, 54, 36)):
            line([(cx + x, cy + y), (cx + x + w, cy + y + h)])
    # Hills: an outline from edge to edge, filled.
    for color, top, wave in ((OLIVE, 235, 26), (GREEN, 285, 18)):
        pen("brush", color, option=("brush", 0))
        line([(x, round(top + wave * math.sin(x / 85 + top))) for x in range(0, IMAGE[0], 4)] + [(IMAGE[0] - 1, round(top + wave * math.sin(IMAGE[0] / 85 + top)))])
        pen("fill", color)
        click(300, IMAGE[1] - 4)
    # A house.
    pen("rectangle", BLACK, PALE_YELLOW, ("fill-style", FILLED))
    line([(90, 232), (210, 322)])
    pen("polygon", BLACK, RED, ("fill-style", FILLED))
    line([(78, 232), (150, 176)])
    line([(150, 176), (222, 232)])
    line([(222, 232), (78, 232)])
    pen("rectangle", BLACK, BROWN, ("fill-style", FILLED))
    line([(136, 268), (162, 322)])
    pen("rectangle", BLACK, BLUE, ("fill-style", FILLED))
    for x in (102, 174):
        line([(x, 248), (x + 24, 272)])
        line([(x + 12, 248), (x + 12, 272)])
    # A tree with apples.
    pen("rectangle", BLACK, BROWN, ("fill-style", FILLED))
    line([(392, 250), (410, 330)])
    pen("ellipse", BLACK, GREEN, ("fill-style", FILLED))
    line([(346, 160), (456, 264)])
    pen("ellipse", MAROON, RED, ("fill-style", FILLED))
    for x, y in ((368, 190), (402, 178), (430, 206), (384, 226), (414, 236)):
        line([(x, y), (x + 10, y + 10)])
    # Grass.
    pen("pencil", YELLOW)
    for _ in range(26):
        x, y = rnd.randint(8, IMAGE[0] - 12), rnd.randint(345, IMAGE[1] - 12)
        line([(x, y), (x + 2, y - 7)], settle=0.02)
    # A text box, still open.
    pen("text", BLACK, WHITE, ("transparency", TRANSPARENT))
    line([(236, 104), (372, 140)])
    app.type_text("Hello, world!")


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--exe", required=True)
    ap.add_argument("--out", default=os.path.join(ROOT, ".github", "screenshot.png"))
    a = ap.parse_args()
    size = "{}x{}".format(*IMAGE)
    app = App(a.exe, size=(720, 570), args=("--size", size, "--noactivate"))
    try:
        app.command("text-toolbar")
        draw(app)
        app.look_active(app.main)
        app.capture().save(a.out, optimize=True)
    finally:
        app.close()
    print(a.out)


if __name__ == "__main__":
    main()
