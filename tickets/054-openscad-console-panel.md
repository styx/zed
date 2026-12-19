---
id: ZSCAD-054
title: Console panel
epic: F, OpenSCAD in Zed
repo: zed
depends_on: [ZSCAD-051]
estimate: 2d
status: todo
priority: low (last in Epic F, decided 2026-12-19)
---

## Scope

- `OpenScadConsole: workspace::Panel` (bottom dock), showing per-job output:
  `ECHO`, warnings, errors, traces, timings, geometry statistics (like
  OpenSCAD's "Rendering finished" summary).
- Entries with a location are clickable and open the editor at that range.
- Filter by severity; clear; "clear on each run" setting (default on);
  copy entries.
- Virtualised list (`uniform_list`) so 100 k echo lines stay smooth.
- Shows which file/job produced the output when several previews are open.

## Acceptance criteria

- `for (i=[0:99999]) echo(i);` does not stall the UI.
- Clicking an error jumps to the source.
