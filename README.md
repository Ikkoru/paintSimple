<!-- audience: human -->
# paintSimple

**Classic Paint, as fast as it ever was, for Windows 11.**

paintSimple is a native replacement for Microsoft Paint with the Windows 98 look: the same tools, menus and keyboard shortcuts, in a window that shows its first frame about 60 ms after you start it, where Windows 11 Paint takes over half a second ([measurements](research/measurements.md#against-windows-11-paint-and-jspaint)). It is written in Rust straight on Win32, with no browser engine and no GUI framework in between.

![paintSimple's window: the tool box, the colour box and a drawing of a house and a tree, with a text box open](.github/screenshot.png)

It keeps classic Paint's behaviour, down to how its lines and curves are drawn, and adds what Paint 98 never had:

- **Transparency**: pictures with alpha open, edit and save with it intact, and each colour has an opacity slider.
- **Zoom with Ctrl+wheel** at the pointer, from 3% to 8000%, plus Zoom To Window and Normal Size buttons in the tool box.
- **Panning** with a middle-button drag, or Space and a left drag.
- **All eight canvas handles** resize the picture, top and left included.
- **The colour under the pointer** in the status bar, as `#RRGGBB`.
- **Pictures from anywhere**: drag one in from a browser or File Explorer, or paste a picture file you copied in Explorer. Opens every format Windows has a codec for, plus OpenEXR and SVG.
- **Palettes** from GIMP, Paint.NET, Paint Shop Pro, Photoshop and other Adobe programs, and lists of hex codes, as well as Paint's own.
- **Vertical text** in any font, and Japanese, Chinese and Korean typed right at the caret.
- **Crash recovery**: unsaved work comes back after a crash.
- **Three themes**: Classic Light, Classic Dark and Occult.

## Getting it

Download one of these from the [releases](https://github.com/Ikkoru/paintSimple/releases). Both need 64-bit Windows, and neither needs administrator rights.

- **`paintSimple-…-setup.exe`** installs it for your account, with a Start menu entry. Remove it under Settings > Apps > Installed apps; it asks whether your settings should go too.
- **`paintSimple-…-portable.zip`** needs no installing: unzip it anywhere and start `paintSimple.exe`. It keeps its settings in the `data` folder beside it, so you can carry it on a USB stick.

The downloads aren't signed, because a certificate costs money every year, so Windows may say it protected your PC from an unrecognized app. **More info > Run anyway** starts it.

**Extras > Add To Explorer** puts "Edit with paintSimple" on pictures' right-click menu and paintSimple in their Open With list, for your account only. Choose it again to remove both. **Extras > Hide "Edit with Paint"** hides Windows 11 Paint's own entry, and shows it again when chosen a second time. File Explorer picks up that change once it restarts. The installer offers the first of these, and uninstalling undoes both. If you use the portable version, undo them before you delete it, and after moving it to another folder choose Add To Explorer twice, to remove the entries and add them again.

### Building it yourself

Install Rust with the MSVC toolchain. The build asks for MSVC 14.44.35207 (v143, from Visual Studio Build Tools); with another version, change the number in `.cargo/config.toml`. Then in this folder run:

```powershell
cargo build --release
```

The program is `target\release\paintSimple.exe`, a single file that needs nothing installed beside it.

## Privacy

paintSimple never connects to the internet. It doesn't download anything, even when a picture dragged in from a browser carries only a link.

It writes only:

- your settings and recent files, to `%APPDATA%\paintSimple\settings.ini`;
- unsaved work, to `%LOCALAPPDATA%\paintSimple\recovery`, deleted once the picture is saved or its changes are discarded;
- registry entries under your account, when you choose Add To Explorer or Hide "Edit with Paint", or leave the installer's File Explorer box ticked. Choosing either again removes them.

The portable version keeps the first two in its `data` folder instead.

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
