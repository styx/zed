use gpui::{Action, App, Context, Entity, SharedString, Window, actions};
use multi_buffer::MultiBuffer;
use preview_registry::{PreviewPlacement, PreviewProvider};
use workspace::{Pane, Workspace, item::ItemHandle};

use crate::svg_preview_view::SvgPreviewView;

pub mod svg_preview_view;

pub use zed_actions::preview::svg::{OpenPreview, OpenPreviewToTheSide};

actions!(
    svg,
    [
        /// Opens a following SVG preview that syncs with the editor.
        OpenFollowingPreview
    ]
);

pub fn init(cx: &mut App) {
    preview_registry::register(SvgPreviewProvider, cx);
    cx.observe_new(|workspace: &mut Workspace, window, cx| {
        let Some(window) = window else {
            return;
        };
        SvgPreviewView::register(workspace, window, cx);
    })
    .detach();
}

struct SvgPreviewProvider;

impl PreviewProvider for SvgPreviewProvider {
    fn id(&self) -> &'static str {
        "toggle-svg-preview"
    }

    fn tooltip(&self) -> SharedString {
        "Preview SVG".into()
    }

    fn open_action(&self) -> Box<dyn Action> {
        Box::new(OpenPreview)
    }

    fn can_preview(&self, item: &dyn ItemHandle, cx: &App) -> bool {
        item.act_as::<MultiBuffer>(cx)
            .is_some_and(|buffer| SvgPreviewView::is_svg_file(&buffer, cx))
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
        let Some(buffer) = item.act_as::<MultiBuffer>(cx) else {
            return;
        };
        match placement {
            PreviewPlacement::InPane => {
                SvgPreviewView::open_preview_in_pane(workspace, buffer, pane, window, cx)
            }
            PreviewPlacement::ToTheSide => SvgPreviewView::open_preview_to_the_side_of_pane(
                workspace, buffer, pane, window, cx,
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Focusable as _, TestAppContext, VisualTestContext};
    use project::{FakeFs, Project};
    use serde_json::json;
    use std::path::PathBuf;
    use util::path;
    use workspace::{AppState, MultiWorkspace, OpenOptions};

    #[gpui::test]
    async fn quick_action_bar_previews_svg_files(cx: &mut TestAppContext) {
        cx.update(|cx| {
            AppState::test(cx);
            editor::init(cx);
            crate::init(cx);
        });
        let fs = FakeFs::new(cx.executor());
        fs.insert_tree(
            path!("/project"),
            json!({
                "icon.svg": "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1\" height=\"1\"/>",
                "notes.txt": "Notes\n",
            }),
        )
        .await;
        let project = Project::test(fs, [path!("/project").as_ref()], cx).await;
        let (multi_workspace, cx) =
            cx.add_window_view(|window, cx| MultiWorkspace::test_new(project, window, cx));
        let workspace =
            multi_workspace.read_with(cx, |multi_workspace, _| multi_workspace.workspace().clone());
        let notes = open_file(&workspace, path!("/project/notes.txt"), cx).await;
        let icon = open_file(&workspace, path!("/project/icon.svg"), cx).await;
        let provider = cx.update(|_, cx| {
            assert!(preview_registry::provider_for(notes.as_ref(), cx).is_none());
            preview_registry::provider_for(icon.as_ref(), cx).expect("SVG has a preview")
        });
        assert_eq!(provider.id(), "toggle-svg-preview");
        assert_eq!(provider.tooltip(), "Preview SVG");
        assert_eq!(provider.open_action().name(), "svg::OpenPreview");
        let icon_pane = workspace.read_with(cx, |workspace, _| {
            workspace.pane_for(icon.as_ref()).expect("icon is open")
        });
        let open_preview = |placement, cx: &mut VisualTestContext| {
            workspace.update_in(cx, |workspace, window, cx| {
                preview_registry::open_preview(
                    provider.as_ref(),
                    icon.as_ref(),
                    placement,
                    workspace,
                    window,
                    cx,
                )
            });
            cx.run_until_parked();
        };

        open_preview(PreviewPlacement::InPane, cx);
        assert_eq!(
            previews_by_pane(&workspace, cx),
            vec![(icon_pane.clone(), 1)]
        );
        cx.update(|window, cx| {
            let preview = icon_pane
                .read(cx)
                .active_item()
                .and_then(|item| item.downcast::<SvgPreviewView>())
                .expect("the preview is the pane's active item");
            assert!(preview.focus_handle(cx).contains_focused(window, cx));
        });

        open_preview(PreviewPlacement::ToTheSide, cx);
        let previews = previews_by_pane(&workspace, cx);
        assert_eq!(previews.len(), 2, "the second preview opens in a split");
        assert_eq!(previews[0], (icon_pane, 1));
        assert_eq!(previews[1].1, 1);
    }

    async fn open_file(
        workspace: &Entity<Workspace>,
        abs_path: &str,
        cx: &mut VisualTestContext,
    ) -> Box<dyn ItemHandle> {
        let open = workspace.update_in(cx, |workspace, window, cx| {
            workspace.open_abs_path(PathBuf::from(abs_path), OpenOptions::default(), window, cx)
        });
        open.await.expect("file opens")
    }

    fn previews_by_pane(
        workspace: &Entity<Workspace>,
        cx: &mut VisualTestContext,
    ) -> Vec<(Entity<Pane>, usize)> {
        workspace.read_with(cx, |workspace, cx| {
            workspace
                .panes()
                .iter()
                .map(|pane| {
                    let previews = pane.read(cx).items_of_type::<SvgPreviewView>();
                    (pane.clone(), previews.count())
                })
                .collect()
        })
    }
}
