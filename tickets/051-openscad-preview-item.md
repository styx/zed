---
id: ZSCAD-051
title: Live preview item
epic: F, OpenSCAD in Zed
repo: zed
depends_on: [ZSCAD-011, ZSCAD-020, ZSCAD-042]
estimate: 6d
status: todo
---

## Context

Model: `svg_preview` / `markdown_preview` (following preview that tracks the
active editor), but the content is a `gpu_viewport` fed by the engine.

## Scope

Crate `plugins/openscad/openscad_preview` (`NativePlugin`, `id = "openscad"`).

- `OpenScadPreview: Item` holding `Entity<Viewport>`, the source
  `Entity<Buffer>`, the latest `JobOutput`, and the running `Job`.
- Opening:
  - `PreviewProvider` (ZSCAD-011) for buffers whose language is OpenSCAD,
  - actions `openscad::OpenPreview`, `openscad::OpenPreviewToTheSide`,
    `openscad::OpenFollowingPreview` (follows the active `.scad` editor).
- Live update: subscribe to `BufferEvent::Edited`; debounce (setting,
  default 300 ms) on the GPUI background executor timer; submit a `Preview`
  job with the buffer snapshot text. Previous job is cancelled by supersede
  (ZSCAD-042). Saving is not required.
- Unsaved included files: build the `SourceOverlay` from open buffers in the
  project; re-render when a dependency buffer is edited or a dependency file
  changes on disk.
- Keep the last good geometry visible while a new job runs or fails; show a
  slim progress bar and an error badge in the item's toolbar.
- Toolbar (pane toolbar item, like markdown preview's): render, export,
  shading mode, view presets, toggles for axes/edges/scale, "auto-update"
  switch.
- Tab title `Preview <file name>`, icon from `file_icons`.
- Persistence: `SerializableItem` so open previews and camera restore on
  restart (workspace DB, like other items).
- Remote projects: the engine runs locally and reads remote files through the
  project (buffer text + overlay); document limitations for includes that are
  not open (read through `project.fs()`/worktree; if unavailable, show a clear
  message).
- Workspace Trust: evaluating a `.scad` file executes no external programs,
  but `import()` reads files: follow project trust settings, and refuse to
  evaluate in untrusted worktrees until trusted (shown in the preview).

## Touches existing code

- `crates/zed_plugins/Cargo.toml`: optional `openscad_preview` dependency and the
  feature `openscad = ["mesh_viewer", "dep:openscad_preview"]`.
- `crates/zed_plugins/src/zed_plugins.rs`: one
  `#[cfg(feature = "openscad")]` element in the `vec![...]`.
- `crates/zed/Cargo.toml`: feature `plugin-openscad = ["zed_plugins/openscad"]`.

## Acceptance criteria

- Typing in a `.scad` buffer updates the preview within debounce + render
  time; the UI never blocks (measured with Zed's frame timing in debug).
- Closing the editor or preview cancels work; no leaked tasks.
- Restart restores previews and camera.
- Visual test with a fake engine backend: edit → job → mesh shown.
