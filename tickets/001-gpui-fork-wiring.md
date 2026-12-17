---
id: ZSCAD-001
title: Fork GPUI and wire it into Zed via [patch]
epic: A, GPUI external textures
repo: gpui, zed
depends_on: []
estimate: 0.5d
status: done
---

## Context

GPUI is no longer in the Zed tree. Zed pins it as a git dependency
(`Cargo.toml`, `gpui`, `gpui_macros`, `gpui_platform`, `gpui_shared_string`,
`gpui_util` at `zed-industries/gpui` rev `ae352876787d0f3ec39592b7ba8fc6186eb4700e`).
Epic A changes GPUI, so we need a fork that Zed resolves without editing every
dependency line.

## Scope

1. Fork `zed-industries/gpui`; create branch `external-texture` from the pinned
   rev `ae352876…`.
2. In Zed, redirect the git source with a single `[patch]` section, so the
   `[workspace.dependencies]` lines stay untouched:

   ```toml
   [patch."https://github.com/zed-industries/gpui"]
   gpui = { git = "https://github.com/<user>/gpui", branch = "external-texture" }
   gpui_macros = { package = "gpui-macros", git = "…", branch = "external-texture" }
   gpui_platform = { git = "…", branch = "external-texture" }
   gpui_shared_string = { git = "…", branch = "external-texture" }
   gpui_util = { git = "…", branch = "external-texture" }
   ```

   Patch exactly the crates Zed names in `[workspace.dependencies]` from that
   source: besides the five above, `http_client` (`gpui_http_client`),
   `refineable` (`gpui_refineable`) and `sum_tree` (`gpui_sum_tree`).
   Transitive crates (`gpui_renderer_wgpu`, `gpui_platform_linux`, …) need no
   entry: once their dependents come from the fork, so do they, and an entry
   for them would only produce "patch was not used" warnings. Verified: with
   these eight entries `Cargo.lock` has no package left from
   `zed-industries/gpui`, while patching `gpui` alone links two copies of
   eight crates.
3. Document local development: a commented-out `path = "../gpui/crates/…"`
   variant in the same section, and a note in `tickets/README.md`.
4. Script `script/check-gpui-patch` (bash, `set -euo pipefail`) that fails if
   any GPUI crate (`gpui`, `gpui-*`, `gpui_*`) is linked more than once. It
   reads `cargo tree --workspace --target all` rather than
   `cargo tree -d -p gpui`: with two copies of `gpui` the `-p gpui` spec is
   ambiguous and cargo errors out before reporting anything.

## Touches existing code

- Zed `Cargo.toml`: one new `[patch]` section. `Cargo.lock` updates.
- New file `script/check-gpui-patch`.

## Acceptance criteria

- `cargo build -p zed` on Linux builds against the fork; `cargo tree -i gpui`
  shows exactly one `gpui` from the fork.
- Rebasing the fork onto a new upstream rev is: bump upstream, rebase branch,
  `cargo update -p gpui`. Write those steps in the ticket's PR description.

## Out of scope

- Any GPUI code change (ZSCAD-002+).
