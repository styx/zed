---
id: ZSCAD-004
title: Metal, D3D11, web and headless stubs
epic: A, GPUI external textures
repo: gpui
depends_on: [ZSCAD-002]
estimate: 1d
status: done
---

## Context

First iteration is Linux only, but GPUI must keep building and behaving on
every platform it supports, and callers need one clear signal that the
feature is unavailable.

## Scope

- `gpui_renderer_metal`, `gpui_renderer_d3d11`: the empty
  `PrimitiveBatch::ExternalTextures` arm already landed with ZSCAD-002 (gpui's
  tests don't build without it). The platform windows keep the default
  `external_texture_host() -> None`.
- Add `// Not yet supported: see ZSCAD-090` style comments only where the
  reason is not obvious; otherwise rely on the trait default.
- Web (`gpui_platform_web`, wgpu/webgl): decide and document: either it works
  through ZSCAD-003 unchanged, or returns `None` until tested. Default: return
  `None` and note it.
- Test/headless platform (`test-support`): return `None` unless a test
  explicitly installs a fake host, so view code can unit-test both paths.
- Add a `GpuSpecs`-like capability flag, or rely only on
  `external_texture_host().is_some()`. Prefer the latter (one source of truth).

## Acceptance criteria

- `cargo check` for `gpui` and all renderer crates on
  `x86_64-unknown-linux-gnu`, `aarch64-apple-darwin`, `x86_64-pc-windows-msvc`,
  `wasm32-unknown-unknown` (CI matrix or `cargo check --target`).
- No `todo!()`/`unimplemented!()`/`panic!()` introduced.

## Implementation notes

Checked against GPUI at `24efc3ca` before coding. Where the code differs from
the plan above, and why:

- Metal and D3D11 needed no code: their draw loops already have the empty
  `ExternalTextures` arm, and their windows keep the trait default `None`.
  No comments were added there; the default is the obvious reason.
- Web returns `None` through the trait default. It cannot do otherwise yet:
  wgpu types are not `Send + Sync` on wasm, so `WgpuTextureHost` does not
  implement `ExternalTextureHost` there (ZSCAD-003). One comment in
  `gpui_platform_web/src/window.rs` says so.
- Headless differs from the plan. Test windows (`TestWindow`) can own a real
  headless renderer (the visual tests and benchmarks use one), and ZSCAD-005's
  visual tests must paint external textures through such a window. So
  `PlatformHeadlessRenderer` gained `external_texture_host()`, defaulting to
  `None`; `WgpuHeadlessRenderer` returns its `WgpuTextureHost`, Metal and
  D3D11 keep the default. A test window returns, in order: a host the test
  installed, its headless renderer's host, `None`. Plain `TestAppContext`
  windows have no renderer, so they return `None` unless a test installs a
  host.
- Installing a host: `TestAppContext::set_window_external_texture_host(window,
  Option<Arc<dyn ExternalTextureHost>>)` and
  `VisualTestContext::set_external_texture_host(host)`. `None` restores the
  renderer's host. GPUI ships no fake host type: the trait has two methods,
  and a view's tests know best what their fake should downcast to.
- No capability flag: `external_texture_host().is_some()` is the one signal.

## Status

Done in GPUI `8152054e` on `external-texture`. `cargo check --locked` passes
for gpui, gpui_renderer_wgpu, gpui_renderer_metal, gpui_renderer_d3d11 and
the platform crates on `aarch64-apple-darwin` and `x86_64-pc-windows-msvc`,
for gpui, gpui_renderer_wgpu and gpui_platform_web on
`wasm32-unknown-unknown`, and for the whole workspace on Linux (clippy, all
targets, all features). A whole-workspace check for macOS and Windows fails
on this machine only because `gpui_bench_metrics` pulls in criterion's
`alloca`, whose build script needs a C cross-compiler. GPUI's CI runs those
on native runners. Nothing was linked for macOS or Windows (no SDKs here).

## Out of scope

- Real implementations (ZSCAD-090).
