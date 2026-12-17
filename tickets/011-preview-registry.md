---
id: ZSCAD-011
title: Extensible preview registry for the quick action bar
epic: B, Zed plugin interface
repo: zed
depends_on: [ZSCAD-010]
estimate: 2d
status: done
---

## Context

The eye button in the quick action bar is hard-coded:
`crates/zed/src/zed/quick_action_bar/preview.rs` has an enum
`PreviewTarget { Markdown, Svg, TabularData }` and matches on it to pick the
icon, tooltip, action and open function. A plugin cannot add a preview type
without editing this file.

## Scope

### `crates/preview_registry` (new, upstreamable)

```rust
pub trait PreviewProvider: 'static {
    /// Unique id, also used as the button's ElementId.
    fn id(&self) -> &'static str;
    fn tooltip(&self) -> SharedString;
    /// Action shown as the keybinding hint in the tooltip.
    fn open_action(&self) -> Box<dyn Action>;
    /// Whether this provider can preview `item`. Cheap; called on every
    /// quick action bar render.
    fn can_preview(&self, item: &dyn ItemHandle, cx: &App) -> bool;
    fn open(
        &self,
        item: &dyn ItemHandle,
        placement: PreviewPlacement, // InPane | ToTheSide
        workspace: &mut Workspace,
        pane: Entity<Pane>,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    );
}

pub struct PreviewRegistry { /* ordered Vec<Arc<dyn PreviewProvider>> */ }
impl Global for PreviewRegistry {}
pub fn register(provider: impl PreviewProvider, cx: &mut App);
pub fn provider_for(item: &dyn ItemHandle, cx: &App) -> Option<Arc<dyn PreviewProvider>>;
```

### Refactor

- Implement `PreviewProvider` for Markdown, SVG and tabular data inside their
  own crates (`markdown_preview`, `svg_preview`, `tabular_data_preview`), each
  registered from its existing `init`.
- The button itself (eye icon, tooltip with the open action and the
  alt-click hint, click handler that resolves the item's pane and picks the
  placement from the alt modifier) moves into `preview_registry` as
  `preview_button(item, workspace, cx) -> Option<AnyElement>`, so a test
  provider can be clicked in a test without the `zed` crate.
- `preview.rs` keeps its exact behaviour (button id, icon, tooltip text,
  alt-click to the side) but asks the registry instead of the enum. Built-in
  providers are registered first, so their priority is unchanged.

### Verified against the sources (2026-12-17)

- SVG detection goes through `act_as::<MultiBuffer>`, Markdown and tabular
  data through `act_as::<Editor>`. `can_preview` takes `&dyn ItemHandle`, so
  each provider resolves what it needs.
- `crates/zed/src/main.rs` calls `markdown_preview::init`,
  `tabular_data_preview::init`, `svg_preview::init` in that order, while the
  old enum tried Markdown, SVG, tabular. SVG and tabular data match disjoint
  file extensions (`svg` against `csv`, `tsv`, `psv`, `ssv`, `jsonl`, `ndjson`), so no item
  matches both and the order between them cannot change behaviour;
  `main.rs` stays as it is.

## Touches existing code

- `crates/zed/src/zed/quick_action_bar/preview.rs`: rewritten, but smaller.
- Three preview crates: one `impl PreviewProvider` each plus one `register`
  call. About 40 lines per crate.

This is the largest change to existing code in the whole plan; it is
self-contained and worth proposing upstream separately (open a GitHub
Discussion first, per `CONTRIBUTING.md`).

## Acceptance criteria

- Markdown, SVG and CSV previews behave exactly as before (manual check +
  existing tests).
- A test provider registered in a test shows a button for its item type and
  opens in the pane / to the side as requested.

## Out of scope

- Previews for multi-buffers or non-file items.

## Implementation notes

- `crates/preview_registry/src/preview_registry.rs`: `PreviewPlacement`
  (`InPane`, `ToTheSide`, `for_modifiers`), `PreviewProvider`, the
  `PreviewRegistry` global, `register` (a second provider with an id already
  registered is logged and ignored), `provider_for`, `preview_button` (the eye
  button, moved here from `preview.rs` unchanged) and `open_preview` (what a
  click does: find the item's pane, then `provider.open`). Tests and the
  per-crate provider tests call `open_preview` the way the button does.
- `preview.rs` is now a single call to `preview_registry::preview_button`.
- Providers: `MarkdownPreviewProvider` (`markdown_preview.rs`),
  `SvgPreviewProvider` (`svg_preview.rs`), `TabularDataPreviewProvider`
  (`tabular_data_preview.rs`), each registered first thing in its crate's
  `init`. `svg_preview` had `test = false`; that line is gone, and it gained
  dev-dependencies for its first test.
- Tests: `cargo test -p preview_registry` (6): no provider before any
  registration; the first matching provider wins; a duplicate id keeps the
  first provider; no button for an item no provider accepts; a click on a test
  provider's button in a pane toolbar opens in the item's pane; alt-click opens
  to the side. One test per built-in crate (`quick_action_bar_previews_*`):
  id, tooltip and action unchanged, no provider for a `.txt` file, `InPane`
  adds the preview to the file's pane (SVG and tabular: active and focused),
  `ToTheSide` adds it to a second pane. Every function's CRAP score is 3.0 or
  lower; mutation score 100% on the changed lines; `dryer` finds no duplicates
  at 0.8.
- Zed: `./script/clippy` on the five crates; `test_action_namespaces`,
  `test_bundled_settings_and_themes`, `test_base_keymap` pass. Checked by
  hand in a running debug build: the eye button appears for `.md`, `.svg` and
  `.csv` and not for `.txt`. Clicking it was not checked by hand (no pointer
  tool here); the tests cover the click path through `open_preview`.
- Not done: the upstream GitHub Discussion (the user's call).
