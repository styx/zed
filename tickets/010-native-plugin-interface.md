---
id: ZSCAD-010
title: native_plugin crate and zed_plugins aggregation
epic: B, Zed plugin interface
repo: zed
depends_on: []
estimate: 3d
status: todo
---

## Context

Zed's extension system is WASM-only and cannot draw UI. Native features are
ordinary crates initialised from `crates/zed/src/main.rs` (for example
`svg_preview::init(cx)`). Adding ours there directly would scatter OpenSCAD
references through core crates and make extraction painful.

We want a small, explicit, compile-time plugin interface.

### Why not dynamic loading

`.so` plugins would need a stable ABI across every GPUI/Zed type they touch
(`App`, `Window`, `Entity`, elements). Rust guarantees none of that, so a
plugin would have to be built with the exact same compiler, GPUI revision and
feature flags as Zed: no real gain over static linking, plus unsoundness risk.
Revisit only if Zed itself gains a stable native ABI.

## Scope

### `crates/native_plugin` (new, tiny, upstreamable)

```rust
/// A feature compiled into Zed that initialises itself through this
/// interface rather than being wired into `main.rs` by hand.
pub trait NativePlugin: Send + Sync + 'static {
    /// Stable, unique, kebab-case id used in settings and logs, e.g. "openscad".
    fn id(&self) -> &'static str;
    fn display_name(&self) -> &'static str;
    /// Called once at startup after core subsystems (settings, languages,
    /// workspace) are initialised. Register actions, settings, project items,
    /// preview providers, panels here.
    fn init(&self, cx: &mut App);
}

pub struct NativePlugins { /* Vec<Arc<dyn NativePlugin>> */ }
impl Global for NativePlugins {}

pub fn init(plugins: Vec<Arc<dyn NativePlugin>>, cx: &mut App);
pub fn loaded(cx: &App) -> impl Iterator<Item = &dyn NativePlugin>;
```

- Settings: `"native_plugins": { "<id>": { "enabled": bool } }`, default
  enabled. Disabled plugins are not initialised (restart required; say so in
  the settings doc comment). Use `RegisterSetting` like
  `image_viewer_settings.rs`.
- Duplicate ids → log error, keep the first.
- `init` runs inside a `tracing`/`ztracing` span named after the plugin.

### `crates/zed_plugins` (new, aggregation)

```toml
[features]
default = []
mesh_viewer = ["dep:mesh_viewer"]
openscad = ["mesh_viewer", "dep:openscad_preview"]
```

```rust
pub fn init(cx: &mut App) {
    let mut plugins: Vec<Arc<dyn NativePlugin>> = Vec::new();
    #[cfg(feature = "mesh_viewer")]
    plugins.push(Arc::new(mesh_viewer::Plugin));
    #[cfg(feature = "openscad")]
    plugins.push(Arc::new(openscad_preview::Plugin));
    native_plugin::init(plugins, cx);
}
```

No `inventory`/linker-section registration: explicit lists are easier to audit
and work on every target.

### Wiring in Zed

- `crates/zed/Cargo.toml`: dependency on `zed_plugins`, and features
  `plugin-mesh-viewer`, `plugin-openscad` forwarding to it.
- `crates/zed/src/main.rs`: one call `zed_plugins::init(cx);` after the
  existing `*_preview::init(cx)` calls.
- Workspace `Cargo.toml`: add `crates/native_plugin`, `crates/zed_plugins`,
  and the `plugins/*` crates to `members` and `[workspace.dependencies]`.
- Command palette: `zed: show native plugins` action opening a small modal
  listing loaded plugins with their state (helps support).

## Touches existing code

- Root `Cargo.toml`: members and workspace deps.
- `crates/zed/Cargo.toml`: one dependency, two features.
- `crates/zed/src/main.rs`: one line.

## Acceptance criteria

- With no plugin features enabled, the Zed binary is byte-for-byte behaviour
  equivalent (no new settings appear in the settings UI except the empty
  `native_plugins` object).
- A test plugin in `native_plugin` tests registers an action; the action is
  dispatchable after `init`; disabling it in settings prevents registration.
- Rustdoc explains the contract: what can be registered in `init`, threading
  (main thread only), that plugins must not depend on `zed` itself.

## Out of scope

- Hot reload, sandboxing, permissions.
