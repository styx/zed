---
id: ZSCAD-022
title: "Mesh rendering: shading, MSAA, edges, colours"
epic: C, generic 3D viewport
repo: zed
depends_on: [ZSCAD-020]
estimate: 6d
status: in-progress
---

## Context

The renderer has to look clean and crisp in Zed's themes, show model colours
faithfully, and stay fast with meshes of millions of triangles.

## Scope

- Pipeline: depth pre-pass optional; main pass with 4× MSAA (fall back to 1×
  if the format does not support it), resolve into the registered texture.
- Shading modes (setting + action `viewport::CycleShading`):
  - **Solid**: two-light studio setup plus hemispheric ambient, gentle
    specular; normals from mesh or computed flat per triangle.
  - **Solid + edges**: feature edges (dihedral angle > configurable threshold,
    default 30°) drawn as screen-space thick lines (instanced quads, 1–2 px,
    depth-tested with small bias), not `PolygonMode::Line`.
  - **Wireframe**: all triangle edges via barycentric coordinates in the
    fragment shader (no extra geometry).
  - **X-ray**: order-independent transparency (weighted blended OIT).
- Colours: per-instance and per-vertex RGBA; alpha < 1 rendered through the
  OIT path so OpenSCAD `%` / transparent `color()` work later.
- Back faces drawn in a distinct colour (like OpenSCAD's purple) to reveal
  bad geometry; toggle.
- Theme: background, grid and default model colour come from the active Zed
  theme (`cx.theme()`); re-render on theme change. Add a
  `gpu_viewport` colour palette struct derived from theme tokens rather than
  new theme keys (no theme schema changes).
- Large meshes: 32-bit indices, frustum culling per mesh, one draw per mesh
  instance. Target: 5 M triangles at 60 fps on a mid-range iGPU at 1440p.

## Acceptance criteria

- Visual reference images (Linux CI optional, local mandatory) for each mode
  on a test model set: cube, sphere, thin wall, coplanar faces, 1 M triangle
  scan.
- No z-fighting artefacts on edges for models from 0.1 mm to 1 m size.
- Performance target above met; numbers in PR.

## Implementation notes

Checked against Zed `e3302e4884` before coding. Where the code differs from
the plan above, and why:

- **No setting in this ticket.** ZSCAD-057 owns the `viewport` settings
  ("shading defaults, colours override, edges angle"), and `gpu_viewport` has
  no settings dependency yet. 022 ships the state and its API
  (`Viewport::set_appearance`, `Appearance { shading, show_back_faces,
  edge_angle }`) and the actions `viewport::CycleShading` and
  `viewport::ToggleBackFaces`; 057 binds the settings to that API.
- **Focus.** An action needs a focused element to reach it, so the viewport
  gets its `FocusHandle` here (`Viewport::new` takes `cx`, `impl Focusable`,
  key context `Viewport`, focus on mouse down). ZSCAD-021 keeps the focus
  ring and the key bindings.
- **Edge threshold without re-uploads.** Feature edges are computed once per
  mesh upload (on the background executor for large meshes), welded by
  position so unwelded STL triangles still find their neighbours, and stored
  sorted by dihedral angle, together with a per-degree count. Any threshold
  from 1° to 180° then draws a prefix of one buffer: changing it never
  re-uploads. Edges under 1° (coplanar triangles) are not stored. Edges a
  caller passes in `MeshData::feature_edges` are drawn at every threshold.
- **Wireframe and edges read the mesh's own buffers** as storage buffers
  (vertex pulling), so wireframe needs no extra geometry. GPUI asks for
  `Limits::downlevel_defaults()`: four storage buffers per stage, 128 MiB
  per binding. A mesh larger than that (about 11 M vertices or triangles)
  falls back to solid shading in those modes, with a warning.
- **Depth pre-pass: not done.** It is optional in the plan, and one draw
  per mesh with early depth testing does not need it at the target sizes.
- **Palette** (`Palette::from_theme`): background `editor_background`,
  model `terminal_ansi_yellow` (OpenSCAD's yellow, in the theme's tone),
  back faces `terminal_ansi_magenta` (OpenSCAD's purple), edges `text` or
  `editor_background`, whichever contrasts more with the model colour. The
  grid colour comes with the grid (ZSCAD-023). `Instance::color` becomes an
  `Option`: `None` takes the palette's model colour.
