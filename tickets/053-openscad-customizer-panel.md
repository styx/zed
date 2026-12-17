---
id: ZSCAD-053
title: Customizer panel
epic: F, OpenSCAD in Zed
repo: zed
depends_on: [ZSCAD-051]
estimate: 5d
status: todo
---

## Context

OpenSCAD's customizer (`src/gui/parameter/*`) generates widgets from
specially commented top-level variables and saves named parameter sets to a
`<file>.json` next to the model.

## Scope

- `CustomizerPanel: workspace::Panel` (right dock by default), showing the
  parameters of the `.scad` file of the active preview (or active editor).
- Widgets built from `ui` components only: checkbox, number with slider +
  spin (respecting min/max/step), dropdown for enumerations, text, vectors
  (1–4 numeric fields). Groups as collapsible sections; descriptions as muted
  text; reset-to-default per parameter.
- Changing a value updates `overrides` and submits a job immediately (no
  debounce for discrete controls; 100 ms for slider drags). The source text is
  not modified.
- Parameter sets: load/save/rename/delete in `<file>.json`, compatible with
  OpenSCAD's format (same file can be used by OpenSCAD and Zed).
- "Write values to source" action: applies current overrides as text edits to
  the buffer (single undo step).
- Keyboard: fully navigable; focus order top to bottom.

## Acceptance criteria

- All parameter types from OpenSCAD's customizer examples
  (`examples/Parametric/`) render and round-trip.
- Parameter set JSON written by Zed loads in OpenSCAD and vice versa.
