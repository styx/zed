# 3D viewport and OpenSCAD in Zed: tickets

Native, GPU-accelerated 3D preview inside Zed, built so that it can be lifted out
of this fork with as little friction as possible. OpenSCAD is the first real
consumer; a plain mesh viewer (STL/3MF/OBJ) is the first, dependency-free one.

Branch: `openscad-3d-preview` (Zed fork). GPUI changes live on a branch of the
GPUI fork (see ZSCAD-001).

### Working on GPUI locally

Zed resolves GPUI from the fork's `external-texture` branch through the
`[patch."https://github.com/zed-industries/gpui"]` section at the end of the
root `Cargo.toml`. To build against a local checkout at `../gpui` instead, swap
each entry's `git`/`branch` pair for the `path` shown in the comment above the
section, and do not commit that swap. Run `script/check-gpui-patch` after any
change to the section; it fails if two copies of a GPUI crate get linked.

## Goals

1. **Real GPU rendering, zero copies.** The 3D scene is rendered with wgpu on the
   *same device and queue* GPUI uses, into a texture that GPUI composites like
   any other primitive (clipping, z-order, overlays all work).
2. **Minimally invasive.** Every change to existing Zed/GPUI code is small,
   generic and upstreamable on its own merit. All feature code lives in
   self-contained crates under `plugins/`.
3. **Plugin interface.** Zed gains a small, compile-time *native plugin*
   interface (no WASM, no dynamic loading) and an extensible preview registry.
   Plugins depend only on public Zed crates; Zed depends on plugins only through
   one aggregation crate behind cargo features.
4. **Linux first.** Linux (Wayland + X11, wgpu/Vulkan) is fully implemented.
   macOS, Windows and web compile and run, but report "3D viewport not supported
   on this platform yet" through explicit, documented stubs.

## Non-goals (first iteration)

- WASM extensions or the Zed extension API.
- Dynamically loaded plugins (`.so`). Rust has no stable ABI and GPUI types cross
  every boundary; see ZSCAD-010 for the rationale.
- macOS/Windows rendering backends (stubbed; see ZSCAD-090).
- Remote development (preview runs where the UI runs; see ZSCAD-051 notes).

## Architecture

```
┌──────────────────────────── Zed (fork) ─────────────────────────────┐
│ crates/zed ──(1 line)──► crates/zed_plugins  [features: mesh_viewer, │
│                                │                         openscad]   │
│ zed quick action bar ────► crates/preview_registry ◄──┐              │
│ crates/native_plugin ◄─────────┴───────────────────────┤             │
└────────────────────────────────────────────────────────┼─────────────┘
                                                         │ depends on
┌──────────────────────────── plugins/ ──────────────────┴─────────────┐
│ gpu_viewport      generic 3D viewport: element, camera, mesh render, │
│                   overlays, picking, input devices                   │
│ mesh_viewer       STL/3MF/OBJ project items (first consumer)         │
│ openscad/openscad_sys      C++ core build + cxx bridge (Linux)       │
│ openscad/openscad_engine   safe async engine API                     │
│ openscad/openscad_preview  preview item, customizer, console, diags  │
└──────────────────────────────────────────────────────────────────────┘
┌──────────────────────────── GPUI (fork) ─────────────────────────────┐
│ gpui                 ExternalTexture primitive + interop accessor    │
│ gpui_renderer_wgpu   texture host, draw pass (Linux, web)            │
│ gpui_renderer_metal / gpui_renderer_d3d11   stubs (return None)      │
└──────────────────────────────────────────────────────────────────────┘
┌──────────────────────────── OpenSCAD (fork) ─────────────────────────┐
│ headless static library target, no Qt; no API changes if avoidable  │
└──────────────────────────────────────────────────────────────────────┘
```

## Ticket index

| ID | Title | Repo | Depends on |
|---|---|---|---|
| **Epic A: GPUI external textures** ||||
| [ZSCAD-001](001-gpui-fork-wiring.md) | Fork GPUI and wire it into Zed via `[patch]` | gpui, zed | – |
| [ZSCAD-002](002-gpui-external-texture-api.md) | Backend-agnostic external texture API in `gpui` | gpui | 001 |
| [ZSCAD-003](003-gpui-wgpu-texture-host.md) | `gpui_renderer_wgpu`: texture host and draw pass | gpui | 002 |
| [ZSCAD-004](004-gpui-platform-stubs.md) | Metal, D3D11, web and headless stubs | gpui | 002 |
| [ZSCAD-005](005-gpui-example-and-tests.md) | `external_texture` example, visual tests, benchmark | gpui | 003, 004 |
| **Epic B: Zed plugin interface** ||||
| [ZSCAD-010](010-native-plugin-interface.md) | `native_plugin` crate and `zed_plugins` aggregation | zed | – |
| [ZSCAD-011](011-preview-registry.md) | Extensible preview registry for the quick action bar | zed | 010 |
| **Epic C: generic 3D viewport** ||||
| [ZSCAD-020](020-gpu-viewport-element.md) | `gpu_viewport` crate: element, frame loop, resize | zed | 003, 010 |
| [ZSCAD-021](021-viewport-camera-navigation.md) | Camera, navigation, view actions | zed | 020 |
| [ZSCAD-022](022-viewport-mesh-rendering.md) | Mesh rendering: shading, MSAA, edges, colours | zed | 020 |
| [ZSCAD-023](023-viewport-overlays.md) | Overlays: axes, grid, scale, bounding box | zed | 022 |
| [ZSCAD-024](024-viewport-picking-measurement.md) | GPU picking and measurement | zed | 022 |
| [ZSCAD-025](025-viewport-input-devices.md) | 3D mouse support (spacenavd) | zed | 021 |
| **Epic D: mesh viewer** ||||
| [ZSCAD-030](030-mesh-viewer.md) | STL/3MF/OBJ viewer as project items | zed | 011, 022 |
| **Epic E: OpenSCAD engine** ||||
| [ZSCAD-040](040-openscad-headless-library.md) | OpenSCAD: installable headless library target | openscad | – |
| [ZSCAD-041](041-openscad-sys.md) | `openscad_sys`: build and `cxx` bridge | zed | 040 |
| [ZSCAD-042](042-openscad-engine.md) | `openscad_engine`: safe async engine | zed | 041 |
| **Epic F: OpenSCAD in Zed** ||||
| [ZSCAD-050](050-openscad-language-support.md) | Language support (grammar, LSP) | zed | – |
| [ZSCAD-051](051-openscad-preview-item.md) | Live preview item | zed | 011, 020, 042 |
| [ZSCAD-052](052-openscad-diagnostics.md) | Engine diagnostics in the editor | zed | 051 |
| [ZSCAD-053](053-openscad-customizer-panel.md) | Customizer panel | zed | 051 |
| [ZSCAD-054](054-openscad-console-panel.md) | Console panel | zed | 051 |
| [ZSCAD-055](055-openscad-source-geometry-linking.md) | Source ↔ geometry linking | zed | 024, 051 |
| [ZSCAD-056](056-openscad-render-export.md) | Full render and export actions | zed | 051 |
| [ZSCAD-057](057-openscad-settings-docs.md) | Settings, keymaps, docs | zed | 051 |
| **Epic G: later** ||||
| [ZSCAD-060](060-csg-preview-renderer.md) | Image-based CSG preview (OpenCSG port) | zed | 022, 042 |
| [ZSCAD-090](090-macos-windows-backends.md) | macOS and Windows backends | gpui, zed | 005 |

Critical path: 001 → 002 → 003 → 020 → 022 → 051. The mesh viewer (030) proves
the whole stack end-to-end before any C++ is involved.

## Conventions

- **Ticket format.** Each ticket has front matter (`id`, `title`, `epic`,
  `repo`, `depends_on`, `estimate`, `status`), then *Context*, *Scope*,
  *Design*, *Acceptance criteria*, *Tests*, *Out of scope*.
  `status` is one of `todo`, `in-progress`, `review`, `done`.
- **Code standards.** Follow the repo's `AGENTS.md` and `CONTRIBUTING.md`:
  no `mod.rs`, `[lib] path = "<crate>.rs"`, no `unwrap()` outside tests, no
  silent `let _ =` on fallible calls (use `?`, `.log_err()`, or explicit
  handling), full-word identifiers, comments only for non-obvious *why*.
  Lint with `./script/clippy`. Every non-trivial change has tests.
- **Licensing.** New crates under `plugins/` are `GPL-3.0-or-later` (OpenSCAD is
  GPL-2.0-or-later; linking it forces GPL anyway). GPUI changes keep GPUI's
  `Apache-2.0` licence so they stay upstreamable.
- **Platform gating.** Use `#[cfg(any(target_os = "linux", target_os = "freebsd"))]`
  for implemented paths (both go through `gpui_platform_linux`); every other
  target gets an explicit stub that compiles and returns a typed
  `Unsupported` error. No `todo!()`/`unimplemented!()` in stubs.
- **Invasiveness budget.** Changes to existing files are listed in each
  ticket under *Touches existing code*. Anything beyond a few lines there needs
  a justification in the ticket.
- **Commits/PRs.** One ticket per PR where possible; PR titles follow
  `AGENTS.md` (`crate_name: Imperative summary`), with a `Release Notes:`
  section.

## Extraction story

- `plugins/` crates depend only on published-in-workspace Zed crates (`gpui`,
  `ui`, `workspace`, `editor`, `language`, `project`, `settings`, …) and on
  `native_plugin`/`preview_registry`. Nothing in `crates/` depends on them
  except `zed_plugins`, and only behind cargo features.
- Moving them out = move `plugins/` into its own repository, replace `path =`
  with `git =` dependencies in `zed_plugins`, delete them from the workspace
  `members` list.
- GPUI and the preview registry changes are designed to be proposed upstream;
  if accepted, the forks reduce to the `plugins/` tree plus `zed_plugins`.
