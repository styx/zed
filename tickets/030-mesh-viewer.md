---
id: ZSCAD-030
title: STL/3MF/OBJ viewer as project items
epic: D, mesh viewer
repo: zed
depends_on: [ZSCAD-011, ZSCAD-022]
estimate: 4d
status: todo
---

## Context

The cheapest end-to-end proof of the whole stack (GPUI interop, plugin
interface, viewport) with no C++: open a mesh file from the project panel and
see it in 3D. `image_viewer` is the model to follow
(`impl ProjectItem for ImageView`, `workspace::register_project_item`).

## Scope

Crate `plugins/mesh_viewer`, implementing `NativePlugin` (`id = "mesh-viewer"`).

- `MeshView: Item + ProjectItem` opening `.stl` (ASCII/binary), `.3mf`
  (core spec, colour/material groups, multiple objects and build items), `.obj`
  (positions, normals, faces; groups as separate meshes), `.off`.
  Parsing in a background task with a progress indicator; parse errors shown
  in the item, not as panics.
- Large files: stream binary STL; 200 MB STL opens without freezing the UI.
- Reload when the file changes on disk (project file watcher), keeping the
  camera.
- Tab: file icon from `file_icons`, title from file name, `Item::tab_tooltip`
  shows triangle count and bounding box.
- Status bar item (only while active): triangles, size (X×Y×Z), units.
- Settings `mesh_viewer.enabled_extensions`, default `["stl", "3mf", "obj", "off"]`.

## Touches existing code

- `crates/zed_plugins/Cargo.toml`: optional `mesh_viewer` dependency and the
  feature `mesh_viewer = ["dep:mesh_viewer"]`.
- `crates/zed_plugins/src/zed_plugins.rs`: one
  `#[cfg(feature = "mesh_viewer")]` element in the `vec![...]`.
- `crates/zed/Cargo.toml`: feature `plugin-mesh-viewer = ["zed_plugins/mesh_viewer"]`.

## Acceptance criteria

- Opening each format from the project panel shows the model; colours from
  3MF are visible.
- Corrupt files show a clear error with the file name and reason.
- Parsers covered by unit tests with fixtures in `plugins/mesh_viewer/test_data`
  (small files only, < 200 KB total).
