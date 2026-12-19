r"""How paintSimple's swap chain reaches the screen, measured by PresentMon.

PresentMon records each frame's present mode (`Composed: Flip`,
`Hardware: Independent Flip`, `Hardware Composed: Independent Flip` for a
hardware overlay plane) and the time from Present to the screen
(`MsUntilDisplayed`). Desktop Duplication, which the harness measures
with, cannot see either: duplicating the screen makes DWM compose every
window. PresentMon cannot see GDI drawing at all, so only the flip
presenter is measured.

For each monitor and each variant (Present(0) and Present(1) with no
frame torn, every frame torn, and the default, Low-Latency Drawing) it
starts PresentMon on paintSimple.exe, opens the app on that monitor
through appdrive with a timing log, draws strokes at about one move per
frame, leaves the app idle for a second, closes it, and reports per run:
the frames in each present mode, how many were torn (`AllowsTearing`),
the median and 95th percentile of MsUntilDisplayed over the displayed
frames, and the mode changes the app's timing log marked (the app reads
them from DXGI's frame statistics), as a second witness. The default
variant opens a 4000x4000 picture and, after drawing, pauses and scrolls
with the wheel at one notch per frame; its report counts the torn frames
before and after the pause apart, since strokes should tear and scrolls
not. Where PresentMon writes no rows it runs once more without display
tracking, which loses MsUntilDisplayed.

PresentMon's trace session needs administrator rights or membership of
Performance Log Users. Run without either, the script starts itself again
elevated, which shows a UAC prompt, waits for that copy and prints its
report.

    py -3 tools/appdrive/present_mode.py [--monitors 0 2] [--exe PATH]
        [--presentmon PATH] [--out DIR]
    py -3 tools/appdrive/present_mode.py --from DIR [--monitors 0 2]

--presentmon defaults to the newest PresentMon-*.exe in a PresentMon
folder one level down on the system drive, such as
C:\Program Files\PresentMon; --out to a new folder under %TEMP%,
which keeps the CSVs, the timing logs and report.txt. --from reads those
files again and prints the summary, without PresentMon or administrator
rights.
"""
import argparse
import collections
import csv
import ctypes
import ctypes.wintypes as wt
import glob
import os
import statistics
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import appdrive  # noqa: E402

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
VARIANTS = [("present0", "flip, Present(0)", ["--no-tearing"]), ("present1", "flip, Present(1)", ["--interval", "1"]),
            ("tearing", "flip, every frame torn", ["--tearing"]),
            ("default", "flip, Low-Latency Drawing (draw, pause, scroll)", ["--size", "4000x4000"])]
# The variant whose run scrolls after drawing: its frames before the pause
# should be torn, those after it not.
SCROLLS = "default"
PAUSE_SECONDS = 1.5
SCROLL_SECONDS = 3.0
SESSION = "paintSimple_present_mode"
# PresentMon's --timed; a run (session start, app open, drawing, idle,
# close) fits inside it.
RECORD_SECONDS = 16
DRAW_SECONDS = 6.0
FRAME = 1 / 60


def is_admin():
    return bool(ctypes.windll.shell32.IsUserAnAdmin())


class _SHELLEXECUTEINFOW(ctypes.Structure):
    _fields_ = [("cbSize", wt.DWORD), ("fMask", ctypes.c_ulong), ("hwnd", wt.HWND), ("lpVerb", wt.LPCWSTR),
                ("lpFile", wt.LPCWSTR), ("lpParameters", wt.LPCWSTR), ("lpDirectory", wt.LPCWSTR),
                ("nShow", ctypes.c_int), ("hInstApp", wt.HINSTANCE), ("lpIDList", ctypes.c_void_p),
                ("lpClass", wt.LPCWSTR), ("hkeyClass", wt.HKEY), ("dwHotKey", wt.DWORD),
                ("hIconOrMonitor", wt.HANDLE), ("hProcess", wt.HANDLE)]


def run_elevated(argv, out):
    """Starts this script again with administrator rights (a UAC prompt)
    and waits for it; returns its exit code, or None when refused."""
    params = subprocess.list2cmdline([os.path.abspath(__file__), *argv, "--out", out, "--elevated"])
    info = _SHELLEXECUTEINFOW(cbSize=ctypes.sizeof(_SHELLEXECUTEINFOW), fMask=0x40, lpVerb="runas",
                              lpFile=sys.executable, lpParameters=params, lpDirectory=ROOT, nShow=1)
    if not ctypes.windll.shell32.ShellExecuteExW(ctypes.byref(info)):
        return None
    k32 = ctypes.windll.kernel32
    k32.WaitForSingleObject(info.hProcess, 0xFFFFFFFF)
    code = wt.DWORD()
    k32.GetExitCodeProcess(info.hProcess, ctypes.byref(code))
    k32.CloseHandle(info.hProcess)
    return code.value


def draw(app):
    """Strokes across the picture, one pointer move per frame; within the
    default picture's size, so a larger picture's strokes stay in view."""
    w, h = min(app.image[0], 683), min(app.image[1], 384)
    end = time.perf_counter() + DRAW_SECONDS
    row = 0
    while time.perf_counter() < end:
        y = 20 + (row * 23) % (h - 40)
        app.press(20, y)
        for i in range(1, 31):
            app.move(20 + i * (w - 40) // 30, y + (i % 2) * 8, settle=FRAME)
        app.release(w - 20, y, settle=FRAME)
        row += 1


def scroll(app):
    """Wheel notches without Ctrl, one per frame, down then up again, so
    the view moves every frame."""
    end = time.perf_counter() + SCROLL_SECONDS
    step = 0
    while time.perf_counter() < end:
        app.wheel(-1 if step % 40 < 20 else 1, 100, 100, ctrl=False, settle=FRAME)
        step += 1


def record(pm_exe, exe, monitor, tag, vargs, out, track_display=True):
    """One run; returns (csv rows, PresentMon's output, timing log text)."""
    suffix = "" if track_display else "_nodisplay"
    csv_path = os.path.join(out, f"m{monitor}_{tag}{suffix}.csv")
    log_path = os.path.join(out, f"m{monitor}_{tag}{suffix}.timing.log")
    cmd = [pm_exe, "--process_name", "paintSimple.exe", "--output_file", csv_path, "--v1_metrics",
           "--no_console_stats", "--session_name", SESSION, "--stop_existing_session",
           "--timed", str(RECORD_SECONDS), "--terminate_after_timed"]
    if not track_display:
        cmd.append("--no_track_display")
    pm = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, errors="replace")
    time.sleep(2.0)
    app = appdrive.App(exe, presenter="flip", monitor=monitor, args=[*vargs, "--timing-log", log_path])
    draw(app)
    if tag == SCROLLS:
        time.sleep(PAUSE_SECONDS)
        scroll(app)
    time.sleep(1.0)
    app.close()
    try:
        pm_out = pm.communicate(timeout=RECORD_SECONDS + 30)[0]
    except subprocess.TimeoutExpired:
        pm.kill()
        pm_out = pm.communicate()[0] + "\n(PresentMon did not stop; killed)"
    rows, log = read_run(csv_path, log_path)
    return rows, pm_out, log


def read_run(csv_path, log_path):
    """A run's PresentMon rows and timing log text. Column names are
    lower-cased: PresentMon's spelling differs between its metric sets
    (`msUntilDisplayed` with --v1_metrics), and a key that misses reads
    as a run with no displayed frames."""
    rows = []
    # PresentMon names the file it writes after --output_file, adding the
    # process name and id when it splits by process.
    for path in glob.glob(glob.escape(csv_path[:-4]) + "*.csv"):
        with open(path, newline="", encoding="utf-8-sig", errors="replace") as f:
            rows += [{k.lower(): v for k, v in r.items()} for r in csv.DictReader(f)]
    try:
        with open(log_path, encoding="utf-8") as f:
            log = f.read()
    except FileNotFoundError:
        log = ""
    return rows, log


def percentile(values, p):
    return values[min(len(values) - 1, round(p / 100 * (len(values) - 1)))]


def torn(rows):
    return sum(r.get("allowstearing") == "1" for r in rows)


def summary(rows, log, phases=False):
    """The report's lines for one run; with `phases`, the frames before
    and after the run's longest pause between presents are counted
    apart (the scrolling run's drawing and scrolling)."""
    lines = []
    modes = collections.Counter(r.get("presentmode", "?") for r in rows)
    lines.append(f"  frames: {len(rows)}; present modes: "
                 + (", ".join(f"{m} {n}" for m, n in modes.most_common()) or "none"))
    lines.append(f"  torn (AllowsTearing): {torn(rows)} of {len(rows)}")
    if phases and len(rows) > 2:
        times = [float(r.get("timeinseconds", "0")) for r in rows]
        cut = max(range(1, len(times)), key=lambda i: times[i] - times[i - 1])
        before, after = rows[:cut], rows[cut:]
        lines.append(f"  before the {times[cut] - times[cut - 1]:.2f} s pause: {len(before)} frames,"
                     f" {torn(before)} torn; after it: {len(after)} frames, {torn(after)} torn")

    def displayed(r):
        return r.get("dropped", "0") in ("0", "") and r.get("msuntildisplayed", "NA") not in ("", "NA")

    shown = [float(r["msuntildisplayed"]) for r in rows if displayed(r)]
    if shown:
        shown.sort()
        lines.append(f"  MsUntilDisplayed over {len(shown)} displayed frames: median {statistics.median(shown):.2f},"
                     f" p95 {percentile(shown, 95):.2f}, min {shown[0]:.2f}, max {shown[-1]:.2f}")
    by_mode = collections.defaultdict(list)
    for r in rows:
        if displayed(r):
            by_mode[r.get("presentmode", "?")].append(float(r["msuntildisplayed"]))
    if len(by_mode) > 1:
        for m, v in by_mode.items():
            lines.append(f"    {m}: {len(v)} frames, median {statistics.median(v):.2f}")
    marks = [part for line in log.splitlines() for part in line.split() if part.startswith("mode_")]
    lines.append("  timing log's mode marks (name=ms after start): " + (" ".join(marks) or "none"))
    return lines


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--monitors", type=int, nargs="+", default=[0, 2])
    ap.add_argument("--exe", default=os.path.join(ROOT, "target", "release", "paintSimple.exe"))
    ap.add_argument("--presentmon")
    ap.add_argument("--out")
    ap.add_argument("--from", dest="source", metavar="DIR",
                    help="summarise the files a finished run left in DIR; measures nothing")
    ap.add_argument("--elevated", action="store_true", help=argparse.SUPPRESS)
    a = ap.parse_args()
    if a.source:
        for monitor in a.monitors:
            for tag, name, _ in VARIANTS:
                for suffix, note in (("", ""), ("_nodisplay", " (no display tracking)")):
                    stem = os.path.join(a.source, f"m{monitor}_{tag}{suffix}")
                    rows, log = read_run(stem + ".csv", stem + ".timing.log")
                    if rows or log:
                        print(f"monitor {monitor}, {name}{note}:")
                        print("\n".join(summary(rows, log, phases=tag == SCROLLS)))
        return
    out = a.out or tempfile.mkdtemp(prefix="paintSimple-presentmon-")
    os.makedirs(out, exist_ok=True)
    report = os.path.join(out, "report.txt")

    if not is_admin():
        if a.elevated:
            sys.exit("present_mode: still not elevated after the UAC prompt")
        argv = [x for x in sys.argv[1:]]
        if a.out:
            i = argv.index("--out")
            del argv[i:i + 2]
        code = run_elevated(argv, out)
        if code is None:
            sys.exit("present_mode: the UAC prompt was refused; PresentMon needs administrator rights")
        if os.path.exists(report):
            with open(report, encoding="utf-8") as f:
                print(f.read(), end="")
        print(f"present_mode: elevated run exited {code}; files in {out}")
        sys.exit(code)

    pm_exe = a.presentmon
    if not pm_exe:
        found = glob.glob(os.path.join(os.environ["SystemDrive"] + os.sep, "*", "PresentMon", "PresentMon-*.exe"))
        if not found:
            sys.exit("present_mode: PresentMon not found; pass --presentmon")
        pm_exe = max(found, key=os.path.getmtime)

    lines = [f"PresentMon: {pm_exe}", f"paintSimple: {a.exe}", f"monitors: {appdrive.monitors()}"]
    try:
        for monitor in a.monitors:
            for tag, name, vargs in VARIANTS:
                rows, pm_out, log = record(pm_exe, a.exe, monitor, tag, vargs, out)
                lines.append(f"monitor {monitor}, {name}:")
                if not rows:
                    lines.append("  no rows with display tracking; PresentMon said: "
                                 + " | ".join(x.strip() for x in pm_out.splitlines() if x.strip())[:400])
                    rows, pm_out, log = record(pm_exe, a.exe, monitor, tag, vargs, out, track_display=False)
                    lines.append("  without display tracking:")
                    if not rows:
                        lines.append("  no rows either; PresentMon said: "
                                     + " | ".join(x.strip() for x in pm_out.splitlines() if x.strip())[:400])
                lines += summary(rows, log, phases=tag == SCROLLS)
                print("\n".join(lines[-6:]), flush=True)
    finally:
        with open(report, "w", encoding="utf-8") as f:
            f.write("\n".join(lines) + "\n")
    print(f"report: {report}")
    if a.elevated:
        time.sleep(3)


if __name__ == "__main__":
    main()
