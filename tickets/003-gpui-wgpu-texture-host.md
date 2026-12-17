---
id: ZSCAD-003
title: "gpui_renderer_wgpu: texture host and draw pass"
epic: A, GPUI external textures
repo: gpui
depends_on: [ZSCAD-002]
estimate: 5d
status: todo
---

## Context

On Linux, X11 and Wayland windows each own a `WgpuRenderer`
(`gpui_platform_linux/src/linux/{x11,wayland}/window.rs`) created from a shared
`WgpuContext` (`instance`, `adapter`, `Arc<Device>`, `Arc<Queue>`). wgpu 31.
Elements that render with the same device and queue need no copies and no
cross-API synchronisation: wgpu orders submissions on one queue.

## Scope

### `WgpuTextureHost` (public, in `gpui_renderer_wgpu`)

```rust
pub struct WgpuTextureHost { /* Arc<Device>, Arc<Queue>, registry, generation */ }

impl WgpuTextureHost {
    pub fn device(&self) -> &Arc<wgpu::Device>;
    pub fn queue(&self) -> &Arc<wgpu::Queue>;
    pub fn adapter_info(&self) -> wgpu::AdapterInfo;
    /// Texture formats the renderer can sample with its external texture
    /// pipeline. Rgba8Unorm and Bgra8Unorm at least; Rgba16Float if supported.
    pub fn supported_formats(&self) -> &[wgpu::TextureFormat];
    /// Registers a view; the returned guard unregisters on drop.
    pub fn register(&self, view: wgpu::TextureView) -> ExternalTextureRegistration;
}

pub struct ExternalTextureRegistration { /* id, Weak<registry> */ }
impl ExternalTextureRegistration {
    pub fn id(&self) -> ExternalTextureId;
    /// Swaps the view behind the id (resize, buffer rotation) without
    /// changing the id painted by elements.
    pub fn replace(&self, view: wgpu::TextureView);
}
```

- The registry is shared by all windows that share the `WgpuContext`, so a
  viewport can move between windows without re-registering.
- `PlatformWindow::external_texture_host` returns it for X11 and Wayland
  windows (one-line implementations in `gpui_platform_linux`).

### Draw pass

- New pipeline `external_textures` in `shaders.wgsl`: an instanced quad
  sampling a `texture_2d<f32>` with clipping and rounded corners reusing the
  existing `content_mask`/corner SDF helpers from the polychrome sprite path.
  Also add it to `shaders_webgl.wgsl`, or disable it there with a clear log if
  the webgl path cannot bind it.
- Per-texture bind groups cached by `(ExternalTextureId, view generation)`.
- `PrimitiveBatch::ExternalTextures { texture, range }` in `draw`: look up the
  view; missing → skip, log once.
- Sample with the external texture's own format, convert to the surface's
  output colour space exactly like `PolychromeSprite` does (check
  `SurfaceFormats` for sRGB vs linear views so colours match the rest of the UI).

### Device features

- Add an opt-in to `WgpuContext` creation to request extra optional features
  when the adapter supports them (`DEPTH32FLOAT_STENCIL8`,
  `TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES` for MSAA on more formats,
  `TIMESTAMP_QUERY` for profiling). Never require them: fall back silently and
  expose what was granted via `device().features()`.
- Expose `device_generation()`; bump it when `device_lost` is observed and the
  context is recreated. Registry entries from an old generation are dropped.

## Touches existing code

- `wgpu_renderer.rs`: new pipeline, one batch arm, bind group cache.
- `wgpu_context.rs`: optional feature request, generation accessor.
- `gpui_platform_linux` x11/wayland `window.rs`: `external_texture_host`.

## Acceptance criteria

- A texture rendered by user code on `host.queue()` before the frame is drawn
  shows in the same frame (no one-frame lag).
- Clipping by scroll containers, rounded corners and opacity match a quad of
  the same bounds pixel-for-pixel (visual test in ZSCAD-005).
- Resizing (`replace`) every frame for 10 s causes no validation errors and no
  growth in bind group cache size.
- Dropping a registration while it is painted in the current scene does not
  crash or produce wgpu validation errors.
- Runs with `WGPU_VALIDATION=1` clean on Intel, AMD and NVIDIA Vulkan drivers
  (whichever available; note results in PR).

## Tests

- Unit tests for the registry (register, replace, drop, generation bump).
- Headless renderer test drawing a solid-colour external texture and reading
  back pixels (uses the existing headless renderer support).

## Out of scope

- Metal and D3D11 (ZSCAD-004 stubs, ZSCAD-090 real work).
