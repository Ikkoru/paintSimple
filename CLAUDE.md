# paint

A native, Windows-only replacement for Microsoft Paint: Windows 98-style, self-drawn UI, Rust on raw Win32 through Microsoft's `windows` crate, no GUI framework.

- [PLAN.md](PLAN.md) holds the decisions, architecture, scope and milestones. Read it before any work; a change to a decision goes there, with its reason.
- [research/](research/) holds the evidence behind the plan, one topic per file; [research/jspaint-map.md](research/jspaint-map.md) maps jspaint's code with `file:line` references.
- `..\jspaint` is the behaviour spec (MIT, mapped at commit `53be67ab`): read it, never edit it. Ported code keeps jspaint's MIT notice.
- ReactOS Paint is LGPL: read it for classic Paint's behaviour, never copy or translate its code.
- Build traps on this PC: `.cargo/config.toml` must pin `VCToolsVersion = "14.44.35207"` (otherwise cargo links with v145); the manifest is embedded through a `.rc` file, since an absolute `/MANIFESTINPUT:` path breaks at the comma in this folder's path.
