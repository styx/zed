---
id: ZSCAD-090
title: macOS and Windows backends
epic: G, later
repo: gpui, zed
depends_on: [ZSCAD-005]
estimate: 2-3w
status: todo
---

## Context

First iteration stubs these platforms (ZSCAD-004). This ticket records the
intended design so the Linux work does not paint us into a corner.

## Design

The 3D viewport always renders with wgpu. Only the hand-over to GPUI's
platform renderer differs.

- **macOS (Metal renderer):** wgpu on its Metal backend renders into an
  `IOSurface`-backed `MTLTexture` (create the IOSurface, wrap it with
  `wgpu::hal` `texture_from_raw`). Two options for presentation:
  1. reuse GPUI's existing `PaintSurface` (`CVPixelBuffer` from the IOSurface):
     zero changes to the Metal renderer, already production code,
  2. implement `ExternalTextureHost` in `gpui_renderer_metal` with
     `MTLTexture` registration for parity with Linux.
  Prefer 2 if `wgpu::Device` can be created from GPUI's `MTLDevice`
  (`wgpu::hal::metal::Device` from raw) so both share one device; otherwise 1.
- **Windows (D3D11 renderer):** wgpu on DX12 renders into a texture created
  with `D3D12_HEAP_FLAG_SHARED`; open it in D3D11 with
  `ID3D11Device1::OpenSharedResource1`; synchronise with a shared
  `ID3D11Fence`/`ID3D12Fence` pair (or keyed mutex). Implement
  `ExternalTextureHost` in `gpui_renderer_d3d11` accordingly.
- **OpenSCAD engine:** build of `OpenSCADLibInternal` on macOS (Homebrew deps)
  and Windows (MSYS2/vcpkg); `openscad_sys/build.rs` gains those paths.
- **3D mouse:** 3DxWare SDKs on macOS/Windows.

## Acceptance criteria (for when this is picked up)

- `external_texture` GPUI example and visual tests pass on both platforms.
- No changes required in `gpu_viewport`/`openscad_preview` beyond removing
  `cfg` gates.
