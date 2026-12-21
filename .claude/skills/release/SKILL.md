---
name: release
description: Prepare a paintSimple release up to the point of publishing - CHANGELOG section, version, checks, the two downloads, the winget manifest and the release notes - then stop for the owner's go. Run by hand only. Text after the command is part of the request - a version, a release name, a step to skip.
disable-model-invocation: true
---

# Release

**Run by hand, never on inference.** What a release holds is the owner's judgement, so nothing here starts because one seems due.

**Read what was typed after the command first.** It is part of the request: a version, a name, a step to skip. Say which steps it changes, then run the rest as written. With no version given, ask, proposing one: the minor number goes up when anything was added, the patch number when only fixes shipped.

The commands are in CLAUDE.md (*Build and check*, *Running it in tests*); this is the order and the judgement.

## Order

1. **The owner's edits to the last release**, then ask what they leave unclear (*Learning from the owner's edits*). Asking first lets the answers come in while the rest runs.
2. **Doc audit**, `/craft:doc-audit`: the privacy sweep over everything tracked comes first, since the repository is public. Then the docs that describe a behaviour this release changed: the README's feature list, COMPARISON.md, PLAN.md, the tools' READMEs. COMPARISON.md names the Paint version it was checked against; where the installed Paint is newer (`Get-AppxPackage Microsoft.Paint`), say so to the owner rather than rechecking it unasked. It runs before the CHANGELOG pass so it does not audit prose just rewritten.
3. **CHANGELOG pass** (below): the `Unreleased` section, written from the commits since the last tag.
4. **Version**: `version` in the root `Cargo.toml`, then a build so `Cargo.lock` follows. The installer and the zip take it from there. The section header becomes `## [X.Y.Z] - YYYY-MM-DD - <name>`, with a link line at the file's foot. The name is one or two themes, not a list.
5. **Checks**: CLAUDE.md's fmt, clippy and test line, then appdrive's `compare.py`, `menus.py`, `dialogs.py` and `effects.py` on the executable `tools/release.py` builds. They post messages and leave the mouse alone, so the owner may keep working; a monitor switched off fails its runs.
6. **The README picture**: where the window's look changed since the last tag, `py -3 tools/appdrive/readme_shot.py --exe <exe>` retakes `.github/screenshot.png`. Look at it before keeping it.
7. **Downloads**: `py -3 tools/release.py`, then `py -3 tools/installer_test.py`.
8. **winget**: copy the last version's folder under `installer/winget/manifests/i/Ikkoru/paintSimple/` to the new version; change `PackageVersion` in all three files, and `InstallerUrl`, `InstallerSha256` (of the built setup, upper case) and `ReleaseDate` in the installer file, and `ReleaseNotesUrl`. Then `winget validate --manifest <folder>`. The `ProductCode` stays: it is the installer's fixed AppId.
9. **Release notes** (below), into `.claude/releases/<X.Y.Z>/notes.md`, and the CHANGELOG section as delivered into `.claude/releases/<X.Y.Z>/changelog.md`.
10. **Commit**, then stop and hand over (*Handing over*).

## Learning from the owner's edits

What the last release delivered, the owner edited, and those edits calibrate this one better than any rule here.

- `.claude/releases/<last>/notes.md` against what was published: `gh release view v<last> --json body --jq .body`.
- `.claude/releases/<last>/changelog.md` against that version's section of `CHANGELOG.md`.
- An `edits.md` beside them, where the owner wrote one, explains them.

Read the older versions' too: an edit pass can stop partway, and a passage left alone is not an endorsement of it. Where an edit's intent or reach is unclear, a one-off or a rule, ask.

## CHANGELOG pass

**Source**: `git log v<last>..HEAD`, the bodies included. Start-of-turn checkpoints carry no news of their own; the commit that finished the work does.

**Accuracy first.** Each entry describes the build being shipped, not what was intended when its commit was written: a feature that changed later in the cycle reads wrong, and nothing flags it. Check each one against the program or the code.

**Then the register.** The reader is a user who wants the smaller changes too. User words (the menu's and the dialog's own names), short sentences. Cut, in this order:

- **Anything that argues**: a figure defending a choice, why an alternative lost. These notify; they never persuade.
- **Mechanism a user cannot act on**: which Win32 call, which thread, which constant.
- **Words.** One line per entry by default. An entry carrying several things becomes a headline with its parts under it.
- **Entries that should not exist**: a fix to something this release adds (the Added entry was simply not true yet), a build or test change, a settings-file shape, churn inside a feature the last release called unfinished. Check a Fixed entry's feature against the last release's section before keeping it.

**Read the section whole before tightening entries.** Small visual changes that generalise together become one line; three or more entries about one window or menu become a parent with sub-bullets; bold on nearly every entry marks nothing. Then check each surviving entry still states the whole change: tightening is where half of it goes missing. Diff the entries' leads before and after, and name each that went.

## Release notes

**Not a shorter CHANGELOG**: what someone installing this version is told. It links the CHANGELOG, which is what allows every cut. Expect most entries not to survive, and Fixed to come out empty or nearly so.

- **Unmissable, or merely visible?** A new menu item the user meets by opening the menu goes in a word or two where they would find it useful. A behaviour that shows only in one state does not.
- **Does something read as broken?** One case behaving unlike every comparable one, with nothing on screen explaining it, earns a line.
- **Must the user do something?** Give the steps whole: what to open, where, how often.
- **Could it be over-read?** Say what the change does not do.
- **Would anyone notice it?** A guarantee no one can observe is implementation.

The layout follows the last published release's: a line or two at the top saying what this release is about, the picture where it changed, the downloads (what each is, the SmartScreen line while the files are unsigned), the issues link. No checksums: GitHub shows each asset's SHA-256.

## Handing over

Show the owner the notes, the CHANGELOG section and a list of what waits on them, and stop. Each of these is the owner's, every release:

- **Updating a real install**: download the last release's setup, install it, install the new one over it, open it. `installer_test.py` updates only the new build over itself, under a name of its own; the real installer touches the owner's install.
- **The go to publish.** On it: push `master` alone, then `gh release create v<X.Y.Z> --target <release commit> --title "paintSimple <X.Y.Z>" --notes-file .claude/releases/<X.Y.Z>/notes.md` with the two files from `target/dist`. Check the release's page and its assets' digests against the built files afterwards.
- **The winget pull request** to `microsoft/winget-pkgs`, which the owner opens.

## Verifying

- Entries per CHANGELOG section against the notes, every difference intended.
- `Cargo.toml`'s version matches the section header, the downloads' names and the winget manifest.
- The winget `InstallerSha256` matches the setup in `target/dist`.
