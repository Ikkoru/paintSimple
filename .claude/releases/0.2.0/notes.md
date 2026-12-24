paintSimple can now tell you when there is a newer version, pasting takes fewer clicks, and pictures can be larger.

## What's new

- **Extras > Check for Updates** asks GitHub whether there is a newer paintSimple, and offers to open this page if there is. It never checks on its own, and it doesn't download or install anything.
- **Pasting no longer asks whether to enlarge the picture.** An empty canvas takes the size of what you paste, even when that is smaller; one you have drawn on grows if it needs to. One Undo brings back the old size.
- **Pictures up to 16384 x 16384 pixels**, four times as large as before. The limit is lower while there is too little free memory.

The [CHANGELOG](https://github.com/Ikkoru/paintSimple/blob/v0.2.0/CHANGELOG.md) lists every change.

## Downloads

Both need 64-bit Windows, and neither needs administrator rights.

- **paintSimple-0.2.0-setup.exe** installs it for your account, with a Start menu entry, or updates an installed paintSimple and keeps its settings. It can also add "Edit with paintSimple" to File Explorer's right-click menu for pictures. Remove it under Settings > Apps > Installed apps.
- **paintSimple-0.2.0-portable.zip** needs no installing: unzip it anywhere and start `paintSimple.exe`. Its settings stay in the `data` folder beside it; to update, replace `paintSimple.exe` and keep the `data` folder.

The downloads aren't signed, so Windows may say it protected your PC from an unrecognized app. **More info > Run anyway** starts it.

Found a bug, or missing something from Paint? Please open an [issue](https://github.com/Ikkoru/paintSimple/issues).
