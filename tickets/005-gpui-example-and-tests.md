---
id: ZSCAD-005
title: external_texture example, visual tests, benchmark
epic: A, GPUI external textures
repo: gpui
depends_on: [ZSCAD-003, ZSCAD-004]
estimate: 2d
status: todo
---

## Context

GPUI's examples double as documentation and manual tests (`crates/gpui/examples`).
Visual regression tests live in `crates/gpui_visual_tests`.

## Scope

1. `crates/gpui/examples/external_texture.rs`: a window with a scrollable
   list; one row hosts a spinning, depth-tested, MSAA-resolved cube rendered
   with wgpu through `WgpuTextureHost`, with a GPUI tooltip and a popover
   overlapping it. Shows:
   - register once, `replace` on resize,
   - render in the element's paint phase on `host.queue()`,
   - `window.request_animation_frame()` only while animating,
   - placeholder text when `external_texture_host()` is `None` (other
     platforms).
   Example-level `cfg` like `native_view.rs` does for macOS.
2. Visual tests: external texture under a clip, with rounded corners, with
   opacity 0.5, overlapped by a quad drawn later (z-order).
3. Benchmark (`bench-support`): 1, 4, 16 viewports at 1920×1080, report frame
   time with and without external textures. Target: < 0.2 ms GPU cost per
   composited viewport on integrated graphics.

## Acceptance criteria

- `cargo run -p gpui --example external_texture` works on Wayland and X11.
- Visual tests pass and are stable across 3 runs.
- Benchmark numbers recorded in the PR.
