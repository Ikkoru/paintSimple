<!-- audience: human -->
# paintSimple

**Classic Paint, blazing fast, for Windows 11.**

Made to be the program you reach for when in need of a **fast crop or edit**, simple drawings, or having a nostalgic trip to the 90s and early 2000s. It is a native replacement for Microsoft Paint with the Windows 98 look.

**Incredibly fast**: it's fully loaded **60 ms** after you start it, while Windows 11 Paint takes over half a second ([measurements](research/measurements.md#against-windows-11-paint-and-jspaint)). Written in Rust straight on Win32, with no browser engine and no GUI framework in between.

![paintSimple's window: the tool box, the colour box and a drawing of a house and a tree, with a text box open](.github/screenshot.png)

It keeps classic Paint's behaviour, but with features Paint 98 never had:

- **Transparency**.
- **Zoom with Ctrl+wheel**, Ctrl+= and Ctrl+-, or the keypad's + and -, also in Fullscreen Image; Zoom To Window and 100% Size buttons in the tool box.
- **Panning** by holding middle mouse button, or Space and left mouse button and dragging.
- **All eight canvas handles**: resize the picture by dragging with the mouse, top and left sides included. A handle stays in the center of its side even at high zoom levels.
- **The colour under the pointer** in the status bar, as `#RRGGBB`.
- **Drop in images from anywhere**: drag one in from a browser or File Explorer, or paste a picture file you copied in Explorer. Opens every format Windows has a codec for, plus OpenEXR and SVG.
- **Palettes** from GIMP, Paint.NET, Paint Shop Pro, Photoshop and other Adobe programs, and lists of hex codes, as well as Paint's own.
- **Vertical text** in any font, with added support for Japanese, Chinese, and Korean.
- **Crash recovery**: unsaved work comes back after a crash.
- **Three themes**: Classic Light, Classic Dark, and Occult.

[COMPARISON.md](COMPARISON.md) sets it beside Windows 11 Paint, feature by feature.

## Getting it

Download one of these from [Releases](https://github.com/Ikkoru/paintSimple/releases); the [CHANGELOG](CHANGELOG.md) says what changed in each. Both need 64-bit Windows, neither needs administrator rights.

- **`paintSimple-…-setup.exe`** installs it for your account, with a Start menu entry. Remove it under Settings > Apps > Installed apps.
- **`paintSimple-…-portable.zip`** needs no installing: unzip it anywhere and start `paintSimple.exe`. It keeps its settings in the `data` folder beside it, so you can carry it on a USB stick.

The downloads aren't signed (a certificate costs money every year), so Windows may say it protected your PC from an unrecognized app. **More info > Run anyway** starts it.

**Extras > Add To Explorer** puts "Edit with paintSimple" on pictures' right-click menu and paintSimple in their Open With list, for your account only. Click it again to remove both.

**Extras > Hide "Edit with Paint"** hides Windows 11 Paint's own entry, and shows it again when clicked a second time. File Explorer picks up that change once it restarts. Uninstalling reverts both. If you use the portable version, undo them before you delete it, and after moving it to another folder choose Add To Explorer twice, to remove the entries and add them again.

## Privacy

paintSimple never connects to the internet on its own and doesn't download anything. Only **Extras > Check for Updates** goes online: it asks GitHub for the newest release, and shows you its page if you say yes.

It writes only:

- your settings and recent files, to `%APPDATA%\paintSimple\settings.ini`;
- unsaved work, to `%LOCALAPPDATA%\paintSimple\recovery`;
- registry entries under your account, when you choose `Add To Explorer` or `Hide "Edit with Paint"`, or leave the installer's File Explorer box ticked. Clicking either again removes them.

The portable version keeps the first two in its `data` folder instead.

### Building it yourself

Install Rust with the MSVC toolchain. The build asks for MSVC 14.44.35207 (v143, from Visual Studio Build Tools); with another version, change the number in `.cargo/config.toml`. Then in this folder run:

```powershell
cargo build --release
```

The program is `target\release\paintSimple.exe`, a single file that needs nothing installed beside it.

## Credits

paintSimple's behaviour, dialogs and many algorithms are ported from [jspaint](https://github.com/1j01/jspaint) by Isaiah Odhner. The radio buttons and check marks are [98.css](https://github.com/jdan/98.css)'s, by Jordan Scales. Classic Dark's colours are tpenguinltg's [Vista-esque Midnight Green](https://www.deviantart.com/tpenguinltg/art/Vista-esque-Midnight-Green-563591910). [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) says what else it builds on, [THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt) has the licences of the libraries in it, and **Extras > About** shows both. All other art is paintSimple's own; none of it comes from Microsoft's.

## Questions and problems

Ask or report them in the [issues](https://github.com/Ikkoru/paintSimple/issues).

## Licence

MIT, see [LICENSE](LICENSE). © 2026 Ikkoru. Classic Dark's colour scheme is under CC BY-SA 3.0, as [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) explains.

## Support

This is free and stays free. If it saved you time and you'd like to say thanks, a tip is welcome but never expected:

<a href="https://ko-fi.com/eepycoding"><img src=".github/support_me_on_kofi_blue.webp" alt="Support me on Ko-fi" width="245"></a>

- or on [GitHub Sponsors](https://github.com/sponsors/Ikkoru)
