"""Run a cold-start probe N times and summarise.

Usage: run_probe.py <exe> <runs> [args...]

Each probe appends "<label> <first_paint_ms> <after_dwmflush_ms> ..." to the
file named by PROBE_OUT, timed from its own process creation time. This
script also records the wall time from Popen to process exit. Runs are
sequential, with a short pause so the previous window is gone.
"""
import os
import statistics
import subprocess
import sys
import tempfile
import time

exe, runs, extra = sys.argv[1], int(sys.argv[2]), sys.argv[3:]
out = tempfile.NamedTemporaryFile(delete=False, suffix=".txt",
                                  dir=os.path.dirname(os.path.abspath(__file__)))
out.close()
os.remove(out.name)
env = dict(os.environ, PROBE_OUT=out.name)
walls = []
for i in range(runs):
    t0 = time.perf_counter()
    flags = 0x80 if os.environ.get("PROBE_PRIO") == "high" else 0  # HIGH_PRIORITY_CLASS
    p = subprocess.Popen([exe, *extra], env=env, cwd=os.path.dirname(exe),
                         stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                         creationflags=flags)
    try:
        p.wait(timeout=30)
    except subprocess.TimeoutExpired:
        p.kill()
        print("TIMEOUT on run", i)
    walls.append((time.perf_counter() - t0) * 1000)
    time.sleep(0.4)
with open(out.name, encoding="utf-8") as f:
    lines = [l.split() for l in f if l.strip()]
os.remove(out.name)
first = [float(l[1]) for l in lines]
flush = [float(l[2]) for l in lines]
label = lines[0][0] if lines else "?"
extra_cols = " ".join(lines[0][3:]) if lines else ""


def s(xs):
    return (f"median {statistics.median(xs):7.1f}  min {min(xs):7.1f}  "
            f"max {max(xs):7.1f}  (n={len(xs)})")


print(f"{label} {extra_cols}")
if os.environ.get("PROBE_VERBOSE"):
    for l in lines:
        print("   ", " ".join(l[1:]))
print(f"  first paint done : {s(first)}")
print(f"  after DwmFlush   : {s(flush)}")
print(f"  wall to exit     : {s(walls)}")
print(f"  first run first paint: {first[0]:.1f} ms")
