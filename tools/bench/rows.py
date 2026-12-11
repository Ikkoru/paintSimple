"""paintSimple's command rows of README.md for one or more builds,
alternated in one session: per round, each build runs every row on a
fresh window. Real input (psh action sends SendInput), so run it only
when nobody is using the PC; psh puts the pointer back after each row.

    py -3 tools/bench/rows.py <pictures> <data> <rounds> <label>=<exe> [<label>=<exe> ...]

<pictures> holds `bench.py pictures`' output; <data> is the --data-dir
the builds share. Prints each row's psh summary and appends psh's whole
output to rows.log in <data>. Fill, Invert Colors and the undo row run
on white10k.png, the undo row in the fill row's window, so it undoes and
redoes that row's last fill; Rotate on half10k.png; the stretches on
grad4k.png.
"""
import ctypes
import ctypes.wintypes as wt
import os
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "..", "appdrive"))
import appdrive  # noqa: E402

PSH = os.path.join(HERE, "..", "harness", "target", "release", "psh.exe")
POS = "20,100,720,700"
u32 = appdrive.u32

# (row, picture to open first or None to stay in the window, fill tool
# chosen first, psh action arguments)
ROWS = [
    ("fill", "white10k.png", True, ["--click", "20,20", "--buttons", "left,right", "--probe", "600,520", "--runs", "10"]),
    ("undo/redo", None, False, ["--keys", "ctrl+z;ctrl+y", "--probe", "600,520", "--runs", "10"]),
    ("invert", "white10k.png", False, ["--keys", "ctrl+i", "--probe", "600,520", "--runs", "10"]),
    ("memory, 20 fills", "white10k.png", True,
     ["--click", "20,20", "--buttons", "left,right", "--probe", "600,520", "--runs", "20", "--memory"]),
    ("rotate 90", "half10k.png", False, ["--prep", "ctrl+r r 9;ctrl+r r 2", "--keys", "enter", "--probe", "40,40", "--runs", "10"]),
    ("stretch 50%", "grad4k.png", False,
     ["--prep", "ctrl+w 5 0 alt+v 5 0", "--keys", "enter", "--after", "ctrl+z", "--probe", "40,40", "--runs", "10"]),
    ("stretch 200%", "grad4k.png", False,
     ["--prep", "ctrl+w 2 0 0 alt+v 2 0 0", "--keys", "enter", "--after", "ctrl+z", "--probe", "40,40", "--runs", "10"]),
]


def main_window(proc):
    for _ in range(500):
        found = []

        def cb(h, lp):
            p = wt.DWORD()
            u32.GetWindowThreadProcessId(h, ctypes.byref(p))
            buf = ctypes.create_unicode_buffer(64)
            u32.GetClassNameW(h, buf, 64)
            if p.value == proc.pid and buf.value == "paintSimple.Main" and u32.IsWindowVisible(h):
                found.append(h)
            return True

        u32.EnumWindows(appdrive.WNDENUMPROC(cb), 0)
        if found:
            return found[0]
        time.sleep(0.01)
    raise RuntimeError("paintSimple.Main did not appear")


def open_app(exe, picture, pictures, data):
    proc = subprocess.Popen([exe, "--pos", POS, "--topmost", "--unattended", "--data-dir", data,
                             os.path.join(pictures, picture)])
    main = main_window(proc)
    # Long enough for the largest picture to load and show.
    time.sleep(2.0)
    return proc, main


def pick_fill(main):
    """Clicks the fill tool with posted messages, as appdrive does."""
    a = appdrive.App.__new__(appdrive.App)
    a.main = main
    area = u32.FindWindowExW(main, None, "paintSimple.CanvasArea", None)
    a.view = u32.FindWindowExW(area, None, "paintSimple.View", None)
    a.scale = 1
    a.pick_tool("fill")
    time.sleep(0.3)


def close_app(proc, main):
    # --unattended answers the save prompt No.
    u32.PostMessageW(main, 0x0010, 0, 0)  # WM_CLOSE
    try:
        proc.wait(10)
    except subprocess.TimeoutExpired:
        proc.kill()
        proc.wait()


def run_row(label, exe, row, state, pictures, data, log):
    name, picture, fill, args = row
    if picture is not None:
        if state.get("app"):
            close_app(*state["app"])
        state["app"] = open_app(exe, picture, pictures, data)
    _, main = state["app"]
    if fill:
        pick_fill(main)
    # A fresh window driven by keys is brought forward by one click: a
    # pencil dot at 300,300, away from every probe. A click row's own
    # first click does that.
    activate = ["--activate", "300,300"] if picture is not None and "--click" not in args else []
    cmd = [PSH, "action", "--class", "paintSimple.View", *activate, "--settle-ms", "800", *args]
    out = subprocess.run(cmd, capture_output=True, text=True, encoding="utf-8", errors="replace")
    log.write(f"=== {label} {name}\n{' '.join(cmd[1:])}\n{out.stdout}{out.stderr}\n")
    log.flush()
    lines = [line for line in (out.stdout + out.stderr).splitlines() if line.strip()]
    print(f"{label:>8} {name:<18} " + " | ".join(lines[-2:]), flush=True)


def main():
    if len(sys.argv) < 5:
        sys.exit(__doc__)
    pictures, data, rounds = sys.argv[1], sys.argv[2], int(sys.argv[3])
    builds = [a.split("=", 1) for a in sys.argv[4:]]
    appdrive.require_displays_on()
    with open(os.path.join(data, "rows.log"), "a", encoding="utf-8") as log:
        for r in range(rounds):
            print(f"--- round {r + 1}", flush=True)
            for label, exe in builds:
                state = {}
                try:
                    for row in ROWS:
                        run_row(label, os.path.abspath(exe), row, state, pictures, data, log)
                finally:
                    if state.get("app"):
                        close_app(*state["app"])


if __name__ == "__main__":
    main()
