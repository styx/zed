---
id: ZSCAD-020
title: "gpu_viewport crate: element, frame loop, resize"
epic: C, generic 3D viewport
repo: zed
depends_on: [ZSCAD-003, ZSCAD-010]
estimate: 5d
status: todo
---

## Context

All 3D consumers (mesh viewer, OpenSCAD, later others such as CadQuery or
build123d) need the same thing: a GPUI element backed by a wgpu render target
that redraws only when needed. This crate knows nothing about OpenSCAD.

## Scope

Crate `plugins/gpu_viewport` (`[lib] path = "src/gpu_viewport.rs"`), depending
on `gpui`, `gpui_renderer_wgpu` (Linux only), `ui`, `theme`, `settings`,
`wgpu`, `glam`.

### Types

```rust
/// State of one viewport. Owned by the embedding view.
pub struct Viewport { scene: Scene, camera: Camera, targets: Option<RenderTargets>, … }

/// GPU-side scene content. Meshes are uploaded once, referenced by handle.
pub struct Scene { … }
pub struct MeshHandle(…);
impl Scene {
    pub fn insert_mesh(&mut self, mesh: MeshData) -> MeshHandle;
    pub fn update_mesh(&mut self, handle: MeshHandle, mesh: MeshData);
    pub fn remove_mesh(&mut self, handle: MeshHandle);
    pub fn set_instance(&mut self, handle: MeshHandle, instance: Instance); // transform, colour, flags
}

pub struct MeshData {
    pub positions: Vec<[f32; 3]>,
    pub normals: Option<Vec<[f32; 3]>>,
    pub colors: Option<Vec<[f32; 4]>>,
    pub indices: Vec<u32>,
    pub feature_edges: Option<Vec<[u32; 2]>>,
    /// Caller-defined id per triangle, returned by picking (ZSCAD-024).
    pub triangle_ids: Option<Vec<u32>>,
}

/// The element. `viewport(entity)` like `img(...)`.
pub fn viewport(state: Entity<Viewport>) -> ViewportElement;
```

### Rendering flow

1. `prepaint`: compute device-pixel size from bounds and scale factor; if it
   changed, (re)create colour/depth/MSAA targets and `registration.replace(view)`.
2. `paint`: if the viewport is dirty (scene changed, camera moved, theme
   changed, resized), encode and submit the 3D pass on `host.queue()`, then
   `window.paint_external_texture(bounds, id, …)`. If not dirty, only paint
   the existing texture (no GPU work).
3. While the camera animates (inertia, transitions), call
   `window.request_animation_frame()`; otherwise idle at 0% GPU.

- Mesh uploads go through `queue.write_buffer`; large meshes (> 16 MB) are
  uploaded from a background task through a staging buffer so the UI thread
  never stalls; the viewport shows the previous scene until done.
- Device loss: on `device_generation()` change, drop all GPU resources and
  re-upload from retained CPU-side `MeshData` (retention configurable; default
  on).

### Unsupported platforms

`ViewportElement` renders a centred, theme-styled label "3D viewport isn't
supported on this platform yet" when `external_texture_host()` is `None` or not
a `WgpuTextureHost`. All wgpu code is behind
`cfg(any(target_os = "linux", target_os = "freebsd"))`; the crate compiles
everywhere.

## Acceptance criteria

- Example binary `cargo run -p gpu_viewport --example viewport` shows a mesh
  in a resizable window.
- Idle viewport: no GPU submissions per frame (verify with a counter in debug
  builds).
- Resize storms (dragging a split) never show a stretched or black frame for
  more than one frame.
- Builds for macOS/Windows/wasm targets (`cargo check --target …`).

## Tests

- Unit tests: dirty tracking, target resize logic, scene handle lifecycle.
- GPU smoke test (Linux, `#[ignore]` unless a GPU is present): render a known
  triangle and read back the centre pixel.
