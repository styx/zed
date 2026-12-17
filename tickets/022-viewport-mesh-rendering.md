---
id: ZSCAD-022
title: "Mesh rendering: shading, MSAA, edges, colours"
epic: C, generic 3D viewport
repo: zed
depends_on: [ZSCAD-020]
estimate: 6d
status: review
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
- **Rendering** (`wgpu_backend/renderer.rs`, shaders `viewport.wgsl` and
  `composite.wgsl`): 4× MSAA when every target format (`Rgba8UnormSrgb`,
  `Depth32Float`, `Rgba16Float`, `R8Unorm`) guarantees it, else 1×. The
  opaque pass resolves into the registered texture. Surfaces use one of
  four vertex layouts (with or without colours and normals); flat normals
  come from screen-space derivatives. Lights are fixed in view space.
- **Routing per mesh** (`Route::of`): x-ray sends everything through OIT;
  wireframe draws wires; otherwise a see-through mesh (instance alpha or
  any vertex alpha under 1) goes through OIT and the rest is solid, plus
  edges in `SolidWithEdges`. OIT targets are made the first time a frame
  needs them. X-ray draws surfaces at 30 % opacity, without back-face
  colour.
- **Edges and wires.** Edge quads are 1.25 logical pixels wide and pulled
  towards the eye by two pixels' worth of distance, which is scale
  invariant: the 0.1 mm and 1 m cube render the same. Wireframe is
  see-through (no hidden-line removal) and antialiased by writing a
  sample mask, so it needs neither blending nor sorting.
- **Welding is exact.** Feature edges match vertices by identical
  position. Meshes whose seams differ in the last float bit (a UV sphere
  generated with `sin(TAU)`) show those seams as edges. Real STL and
  indexed formats repeat positions exactly.
- **Culling**: `camera::Frustum` (Gribb–Hartmann planes for depth 0..1)
  against each mesh's world box (`SceneMesh::world_bounds`).
- `MeshData::gpu_size` now counts normals and an upper bound on feature
  edges (one per index, or the caller's list), so a mesh of about 600 k
  triangles and up uploads on the background executor, where the edge
  extraction also runs.
- `Viewport::new(scene, camera, cx)`; `appearance()`, `set_appearance`,
  `cycle_shading`, `toggle_back_faces`; `KEY_CONTEXT = "Viewport"`.

## Status

- Tests (48, plus one ignored measurement): feature edges (cube, unwelded
  cube, folds below and above the angle, open and non-manifold edges,
  degenerate triangles, sorted prefixes, given edges); edge angle range;
  shading cycle; palette tokens and edge contrast; frustum culling; routes;
  base colours; uniform sizes; on the GPU: lit triangle, antialiased
  sides, back faces on and off, palette and vertex colours, wireframe
  without fill, alpha and x-ray mixing layers, edges at 30° but not 120°
  drawn over their faces, culling, appearance changes without re-uploads,
  actions reaching the viewport only after a click focuses it.
- Reference images: `test_data/reference/<model>_<mode>.png`, 160×120,
  for cube, sphere, thin wall, coplanar faces (each face split into 32
  coplanar triangles) and a 1 M triangle scan, in all four modes; checked
  by eye. Compared with a tolerance (channel off by more than 24 on at most
  0.5 % of pixels). `UPDATE_REFERENCE_IMAGES=1` rewrites them.
- Performance (`cargo test --release -p gpu_viewport --lib -- --ignored
  --nocapture frame_times`), 5 005 448 triangles at 2560×1440 on the
  RTX 5070 Ti: solid 0.63 ms, solid + edges 0.60 ms, wireframe 1.26 ms,
  x-ray 0.98 ms per frame (submit to finished). Upload with edge extraction
  0.90 s, off the UI thread. **Not measured on a mid-range iGPU**: none is
  available here, so the ticket's 60 fps iGPU target is unverified.
- Quality tools: every function under CRAP 10, no duplication at rank
  0.8 or above, mutation score 310/310 covered sites killed (the two
  survivors were a vertex alpha of exactly 1 counting as see-through, now
  pinned by `opaque_vertex_colours_hide_what_is_behind`, and the reference
  images' tolerance, now `within_tolerance` with its own test).
- **Why `review`, not `done`:** the iGPU half of the performance target
  needs a machine with a mid-range iGPU. Everything else is met.
