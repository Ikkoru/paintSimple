"""Time from launch to a visible, uncloaked top-level window of a program.

Usage: window_poll.py <exe> <image-name> <runs> [--close]

Polls EnumWindows in a tight loop for a new top-level window whose process
image name is <image-name>, visible and not DWM-cloaked. With --close it
posts WM_CLOSE to that window and waits for it to go away; only windows
that appeared after the launch are touched. Prints per-run and median ms.
"""
import ctypes
import ctypes.wintypes as wt
import statistics
import subprocess
import sys
import time

user32 = ctypes.WinDLL("user32", use_last_error=True)
kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
dwmapi = ctypes.WinDLL("dwmapi")
WNDENUMPROC = ctypes.WINFUNCTYPE(wt.BOOL, wt.HWND, wt.LPARAM)
user32.EnumWindows.argtypes = [WNDENUMPROC, wt.LPARAM]
user32.GetWindowThreadProcessId.argtypes = [wt.HWND, ctypes.POINTER(wt.DWORD)]
user32.IsWindowVisible.argtypes = [wt.HWND]
user32.PostMessageW.argtypes = [wt.HWND, wt.UINT, wt.WPARAM, wt.LPARAM]
user32.IsWindow.argtypes = [wt.HWND]
user32.GetWindow.argtypes = [wt.HWND, wt.UINT]
user32.GetWindow.restype = wt.HWND
dwmapi.DwmGetWindowAttribute.argtypes = [wt.HWND, wt.DWORD, ctypes.c_void_p, wt.DWORD]
kernel32.OpenProcess.restype = wt.HANDLE
kernel32.QueryFullProcessImageNameW.argtypes = [wt.HANDLE, wt.DWORD, wt.LPWSTR,
                                                ctypes.POINTER(wt.DWORD)]
PROCESS_QUERY_LIMITED_INFORMATION = 0x1000
DWMWA_CLOAKED = 14
GW_OWNER = 4
WM_CLOSE = 0x0010
_names = {}


def image_name(pid):
    if pid in _names:
        return _names[pid]
    h = kernel32.OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, False, pid)
    name = ""
    if h:
        buf = ctypes.create_unicode_buffer(1024)
        n = wt.DWORD(1024)
        if kernel32.QueryFullProcessImageNameW(h, 0, buf, ctypes.byref(n)):
            name = buf.value.rsplit("\\", 1)[-1].lower()
        kernel32.CloseHandle(h)
    _names[pid] = name
    return name


def top_windows(target):
    found = []

    def cb(hwnd, _):
        pid = wt.DWORD()
        user32.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
        if image_name(pid.value) == target and not user32.GetWindow(hwnd, GW_OWNER):
            found.append(hwnd)
        return True

    user32.EnumWindows(WNDENUMPROC(cb), 0)
    return found


def shown(hwnd):
    if not user32.IsWindowVisible(hwnd):
        return False
    cloaked = wt.DWORD()
    dwmapi.DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, ctypes.byref(cloaked), 4)
    return cloaked.value == 0


exe, target, runs = sys.argv[1], sys.argv[2].lower(), int(sys.argv[3])
close = "--close" in sys.argv
times = []
for i in range(runs):
    before = set(top_windows(target))
    t0 = time.perf_counter()
    subprocess.Popen([exe], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    hit = None
    while time.perf_counter() - t0 < 20:
        for h in top_windows(target):
            if h not in before and shown(h):
                hit = h
                break
        if hit:
            break
    dt = (time.perf_counter() - t0) * 1000
    print(f"run {i}: {'%.1f ms' % dt if hit else 'no window'}", flush=True)
    if hit:
        times.append(dt)
        if close:
            time.sleep(1.0)
            user32.PostMessageW(hit, WM_CLOSE, 0, 0)
            t1 = time.perf_counter()
            while user32.IsWindow(hit) and time.perf_counter() - t1 < 10:
                time.sleep(0.05)
            if user32.IsWindow(hit):
                print("  window still open after WM_CLOSE", flush=True)
    time.sleep(1.5)
if times:
    print(f"median {statistics.median(times):.1f} ms  min {min(times):.1f}  "
          f"max {max(times):.1f}  n={len(times)}")
