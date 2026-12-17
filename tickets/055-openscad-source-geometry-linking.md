---
id: ZSCAD-055
title: Source ↔ geometry linking
epic: F, OpenSCAD in Zed
repo: zed
depends_on: [ZSCAD-024, ZSCAD-051]
estimate: 5d
status: todo
---

## Context

This is what an editor-integrated CAD preview can do better than OpenSCAD's
own GUI. Triangles carry node ids (ZSCAD-041), nodes carry source ranges.

## Scope

- **Geometry → source:** click in the viewport picks a triangle → node → the
  innermost node with a source location in a user file → open/activate the
  editor and select that range. `alt`-click walks up to the parent node on
  repeated clicks (e.g. `cube` → `translate` → `difference`). Hover shows a
  tooltip with the node path (`difference > translate > cube`).
- **Source → geometry:** when the cursor in the linked editor is inside a
  module instantiation, highlight the geometry produced by that node subtree
  (outline + tint, ZSCAD-024 `set_highlight`). Debounced on cursor move; no
  new engine job needed.
- Like OpenSCAD's `#` modifier but live and non-destructive; toggle with
  action `openscad::ToggleCursorHighlight`.
- Subtracted geometry (`difference` children after the first) does not exist
  in the final mesh: in preview mode, show it as translucent ghost geometry
  when its node is selected (requires engine to return those parts on request
  or the CSG preview from ZSCAD-060; implement the "return parts" path first).

## Acceptance criteria

- On `examples/Basics/CSG.scad`, clicking each primitive selects the right
  source line; moving the cursor onto each line highlights the right shape.
