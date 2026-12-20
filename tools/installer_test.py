"""Tries a release's two downloads on this PC, after tools/release.py.

    py -3 tools/installer_test.py

The installer is compiled once more with /DTest (installer/paintSimple.iss):
the same script under the name "paintSimple test", with a settings folder,
an uninstall entry and a registry key of its own, so an installed
paintSimple, its settings and its File Explorer entries stay as they are.
It is installed into a temporary folder, updated, updated while the program
runs, and uninstalled, all silently. The portable zip is unpacked and
started with a profile folder of its own.

A window opens briefly without taking the focus. Prints PASS or FAIL per
check and exits 1 on a failure; whatever the outcome, what the installer
put on the PC is removed again.
"""
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile
import time
import winreg
import zipfile

REPO = pathlib.Path(__file__).resolve().parent.parent
sys.path[:0] = [str(REPO / "tools"), str(REPO / "tools" / "appdrive")]
import appdrive  # noqa: E402
import release  # noqa: E402

# As the script's Test branch has them.
NAME = "paintSimple test"
ROOT = r"Software\paintSimple-test"
UNINSTALL = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\3f0d0a52-6c0e-4a39-9d53-7d6f3a0c1be4_is1"
EDIT = ROOT + r"\Classes\SystemFileAssociations\image\shell\edit\command"
OPEN_WITH = ROOT + r"\Classes\.png\OpenWithProgids"
BLOCKED = ROOT + r"\CurrentVersion\Shell Extensions\Blocked"
PAINT_EDIT = "{2430F218-B743-4FD6-97BF-5C76541B4AE9}"
SETTINGS = pathlib.Path(os.environ["APPDATA"]) / NAME
LOCAL = pathlib.Path(os.environ["LOCALAPPDATA"]) / NAME
SHORTCUT = pathlib.Path(os.environ["APPDATA"]) / "Microsoft/Windows/Start Menu/Programs" / f"{NAME}.lnk"
SILENT = ["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART"]

failed = []


def check(what, ok):
    print("PASS" if ok else "FAIL", what, flush=True)
    if not ok:
        failed.append(what)


def value(key, name=""):
    try:
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, key) as k:
            return winreg.QueryValueEx(k, name)[0]
    except FileNotFoundError:
        return None


def listed():
    """Whether .png's Open With list has paintSimple: a value without data,
    which `value` cannot tell from none."""
    try:
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, OPEN_WITH) as k:
            winreg.QueryValueEx(k, "paintSimple.Image")
            return True
    except FileNotFoundError:
        return False


def delete_key(key):
    try:
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, key) as k:
            while True:
                try:
                    sub = winreg.EnumKey(k, 0)
                except OSError:
                    break
                delete_key(rf"{key}\{sub}")
        winreg.DeleteKey(winreg.HKEY_CURRENT_USER, key)
    except FileNotFoundError:
        pass


def until(condition, seconds=20):
    """The uninstaller hands over to a copy of itself, which may outlive
    the process that was started."""
    end = time.monotonic() + seconds
    while not condition() and time.monotonic() < end:
        time.sleep(0.05)
    return condition()


class Started:
    """A paintSimple.exe started as a user would: no --data-dir."""

    def __init__(self, exe, profile):
        env = os.environ | {"APPDATA": str(profile / "Roaming"), "LOCALAPPDATA": str(profile / "Local")}
        self.proc = subprocess.Popen([exe, "--noactivate"], env=env)
        if not until(lambda: self.window() is not None):
            self.proc.kill()
            raise RuntimeError("paintSimple.Main did not appear")
        # Until the first timer tick, which follows the first frame.
        time.sleep(1.5)

    def window(self):
        return next((h for h, c in appdrive.process_windows(self.proc.pid) if c == "paintSimple.Main"), None)

    def close(self):
        if self.proc.poll() is None:
            appdrive.u32.PostMessageW(self.window(), appdrive.WM_CLOSE, 0, 0)
            try:
                self.proc.wait(10)
            except subprocess.TimeoutExpired:
                self.proc.kill()


def installer(tmp):
    setup = release.installer(tmp / "out", "/DTest")
    release.check(setup)
    app = tmp / "app"
    exe, uninstaller = app / "paintSimple.exe", app / "unins000.exe"

    def install():
        return subprocess.run([setup, *SILENT, f"/DIR={app}", f"/LOG={tmp / 'setup.log'}"]).returncode

    def uninstall(*options):
        return subprocess.run([uninstaller, *SILENT, *options]).returncode

    def entries():
        return value(EDIT) == f'"{exe}" "%1"' and listed()

    try:
        check("install: exits 0", install() == 0)
        check("install: the program is the released one", exe.read_bytes() == release.EXE.read_bytes())
        check("install: a Start menu shortcut", SHORTCUT.is_file())
        check("install: listed under Installed apps", value(UNINSTALL, "DisplayVersion") == release.VERSION)
        check("install: File Explorer's entries run it", entries())

        remove = [exe, "--remove-from-explorer", "--registry-root", ROOT]
        subprocess.run(remove, check=True)
        check("update: exits 0", install() == 0)
        check("update: entries the user removed stay removed", value(EDIT) is None)
        subprocess.run([exe, "--add-to-explorer", "--registry-root", ROOT], check=True)
        check("the program adds its entries again", entries())

        app_window = Started(exe, tmp / "profile")
        try:
            refused = uninstall()
            check("uninstall while it runs: refused", refused != 0 and exe.is_file() and entries())
            check("update while it runs: exits 0", install() == 0)
            check("update while it runs: the program was closed", until(lambda: app_window.proc.poll() is not None, 5))
        finally:
            app_window.close()

        check("uninstall: File Explorer's entries were there before it", entries())
        with winreg.CreateKey(winreg.HKEY_CURRENT_USER, BLOCKED) as k:
            winreg.SetValueEx(k, PAINT_EDIT, 0, winreg.REG_SZ, "")
        (LOCAL / "recovery").mkdir(parents=True, exist_ok=True)
        SETTINGS.mkdir(parents=True, exist_ok=True)
        (SETTINGS / "settings.ini").write_text("theme=dark\n", encoding="utf-8")
        check("uninstall: exits 0", uninstall() == 0)
        check("uninstall: the program's folder is gone", until(lambda: not app.exists()))
        check("uninstall: the shortcut is gone", not SHORTCUT.exists())
        check("uninstall: no longer under Installed apps", value(UNINSTALL, "DisplayName") is None)
        check("uninstall: File Explorer's entries are gone", value(EDIT) is None and not listed())
        check("uninstall: \"Edit with Paint\" shows again", value(BLOCKED, PAINT_EDIT) is None)
        check("uninstall: the settings stay", (SETTINGS / "settings.ini").is_file())

        install()
        (LOCAL / "recovery" / "1-1.png").write_bytes(b"")
        uninstall("/DELETESETTINGS=1")
        check("uninstall with /DELETESETTINGS=1: the settings go", until(lambda: not SETTINGS.exists() and not LOCAL.exists()))
    finally:
        if uninstaller.is_file():
            uninstall("/DELETESETTINGS=1")
            until(lambda: not app.exists())
        for folder in (SETTINGS, LOCAL):
            shutil.rmtree(folder, ignore_errors=True)
        delete_key(ROOT)


def portable(tmp):
    with zipfile.ZipFile(release.PORTABLE) as z:
        check("portable: one folder in the zip", {n.split("/")[0] for n in z.namelist()} == {"paintSimple"})
        z.extractall(tmp)
    folder, profile = tmp / "paintSimple", tmp / "portable-profile"
    for sub in ("Roaming", "Local"):
        (profile / sub).mkdir(parents=True)

    def in_profile():
        return [p for p in profile.rglob("*") if p.is_file()]

    Started(folder / "paintSimple.exe", profile).close()
    check("portable: the settings are in its data folder", (folder / "data" / "settings.ini").is_file())
    check("portable: nothing in the profile", in_profile() == [])
    shutil.rmtree(folder / "data")
    Started(folder / "paintSimple.exe", profile).close()
    check("without the data folder: the settings are in the profile",
          profile / "Roaming" / "paintSimple" / "settings.ini" in in_profile())
    check("without the data folder: it is not made again", not (folder / "data").exists())


def main():
    if not (release.EXE.is_file() and release.PORTABLE.is_file()):
        sys.exit("installer_test: run py -3 tools/release.py first")
    with tempfile.TemporaryDirectory(prefix="paintSimple-installer-", ignore_cleanup_errors=True) as tmp:
        tmp = pathlib.Path(tmp).resolve()
        portable(tmp)
        installer(tmp)
    if failed:
        sys.exit(f"{len(failed)} failed")


if __name__ == "__main__":
    main()
