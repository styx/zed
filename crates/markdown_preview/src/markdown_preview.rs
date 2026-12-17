use editor::Editor;
use gpui::{Action, App, Context, Entity, SharedString, Window, actions};
use preview_registry::{PreviewPlacement, PreviewProvider};
use workspace::{Pane, Workspace, item::ItemHandle};

pub mod markdown_preview_settings;
pub mod markdown_preview_view;

pub use zed_actions::preview::markdown::{OpenPreview, OpenPreviewToTheSide};

use crate::markdown_preview_view::MarkdownPreviewView;

actions!(
    markdown,
    [
        /// Scrolls up by one page in the markdown preview.
        #[action(deprecated_aliases = ["markdown::MovePageUp"])]
        ScrollPageUp,
        /// Scrolls down by one page in the markdown preview.
        #[action(deprecated_aliases = ["markdown::MovePageDown"])]
        ScrollPageDown,
        /// Scrolls up by approximately one visual line.
        ScrollUp,
        /// Scrolls down by approximately one visual line.
        ScrollDown,
        /// Scrolls up by one markdown element in the markdown preview
        ScrollUpByItem,
        /// Scrolls down by one markdown element in the markdown preview
        ScrollDownByItem,
        /// Scrolls to the top of the markdown preview.
        ScrollToTop,
        /// Scrolls to the bottom of the markdown preview.
        ScrollToBottom,
        /// Opens a following markdown preview that syncs with the editor.
        OpenFollowingPreview,
        /// Closes the markdown preview and returns focus to the source editor.
        CloseAndReturnToEditor
    ]
);

pub fn init(cx: &mut App) {
    workspace::register_serializable_item::<MarkdownPreviewView>(cx);
    preview_registry::register(MarkdownPreviewProvider, cx);

    cx.observe_new(|workspace: &mut Workspace, window, cx| {
        let Some(window) = window else {
            return;
        };
        markdown_preview_view::MarkdownPreviewView::register(workspace, window, cx);
    })
    .detach();
}

struct MarkdownPreviewProvider;

impl PreviewProvider for MarkdownPreviewProvider {
    fn id(&self) -> &'static str {
        "toggle-markdown-preview"
    }

    fn tooltip(&self) -> SharedString {
        "Preview Markdown".into()
    }

    fn open_action(&self) -> Box<dyn Action> {
        Box::new(OpenPreview)
    }

    fn can_preview(&self, item: &dyn ItemHandle, cx: &App) -> bool {
        item.act_as::<Editor>(cx)
            .is_some_and(|editor| MarkdownPreviewView::is_markdown_file(&editor, cx))
    }

    fn open(
        &self,
        item: &dyn ItemHandle,
        placement: PreviewPlacement,
        workspace: &mut Workspace,
        pane: Entity<Pane>,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        let Some(editor) = item.act_as::<Editor>(cx) else {
            return;
        };
        match placement {
            PreviewPlacement::InPane => {
                MarkdownPreviewView::open_preview_in_pane(workspace, editor, pane, window, cx)
            }
            PreviewPlacement::ToTheSide => MarkdownPreviewView::open_preview_to_the_side_of_pane(
                workspace, editor, pane, window, cx,
            ),
        }
    }
}
