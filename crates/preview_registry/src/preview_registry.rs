//! Previews offered by the eye button in the quick action bar.
//!
//! Each preview type registers a [`PreviewProvider`]. For the active pane
//! item, the first registered provider that can preview it supplies the
//! button's tooltip and opens the preview when the button is clicked.

use std::sync::Arc;

use gpui::{Action, AnyElement, App, Context, Entity, Global, Modifiers, WeakEntity, Window};
use ui::{Tooltip, prelude::*, text_for_keystroke};
use workspace::{Pane, Workspace, item::ItemHandle};

/// Where a preview opens, relative to the pane of the item it previews.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewPlacement {
    /// In the item's own pane.
    InPane,
    /// In the pane next to the item's pane, splitting if there is none.
    ToTheSide,
}

impl PreviewPlacement {
    /// Alt-click opens the preview to the side, a plain click in the pane.
    pub fn for_modifiers(modifiers: Modifiers) -> Self {
        if modifiers.alt {
            Self::ToTheSide
        } else {
            Self::InPane
        }
    }
}

/// A preview type the quick action bar can offer for some pane items.
pub trait PreviewProvider: 'static {
    /// Unique id, also used as the button's element id.
    fn id(&self) -> &'static str;

    /// Tooltip title of the button, such as "Preview Markdown".
    fn tooltip(&self) -> SharedString;

    /// Action whose key binding the tooltip shows.
    fn open_action(&self) -> Box<dyn Action>;

    /// Whether this provider can preview `item`. Called on every render of
    /// the quick action bar, so it must be cheap.
    fn can_preview(&self, item: &dyn ItemHandle, cx: &App) -> bool;

    /// Opens the preview of `item`, whose pane is `pane`.
    fn open(
        &self,
        item: &dyn ItemHandle,
        placement: PreviewPlacement,
        workspace: &mut Workspace,
        pane: Entity<Pane>,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    );
}

/// The registered providers, in registration order, which is their priority.
#[derive(Default)]
pub struct PreviewRegistry {
    providers: Vec<Arc<dyn PreviewProvider>>,
}

impl Global for PreviewRegistry {}

/// Adds `provider` after every provider registered before it. A provider
/// whose id is already registered is logged and ignored.
pub fn register(provider: impl PreviewProvider, cx: &mut App) {
    let registry = cx.default_global::<PreviewRegistry>();
    let id = provider.id();
    if registry
        .providers
        .iter()
        .any(|existing| existing.id() == id)
    {
        log::error!("preview provider {id:?} is already registered; ignoring the second one");
        return;
    }
    registry.providers.push(Arc::new(provider));
}

/// The first registered provider that can preview `item`.
pub fn provider_for(item: &dyn ItemHandle, cx: &App) -> Option<Arc<dyn PreviewProvider>> {
    cx.try_global::<PreviewRegistry>()?
        .providers
        .iter()
        .find(|provider| provider.can_preview(item, cx))
        .cloned()
}

/// The eye button for `item`, or `None` when no provider can preview it.
pub fn preview_button(
    item: &dyn ItemHandle,
    workspace: WeakEntity<Workspace>,
    cx: &App,
) -> Option<AnyElement> {
    let provider = provider_for(item, cx)?;
    let item = item.boxed_clone();
    let button = IconButton::new(provider.id(), IconName::Eye)
        .icon_size(IconSize::Small)
        .style(ButtonStyle::Subtle)
        .tooltip({
            let provider = provider.clone();
            move |_window, cx| {
                let open_action = provider.open_action();
                Tooltip::with_meta(
                    provider.tooltip(),
                    Some(open_action.as_ref()),
                    format!(
                        "{} to open in a split",
                        text_for_keystroke(&Modifiers::alt(), "click", cx)
                    ),
                    cx,
                )
            }
        })
        .on_click(move |_, window, cx| {
            let Some(workspace) = workspace.upgrade() else {
                return;
            };
            let placement = PreviewPlacement::for_modifiers(window.modifiers());
            workspace.update(cx, |workspace, cx| {
                open_preview(
                    provider.as_ref(),
                    item.as_ref(),
                    placement,
                    workspace,
                    window,
                    cx,
                );
            });
        });
    Some(button.into_any_element())
}

/// Opens the preview of `item` through `provider`, in or next to the pane
/// that holds `item`, as the button does. Does nothing when no pane holds it.
pub fn open_preview(
    provider: &dyn PreviewProvider,
    item: &dyn ItemHandle,
    placement: PreviewPlacement,
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let Some(pane) = workspace.pane_for(item) else {
        return;
    };
    provider.open(item, placement, workspace, pane, window, cx);
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{EventEmitter, TestAppContext, VisualTestContext, actions};
    use project::Project;
    use settings::SettingsStore;
    use std::{cell::RefCell, rc::Rc};
    use workspace::{
        AppState, MultiWorkspace, ToolbarItemEvent, ToolbarItemLocation, ToolbarItemView,
        item::test::TestItem,
    };

    actions!(preview_registry_test, [OpenTestPreview]);

    type Opened = Rc<RefCell<Vec<(PreviewPlacement, Entity<Pane>)>>>;

    /// Previews `TestItem`s whose label is `label`, and records each open.
    struct TestProvider {
        id: &'static str,
        label: &'static str,
        opened: Opened,
    }

    impl TestProvider {
        fn new(id: &'static str, label: &'static str) -> (Self, Opened) {
            let opened = Opened::default();
            let provider = Self {
                id,
                label,
                opened: opened.clone(),
            };
            (provider, opened)
        }
    }

    impl PreviewProvider for TestProvider {
        fn id(&self) -> &'static str {
            self.id
        }

        fn tooltip(&self) -> SharedString {
            "Preview Test".into()
        }

        fn open_action(&self) -> Box<dyn Action> {
            Box::new(OpenTestPreview)
        }

        fn can_preview(&self, item: &dyn ItemHandle, cx: &App) -> bool {
            item.downcast::<TestItem>()
                .is_some_and(|item| item.read(cx).label == self.label)
        }

        fn open(
            &self,
            _item: &dyn ItemHandle,
            placement: PreviewPlacement,
            _workspace: &mut Workspace,
            pane: Entity<Pane>,
            _window: &mut Window,
            _cx: &mut Context<Workspace>,
        ) {
            self.opened.borrow_mut().push((placement, pane));
        }
    }

    /// Stands in for the quick action bar: shows the preview button of the
    /// active item of the pane whose toolbar it is in.
    struct PreviewBar {
        workspace: WeakEntity<Workspace>,
        active_item: Option<Box<dyn ItemHandle>>,
    }

    impl EventEmitter<ToolbarItemEvent> for PreviewBar {}

    impl Render for PreviewBar {
        fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div().debug_selector(|| "PREVIEW_BAR".into()).children(
                self.active_item
                    .as_ref()
                    .and_then(|item| preview_button(item.as_ref(), self.workspace.clone(), cx)),
            )
        }
    }

    impl ToolbarItemView for PreviewBar {
        fn set_active_pane_item(
            &mut self,
            active_pane_item: Option<&dyn ItemHandle>,
            _window: &mut Window,
            _cx: &mut Context<Self>,
        ) -> ToolbarItemLocation {
            self.active_item = active_pane_item.map(|item| item.boxed_clone());
            ToolbarItemLocation::PrimaryRight
        }
    }

    fn init_test(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let store = SettingsStore::test(cx);
            cx.set_global(store);
        });
    }

    /// Opens a workspace whose pane shows a `TestItem` labelled `label`, with a
    /// `PreviewBar` in the pane's toolbar.
    async fn open_item<'a>(
        label: &'static str,
        cx: &'a mut TestAppContext,
    ) -> (
        Entity<Workspace>,
        Entity<Pane>,
        Box<dyn ItemHandle>,
        &'a mut VisualTestContext,
    ) {
        let app_state = cx.update(AppState::test);
        let project = Project::test(app_state.fs.clone(), [], cx).await;
        let (multi_workspace, cx) =
            cx.add_window_view(|window, cx| MultiWorkspace::test_new(project, window, cx));
        let workspace =
            multi_workspace.read_with(cx, |multi_workspace, _| multi_workspace.workspace().clone());
        let item: Box<dyn ItemHandle> = Box::new(cx.new(|cx| TestItem::new(cx).with_label(label)));
        let pane = workspace.update_in(cx, |workspace, window, cx| {
            let pane = workspace.active_pane().clone();
            let workspace_handle = cx.weak_entity();
            let bar = cx.new(|_| PreviewBar {
                workspace: workspace_handle,
                active_item: None,
            });
            pane.update(cx, |pane, cx| {
                pane.toolbar()
                    .update(cx, |toolbar, cx| toolbar.add_item(bar, window, cx));
            });
            workspace.add_item_to_active_pane(item.boxed_clone(), None, true, window, cx);
            pane
        });
        cx.run_until_parked();
        (workspace, pane, item, cx)
    }

    #[gpui::test]
    async fn no_provider_without_registrations(cx: &mut TestAppContext) {
        init_test(cx);
        let (_, _, item, cx) = open_item("a.test", cx).await;
        cx.update(|_, cx| assert!(provider_for(item.as_ref(), cx).is_none()));
    }

    #[gpui::test]
    async fn first_matching_provider_wins(cx: &mut TestAppContext) {
        init_test(cx);
        cx.update(|cx| {
            register(TestProvider::new("other", "b.test").0, cx);
            register(TestProvider::new("first", "a.test").0, cx);
            register(TestProvider::new("second", "a.test").0, cx);
        });
        let (_, _, item, cx) = open_item("a.test", cx).await;
        let id = cx.update(|_, cx| provider_for(item.as_ref(), cx).map(|provider| provider.id()));
        assert_eq!(id, Some("first"));
    }

    #[gpui::test]
    async fn duplicate_id_keeps_the_first_provider(cx: &mut TestAppContext) {
        init_test(cx);
        let (first, first_opened) = TestProvider::new("test", "b.test");
        let (second, second_opened) = TestProvider::new("test", "a.test");
        cx.update(|cx| {
            register(first, cx);
            register(second, cx);
        });
        let (_, _, item, cx) = open_item("a.test", cx).await;
        cx.update(|_, cx| assert!(provider_for(item.as_ref(), cx).is_none()));
        assert!(first_opened.borrow().is_empty());
        assert!(second_opened.borrow().is_empty());
    }

    #[gpui::test]
    async fn no_button_for_items_no_provider_accepts(cx: &mut TestAppContext) {
        init_test(cx);
        cx.update(|cx| register(TestProvider::new("test", "b.test").0, cx));
        let (workspace, _, item, cx) = open_item("a.test", cx).await;
        let button =
            cx.update(|_, cx| preview_button(item.as_ref(), workspace.downgrade(), cx).is_some());
        assert!(!button);
    }

    #[gpui::test]
    async fn click_opens_the_preview_in_the_items_pane(cx: &mut TestAppContext) {
        init_test(cx);
        let (provider, opened) = TestProvider::new("test", "a.test");
        cx.update(|cx| register(provider, cx));
        let (_, pane, _, cx) = open_item("a.test", cx).await;

        let button = cx
            .debug_bounds("PREVIEW_BAR")
            .expect("preview bar is rendered");
        cx.simulate_click(button.center(), Modifiers::none());

        assert_eq!(*opened.borrow(), vec![(PreviewPlacement::InPane, pane)]);
    }

    #[gpui::test]
    async fn alt_click_opens_the_preview_to_the_side(cx: &mut TestAppContext) {
        init_test(cx);
        let (provider, opened) = TestProvider::new("test", "a.test");
        cx.update(|cx| register(provider, cx));
        let (_, pane, _, cx) = open_item("a.test", cx).await;

        let button = cx
            .debug_bounds("PREVIEW_BAR")
            .expect("preview bar is rendered");
        cx.simulate_click(button.center(), Modifiers::alt());

        assert_eq!(*opened.borrow(), vec![(PreviewPlacement::ToTheSide, pane)]);
    }
}
