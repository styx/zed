//! A compile-time interface for features that are built into Zed but kept out
//! of its core crates.
//!
//! A native plugin is an ordinary crate that implements [`NativePlugin`]. The
//! binary hands every plugin it was compiled with to [`init`] once, at
//! startup, after settings, languages and the workspace are initialised.
//! There is no dynamic loading: Rust has no stable ABI, and GPUI types cross
//! every boundary, so a plugin is linked into Zed like any other crate.
//!
//! # Contract
//!
//! - [`NativePlugin::init`] runs once, on the main thread, with the
//!   application context. Register there whatever a core crate would register
//!   in its own `init`: actions and their handlers, settings, project items,
//!   workspace observers, panels, preview providers.
//! - Plugins depend on Zed's library crates (`gpui`, `ui`, `workspace`,
//!   `editor`, `project`, `settings`, ...) and on this crate. They must not
//!   depend on the `zed` binary crate: the binary depends on them.
//! - Ids are stable, unique and kebab-case. Users disable a plugin with
//!   `"native_plugins": { "<id>": { "enabled": false } }`; this is read once,
//!   so a change takes effect after a restart. When two plugins share an id,
//!   the first one listed is loaded and the other is skipped.

mod native_plugins_modal;

use std::sync::Arc;

use collections::HashSet;
use gpui::{App, Global};
use settings::{RegisterSetting, Settings};

pub use native_plugins_modal::{NativePluginsModal, ShowNativePlugins};

/// A feature compiled into Zed that initialises itself through this
/// interface rather than being wired into `main.rs` by hand.
pub trait NativePlugin: Send + Sync + 'static {
    /// Stable, unique, kebab-case id used in settings and logs, for example
    /// `"mesh-viewer"`.
    fn id(&self) -> &'static str;

    /// Human-readable name, shown in the list of native plugins.
    fn display_name(&self) -> &'static str;

    /// Called once on the main thread at startup, after settings, languages
    /// and the workspace are initialised. Register actions, settings, project
    /// items, panels and preview providers here.
    fn init(&self, cx: &mut App);
}

/// What happened to a plugin compiled into Zed at startup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PluginState {
    /// Its `init` ran.
    Loaded,
    /// The user disabled it in settings, so its `init` did not run.
    Disabled,
    /// A plugin listed earlier has the same id, so its `init` did not run.
    DuplicateId,
}

/// Every plugin compiled into Zed, in the order the binary listed them, with
/// what became of it at startup.
pub struct NativePlugins {
    plugins: Vec<(Arc<dyn NativePlugin>, PluginState)>,
}

impl Global for NativePlugins {}

impl NativePlugins {
    fn classify(plugins: Vec<Arc<dyn NativePlugin>>, is_enabled: impl Fn(&str) -> bool) -> Self {
        let mut seen_ids = HashSet::default();
        let plugins = plugins
            .into_iter()
            .map(|plugin| {
                let state = if !seen_ids.insert(plugin.id()) {
                    PluginState::DuplicateId
                } else if is_enabled(plugin.id()) {
                    PluginState::Loaded
                } else {
                    PluginState::Disabled
                };
                (plugin, state)
            })
            .collect();
        Self { plugins }
    }

    /// Every plugin compiled into Zed, with its state.
    pub fn all(&self) -> impl Iterator<Item = (&dyn NativePlugin, PluginState)> {
        self.plugins
            .iter()
            .map(|(plugin, state)| (plugin.as_ref(), *state))
    }
}

/// Which plugins the user turned off, read once at startup.
#[derive(Clone, Debug, Default, RegisterSetting)]
pub struct NativePluginSettings {
    disabled: HashSet<String>,
}

impl NativePluginSettings {
    pub fn is_enabled(&self, id: &str) -> bool {
        !self.disabled.contains(id)
    }
}

impl Settings for NativePluginSettings {
    fn from_settings(content: &settings::SettingsContent) -> Self {
        Self {
            disabled: content
                .native_plugins
                .iter()
                .flatten()
                .filter(|(_, plugin)| plugin.enabled == Some(false))
                .map(|(id, _)| id.clone())
                .collect(),
        }
    }
}

/// Initialises every enabled plugin, in order. Call once at startup; later
/// calls log an error and do nothing.
pub fn init(plugins: Vec<Arc<dyn NativePlugin>>, cx: &mut App) {
    if cx.has_global::<NativePlugins>() {
        log::error!("native plugins were already initialised; ignoring the second call");
        return;
    }

    let settings = NativePluginSettings::get_global(cx);
    let registry = NativePlugins::classify(plugins, |id| settings.is_enabled(id));
    let mut to_load = Vec::new();
    for (plugin, state) in &registry.plugins {
        match state {
            PluginState::Loaded => to_load.push(plugin.clone()),
            PluginState::Disabled => {
                log::info!("native plugin {:?} is disabled in settings", plugin.id());
            }
            PluginState::DuplicateId => log::error!(
                "native plugin {:?} ({}) has the id of an earlier plugin; skipping it",
                plugin.id(),
                plugin.display_name()
            ),
        }
    }
    if !registry.plugins.is_empty() {
        native_plugins_modal::init(cx);
    }
    cx.set_global(registry);

    for plugin in to_load {
        let span = ztracing::info_span!("native_plugin_init", plugin = plugin.id());
        let _enter = span.enter();
        plugin.init(cx);
    }
}

/// The plugins whose `init` ran.
pub fn loaded(cx: &App) -> impl Iterator<Item = &dyn NativePlugin> {
    cx.try_global::<NativePlugins>()
        .into_iter()
        .flat_map(NativePlugins::all)
        .filter(|(_, state)| *state == PluginState::Loaded)
        .map(|(plugin, _)| plugin)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Entity, TestAppContext, UpdateGlobal as _, actions};
    use project::Project;
    use settings::{NativePluginSettingsContent, SettingsStore};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use workspace::{AppState, MultiWorkspace, Workspace};

    actions!(native_plugin_test, [Greet]);

    struct GreetingPlugin {
        id: &'static str,
        greetings: Arc<AtomicUsize>,
    }

    impl GreetingPlugin {
        fn new(id: &'static str) -> (Arc<dyn NativePlugin>, Arc<AtomicUsize>) {
            let greetings = Arc::new(AtomicUsize::new(0));
            let plugin = Arc::new(Self {
                id,
                greetings: greetings.clone(),
            });
            (plugin, greetings)
        }
    }

    impl NativePlugin for GreetingPlugin {
        fn id(&self) -> &'static str {
            self.id
        }

        fn display_name(&self) -> &'static str {
            "Greeting"
        }

        fn init(&self, cx: &mut App) {
            let greetings = self.greetings.clone();
            cx.on_action(move |_: &Greet, _| {
                greetings.fetch_add(1, Ordering::SeqCst);
            });
        }
    }

    fn init_settings(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let store = SettingsStore::test(cx);
            cx.set_global(store);
        });
    }

    fn disable(id: &str, cx: &mut TestAppContext) {
        let id = id.to_string();
        cx.update(|cx| {
            SettingsStore::update_global(cx, |store: &mut SettingsStore, cx| {
                store.update_user_settings(cx, |content| {
                    content.native_plugins.get_or_insert_default().insert(
                        id,
                        NativePluginSettingsContent {
                            enabled: Some(false),
                        },
                    );
                });
            });
        });
    }

    fn loaded_ids(cx: &mut TestAppContext) -> Vec<&'static str> {
        cx.update(|cx| loaded(cx).map(|plugin| plugin.id()).collect())
    }

    fn states(cx: &mut TestAppContext) -> Vec<(&'static str, PluginState)> {
        cx.update(|cx| {
            cx.global::<NativePlugins>()
                .all()
                .map(|(plugin, state)| (plugin.id(), state))
                .collect()
        })
    }

    #[gpui::test]
    fn test_enabled_plugin_registers_its_actions(cx: &mut TestAppContext) {
        init_settings(cx);
        let (plugin, greetings) = GreetingPlugin::new("greeting");

        cx.update(|cx| init(vec![plugin], cx));
        cx.update(|cx| cx.dispatch_action(&Greet));

        assert_eq!(greetings.load(Ordering::SeqCst), 1);
        assert_eq!(loaded_ids(cx), ["greeting"]);
    }

    #[gpui::test]
    fn test_disabled_plugin_is_not_initialised(cx: &mut TestAppContext) {
        init_settings(cx);
        disable("greeting", cx);
        let (plugin, greetings) = GreetingPlugin::new("greeting");

        cx.update(|cx| init(vec![plugin], cx));
        cx.update(|cx| cx.dispatch_action(&Greet));

        assert_eq!(greetings.load(Ordering::SeqCst), 0);
        assert_eq!(loaded_ids(cx), Vec::<&str>::new());
        assert_eq!(states(cx), [("greeting", PluginState::Disabled)]);
    }

    #[gpui::test]
    fn test_disabling_one_plugin_keeps_the_others(cx: &mut TestAppContext) {
        init_settings(cx);
        disable("first", cx);
        let (first, first_greetings) = GreetingPlugin::new("first");
        let (second, second_greetings) = GreetingPlugin::new("second");

        cx.update(|cx| init(vec![first, second], cx));
        cx.update(|cx| cx.dispatch_action(&Greet));

        assert_eq!(first_greetings.load(Ordering::SeqCst), 0);
        assert_eq!(second_greetings.load(Ordering::SeqCst), 1);
        assert_eq!(loaded_ids(cx), ["second"]);
    }

    #[gpui::test]
    fn test_duplicate_id_keeps_the_first_plugin(cx: &mut TestAppContext) {
        init_settings(cx);
        let (first, first_greetings) = GreetingPlugin::new("greeting");
        let (second, second_greetings) = GreetingPlugin::new("greeting");

        cx.update(|cx| init(vec![first, second], cx));
        cx.update(|cx| cx.dispatch_action(&Greet));

        assert_eq!(first_greetings.load(Ordering::SeqCst), 1);
        assert_eq!(second_greetings.load(Ordering::SeqCst), 0);
        assert_eq!(
            states(cx),
            [
                ("greeting", PluginState::Loaded),
                ("greeting", PluginState::DuplicateId),
            ]
        );
    }

    #[gpui::test]
    fn test_second_init_changes_nothing(cx: &mut TestAppContext) {
        init_settings(cx);
        let (plugin, greetings) = GreetingPlugin::new("greeting");
        let (late_plugin, late_greetings) = GreetingPlugin::new("late");

        cx.update(|cx| init(vec![plugin.clone()], cx));
        cx.update(|cx| init(vec![plugin, late_plugin], cx));
        cx.update(|cx| cx.dispatch_action(&Greet));

        assert_eq!(greetings.load(Ordering::SeqCst), 1);
        assert_eq!(late_greetings.load(Ordering::SeqCst), 0);
        assert_eq!(loaded_ids(cx), ["greeting"]);
    }

    #[gpui::test]
    fn test_loaded_is_empty_before_init(cx: &mut TestAppContext) {
        init_settings(cx);
        assert_eq!(loaded_ids(cx), Vec::<&str>::new());
    }

    async fn open_workspace(
        app_state: Arc<AppState>,
        cx: &mut TestAppContext,
    ) -> (Entity<Workspace>, &mut gpui::VisualTestContext) {
        let project = Project::test(app_state.fs.clone(), [], cx).await;
        let (multi_workspace, cx) =
            cx.add_window_view(|window, cx| MultiWorkspace::test_new(project, window, cx));
        let workspace =
            multi_workspace.read_with(cx, |multi_workspace, _| multi_workspace.workspace().clone());
        (workspace, cx)
    }

    #[gpui::test]
    async fn test_show_native_plugins_lists_every_plugin(cx: &mut TestAppContext) {
        let app_state = cx.update(AppState::test);
        disable("second", cx);
        let (first, _) = GreetingPlugin::new("first");
        let (second, _) = GreetingPlugin::new("second");
        cx.update(|cx| init(vec![first, second], cx));
        let (workspace, cx) = open_workspace(app_state, cx).await;

        cx.dispatch_action(ShowNativePlugins);

        let rows = workspace.update(cx, |workspace, cx| {
            workspace
                .active_modal::<NativePluginsModal>(cx)
                .expect("the modal is open")
                .read(cx)
                .rows()
        });
        assert_eq!(
            rows,
            [
                ("Greeting".into(), "first".into(), PluginState::Loaded),
                ("Greeting".into(), "second".into(), PluginState::Disabled),
            ]
        );
    }

    #[gpui::test]
    async fn test_cancel_closes_the_native_plugins_modal(cx: &mut TestAppContext) {
        let app_state = cx.update(AppState::test);
        let (plugin, _) = GreetingPlugin::new("greeting");
        cx.update(|cx| init(vec![plugin], cx));
        let (workspace, cx) = open_workspace(app_state, cx).await;

        cx.dispatch_action(ShowNativePlugins);
        cx.dispatch_action(menu::Cancel);

        workspace.update(cx, |workspace, cx| {
            assert!(workspace.active_modal::<NativePluginsModal>(cx).is_none());
        });
    }

    #[gpui::test]
    async fn test_show_native_plugins_is_absent_without_plugins(cx: &mut TestAppContext) {
        let app_state = cx.update(AppState::test);
        cx.update(|cx| init(Vec::new(), cx));
        let (workspace, cx) = open_workspace(app_state, cx).await;

        cx.dispatch_action(ShowNativePlugins);

        workspace.update(cx, |workspace, cx| {
            assert!(workspace.active_modal::<NativePluginsModal>(cx).is_none());
        });
    }
}
