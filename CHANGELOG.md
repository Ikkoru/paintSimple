<!-- audience: human -->
# Changelog

What changed in each release of paintSimple. The [README](README.md) describes the program as it is now.

## [0.2.0] - 2026-12-24 - Check for Updates, larger pictures

### Added

- **Extras > Check for Updates** asks GitHub whether there is a newer paintSimple, and offers to open the releases page if there is. paintSimple goes online only when you choose it, and downloads nothing.

### Changed

- **Pasting sizes the canvas without asking**: an empty canvas takes the pasted picture's size, larger or smaller, and any other canvas grows to fit a larger picture. One Undo brings back the old size. If the canvas would get larger than paintSimple can hold, a warning asks before pasting.
- **Pictures can be made four times larger**: up to 268 million pixels (16384 x 16384), the same limit as for opening them. It is lower while there is too little free memory.

## [0.1.2] - 2026-12-22 - Zoom keys

### Added

- **Zoom keys**: Ctrl+= and Ctrl+- zoom in and out, as do the keypad's + and -, with or without Ctrl. The + and - keys beside Backspace still resize brushes and selections.
- **Zooming in View > Fullscreen Image**: Ctrl+wheel, the zoom keys, Ctrl+PgUp (100%) and Ctrl+PgDn (400%) zoom the picture instead of closing it.

## [0.1.1] - 2026-12-21 - Color Box in Tool Box

### Added

- **View > Color Box in Tool Box**: the colour box moves from the bottom of the window to the bottom of the tool box, turned on its side. It starts on where the main screen has room for it (a 1080p screen at 100% or 125% scaling, a 4K screen at up to 225%), including after updating from 0.1.0; after that, paintSimple remembers the choice.

## [0.1.0] - 2026-12-21 - First release

Classic Paint with the Windows 98 look, as a native Windows 11 program: Paint's tools, menus and shortcuts, plus transparency, Ctrl+wheel zoom, panning, resizing from all eight canvas handles, vertical text, crash recovery and three themes. The [README as released](https://github.com/Ikkoru/paintSimple/blob/v0.1.0/README.md) lists everything.

[0.2.0]: https://github.com/Ikkoru/paintSimple/releases/tag/v0.2.0
[0.1.2]: https://github.com/Ikkoru/paintSimple/releases/tag/v0.1.2
[0.1.1]: https://github.com/Ikkoru/paintSimple/releases/tag/v0.1.1
[0.1.0]: https://github.com/Ikkoru/paintSimple/releases/tag/v0.1.0
