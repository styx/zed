---
id: ZSCAD-025
title: 3D mouse support (spacenavd)
epic: C, generic 3D viewport
repo: zed
depends_on: [ZSCAD-021]
estimate: 3d
status: todo
---

## Context

OpenSCAD supports 3Dconnexion devices on Linux through `spacenavd` and HIDAPI
(`src/gui/input/SpaceNavInputDriver.cc`, `HidApiInputDriver.cc`).

## Scope

- Module `gpu_viewport::input_devices` behind a cargo feature `spacenav`
  (default on for Linux builds of `zed_plugins`).
- Connect to the `spacenavd` UNIX socket (`/var/run/spnav.sock`) with the
  documented protocol directly (no C library dependency), in a background
  task; reconnect with back-off if the daemon restarts.
- Events go to the **focused** viewport, or the most recently hovered one if
  none is focused. Translation/rotation scaled by settings
  (`sensitivity`, per-axis invert, dominant-axis mode).
- Buttons mapped to viewport actions via settings (defaults: fit, reset view).
- Request animation frames only while motion events arrive.

## Out of scope

- Direct HIDAPI access (needs udev rules; spacenavd covers the common case).
  Note as follow-up.
- Gamepads.

## Acceptance criteria

- With `spacenavd` running, motion is smooth at the device's event rate; with
  it absent, no errors are logged beyond one `info` line.
- Protocol parser unit-tested with recorded packets.
