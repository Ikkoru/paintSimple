"""Builds a release's two downloads, the installer and the portable zip,
from an executable it checks for local paths.

A plain `cargo build --release` leaves the source path of every crate that
can panic in the executable, and those paths hold the Windows user name
(`C:\\Users\\<name>\\.cargo\\registry\\...`). This build maps them to
short ones. It has a target folder of its own, target/dist, because the
extra flags would otherwise rebuild everything each time the two kinds of
build alternate.

    py -3 tools/release.py            build all three into target/dist:
        release/paintSimple.exe
        paintSimple-<version>-setup.exe      installer/paintSimple.iss
        paintSimple-<version>-portable.zip   the executable, and a `data`
            folder, which makes it keep its settings there (args.rs)
    py -3 tools/release.py --check E  only check the executable E

The installer needs Inno Setup 7 in its usual folder; the variable ISCC
names an ISCC.exe elsewhere. tools/installer_test.py tries both downloads.

It fails when THIRD-PARTY-NOTICES.md or THIRD-PARTY-LICENSES.txt is out of
date (notices_check.py, licences.py), and when the executable still holds
the user's folder, the repository's path or the computer's name.
"""
import argparse
import os
import pathlib
import subprocess
import sys
import tomllib
import zipfile

REPO = pathlib.Path(__file__).resolve().parent.parent
HOME = pathlib.Path.home()
CARGO = pathlib.Path(os.environ.get("CARGO_HOME", HOME / ".cargo"))
TARGET = REPO / "target" / "dist"
EXE = TARGET / "release" / "paintSimple.exe"
ISCC = pathlib.Path(os.environ.get("ISCC", r"C:\Program Files\Inno Setup 7\ISCC.exe"))
VERSION = tomllib.loads((REPO / "Cargo.toml").read_text(encoding="utf-8"))["workspace"]["package"]["version"]
SETUP = f"paintSimple-{VERSION}-setup.exe"
PORTABLE = TARGET / f"paintSimple-{VERSION}-portable.zip"
# In the `data` folder, so that no unzipping program drops it as empty.
DATA_README = """\
paintSimple keeps its settings, and a copy of unsaved work, in this folder
because it is beside paintSimple.exe. Move the two together and they stay
yours on any PC.

Delete this folder and paintSimple keeps them in your Windows profile
instead.
"""


def build():
    # The About box holds both files, so they are checked first.
    for script in (["notices_check.py"], ["licences.py", "--check"]):
        code = subprocess.run([sys.executable, REPO / "tools" / script[0], *script[1:]], cwd=REPO).returncode
        if code:
            sys.exit(code)
    # When several prefixes match, rustc takes the last one given.
    remaps = [(HOME, "~"), (CARGO / "registry" / "src", "crates"), (REPO, ".")]
    flags = ", ".join(f"'--remap-path-prefix={a}={b}'" for a, b in remaps)
    # Cargo joins this list to the one in .cargo/config.toml; a RUSTFLAGS
    # variable would replace it, and the static CRT with it.
    config = f"target.x86_64-pc-windows-msvc.rustflags=[{flags}]"
    env = {k: v for k, v in os.environ.items() if k not in ("RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS")}
    cmd = ["cargo", "build", "--release", "-p", "paintsimple", "--target-dir", str(TARGET), "--config", config]
    code = subprocess.run(cmd, cwd=REPO, env=env).returncode
    if code:
        sys.exit(code)


def check(exe):
    data = exe.read_bytes().lower()
    found = []
    for text in {str(HOME), HOME.as_posix(), str(REPO), REPO.as_posix(), os.environ.get("COMPUTERNAME", "")}:
        t = text.lower()
        if t and any(t.encode(enc) in data for enc in ("utf-8", "utf-16-le")):
            found.append(text)
    if found:
        sys.exit(f"release: {exe} holds {', '.join(sorted(found))}")
    print(f"release: {exe}, {exe.stat().st_size} bytes, no local paths")


def installer(out, *options):
    """Compiles the installer into the folder `out`, with Inno Setup's
    `options` besides its own, and returns its path."""
    if not ISCC.is_file():
        sys.exit(f"release: no Inno Setup at {ISCC}; set ISCC to its ISCC.exe")
    cmd = [ISCC, "/Qp", f"/DVersion={VERSION}", f"/DExe={EXE}", f"/DOut={out}", *options,
           REPO / "installer" / "paintSimple.iss"]
    code = subprocess.run(cmd, cwd=REPO).returncode
    if code:
        sys.exit(code)
    return pathlib.Path(out) / SETUP


def portable():
    """One folder, so unzipping in place spills nothing."""
    with zipfile.ZipFile(PORTABLE, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
        z.write(EXE, "paintSimple/paintSimple.exe")
        z.write(REPO / "LICENSE", "paintSimple/LICENSE.txt")
        z.writestr("paintSimple/data/README.txt", DATA_README.replace("\n", "\r\n"))
    return PORTABLE


if __name__ == "__main__":
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--check", type=pathlib.Path, metavar="EXE", help="check this executable instead of building")
    a = ap.parse_args()
    if not a.check:
        build()
    check(a.check or EXE)
    if not a.check:
        for made in (installer(TARGET), portable()):
            print(f"release: {made}, {made.stat().st_size} bytes")
