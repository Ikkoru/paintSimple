# doc-audit overlay: paintSimple

- **Scope**: CLAUDE.md, PLAN.md, README.md, CHANGELOG.md, COMPARISON.md, .claude/skills/, research/*.md, tools/*/README.md, THIRD-PARTY-NOTICES.md, crates/app/assets/MANIFEST.md, and the doc comments and comments under crates/ and tools/.
- **Archives**, exempt from the sweeps: research/probes/ (the planning phase's start-up evidence) and the tables of research/measurements.md, each of which names its build and method.
- **jspaint references**: research/jspaint-map.md's `file:line` references are to jspaint at commit 53be67ab. Check them against that commit (`git -C ..\jspaint show 53be67ab:<file>`), never against jspaint's current tree.
- **Published repositories**: this one, public at github.com/Ikkoru/paintSimple. The files hold no local path; commits from before the publishing sweep do (the owner's folder in README commands), which the owner accepted when publishing. Push `master` alone: `refs/checkpoints/` holds snapshots of uncommitted work.
- **Checks**: CLAUDE.md's "Build and check" commands; tools/break_check.py proves a new test fails.
- **Not stale outputs**: PLAN.md's Status lines, and its measured figures that cite a research/ source.
- **Misfire queue**: none; the project has no entry in the hub's projects.toml.
