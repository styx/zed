//! A 3D preview of STL files, opened like the SVG and Markdown previews:
//! from the eye button of an editor showing an `.stl` file, or with
//! `mesh_viewer::OpenPreview` from any tab whose file is one, including the
//! tab Zed shows for a binary file it can't edit.

mod mesh_display;
mod mesh_preview;
mod progress;
mod stl;

use std::path::PathBuf;

use gpui::{Action, App, AppContext as _, Context, Entity, SharedString, Window, actions};
use multi_buffer::MultiBuffer;
use native_plugin::NativePlugin;
use preview_registry::{PreviewPlacement, PreviewProvider};
use workspace::{Pane, Workspace, invalid_item_view::InvalidItemView, item::ItemHandle};

pub use mesh_display::{MeshDisplay, MeshSummary, Progress, load_stl};
pub use mesh_preview::MeshPreview;

actions!(
    mesh_viewer,
    [
        /// Opens a 3D preview of the active STL file in the same pane.
        OpenPreview,
        /// Opens a 3D preview of the active STL file in the pane to the right.
        OpenPreviewToTheSide,
    ]
);

/// The plugin, for `zed_plugins`.
pub struct MeshViewerPlugin;

impl NativePlugin for MeshViewerPlugin {
    fn id(&self) -> &'static str {
        "mesh-viewer"
    }

    fn display_name(&self) -> &'static str {
        "Mesh Viewer"
    }

    fn init(&self, cx: &mut App) {
        init(cx);
    }
}

pub fn init(cx: &mut App) {
    preview_registry::register(MeshPreviewProvider, cx);
    cx.observe_new(|workspace: &mut Workspace, _, _| {
        workspace.register_action(|workspace, _: &OpenPreview, window, cx| {
            open_for_active_item(PreviewPlacement::InPane, workspace, window, cx);
        });
        workspace.register_action(|workspace, _: &OpenPreviewToTheSide, window, cx| {
            open_for_active_item(PreviewPlacement::ToTheSide, workspace, window, cx);
        });
    })
    .detach();
}

struct MeshPreviewProvider;

impl PreviewProvider for MeshPreviewProvider {
    fn id(&self) -> &'static str {
        "mesh-viewer-preview"
    }

    fn tooltip(&self) -> SharedString {
        "Preview 3D Model".into()
    }

    fn open_action(&self) -> Box<dyn Action> {
        Box::new(OpenPreview)
    }

    fn can_preview(&self, item: &dyn ItemHandle, cx: &App) -> bool {
        stl_path(item, cx).is_some()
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
        if let Some(path) = stl_path(item, cx) {
            open_preview(path, placement, workspace, pane, window, cx);
        }
    }
}

/// The local STL file `item` shows: an editor's file, or the file of the
/// tab Zed opens for a binary file.
fn stl_path(item: &dyn ItemHandle, cx: &App) -> Option<PathBuf> {
    let path = match item.downcast::<InvalidItemView>() {
        Some(invalid) => invalid.read(cx).abs_path.to_path_buf(),
        None => {
            let buffer = item.act_as::<MultiBuffer>(cx)?.read(cx).as_singleton()?;
            buffer.read(cx).file()?.as_local()?.abs_path(cx)
        }
    };
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("stl"))
        .then_some(path)
}

fn open_for_active_item(
    placement: PreviewPlacement,
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let Some(item) = workspace.active_item(cx) else {
        return;
    };
    let Some(path) = stl_path(item.as_ref(), cx) else {
        return;
    };
    let pane = workspace.active_pane().clone();
    open_preview(path, placement, workspace, pane, window, cx);
}

/// Shows the preview of `path` in `pane` or the pane to its right, reusing
/// one already open there.
fn open_preview(
    path: PathBuf,
    placement: PreviewPlacement,
    workspace: &mut Workspace,
    pane: Entity<Pane>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let (pane, focus) = match placement {
        PreviewPlacement::InPane => (pane, true),
        PreviewPlacement::ToTheSide => (workspace.adjacent_pane_of(&pane, window, cx), false),
    };
    let existing = pane
        .read(cx)
        .items_of_type::<MeshPreview>()
        .find(|preview| preview.read(cx).path() == path);
    let preview = match existing {
        Some(preview) => preview,
        None => {
            let fs = workspace.app_state().fs.clone();
            cx.new(|cx| MeshPreview::new(path, fs, cx))
        }
    };
    pane.update(cx, |pane, cx| {
        pane.add_item(Box::new(preview), focus, focus, None, window, cx)
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use fs::FakeFs;
    use gpu_viewport::glam::Vec3;
    use gpu_viewport::{Aabb, Camera};
    use gpui::{Focusable as _, TestAppContext, VisualTestContext};
    use project::Project;
    use serde_json::json;
    use std::path::Path;
    use std::sync::Arc;
    use util::path;
    use workspace::item::Item as _;
    use workspace::{AppState, MultiWorkspace, OpenOptions};

    fn fixture(name: &str) -> Vec<u8> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("test_data")
            .join(name);
        std::fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
    }

    const ONE_TRIANGLE: &str = "solid one\nfacet normal 0 0 1\nouter loop\n\
        vertex 0 0 0\nvertex 2 0 0\nvertex 0 3 0\nendloop\nendfacet\nendsolid one\n";

    struct TestWorkspace<'a> {
        workspace: Entity<Workspace>,
        fs: Arc<FakeFs>,
        cx: &'a mut VisualTestContext,
    }

    /// A workspace on `/project`, holding `files` (name → bytes).
    async fn test_workspace<'a>(
        files: &[(&str, Vec<u8>)],
        cx: &'a mut TestAppContext,
    ) -> TestWorkspace<'a> {
        cx.update(|cx| {
            AppState::test(cx);
            editor::init(cx);
            crate::init(cx);
        });
        let fs = FakeFs::new(cx.executor());
        fs.insert_tree(path!("/project"), json!({})).await;
        for (name, bytes) in files {
            fs.insert_file(Path::new(path!("/project")).join(name), bytes.clone())
                .await;
        }
        let project = Project::test(fs.clone(), [path!("/project").as_ref()], cx).await;
        let (multi_workspace, cx) =
            cx.add_window_view(|window, cx| MultiWorkspace::test_new(project, window, cx));
        let workspace =
            multi_workspace.read_with(cx, |multi_workspace, _| multi_workspace.workspace().clone());
        TestWorkspace { workspace, fs, cx }
    }

    impl TestWorkspace<'_> {
        async fn open(&mut self, name: &str) -> Box<dyn ItemHandle> {
            let path = Path::new(path!("/project")).join(name);
            let open = self.workspace.update_in(self.cx, |workspace, window, cx| {
                workspace.open_abs_path(path, OpenOptions::default(), window, cx)
            });
            let item = open.await.expect("the file opens");
            self.cx.run_until_parked();
            item
        }

        fn previews(&mut self) -> Vec<Entity<MeshPreview>> {
            self.workspace.read_with(self.cx, |workspace, cx| {
                workspace
                    .panes()
                    .iter()
                    .flat_map(|pane| pane.read(cx).items_of_type::<MeshPreview>())
                    .collect()
            })
        }

        fn only_preview(&mut self) -> Entity<MeshPreview> {
            let previews = self.previews();
            assert_eq!(previews.len(), 1, "one preview is open");
            previews[0].clone()
        }

        fn dispatch(&mut self, action: impl Action) {
            self.cx.dispatch_action(action);
            self.cx.run_until_parked();
        }

        fn camera(&mut self, preview: &Entity<MeshPreview>) -> Camera {
            preview.read_with(self.cx, |preview, cx| preview.viewport().read(cx).camera())
        }
    }

    fn unit_cube() -> Option<MeshSummary> {
        Some(MeshSummary {
            triangles: 12,
            bounds: Aabb {
                min: Vec3::ZERO,
                max: Vec3::ONE,
            },
        })
    }

    #[gpui::test]
    async fn the_eye_button_previews_stl_files_open_as_text(cx: &mut TestAppContext) {
        let mut test = test_workspace(
            &[
                ("cube.stl", fixture("cube_ascii.stl")),
                ("notes.txt", b"Notes\n".to_vec()),
            ],
            cx,
        )
        .await;
        let notes = test.open("notes.txt").await;
        let cube = test.open("cube.stl").await;
        let provider = test.cx.update(|_, cx| {
            assert!(preview_registry::provider_for(notes.as_ref(), cx).is_none());
            preview_registry::provider_for(cube.as_ref(), cx).expect("STL has a preview")
        });
        assert_eq!(provider.id(), "mesh-viewer-preview");
        assert_eq!(provider.tooltip(), "Preview 3D Model");
        assert_eq!(provider.open_action().name(), "mesh_viewer::OpenPreview");

        test.workspace.update_in(test.cx, |workspace, window, cx| {
            preview_registry::open_preview(
                provider.as_ref(),
                cube.as_ref(),
                PreviewPlacement::InPane,
                workspace,
                window,
                cx,
            )
        });
        test.cx.run_until_parked();

        let preview = test.only_preview();
        preview.read_with(test.cx, |preview, _| {
            assert_eq!(preview.summary(), unit_cube());
            assert_eq!(preview.error(), None);
            assert!(!preview.is_loading());
        });
        assert_eq!(
            test.camera(&preview),
            Camera::framing(unit_cube().expect("cube").bounds)
        );
        test.cx.update(|window, cx| {
            assert!(preview.focus_handle(cx).contains_focused(window, cx));
            let preview = preview.read(cx);
            assert_eq!(preview.tab_content_text(0, cx), "Preview cube.stl");
            assert_eq!(
                preview.tab_tooltip_text(cx).expect("tooltip"),
                format!("{}\n12 triangles, 1 × 1 × 1", path!("/project/cube.stl"))
            );
        });
    }

    #[gpui::test]
    async fn the_action_previews_binary_files_zed_cannot_edit(cx: &mut TestAppContext) {
        // Its header starts with "solid", like ASCII STL: only its length
        // tells it apart.
        let mut test =
            test_workspace(&[("cube.stl", fixture("cube_binary_solid_header.stl"))], cx).await;
        let item = test.open("cube.stl").await;
        assert!(item.downcast::<InvalidItemView>().is_some());

        test.dispatch(OpenPreview);

        let preview = test.only_preview();
        assert_eq!(
            preview.read_with(test.cx, |preview, _| preview.summary()),
            unit_cube()
        );
    }

    #[gpui::test]
    async fn the_action_ignores_other_files(cx: &mut TestAppContext) {
        let mut test = test_workspace(&[("notes.txt", b"Notes\n".to_vec())], cx).await;
        test.open("notes.txt").await;

        test.dispatch(OpenPreview);
        test.dispatch(OpenPreviewToTheSide);

        assert!(test.previews().is_empty());
    }

    #[gpui::test]
    async fn opening_again_reuses_the_preview_and_to_the_side_splits(cx: &mut TestAppContext) {
        let mut test = test_workspace(&[("cube.stl", fixture("cube_ascii.stl"))], cx).await;
        test.open("cube.stl").await;
        test.dispatch(OpenPreviewToTheSide);
        assert_eq!(test.previews().len(), 1);
        let panes = test
            .workspace
            .read_with(test.cx, |workspace, _| workspace.panes().len());
        assert_eq!(panes, 2, "the preview opens in a split");

        test.workspace.update_in(test.cx, |workspace, window, cx| {
            let first_pane = workspace.panes()[0].clone();
            window.focus(&first_pane.focus_handle(cx), cx);
        });
        test.dispatch(OpenPreviewToTheSide);

        assert_eq!(test.previews().len(), 1, "the open preview is reused");
    }

    #[gpui::test]
    async fn a_changed_file_reloads_and_keeps_the_camera(cx: &mut TestAppContext) {
        let mut test = test_workspace(&[("cube.stl", fixture("cube_binary.stl"))], cx).await;
        test.open("cube.stl").await;
        test.dispatch(OpenPreview);
        let preview = test.only_preview();
        let moved = Camera::default()
            .orbit(1., 0.2)
            .pan([30., 10.].into(), 400.);
        preview.update(test.cx, |preview, cx| {
            preview
                .viewport()
                .update(cx, |viewport, cx| viewport.set_camera(moved, cx))
        });

        test.fs
            .insert_file(path!("/project/cube.stl"), ONE_TRIANGLE.as_bytes().to_vec())
            .await;
        test.cx.run_until_parked();

        let summary = preview.read_with(test.cx, |preview, _| preview.summary());
        assert_eq!(
            summary,
            Some(MeshSummary {
                triangles: 1,
                bounds: Aabb {
                    min: Vec3::ZERO,
                    max: Vec3::new(2., 3., 0.),
                },
            })
        );
        assert_eq!(test.camera(&preview), moved);
    }

    #[gpui::test]
    async fn a_corrupt_file_says_which_file_and_why(cx: &mut TestAppContext) {
        let mut test = test_workspace(&[("truncated.stl", fixture("truncated.stl"))], cx).await;
        test.open("truncated.stl").await;
        test.dispatch(OpenPreview);

        let preview = test.only_preview();
        preview.read_with(test.cx, |preview, _| {
            assert_eq!(
                preview.error().map(|error| error.as_ref()),
                Some(
                    "Couldn't open truncated.stl: \
                     the file says it holds 12 triangles but ends inside triangle 5"
                )
            );
            assert_eq!(preview.summary(), None);
        });
        assert!(test.cx.debug_bounds("mesh-display-error").is_some());
    }

    #[gpui::test]
    async fn a_failed_reload_keeps_the_last_mesh_until_a_good_one(cx: &mut TestAppContext) {
        let mut test = test_workspace(&[("cube.stl", fixture("cube_ascii.stl"))], cx).await;
        test.open("cube.stl").await;
        test.dispatch(OpenPreview);
        let preview = test.only_preview();

        test.fs
            .insert_file(path!("/project/cube.stl"), fixture("bad_vertex.stl"))
            .await;
        test.cx.run_until_parked();
        preview.read_with(test.cx, |preview, _| {
            assert_eq!(preview.summary(), unit_cube());
            assert!(
                preview
                    .error()
                    .is_some_and(|error| error.contains("line 13"))
            );
        });
        let preview_bounds = test.cx.debug_bounds("mesh-display").expect("rendered");
        let error_bounds = test
            .cx
            .debug_bounds("mesh-display-error")
            .expect("rendered");
        assert_eq!(
            error_bounds.bottom(),
            preview_bounds.bottom(),
            "the error sits below the mesh"
        );
        assert!(error_bounds.size.height < preview_bounds.size.height / 2.);

        test.fs
            .insert_file(path!("/project/cube.stl"), ONE_TRIANGLE.as_bytes().to_vec())
            .await;
        test.cx.run_until_parked();
        preview.read_with(test.cx, |preview, _| {
            assert_eq!(preview.summary().map(|summary| summary.triangles), Some(1));
            assert_eq!(preview.error(), None);
        });
        assert!(test.cx.debug_bounds("mesh-display-error").is_none());
    }

    #[gpui::test]
    async fn the_plugin_registers_itself(cx: &mut TestAppContext) {
        let plugin = MeshViewerPlugin;
        assert_eq!(plugin.id(), "mesh-viewer");
        assert_eq!(plugin.display_name(), "Mesh Viewer");
        cx.update(|cx| {
            AppState::test(cx);
            plugin.init(cx);
        });
        assert!(cx.update(|cx| cx.has_global::<preview_registry::PreviewRegistry>()));
    }
}
