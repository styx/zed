---
id: ZSCAD-005
title: external_texture example, visual tests, benchmark
epic: A, GPUI external textures
repo: gpui
depends_on: [ZSCAD-003, ZSCAD-004]
estimate: 2d
status: done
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

## Implementation notes

Checked against GPUI at `8152054e` before coding. Where the code differs from
the plan above, and why:

- Example (`crates/gpui/examples/external_texture.rs`). The cube's vertices
  come from `vertex_index` in WGSL, so the example needs no vertex-buffer
  crate. `gpui_renderer_wgpu` (which re-exports `wgpu`) is a Linux and
  FreeBSD dev-dependency of `gpui`. The cube is resolved into an
  `Rgba8UnormSrgb` texture cleared transparent, so the row shows through
  around it. The popover button sits in the viewport's corner, like a 3D
  viewport's view menu, so the popover really overlaps the texture.
- The example rebuilds its GPU resources when `device_generation()`
  changes. It logs with `env_logger` (GPUI reports GPU errors in a window
  only through `log::error!`), and `--resize-every-frame` resizes the
  viewport every frame, which replaces its texture every frame. That flag
  is how ZSCAD-003's 10 s check was run.
- Only the wgpu module is behind `cfg`; the window runs everywhere and shows
  the placeholder where `external_texture_host()` is `None`. It uses
  `web_time::Instant`, because `std::time::Instant` panics on wasm.
- Visual tests. The catalog has no reference images in the repository (the
  daily workflow keeps baselines as artifacts), so "pass" needs a property.
  The `external_textures` scene paints textures, under each effect the
  ticket names plus element opacity, above quads under the same effects.
  The invariant `external_textures_paint_like_quads_of_their_color`
  (Linux only) renders it against `external_textures_drawn_as_quads()` at
  every scale factor and allows one level per channel. The scene is in
  the catalog, so the other invariants (repeatable, translation, cached
  views) cover it too.
- Benchmark (`crates/gpui_platform/benches/external_textures.rs`, with
  GPUI's other frame benchmarks). Bench windows have a scale factor of 2,
  so the window is sized to 1920 x 1080 device pixels. Without textures
  means an opaque quad per viewport. A third case, `replaced`, replaces
  every texture every frame. GPU cost comes from the headless renderer's
  timestamp queries, which the GPUI bench report prints.
- Benchmark numbers. They go in the GPUI commit `1622be3c` (there is no
  PR: the fork branch isn't proposed upstream yet) and here. RTX 5070 Ti,
  Vulkan, NVIDIA 620.85.02, headless wgpu, sample size 10, 2 s measurement.
  The integrated-graphics target can't be measured here.

  | Viewports | GPU frame, quads | GPU frame, textures | CPU frame, quads / textures / replaced |
  |---|---|---|---|
  | 1 | 0.011 ms | 0.013 ms | 65.0 / 70.1 / 77.3 µs |
  | 4 | 0.011 ms | 0.013 ms | 65.4 / 68.2 / 87.5 µs |
  | 16 | 0.012 ms | 0.013 ms | 68.8 / 76.6 / 114.2 µs |

  So compositing costs at most about 0.002 ms of GPU time per viewport,
  against the 0.2 ms target. Replacing a texture costs about 2.3 µs of CPU
  per frame for its new bind group.

## Status

Done in GPUI `51ca5e3c` (visual tests), `1622be3c` (benchmark) and
`bff0efd1` (example) on `external-texture`.

- The example ran on Wayland (Hyprland) and X11 (XWayland); screenshots
  checked by eye. Scrolling was not driven: no pointer tool is installed.
  Clipping against a content mask is covered by the visual test.
- `cargo test -p gpui_visual_tests` passed three runs in a row. The new
  invariant fails when the texture's opacity is dropped.
- clippy (release, all targets, all features, deny warnings) for gpui,
  gpui_platform and gpui_visual_tests. `cargo check` of the example for
  macOS, Windows and wasm, and of gpui_visual_tests for macOS and Windows.
  The benchmark is not checked for macOS or Windows, because criterion's
  `alloca` needs a C cross-compiler.

