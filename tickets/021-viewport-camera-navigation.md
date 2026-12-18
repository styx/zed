---
id: ZSCAD-021
title: Camera, navigation, view actions
epic: C, generic 3D viewport
repo: zed
depends_on: [ZSCAD-020]
estimate: 4d
status: todo
---

## Context

Navigation must feel at least as good as OpenSCAD's `QGLView`: orbit, pan,
zoom to cursor, standard views, and fit-to-scene, with keyboard parity.

## Scope

- `Camera`: target, distance, orientation (quaternion, no gimbal lock),
  perspective/orthographic, field of view, near/far computed from scene bounds
  so precision holds from 0.01 mm to 10 m models (reverse-Z depth).
- Mouse (defaults match OpenSCAD, configurable in settings):
  - left drag: orbit (free rotation by default, like Onshape; turntable around Z as option),
  - right or middle drag / shift+left: pan,
  - wheel / pinch: zoom towards the point under the cursor (uses depth
    readback from ZSCAD-024 when available, else the target plane),
  - double-click: re-centre on the clicked point.
- Touchpad gestures as delivered by GPUI (scroll with precise deltas → pan
  with modifier, zoom otherwise).
- Smooth transitions (150 ms, eased) between standard views; respect a
  "reduce motion" setting by snapping.
- Actions (namespace `viewport`, documented with doc comments, shown in the
  command palette):
  `ViewTop/Bottom/Left/Right/Front/Back/Diagonal`, `ZoomToFit`, `ZoomIn`,
  `ZoomOut`, `ResetView`, `TogglePerspective`, `RotateLeft/Right/Up/Down`,
  `PanLeft/Right/Up/Down`.
- Default bindings are registered by the plugin in `init`
  (`KeyBinding::new(…, Some("Viewport"))`, `Viewport` key context), so the core
  keymap files in `assets/keymaps` stay untouched. Vim users:
  avoid single letters without modifiers by default.
- Focus: the element has a `FocusHandle`; focused ring follows the UI/UX
  checklist. (ZSCAD-022 already added the handle, `impl Focusable`, the
  `Viewport` key context and focus on mouse down; 021 adds the ring and
  the bindings.)

## Acceptance criteria

- No drift when orbiting back and forth; numeric stability tested.
- Zoom to cursor keeps the point under the cursor fixed (±1 px).
- All actions reachable from the keyboard and command palette.

## Tests

- Unit tests for camera math (view/projection matrices, fit-to-bounds,
  unproject round-trip, turntable vs trackball).

## Pulled forward into ZSCAD-030

The STL preview needed to pan and rotate before this ticket, so a first
slice landed with ZSCAD-030 (`plugins/gpu_viewport/src/navigation.rs`):

- The camera holds a quaternion `orientation` (no yaw/pitch, no gimbal
  lock); `Camera::orientation_at(yaw, pitch)` builds one with Z up on screen.
- `Camera::orbit(across, up)` turns about the camera's own screen axes, with
  no stops: like Onshape, dragging up carries on over the top (asked for by
  the user on 2026-12-18). `Camera::pan(drag, view_height)` (the target
  follows the pointer exactly) and `Camera::zoom(factor)`.
- Left drag orbits (0.5° per pixel), right, middle and shift + left drags
  pan, the wheel zooms towards the target (one 20 px notch ≈ a fifth of the
  distance). Back/forward buttons do nothing. A move with no button held
  ends a drag whose release the viewport never saw.
- Not configurable yet; this ticket still owns the turntable option, zoom to
  cursor, double-click, touchpad gestures, actions, bindings and
  transitions, and replaces the slice where they differ. Free rotation is
  the default; turntable (around world Z) becomes the option.
