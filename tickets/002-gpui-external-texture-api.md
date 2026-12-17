---
id: ZSCAD-002
title: Backend-agnostic external texture API in gpui
epic: A, GPUI external textures
repo: gpui
depends_on: [ZSCAD-001]
estimate: 3d
status: done
---

## Context

An element must be able to show a GPU texture that it renders itself (a 3D
viewport, video, a canvas) without copying pixels through the CPU.

What exists today (`crates/gpui/src/scene.rs`, `window.rs`):

- `Primitive::Surface(PaintSurface)` is macOS/iOS only. Its payload is a
  `CVPixelBuffer`, and `Window::paint_surface` is behind `cfg(macos|ios)`.
  `gpui_renderer_wgpu` ignores it (`PrimitiveBatch::Surfaces(_) => {}`).
- `Primitive::NativeView` composites platform child views (AppKit only).
- `ImageSource::Render(Arc<RenderImage>)` goes through the CPU and the sprite
  atlas; uploading every frame is too slow for interactive 3D.

`gpui` itself does not depend on wgpu, Metal or D3D11, so the API must be
backend-agnostic, with the backend-specific half living in the renderer crates.

## Scope

Add a new primitive kind and a way to reach the renderer's interop object.
Leave `PaintSurface` and its macOS path untouched.

### Public API (gpui)

```rust
/// Identifies a texture registered with a window's renderer by its owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ExternalTextureId(NonZeroU64);

/// The renderer-specific object through which elements create and register
/// external textures. Downcast it to the backend type, e.g.
/// `gpui_renderer_wgpu::WgpuTextureHost`.
pub trait ExternalTextureHost: Send + Sync + 'static {
    fn as_any(&self) -> &dyn Any;
    /// Changes whenever the GPU device is recreated, so owners know to
    /// rebuild their resources.
    fn device_generation(&self) -> u64;
}

impl Window {
    /// `None` on platforms whose renderer does not support external
    /// textures yet.
    pub fn external_texture_host(&self) -> Option<Arc<dyn ExternalTextureHost>>;

    /// Paints a registered texture into `bounds`. Paint phase only.
    pub fn paint_external_texture(
        &mut self,
        bounds: Bounds<Pixels>,
        texture: ExternalTextureId,
        options: ExternalTextureOptions,
    );
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ExternalTextureOptions {
    pub corner_radii: Corners<Pixels>,
    pub opacity: f32,           // default 1.0, see Default impl
    pub sampling: TextureSampling, // Linear (default) | Nearest
}
```

### Internals

- `PrimitiveKind::ExternalTexture`, `Primitive::ExternalTexture(PaintExternalTexture)`
  with `order`, `bounds: Bounds<ScaledPixels>`, `content_mask`, `texture`,
  `corner_radii`, `opacity`, `sampling`.
- `PrimitiveBatch::ExternalTextures { texture: ExternalTextureId, range }`:
  consecutive primitives sharing a texture are batched; order with all other
  primitives must be preserved exactly like sprites.
- `PlatformWindow::external_texture_host(&self) -> Option<Arc<dyn ExternalTextureHost>>`
  with a default implementation returning `None`, so platforms that do nothing
  still compile (ZSCAD-004).
- `paint_external_texture` follows the pattern of `paint_surface`:
  `invalidator.debug_assert_paint()`, `snap_bounds`, `snapped_content_mask`.
- Re-export the new types from `gpui.rs` next to `PaintSurface`.

### Lifetime rules (document in rustdoc)

- Registration and unregistration happen through the backend host (ZSCAD-003);
  `gpui` only carries ids.
- Painting an id that is no longer registered must not crash: the renderer
  skips it and logs once at `debug`.
- The texture is sampled as premultiplied-alpha RGBA.

## Touches existing code

- `scene.rs`: new variants and batching arm (about 60 lines).
- `window.rs`: two methods.
- `platform.rs`: one trait method with a default body.
- Exhaustive `match`es over `PrimitiveBatch` in the renderer crates get a new
  arm (empty in stubs).

## Acceptance criteria

- `gpui` builds on all targets with no new dependencies.
- Scene unit tests: ordering of `ExternalTexture` relative to quads, sprites
  and paths is preserved; adjacent primitives with the same id form one batch;
  different ids form separate batches.
- Rustdoc on every public item, with a short example in the
  `ExternalTextureHost` docs.

## Implementation notes

Where the code differs from the plan above, and why:

- The public types (`ExternalTextureId`, `ExternalTextureHost`,
  `ExternalTextureOptions`, `TextureSampling`) live in a new module,
  `crates/gpui/src/external_texture.rs`, so `scene.rs` only gains
  `PaintExternalTexture` and the batching arm.
- `ExternalTextureId` has `new(NonZeroU64)` and `get()`, so the backend host
  (ZSCAD-003) can mint ids in its own crate.
- `ExternalTextureOptions` implements `Default` by hand (opacity 1.0) instead
  of deriving it, and also derives `PartialEq`.
- Draw order: `PrimitiveKind::ExternalTexture` sits between
  `PolychromeSprite` and `Surface`, and shares a draw order with overlapping
  primitives of its own kind or lower, as `Surface` does. Within one draw
  order, external textures are sorted by order alone, not by texture id like
  sprites. Overlapping textures can share a draw order, so sorting them by id
  would draw them out of paint order. A batch is a run of consecutive textures
  with the same id.
- `Window::paint_external_texture` scales the corner radii, clamps them to the
  snapped bounds, and multiplies the opacity by the element opacity, the way
  `paint_image` does.
- The empty `PrimitiveBatch::ExternalTextures` arms in `gpui_renderer_wgpu`,
  `gpui_renderer_metal` and `gpui_renderer_d3d11` landed here, because `gpui`
  doesn't build its tests without them. That leaves ZSCAD-004 with the web
  and headless decisions only.
- Release note: `release_notes/added/external-texture-api.md`.

## Status

Done. Its last open criterion, building on all targets, was met with
ZSCAD-004: `cargo check` of gpui and every renderer crate passes on Linux,
`aarch64-apple-darwin`, `x86_64-pc-windows-msvc` and
`wasm32-unknown-unknown`. Nothing was linked for macOS or Windows.

## Out of scope

- Any backend implementation (ZSCAD-003, ZSCAD-004).
- Replacing `PaintSurface` on macOS (possible later, see ZSCAD-090).
