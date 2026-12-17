---
id: ZSCAD-057
title: Settings, keymaps, docs
epic: F, OpenSCAD in Zed
repo: zed
depends_on: [ZSCAD-051]
estimate: 2d
status: todo
---

## Scope

- Settings (all under `openscad`, `RegisterSetting`, shown in the Settings UI
  with descriptions):
  - `auto_preview` (bool, true), `debounce_ms` (300),
  - `library_paths` (list; defaults also include `OPENSCADPATH` and OpenSCAD's
    platform library dir),
  - `backend` (`"manifold"` | `"cgal"`, default manifold),
  - `features` (experimental OpenSCAD features to enable, e.g. `textmetrics`),
  - `diagnostics.*` (ZSCAD-052), `customizer.*`, `console.*`.
- Viewport settings live under `viewport` (owned by `gpu_viewport`): mouse
  mapping, navigation mode, shading defaults, colours override, edges angle,
  spacenav.
- Default keybindings, all in plugin-owned key contexts (`OpenScadPreview`,
  `Viewport`); mirror OpenSCAD's well-known keys where they don't clash with
  Zed (`F5` preview, `F6` render, `F7` export STL; check conflicts on Linux
  default keymap and document the result).
- Documentation in `plugins/README.md` and `plugins/openscad/README.md`:
  build prerequisites (Arch packages list), env vars, enabling the features
  (`cargo run -p zed --features plugin-openscad`), architecture summary,
  troubleshooting (Vulkan driver, spacenavd).
- Do **not** add pages to `docs/` (core docs); keep docs with the plugins so
  extraction stays trivial.

## Acceptance criteria

- Every setting appears in the Settings UI with description and default.
- Fresh Arch Linux machine: following the README produces a working build.
