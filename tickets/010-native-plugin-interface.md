---
id: ZSCAD-010
title: native_plugin crate and zed_plugins aggregation
epic: B, Zed plugin interface
repo: zed
depends_on: []
estimate: 3d
status: done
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
  `image_viewer_settings.rs`. Zed's settings are one typed tree
  (`settings_content::SettingsContent`), so the key needs a field there
  (`native_plugins: Option<HashMap<String, NativePluginSettingsContent>>`,
  added to `flattened_deserialize!`) and an empty `"native_plugins": {}` in
  `assets/settings/default.json`. Both are generic and name no plugin.
- Duplicate ids → log error, keep the first.
- The registry keeps every compiled-in plugin with its state (`Loaded`,
  `Disabled`, `DuplicateId`); `loaded()` yields only the loaded ones and the
  modal shows all of them.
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

Cargo rejects a `dep:` feature for a crate that does not exist, so this ticket
ships `zed_plugins` with an empty list and no features. ZSCAD-030 adds
`mesh_viewer` (and `plugin-mesh-viewer` in `crates/zed`), ZSCAD-051 adds
`openscad` (and `plugin-openscad`), each as one `#[cfg(feature = ...)]`
element of the `vec![...]` in `zed_plugins::init`.

### Wiring in Zed

- `crates/zed/Cargo.toml`: dependency on `zed_plugins`, and features
  `plugin-mesh-viewer`, `plugin-openscad` forwarding to it.
- `crates/zed/src/main.rs`: one call `zed_plugins::init(cx);` after the
  existing `*_preview::init(cx)` calls.
- Workspace `Cargo.toml`: add `crates/native_plugin`, `crates/zed_plugins`,
  and the `plugins/*` crates to `members` and `[workspace.dependencies]`.
- Command palette: `zed: show native plugins` action opening a small modal
  listing loaded plugins with their state (helps support). The modal lives in
  `native_plugin` (which therefore depends on `workspace` and `ui`, as every
  plugin does anyway). The action is registered only when at least one plugin
  is compiled in, so a build without plugin features gains no command.

## Touches existing code

- Root `Cargo.toml`: members and workspace deps.
- `crates/zed/Cargo.toml`: one dependency, two features.
- `crates/zed/src/main.rs`: one line.
- `crates/settings_content/src/settings_content.rs`: one field, one content
  struct, one entry in `flattened_deserialize!`.
- `assets/settings/default.json`: one empty object with a comment.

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

## Implementation notes

- `crates/native_plugin/src/native_plugin.rs`: `NativePlugin`, `PluginState`
  (`Loaded`, `Disabled`, `DuplicateId`), the `NativePlugins` global (`all()`),
  `NativePluginSettings` (`is_enabled`), `init` and `loaded`. A second `init`
  logs an error and changes nothing. Each plugin's `init` runs inside a
  `ztracing::info_span!("native_plugin_init", plugin = id)`.
- `crates/native_plugin/src/native_plugins_modal.rs`: `zed::ShowNativePlugins`
  and `NativePluginsModal` (name, id and state per plugin; Escape closes it).
  Registered on workspaces only when at least one plugin is compiled in.
- `crates/zed_plugins`: an empty `vec![]` for now (see Scope).
- Tests (`cargo test -p native_plugin`, 9): action registered after `init`;
  disabled plugin not initialised; disabling one keeps the others; duplicate
  id keeps the first; second `init` is a no-op; `loaded` empty before `init`;
  modal lists every plugin with its state; Escape closes it; no command
  without plugins. Coverage 100% of lines except one `state_label` arm;
  CRAP below 9 everywhere; mutation score 100%.
- Zed: `cargo build -p zed`; `test_action_namespaces`,
  `test_bundled_settings_and_themes`, `test_base_keymap` and the `settings`
  tests pass. Not checked by hand in a running Zed: with no plugin compiled
  in there is nothing to see; ZSCAD-030 is the first chance.
