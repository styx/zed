---
id: ZSCAD-023
title: "Overlays: axes, grid, scale, bounding box"
epic: C, generic 3D viewport
repo: zed
depends_on: [ZSCAD-022]
estimate: 3d
status: todo
---

## Scope

- World axes (X red, Y green, Z blue; colours from theme `status.error`,
  `status.success`, `status.info` or similar existing tokens), drawn in 3D.
- Orientation gizmo in a corner, drawn in 3D into the same texture; clicking a
  face/axis triggers the matching standard view action.
- Infinite ground grid on Z=0 with distance fade, major/minor lines adapting to
  zoom (1/10/100 mm steps).
- Scale markers along axes (OpenSCAD "Show scale markers"), labels rendered by
  GPUI as text elements positioned by projecting 3D points (crisp text, theme
  font), not by rasterising text into the 3D texture.
- Scene bounding box with dimensions label (toggle).
- Each overlay toggleable via action and setting.

## Design note

GPUI text over the external texture is possible because the texture is a
normal scene primitive: draw the viewport, then absolutely positioned
`div`s with labels. Provide `Viewport::project(point) -> Option<Point<Pixels>>`
for this.

## Acceptance criteria

- Labels stay attached to their 3D positions while orbiting (no lag frame).
- Toggling overlays does not trigger mesh re-uploads.
