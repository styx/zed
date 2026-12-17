---
id: ZSCAD-056
title: Full render and export actions
epic: F, OpenSCAD in Zed
repo: zed
depends_on: [ZSCAD-051]
estimate: 3d
status: todo
---

## Scope

- Actions: `openscad::Render` (final render, Manifold backend, replaces the
  preview geometry, shown as "Rendered" badge until the next edit),
  `openscad::Export` (format picker: STL ascii/binary, 3MF, OBJ, OFF, AMF,
  DXF/SVG/PDF for 2D), `openscad::ExportAgain` (last format/destination per
  file), `openscad::CancelRender`.
- Save dialog via GPUI `prompt_for_new_path`; default name `<file>.<ext>`
  next to the source.
- Export options (3MF colours, units, STL binary) in a small modal using `ui`
  components; remembered per file in the workspace DB.
- Exported file opens in the mesh viewer with a notification action "Open".
- Long renders: progress in the status bar with cancel button; notification on
  completion when Zed is not focused.
- Tasks integration: document a `tasks.json` example running the `openscad`
  CLI for CI-like batch exports (no code).

## Acceptance criteria

- Exported 3MF opens in OrcaSlicer with colours.
- Cancelling a render returns to the previous preview within 200 ms.
