---
id: ZSCAD-060
title: Image-based CSG preview (OpenCSG port)
epic: G, later
repo: zed
depends_on: [ZSCAD-022, ZSCAD-042]
estimate: 4-8w
status: todo
---

## Context

OpenSCAD's F5 preview does not compute boolean results: it renders CSG
products directly on the GPU with OpenCSG (Goldfeather / SCS algorithms using
depth and stencil). That is why preview is instant on models where a full
render takes minutes, and why `%`/`#` modifiers show subtracted parts. Manifold
makes full evaluation fast in most cases, so this is an optimisation and a
fidelity feature, not a prerequisite.

## Scope (to be refined after a spike)

- Engine: expose the CSG product list that OpenSCAD's `CSGTreeEvaluator`
  produces (`CSGProducts`: per product, intersected and subtracted primitives
  with transforms and colours/highlight flags) instead of meshing the result.
- Viewport: wgpu implementation of SCS (convex-friendly) and Goldfeather
  (general, layered depth peeling) with `Depth32FloatStencil8` (requested in
  ZSCAD-003 when available, fallback to depth peeling without stencil).
- Highlight (`#`) and background (`%`) modifier rendering identical to
  OpenSCAD.
- Mode switch: automatic (CSG preview while editing, Manifold result when idle
  for N seconds), manual override.

## Spike exit criteria

- Port of Goldfeather for 2-level CSG tree renders `difference(){cube; sphere;}`
  correctly in the viewport; frame time measured for 1 k primitives.
