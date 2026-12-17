---
id: ZSCAD-003
title: "gpui_renderer_wgpu: texture host and draw pass"
epic: A, GPUI external textures
repo: gpui
depends_on: [ZSCAD-002]
estimate: 5d
status: review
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

## Implementation notes

Checked against GPUI at `e4d4a78e` (wgpu 31.0.1) before coding. Where the code
differs from the plan above, and why:

- `register` and `replace` take a `&wgpu::Texture`, not a `wgpu::TextureView`.
  In wgpu 31 a view does not expose its format, and the renderer needs the
  format to validate the texture and to pick its colour handling. The host
  creates the default view itself.
- Both return `Result<_, UnsupportedExternalTexture>`: the texture must be 2D,
  one layer, single-sampled, have `TEXTURE_BINDING` usage, and use one of
  `supported_formats()`. A bad texture is rejected where it comes in, not
  found out at draw time.
- Colour rule, decided by the format: `Rgba8Unorm`/`Bgra8Unorm` hold
  sRGB-encoded colours, like the rest of GPUI, and are sampled as they are.
  The `*Srgb` formats and `Rgba16Float` hold linear colours and are encoded to
  sRGB in the shader. All are premultiplied, as `ExternalTextureHost` says.
- One host per `WgpuContext`, so per device. All windows that share the
  context share the host and its registry. Device recovery creates a new
  context and therefore a new host with a new `device_generation()`, so
  entries from the old generation are dropped with the old host. Generations
  and ids come from process-wide counters: an id from an old host can never
  name a texture of a new one. The generation lives only on the host
  (`WgpuContext::texture_host()`), not on the context too.
- `TextureSampling` is per primitive, but a batch is a run of one texture id.
  The bind group holds a linear and a nearest sampler, and the shader picks
  one per instance, so bind groups are cached by `(id, revision)` alone.
- Optional device features: `WgpuContext::request_optional_features(features)`
  is process-wide and applies to every device created afterwards, including
  after recovery. Call it before the first window opens. Only what the adapter
  supports is requested.
- wgpu 31 cannot tell which device a texture belongs to. Textures must come
  from `host.device()`; this is documented, not checked.
- The sprite draw call became `draw_textured_instances`, shared by sprites
  and external textures. The bind group cache keeps only the ids the current
  scene paints, so its size is bounded by what is on screen.
- `WgpuHeadlessRenderer::external_texture_host()` exists so that the renderer
  tests (and ZSCAD-005) can register textures. Whether headless *windows* hand
  out a host is ZSCAD-004's decision.
- Validation: GPUI creates instances with `InstanceFlags::default()`, which in
  debug builds is `InstanceFlags::debugging()`, and it does not read
  `WGPU_VALIDATION`. The headless tests run validated, and the headless
  renderer turns any uncaptured wgpu error into a test failure.
- On wasm, wgpu types are not `Send + Sync`, so `WgpuTextureHost` does not
  implement `ExternalTextureHost` there. The draw pass and the WebGL decoder
  are built for every target; whether web windows hand out a host is
  ZSCAD-004's decision.

## Status

Implemented in GPUI `24efc3ca` on `external-texture`. Still in `review`,
not `done`, because one criterion is open:

- Done with ZSCAD-005 (GPUI `bff0efd1`): `replace` every frame in a real
  window. `cargo run -p gpui --example external_texture --
  --resize-every-frame` ran 12 s on Wayland and 12 s on X11 (XWayland), as
  a debug build with validation on, and logged no GPU errors.
- Open: validation on more than one driver. Only NVIDIA (RTX 5070 Ti,
  Vulkan, driver 620.85.02) is available; no Intel or AMD. Mesa's software
  Vulkan driver (lavapipe, `vulkan-swrast`) is not installed either.

The pixel comparison with a quad already passes headless, ahead of the
ZSCAD-005 visual test. macOS and Windows were not built (no targets).

## Out of scope

- Metal and D3D11 (ZSCAD-004 stubs, ZSCAD-090 real work).
