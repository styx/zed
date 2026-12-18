---
id: ZSCAD-030
title: STL preview window
epic: D, mesh viewer
repo: zed
depends_on: [ZSCAD-011, ZSCAD-022]
estimate: 4d
status: done
---

## Context

The cheapest end-to-end proof of the whole stack (GPUI interop, plugin
interface, preview registry, viewport) with no C++: preview an STL file in a
3D window inside Zed, and move around it.

**Rescoped on 2026-12-18** (the user: "I don't want STL, 3MF and so on to open
in the UI; what I want is a 3D preview window. KISS. I have to be able to
pan and rotate."). The first version made mesh files open as project items
(`impl ProjectItem`, like `image_viewer`) in four formats, with a setting
and a status bar item. All of that is dropped. What is left is the preview
window that ZSCAD-051 also needs, fed from an STL file, plus mouse
navigation pulled forward from ZSCAD-021.

## Scope

Crate `plugins/mesh_viewer`, implementing `NativePlugin` (`id = "mesh-viewer"`).

- `MeshPreview: Item` holding an `Entity<Viewport>` that shows one `.stl`
  file (binary or ASCII). Tab title `Preview <file name>`, icon from
  `file_icons`, tooltip with the triangle count and the size (X × Y × Z).
- Opening, like the SVG preview:
  - a `PreviewProvider` (ZSCAD-011), so the eye button shows for an editor
    whose file is an `.stl` (ASCII STL opens as text);
  - actions `mesh_viewer::OpenPreview` and `mesh_viewer::OpenPreviewToTheSide`
    for the active item's file. They also work from the tab Zed shows for a
    binary STL ("Binary files are not supported"), which has no quick action
    bar and so no eye button.
- Parsing on the background executor, streamed, with a progress bar; a
  200 MB binary STL opens without freezing the UI. Parse errors show in the
  item with the file name and the reason, never as panics.
- Reload when the file changes on disk, keeping the camera.
- Navigation (the part of ZSCAD-021 the user needs now, in `gpu_viewport`):
  left drag orbits (turntable around Z), right or middle drag and
  shift + left drag pan, the wheel zooms towards the target.

## Touches existing code

- `crates/zed_plugins/Cargo.toml`: optional `mesh_viewer` dependency and the
  feature `mesh_viewer = ["dep:mesh_viewer"]`.
- `crates/zed_plugins/src/zed_plugins.rs`: one
  `#[cfg(feature = "mesh_viewer")]` element in the `vec![...]`.
- `crates/zed/Cargo.toml`: feature `plugin-mesh-viewer = ["zed_plugins/mesh_viewer"]`.
- Root `Cargo.toml`: the workspace member and the `gpu_viewport` and
  `mesh_viewer` workspace dependencies.
- `crates/zed/src/zed.rs`, test `test_action_namespaces`: with
  `plugin-mesh-viewer` on, also expect the `mesh_viewer` and `viewport`
  namespaces (found when running the guard tests with the feature; not in
  the original budget).

## Acceptance criteria

- With `--features plugin-mesh-viewer`, previewing a binary and an ASCII STL
  shows the model, and the mouse orbits, pans and zooms.
- Editing the file on disk updates the preview and keeps the camera.
- A corrupt file shows a clear error with the file name and reason.
- The STL parser is covered by unit tests with fixtures in
  `plugins/mesh_viewer/test_data` (small files only, < 200 KB total).

## Out of scope

- 3MF, OBJ and OFF; opening mesh files as project items; the
  `mesh_viewer.enabled_extensions` setting; the status bar item. All dropped
  with the rescoping above.
- Serialising the preview across restarts (ZSCAD-051 does it for OpenSCAD).
- The rest of ZSCAD-021: quaternion camera, zoom to cursor, standard views,
  key bindings, transitions.

## Implementation notes

Checked against Zed `e4679adec7` before coding. Where the code differs from
the plan above, and why:

- **Crate** `plugins/mesh_viewer`: `stl.rs` (parser), `progress.rs`
  (`ProgressReader`), `mesh_preview.rs` (`MeshPreview` item),
  `mesh_viewer.rs` (`MeshViewerPlugin`, `init`, the provider, the actions).
  Depends on `gpu_viewport`, `fs`, `file_icons`, `multi_buffer`,
  `native_plugin`, `preview_registry`, `ui`, `workspace`; no `project`,
  no settings.
- **Which file.** An editor's singleton buffer file, if local
  (`File::as_local().abs_path`), or `InvalidItemView::abs_path` for the tab
  Zed opens on a binary file ("Binary files are not supported"), with an
  `.stl` extension in any case. Remote buffers get no preview. Zed's quick
  action bar only renders for editors, so binary STL is previewed through
  the command palette (`mesh viewer: open preview`).
- **Reading** goes through `Fs::open_sync` (FakeFs in tests), length by
  seeking to the end. **Watching** uses `Fs::watch` on the file's directory,
  not worktree events: build outputs are often gitignored, and editors save
  by renaming into place. Any event for the path reloads.
- **STL**: binary when the size matches the header's count or the file
  doesn't start with `solid`; ASCII otherwise (case-insensitive keywords,
  several solids). Binary records are read 4096 at a time; counts the file
  can't hold, or that overflow `u32` indices, are refused before allocating.
  Non-finite coordinates, facets without exactly three vertices, unknown
  keywords and empty files are errors, with the line number for ASCII.
  Triangles stay unwelded (three vertices each): the viewport's
  feature-edge extraction welds by position anyway.
- **Progress and cancelling**: `ProgressReader` reports about every percent
  over an unbounded channel; a dropped receiver makes the next read fail, so
  replacing a load (or closing the tab) stops the parse.
- **Keeping the camera**: the first mesh frames the camera
  (`Camera::framing`), later reloads `update_mesh` the same handle and leave
  the camera alone. A failed reload keeps the last good mesh and shows the
  error under it; an error with nothing loaded yet shows centred.
- **Viewport is now a view** (`gpu_viewport` commit `40857b6b10`).
  Previewing a 200 MB file in Zed showed the old mesh after the upload
  landed: panes are cached views, and the viewport was a plain entity read
  by an element, so its notifies (uploads, and camera moves from dragging)
  repainted nothing. `impl Render for Viewport`; embedders add the entity
  as a child; the bare `viewport()` element is crate-private.
- **Navigation** pulled forward from ZSCAD-021: see that ticket's "Pulled
  forward into ZSCAD-030" (`gpu_viewport` commit `a728cf855c`).
- No serialisation: a preview tab doesn't survive a restart.
- **Free rotation** (asked for on 2026-12-18, "like Onshape"): the camera
  holds a quaternion and orbits about its own screen axes with no pole
  stops. See ZSCAD-021's "Pulled forward" section.

## Status

Done.

- Tests: `cargo test -p mesh_viewer --lib` (26, plus one ignored
  measurement), `cargo test -p gpu_viewport --lib` (67), and the Zed guard
  tests `test_action_namespaces test_bundled_settings_and_themes
  test_base_keymap` with and without `--features plugin-mesh-viewer`.
  `./script/clippy -p gpu_viewport -p mesh_viewer` clean.
- Checked by hand in a debug Zed with the feature: binary STL renders from
  the command palette; overwriting the file reloads it and keeps the camera;
  a truncated file shows "Couldn't open torus.stl: the file says it holds
  384 triangles but ends inside triangle 5"; a 200 MB / 4 M-triangle file
  shows a progress bar, then the mesh. Release build: about 37 ms of main-
  thread work for that file (`insert_mesh` validation), the rest in the
  background (`cargo test --release -p mesh_viewer --lib -- --ignored
  --nocapture main_thread_work`). Mouse navigation is covered by tests
  only: no pointer tool on this machine.
- Quality: every function under CRAP 10; dryer clean. Mutator: all
  survivors killed except two that no test can reach cheaply: the initial
  value of the binary read buffer (overwritten before use) and the ASCII
  triangle-limit check (needs a file with 1.4 billion triangles; the same
  `check_count` is tested at the limit directly).
