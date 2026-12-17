---
id: ZSCAD-022
title: "Mesh rendering: shading, MSAA, edges, colours"
epic: C, generic 3D viewport
repo: zed
depends_on: [ZSCAD-020]
estimate: 6d
status: todo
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
