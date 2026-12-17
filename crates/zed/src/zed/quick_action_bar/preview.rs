use gpui::AnyElement;
use ui::prelude::*;

use super::QuickActionBar;

impl QuickActionBar {
    pub fn render_preview_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        // Resolve against this toolbar's own pane item rather than the
        // workspace's focused item, so each pane's button reflects and
        // targets the content of the pane it belongs to.
        let active_item = self.active_item.as_ref()?;
        preview_registry::preview_button(active_item.as_ref(), self.workspace.clone(), cx)
    }
}
