<!-- audience: claude -->
# Comparing paintSimple with Windows 11 Paint and jspaint

The comparison of [research/performance.md](../../research/performance.md) section 8, run the same way for each program from outside it: [psh](../harness/README.md) times start-up, a click and a command; `bench.py` here makes the pictures, opens each program in the same place, and sends the set-up clicks and keys. The results are in [research/measurements.md](../../research/measurements.md).

Everything is real input: `SendInput` moves the pointer and types on the keyboard, and a measured program takes the focus. Run it only when nobody is using the PC. `bench.py` clicks only onto a window of the target's process and types only while that process is in front; psh does the same, and both put the pointer back.

## Set-up

```powershell
$repo = "C:\Users\Ikkoru\Desktop\Coding\Claude Code\paint"
$psh = "$repo\tools\harness\target\release\psh.exe"
$bench = "$repo\tools\bench\bench.py"
$app = "$repo\target\release\paintSimple.exe"
$pics = (New-Item -ItemType Directory -Force "$env:TEMP\paint-bench").FullName
$data = (New-Item -ItemType Directory -Force "$pics\data").FullName
py -3 $bench pictures $pics
```

The pictures: `white10k.png` (10000x10000 white: fill, invert, undo, save), `blue10k.png` (3366CC: opening), `half10k.png` (top half black: a 90-degree turn makes the top-left corner white), `grad4k.png` (4000x4000 gradients: zoom and stretch change every point). They need Pillow and numpy.

Each program's window is 720x700 at (20,100) on the 100% monitor, topmost while measured:

- **paintSimple**: `& $app --pos 20,100,720,700 --topmost --unattended --data-dir $data <file>`. Leave out `--noactivate` where a dialog takes part: with it, the dialog opens without the focus.
- **Windows 11 Paint**: `py -3 $bench paint <grab.png> --pos 20,100,720,700 <file>`, which prints the client origin; psh's points are client points, `bench.py`'s are screen points. When done, `py -3 $bench paint-leave 260,140,1400,850` puts it somewhere ordinary, since Paint reopens where it was closed. Its save prompt is answered with `bench.py click MSPaintApp <Don't save>`.
- **jspaint**: `py -3 $bench serve 8766 <jspaint clone> $pics` in the background, then `py -3 $bench jspaint <grab.png> "$pics\edge" "http://127.0.0.1:8766/#load:http://127.0.0.1:8766/bench/<picture>"`, which prints the window handle psh takes as `--hwnd` (Edge's windows share one class with every browser window open). A large picture brings up jspaint's "Storage Error"; click Ignore. jspaint follows the season in its theme, so read its colours from a grab.

The points below were read from grabs of these windows on this PC; Paint's and jspaint's move when their layouts change, so grab first (`bench.py grab <out.png> --window MSPaintApp`).

## Rows

Start-up, `psh startup`, 30 runs after 3 warm-up (jspaint 10 after 2):

| Program | Arguments |
|---|---|
| paintSimple | `--exe $app --args "--pos 20,100,720,700 --noactivate --topmost --unattended --data-dir $data" --class paintSimple.Main --probe-child paintSimple.View --probe 2,2 --expect 808080` |
| Windows 11 Paint | `--exe mspaint.exe --image-name mspaint.exe --class MSPaintApp --probe 352,400 --expect FFFFFF --hold-ms 1000 --pause-ms 1500`, after `paint-leave 20,100,720,700` |
| jspaint | `--exe <msedge.exe> --args "--user-data-dir=$pics\edge --no-first-run --no-default-browser-check --app=http://127.0.0.1:8766/ --window-position=20,100 --window-size=720,700" --image-name msedge.exe --class Chrome_WidgetWin_1 --probe 392,520 --expect <workspace colour> --tol 2 --hold-ms 1500 --pause-ms 2500 --frame-timeout-s 60` |

Opening a picture at start-up: the same with `blue10k.png` as the file (jspaint: its `#load:` URL), the probe on the picture (paintSimple's view point 300,300; Paint's 352,400; jspaint's 300,200) and `--expect 3366CC`.

Click to frame, `psh latency --sendinput --runs 900` with the pencil (paintSimple's and jspaint's default; in Paint, Tools then the pencil):

| Program | Arguments |
|---|---|
| paintSimple | `--class paintSimple.View --area 300,200` |
| Windows 11 Paint | `--class MSPaintApp --origin 260,220 --area 400,300`; on the 200% monitor `--origin 300,450 --zoom 2`, since Paint shows a picture at 100% as two physical pixels per pixel there |
| jspaint | `--hwnd <h> --origin 100,110 --area 300,200` |

Commands, `psh action`, 10 runs: the fill tool chosen first (paintSimple: its tool box; Paint: Tools, then the bucket; jspaint: its tool box), then:

| Row | paintSimple (`--class paintSimple.View`) | Windows 11 Paint (`--class MSPaintApp`) | jspaint (`--hwnd <h>`) |
|---|---|---|---|
| Fill, `white10k` | `--click 20,20 --buttons left,right --probe 600,520` | `--click 300,200 --buttons left,right --probe 650,480 --timeout-ms 60000` | `--click 320,220 --buttons left,right --probe 560,500` |
| Invert Colors | `--keys ctrl+i`, same probe | `--keys ctrl+shift+i` | `--keys ctrl+i` |
| Undo and redo of a fill | `--keys "ctrl+z;ctrl+y"` | the same | the same |
| Memory after 20 fills | the fill row with `--runs 20 --memory` | the same | |
| Save, PNG | `--keys ctrl+s --file <the open file> --runs 5` | the same | |
| Zoom step, `grad4k` | `--keys "ctrl+pgdn;ctrl+pgup" --probe 450,350 --runs 20` | `--keys "ctrl+pgup;ctrl+pgdn"`, same | as paintSimple |
| Rotate 90°, `half10k` | `--prep "ctrl+r r 9;ctrl+r r 2" --keys enter --probe 40,40` | selection tool; `--prep "@103,79 @116,132" --gap-ms 800 --click 117,172 --after "esc ctrl+z" --probe 592,469` | `--prep "ctrl+alt+r down down" --keys enter --after ctrl+z --expect FFFFFF --probe 100,100` |
| Stretch to 50%, `grad4k` | `--prep "ctrl+w 5 0 alt+v 5 0" --keys enter --after ctrl+z --probe 40,40` | `--prep "ctrl+w tab tab 5 0" --click 282,512 --after ctrl+z --expect <colour> --probe 592,269` | `--prep "ctrl+alt+w 5 0 tab 5 0" --keys enter --after ctrl+z --expect <colour> --probe 100,100` |
| Stretch to 200% | `2 0 0` for `5 0` | the same | the same |

[rows.py](rows.py) runs paintSimple's column of this table, save and zoom left out, for one or more builds alternated in one session, so two builds can be compared on the same machine state: `py -3 "$repo\tools\bench\rows.py" $pics $data 2 new=$app old=<another paintSimple.exe>`.

Settle long enough for the slowest program to finish and undo: 800 ms for paintSimple, 1000-5000 ms for the others (`--settle-ms`), and give dialogs a `--gap-ms` of 500 or more.

A menu opening, click on its title to the menu on screen, `psh action --runs 120 --settle-ms 500 --after esc`: paintSimple with `--class paintSimple.Main --click 14,10 --probe 1,107` (File's title, and a point on the left edge of its menu, which a grab with the menu open shows), on a new picture. [menu_ref.py](menu_ref.py) opens reference windows that show a popup in each way a program can, a native popup menu among them; its docstring has their psh command.

Things that change the result if missed:

- **The probe must not be under a dialog**, or the run ends when the dialog closes. Paint also dims its picture behind a dialog; where a dialog takes part, run once with `--verbose`, read the colour the probe ends on with `bench.py grab --pixel`, and give it as `--expect`.
- **A click on OK can reach the picture** in Paint and draw a dot there, after which `--after ctrl+z` undoes the dot instead of the command: choose the selection tool first.
- **Paint's Image flyout stays open after Rotate**, and the next run's click on Image then closes it: `--after` begins with `esc`.
- **Alt+R is a global hotkey of another program on this PC** (`RegisterHotKey` for it fails as already registered), so Alt+R never reaches any window; paintSimple's dialogs take a mnemonic letter without Alt when no text box has the focus.
- **Paint's undo of a 64-megapixel stretch** can outlast a 3 s settle, and the next run's Ctrl+W is then lost: settle 5 s.
