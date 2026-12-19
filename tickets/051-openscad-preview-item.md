---
id: ZSCAD-051
title: Live preview through the openscad command line
epic: F, OpenSCAD in Zed
repo: zed
depends_on: [ZSCAD-011, ZSCAD-030]
estimate: 2d
status: done
---

## Context

The goal is to edit OpenSCAD code in Zed and see the model next to it. The
first plan linked OpenSCAD's C++ core into Zed (ZSCAD-040 to 042, now in
`archive/`): weeks of build work before the first preview. On 2026-12-18 the
user chose the short path for the first version: run the `openscad` program in
the background to export STL, and show the result in the STL preview from
ZSCAD-030, which already loads in the background, reloads keeping the camera,
keeps the last good model when a load fails, and orbits/pans/zooms.

The engine library can come back later as a speed-up if the command line turns
out too slow; the preview item should not care where the STL comes from.

## Scope

Crate `plugins/openscad` (`NativePlugin`, `id = "openscad"`), depending on
`mesh_viewer`.

- **Opening:** a `PreviewProvider` (ZSCAD-011) for editors whose file ends in
  `.scad` (language support is ZSCAD-050 and not needed: go by the path), and
  the actions `openscad::OpenPreview`, `openscad::OpenPreviewToTheSide`.
- **Item:** `OpenScadPreview: Item` holding the source `Entity<Buffer>`, the
  viewport (reuse `mesh_viewer`'s mesh display rather than copying it: pull out
  what both need, keeping `MeshPreview`'s behaviour), the running render and
  the last error. Tab title `Preview <file name>`.
- **Rendering:** on buffer edits, debounced (300 ms, a constant for now), and
  on save. Write the buffer text to a temporary file and run
  `openscad -o <tmp>.stl --export-format binstl <tmp>.scad` on the background
  executor (`smol::process` / `util::command`), with the source file's
  directory on `OPENSCADPATH` and as the working directory so `include`/`use`
  resolve. Check against the installed OpenSCAD (2026.11-RC1) whether relative
  `import()` paths still resolve; if not, render the file on disk when the
  buffer is clean and document the limit. A new edit kills the running process
  (supersede); dropping the item kills it too.
- **Which openscad:** `OPENSCAD_BINARY` env var, else `openscad` on `PATH`.
  If it is missing, the preview says so and how to install it.
- **Errors:** on a non-zero exit or an empty result, keep the last good model
  and show the first `ERROR:` line of stderr (with file and line when given)
  at the bottom of the preview, like `MeshPreview` does for corrupt files.
  `ECHO:` and `WARNING:` lines are kept for ZSCAD-052/054.
- **Progress:** a slim indeterminate bar while `openscad` runs.

## Implementation notes

Checked against Zed `add3874b8a` and OpenSCAD 2026.11-RC1 before coding.

- **No temporary files.** `openscad` reads the source from stdin (`-` as
  the input file) and writes binary STL to stdout (`-o -`). With the source
  file's directory as the working directory, `include <…>`, `use <…>` and
  relative `import("part.stl")` all resolve, dirty buffer or not. Writing
  the buffer to a temporary `.scad` elsewhere (the plan above) breaks
  relative `import()` ("Can't open import file '<tmp dir>/part.stl'"), and
  `OPENSCADPATH` is not needed for any of them, so neither is used.
- **Messages** name the input `<stdin>`: `ERROR: Parser error: syntax error
  in file <stdin>, line 2`. The preview puts the buffer's file name in its
  place. A model that is empty or 2D fails with exit status 1 and no
  `ERROR:` line, only `Current top level object is empty.` / `… is not a
  3D object.`: then the last line of stderr is shown.
- **Shared display.** `mesh_viewer::MeshDisplay` (viewport, mesh on
  screen, error, progress, and their rendering) came out of `MeshPreview`;
  both items own one and only decide where meshes come from.
  `mesh_viewer::load_stl` parses STL from any reader. `Progress::Busy` is
  the slim indeterminate bar (`ProgressBar` is for known fractions only).
- **Crate** `plugins/openscad`: `export.rs` (`OpenScad`: which program,
  `export_stl(source, directory)`; `ExportError`; pure `failure_message`),
  `openscad_preview.rs` (`OpenScadPreview`), `openscad.rs` (plugin,
  provider `openscad-preview`, actions). `openscad::init(OpenScad, cx)`
  takes the program, so tests pass a fake without touching the
  environment; the plugin passes `OpenScad::from_env()`, read once at
  startup.
- **One render at a time.** The item holds one `render` task covering
  the 300 ms pause and the run. An edit or a save replaces it; dropping it
  drops the background task and the `Child`, spawned with `kill_on_drop`,
  so the previous `openscad` is killed at once and a closed preview leaves
  none behind. The busy bar shows only while `openscad` runs, not during
  the pause.
- **Messages** read "Couldn't preview model.scad: Parser error: syntax
  error in file model.scad, line 2"; a missing program says how to install
  it or set `OPENSCAD_BINARY`.
- **Feature**: `plugin-openscad = ["plugin-mesh-viewer",
  "zed_plugins/openscad"]`, so `cfg!(feature = "plugin-mesh-viewer")` stays
  true in the namespace guard when only the OpenSCAD plugin is asked for.
- Not done: a buffer without a local file gets no preview (remote
  development runs `openscad` where Zed runs; see the README's non-goals).

## Touches existing code

- `crates/zed_plugins/Cargo.toml`: optional `openscad` dependency and the
  feature `openscad = ["mesh_viewer", "dep:openscad"]`.
- `crates/zed_plugins/src/zed_plugins.rs`: one `#[cfg(feature = "openscad")]`
  element in the `vec![...]`.
- `crates/zed/Cargo.toml`: feature `plugin-openscad = ["zed_plugins/openscad"]`.
- Root `Cargo.toml`: workspace member and dependency.

## Acceptance criteria

- Typing in a `.scad` buffer updates the preview after the pause plus
  openscad's run time; the UI never blocks.
- A syntax error shows the message and line; the last good model stays.
- Typing fast starts at most one `openscad` at a time; closing the preview
  leaves no `openscad` process behind.
- The camera stays where the user put it across updates.

## Tests

- A fake `openscad` (a small script in `test_data/`, chosen through
  `OPENSCAD_BINARY`, or a trait seam if the env var is awkward in tests) that
  copies a fixture STL or prints an error: edit → render → mesh shown; error →
  message shown and old mesh kept; supersede kills the previous run.
- One test with the real `openscad`, `#[ignore]` when it isn't installed.

## Out of scope

- Customizer (053), console (054), diagnostics in the editor (052), export
  (056), settings (057), saving open previews across restarts.
- The engine library, CSG preview and source ↔ geometry linking: see
  `archive/`.

## Status

Done.

- Tests: `cargo test -p openscad --lib` (16: the fake `openscad` covers
  render after the pause, one run for fast typing, render on save, error
  with file and line keeping the model, an edit killing the running
  process, closing the preview killing it, a missing program; one test
  runs the installed `openscad` on `include` and a relative `import()`
  and skips when there is none), `cargo test -p mesh_viewer --lib` (27),
  and the Zed guard tests with and without `--features plugin-openscad`.
  `./script/clippy -p openscad -p mesh_viewer -p zed_plugins` clean.
- Quality: every non-test function under CRAP 10 (`export_stl` was split
  to get there); dryer clean; mutator 19 of 19 covered sites killed after
  the busy bar's offset arithmetic was removed (no honest test can pin an
  animation frame).
- By hand: a debug Zed with `plugin-openscad` shows the eye button on a
  `.scad` editor. Opening the preview and typing were not driven by hand:
  sending keys would have needed focus taken from the user's window.
- Cross-target `cargo check -p openscad` for macOS/Windows can't run here:
  `language` pulls tree-sitter and zstd, which need C cross-compilers.
  Nothing in the crate is platform-specific (`util::command` covers
  macOS and Windows).
