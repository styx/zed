---
id: ZSCAD-024
title: GPU picking and measurement
epic: C, generic 3D viewport
repo: zed
depends_on: [ZSCAD-022]
estimate: 4d
status: todo
---

## Scope

- ID pass: render `(mesh handle, triangle id)` into an `Rg32Uint` target plus
  depth, only on demand (hover with delay, click), at the cursor's pixel
  neighbourhood (scissor 1×1 or 5×5 for snapping).
- Async readback with `map_async`; results delivered through a GPUI task, never
  blocking the UI thread. Coalesce: if a newer request arrives, drop the older
  result.
- API:
  ```rust
  pub struct PickHit { pub mesh: MeshHandle, pub triangle_id: u32, pub position: Vec3, pub normal: Vec3 }
  impl Viewport { pub fn pick(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) -> Task<Option<PickHit>>; }
  ```
  Plus event `ViewportEvent::Picked(PickHit)` for click.
- Highlight: `Scene::set_highlight(handle, triangle_ids)` draws an outline or
  tint for a set of triangle ids (was for ZSCAD-055, now archived).
- Measurement tool (action `viewport::Measure`): point-to-point distance,
  edge length, angle between faces, snapping to vertices/edges; result shown in
  a GPUI overlay; `escape` cancels.

## Acceptance criteria

- Picking latency < 1 frame + readback (< 20 ms on iGPU).
- Snapping to vertices works within 6 px.
- Unit tests for ID packing and measurement maths.
