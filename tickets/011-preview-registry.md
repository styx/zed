---
id: ZSCAD-011
title: Extensible preview registry for the quick action bar
epic: B, Zed plugin interface
repo: zed
depends_on: [ZSCAD-010]
estimate: 2d
status: todo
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
- `preview.rs` keeps its exact behaviour (button id, icon, tooltip text,
  alt-click to the side) but asks the registry instead of the enum. Built-in
  providers are registered first, so their priority is unchanged.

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
