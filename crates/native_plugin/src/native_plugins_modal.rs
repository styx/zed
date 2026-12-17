use gpui::{App, DismissEvent, EventEmitter, FocusHandle, Focusable, SharedString, actions};
use ui::prelude::*;
use workspace::{ModalView, Workspace};

use crate::{NativePlugins, PluginState};

actions!(
    zed,
    [
        /// Lists the native plugins compiled into Zed and whether each one is loaded.
        ShowNativePlugins
    ]
);

pub(crate) fn init(cx: &mut App) {
    cx.observe_new(|workspace: &mut Workspace, _, _| {
        workspace.register_action(|workspace, _: &ShowNativePlugins, window, cx| {
            workspace.toggle_modal(window, cx, NativePluginsModal::new);
        });
    })
    .detach();
}

struct PluginRow {
    display_name: SharedString,
    id: SharedString,
    state: PluginState,
}

pub struct NativePluginsModal {
    rows: Vec<PluginRow>,
    focus_handle: FocusHandle,
}

impl NativePluginsModal {
    fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let rows = cx
            .try_global::<NativePlugins>()
            .into_iter()
            .flat_map(NativePlugins::all)
            .map(|(plugin, state)| PluginRow {
                display_name: plugin.display_name().into(),
                id: plugin.id().into(),
                state,
            })
            .collect();
        Self {
            rows,
            focus_handle: cx.focus_handle(),
        }
    }

    /// Display name, id and state of each listed plugin, in the order shown.
    pub fn rows(&self) -> Vec<(SharedString, SharedString, PluginState)> {
        self.rows
            .iter()
            .map(|row| (row.display_name.clone(), row.id.clone(), row.state))
            .collect()
    }

    fn cancel(&mut self, _: &menu::Cancel, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
    }
}

fn state_label(state: PluginState) -> (&'static str, Color) {
    match state {
        PluginState::Loaded => ("Loaded", Color::Success),
        PluginState::Disabled => ("Disabled in settings", Color::Muted),
        PluginState::DuplicateId => ("Skipped: duplicate id", Color::Warning),
    }
}

impl EventEmitter<DismissEvent> for NativePluginsModal {}

impl Focusable for NativePluginsModal {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl ModalView for NativePluginsModal {}

impl Render for NativePluginsModal {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .key_context("NativePluginsModal")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::cancel))
            .elevation_3(cx)
            .w(rems(28.))
            .p_3()
            .gap_2()
            .child(Headline::new("Native Plugins").size(HeadlineSize::Small))
            .children(self.rows.iter().map(|row| {
                let (state, color) = state_label(row.state);
                h_flex()
                    .justify_between()
                    .gap_4()
                    .child(
                        v_flex().child(Label::new(row.display_name.clone())).child(
                            Label::new(row.id.clone())
                                .size(LabelSize::Small)
                                .color(Color::Muted),
                        ),
                    )
                    .child(Label::new(state).size(LabelSize::Small).color(color))
            }))
    }
}
