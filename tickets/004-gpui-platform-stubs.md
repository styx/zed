---
id: ZSCAD-004
title: Metal, D3D11, web and headless stubs
epic: A, GPUI external textures
repo: gpui
depends_on: [ZSCAD-002]
estimate: 1d
status: todo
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

## Out of scope

- Real implementations (ZSCAD-090).
