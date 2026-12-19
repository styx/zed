//! A live 3D preview of OpenSCAD files: the `openscad` program renders the
//! buffer in the background after each pause in typing and on each save, and
//! the model shows in a viewport next to it. Opened like the Markdown
//! preview: from the eye button of an editor showing a `.scad` file, or with
//! `openscad::OpenPreview`.

mod customizer;
mod diagnostics;
mod export;
mod messages;
mod openscad_preview;
mod parameter_sets;
mod parameters;

use gpui::{Action, App, AppContext as _, Context, Entity, Global, SharedString, Window, actions};
use language::Buffer;
use multi_buffer::MultiBuffer;
use native_plugin::NativePlugin;
use preview_registry::{PreviewPlacement, PreviewProvider};
use workspace::{Pane, Workspace, item::ItemHandle};

pub use export::{BINARY_VARIABLE, ExportError, OpenScad};
pub use openscad_preview::OpenScadPreview;

actions!(
    openscad,
    [
        /// Opens a live 3D preview of the active OpenSCAD file in the same pane.
        OpenPreview,
        /// Opens a live 3D preview of the active OpenSCAD file in the pane to the right.
        OpenPreviewToTheSide,
        /// Hides or shows the customizer of the focused OpenSCAD preview.
        ToggleCustomizer,
    ]
);

/// The plugin, for `zed_plugins`.
pub struct OpenScadPlugin;

impl NativePlugin for OpenScadPlugin {
    fn id(&self) -> &'static str {
        "openscad"
    }

    fn display_name(&self) -> &'static str {
        "OpenSCAD"
    }

    fn init(&self, cx: &mut App) {
        init(OpenScad::from_env(), cx);
    }
}

/// The `openscad` program new previews run.
struct Program(OpenScad);

impl Global for Program {}

pub fn init(openscad: OpenScad, cx: &mut App) {
    cx.set_global(Program(openscad));
    preview_registry::register(OpenScadPreviewProvider, cx);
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

struct OpenScadPreviewProvider;

impl PreviewProvider for OpenScadPreviewProvider {
    fn id(&self) -> &'static str {
        "openscad-preview"
    }

    fn tooltip(&self) -> SharedString {
        "Preview OpenSCAD Model".into()
    }

    fn open_action(&self) -> Box<dyn Action> {
        Box::new(OpenPreview)
    }

    fn can_preview(&self, item: &dyn ItemHandle, cx: &App) -> bool {
        scad_buffer(item, cx).is_some()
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
        if let Some(buffer) = scad_buffer(item, cx) {
            open_preview(buffer, placement, pane, workspace, window, cx);
        }
    }
}

/// The buffer of an editor showing a local `.scad` file. `openscad` runs
/// where Zed runs, so remote files get no preview.
fn scad_buffer(item: &dyn ItemHandle, cx: &App) -> Option<Entity<Buffer>> {
    let buffer = item.act_as::<MultiBuffer>(cx)?.read(cx).as_singleton()?;
    let path = buffer.read(cx).file()?.as_local()?.abs_path(cx);
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("scad"))
        .then_some(buffer)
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
    let Some(buffer) = scad_buffer(item.as_ref(), cx) else {
        return;
    };
    let pane = workspace.active_pane().clone();
    open_preview(buffer, placement, pane, workspace, window, cx);
}

/// Shows the preview of `buffer` in `pane` or the pane to its right,
/// reusing one already open there.
fn open_preview(
    buffer: Entity<Buffer>,
    placement: PreviewPlacement,
    pane: Entity<Pane>,
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let (pane, focus) = match placement {
        PreviewPlacement::InPane => (pane, true),
        PreviewPlacement::ToTheSide => (workspace.adjacent_pane_of(&pane, window, cx), false),
    };
    let existing = pane
        .read(cx)
        .items_of_type::<OpenScadPreview>()
        .find(|preview| preview.read(cx).buffer() == &buffer);
    let preview = match existing {
        Some(preview) => preview,
        None => {
            let openscad = cx.global::<Program>().0.clone();
            let project = workspace.project().clone();
            cx.new(|cx| OpenScadPreview::new(buffer, openscad, &project, cx))
        }
    };
    pane.update(cx, |pane, cx| {
        pane.add_item(Box::new(preview), focus, focus, None, window, cx)
    });
}

#[cfg(all(test, target_os = "linux"))]
mod tests;
