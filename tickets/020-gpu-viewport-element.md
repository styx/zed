---
id: ZSCAD-020
title: "gpu_viewport crate: element, frame loop, resize"
epic: C, generic 3D viewport
repo: zed
depends_on: [ZSCAD-003, ZSCAD-010]
estimate: 5d
status: done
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

## Touches existing code

- Root `Cargo.toml`: workspace member `plugins/gpu_viewport`; workspace
  dependencies `gpui_renderer_wgpu` (upstream rev, like the other GPUI
  crates), `glam = "0.30"` and `bytemuck = "1.24"`; one more line in the
  GPUI `[patch]` section, plus its comment's list of crate folders.
  `script/check-gpui-patch` passes.
- No `gpu_viewport = { path = … }` workspace dependency yet: Cargo warns
  about unused ones. ZSCAD-030 adds it with the first user.

## Implementation notes

Checked against Zed `3052003699` and GPUI `bff0efd1` before coding. Where
the code differs from the plan above, and why:

- Dependencies: `bytemuck`, `glam`, `gpui`, `log`, `thiserror`, `ui`; on
  Linux and FreeBSD also `anyhow`, `gpui_renderer_wgpu` and `util`. wgpu
  comes from `gpui_renderer_wgpu::wgpu`, so it can't drift from GPUI's.
  No `theme` or `settings` dependency: the theme is reached through
  `ui::ActiveTheme`, and nothing has settings yet.
- Scene API: meshes are checked where they come in, so `insert_mesh` and
  `update_mesh` return `Result` (`InvalidMesh`: partial triangles,
  out-of-range indices, attribute lengths, NaN positions). `set_instance`
  returns `SceneError::UnknownMesh` for a stale handle. `remove_mesh` is
  idempotent and returns whether the mesh was there. Handles are never
  reused. `Instance` is `transform`, linear `color` and `visible`; more
  flags come with the tickets that need them. `Scene::bounds()` and `Aabb`
  feed `Camera::framing`.
- `Viewport::new(scene, camera)`, `scene()`, `update_scene(cx, |scene| …)`
  (notifies), `camera()`, `set_camera(camera, cx)` (notifies only on a
  change), `gpu_submissions()`. The counter is on in every build, not only
  debug builds: a `u64` costs nothing, and tests read it.
- Dirty tracking is one comparison: a frame renders only when its key
  (device size, linear background, camera, scene revision, landed
  background uploads) differs from the last rendered one. Every visible
  scene change bumps the scene's revision. The background is the theme's
  `editor_background`, so a theme change re-renders. ZSCAD-022 replaces it
  with its palette.
- Targets are resized and the texture registered or `replace`d in `paint`,
  not `prepaint`, right before rendering, so resizing, registering and
  rendering happen in one place. The new texture shows in the frame that
  resized.
- Uploads: every mesh is copied into buffers created with
  `mapped_at_creation`, not `queue.write_buffer`. One code path then serves
  both cases: inline for meshes up to 16 MiB, on the background executor
  above that. A pending upload keeps the previous geometry on screen. An
  upload whose mesh was changed or removed meanwhile is dropped. The GPU
  copy holds positions, colours and indices; normals, feature edges and
  triangle ids stay on the CPU until ZSCAD-022 and ZSCAD-024 use them.
- Retention is `Scene::set_retain_mesh_data` (default on). With it off, the
  scene drops a mesh's data once the GPU has it, and a lost device leaves
  that mesh empty until the caller updates it.
- Rendering is the minimum to show a mesh: one sample, Depth32Float,
  `Rgba8UnormSrgb` target, flat shading from screen-space derivatives lit
  from the eye, two pipelines (with and without vertex colours). MSAA,
  shading modes, edges and back faces are ZSCAD-022.
- Nothing animates yet, so nothing calls `request_animation_frame`.
  ZSCAD-021 adds that for camera transitions.
- `Camera` is a minimal Z-up orbit camera (`target`, `distance`, `yaw`,
  `pitch`, `vertical_fov`, `eye`, `clip_from_world`, `framing`). ZSCAD-021
  replaces it.
- The unsupported message also shows when the host can't composite
  `Rgba8UnormSrgb`. The element paints its style's background and border,
  and clips the scene to the style's corner radii.
- macOS, Windows and wasm share one stub `Backend` that never renders, so
  the element code has no per-platform branches.
- GPU tests skip, with a note on stderr, when no GPU adapter exists, instead
  of `#[ignore]`: they run wherever they can. Each runs inside a wgpu
  validation error scope and fails on any validation error. They use the
  headless renderer's host (`gpui_renderer_wgpu` with `headless-renderer`,
  a dev-dependency) in a `VisualTestContext` window. The headless device is
  shared and can't be lost on demand, so the device-loss tests set the
  renderer's generation to a stale value.

## Status

- Tests (23): scene handle lifecycle, revision bumps, mesh checks, bounds,
  retention; camera framing; device-pixel rounding; background colour
  conversion; the unsupported message. On the GPU: known-triangle readback
  (centre and corner pixels), idle redraws submit nothing, which changes
  render again, resize matches the new size in the same frame, background
  upload keeps the old geometry and then shows the new one, stale uploads
  dropped, device change re-uploads retained meshes, and without retention
  leaves the viewport empty.
- Example: `cargo run -p gpu_viewport --example viewport` on Wayland
  (Hyprland). It shows a coloured torus, resizes with the window and a
  draggable divider, and sits at 0% CPU when idle. During a drag storm the
  user saw no stretched or black frames.
- `cargo check -p gpu_viewport --lib` passes for `aarch64-apple-darwin`,
  `x86_64-pc-windows-msvc` and `wasm32-unknown-unknown`, with no warnings.
- Not checked on X11 for this ticket. ZSCAD-003 covered the texture host
  there.
