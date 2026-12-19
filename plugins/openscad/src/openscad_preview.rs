//! The preview item: an OpenSCAD buffer rendered by `openscad`, again after
//! each pause in typing and on each save.

use std::path::{Path, PathBuf};
use std::time::Duration;

use file_icons::FileIcons;
use gpu_viewport::MeshData;
use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement,
    Render, SharedString, Subscription, Task, Window,
};
use language::{Buffer, BufferEvent};
use mesh_viewer::{MeshDisplay, MeshSummary, Progress, load_stl};
use project::Project;
use ui::{Icon, prelude::*};
use util::ResultExt as _;
use workspace::item::Item;

use crate::ToggleCustomizer;
use crate::customizer::{Customizer, CustomizerEvent};
use crate::diagnostics::ModelDiagnostics;
use crate::export::OpenScad;
use crate::messages::Message;
use crate::parameter_sets::{ParameterSet, parameter_sets_path, parse_parameter_sets};
use crate::parameters::Parameter;

/// How long typing has to pause before the model is rendered again.
pub(crate) const DEBOUNCE: Duration = Duration::from_millis(300);

/// A live 3D preview of one OpenSCAD buffer.
pub struct OpenScadPreview {
    buffer: Entity<Buffer>,
    openscad: OpenScad,
    display: MeshDisplay,
    /// The next render: waiting for typing to pause, or running. Dropping
    /// it kills `openscad`, so there is never more than one.
    render: Option<Task<()>>,
    diagnostics: ModelDiagnostics,
    customizer: Entity<Customizer>,
    show_customizer: bool,
    _buffer_events: Subscription,
    _customizer_events: Subscription,
    _clear_diagnostics: Subscription,
}

impl OpenScadPreview {
    pub fn new(
        buffer: Entity<Buffer>,
        openscad: OpenScad,
        project: &Entity<Project>,
        cx: &mut Context<Self>,
    ) -> Self {
        let buffer_events = cx.subscribe(&buffer, |this, _, event, cx| match event {
            BufferEvent::Edited { .. } => this.schedule(Some(DEBOUNCE), cx),
            BufferEvent::Saved => this.schedule(None, cx),
            _ => {}
        });
        let clear_diagnostics = cx.on_release(|this, cx| this.diagnostics.clear(cx));
        let customizer = cx.new(Customizer::new);
        let customizer_events = cx.subscribe(&customizer, |this, _, event, cx| match event {
            CustomizerEvent::Changed { at_once: true } => this.schedule(None, cx),
            CustomizerEvent::Changed { at_once: false } => this.schedule(Some(DEBOUNCE), cx),
        });
        let mut preview = Self {
            display: MeshDisplay::new(cx),
            buffer,
            openscad,
            render: None,
            diagnostics: ModelDiagnostics::new(project, cx),
            customizer,
            show_customizer: true,
            _buffer_events: buffer_events,
            _customizer_events: customizer_events,
            _clear_diagnostics: clear_diagnostics,
        };
        preview.schedule(None, cx);
        preview
    }

    pub fn buffer(&self) -> &Entity<Buffer> {
        &self.buffer
    }

    pub fn customizer(&self) -> &Entity<Customizer> {
        &self.customizer
    }

    pub fn display(&self) -> &MeshDisplay {
        &self.display
    }

    /// Whether a render is waiting for typing to pause or running.
    pub fn is_rendering(&self) -> bool {
        self.render.is_some()
    }

    fn file_name(&self, cx: &App) -> String {
        match self.buffer.read(cx).file() {
            Some(file) => file.file_name(cx).to_string(),
            None => "untitled".to_string(),
        }
    }

    fn abs_path(&self, cx: &App) -> Option<PathBuf> {
        Some(self.buffer.read(cx).file()?.as_local()?.abs_path(cx))
    }

    /// Renders the buffer after `delay`, replacing any render already
    /// waiting or running.
    fn schedule(&mut self, delay: Option<Duration>, cx: &mut Context<Self>) {
        self.display.set_progress(None);
        let openscad = self.openscad.clone();
        self.render = Some(cx.spawn(async move |this, cx| {
            if let Some(delay) = delay {
                cx.background_executor().timer(delay).await;
            }
            let Ok((source, path, definitions)) = this.update(cx, |this, cx| {
                this.display.set_progress(Some(Progress::Busy));
                cx.notify();
                let definitions = this.customizer.read(cx).definitions();
                (this.buffer.read(cx).text(), this.abs_path(cx), definitions)
            }) else {
                return;
            };
            let run = cx.background_spawn(async move {
                let directory = path.as_deref().and_then(Path::parent);
                let (export, parameters) = futures::join!(
                    openscad.export_stl(source.clone(), directory, &definitions),
                    openscad.export_parameters(source, directory),
                );
                let rendered = export
                    .stl
                    .map_err(anyhow::Error::from)
                    .and_then(|stl| load_stl(stl.as_slice(), stl.len() as u64));
                // A model that doesn't parse keeps the parameters it had.
                let parameters = parameters.ok().map(|parameters| {
                    let sets = path.as_deref().map(read_parameter_sets).unwrap_or_default();
                    (parameters, sets)
                });
                Rendered {
                    model: rendered,
                    messages: export.messages,
                    parameters,
                }
            });
            let rendered = run.await;
            this.update(cx, |this, cx| this.finish(rendered, cx)).ok();
        }));
        cx.notify();
    }

    fn finish(&mut self, rendered: Rendered, cx: &mut Context<Self>) {
        self.render = None;
        if let Some(root) = self.abs_path(cx) {
            self.diagnostics.publish(&rendered.messages, &root, cx);
        }
        if let Some((parameters, sets)) = rendered.parameters {
            self.customizer.update(cx, |customizer, cx| {
                customizer.set_parameters(parameters, sets, cx)
            });
        }
        let file_name = self.file_name(cx);
        // openscad reads the source from stdin, so its messages name it that.
        let rendered = rendered.model.map_err(|error| {
            anyhow::Error::msg(format!("{error:#}").replace("<stdin>", &file_name))
        });
        self.display
            .finish(rendered, &format!("Couldn't preview {file_name}"), cx);
        cx.notify();
    }
}

/// What one render gave.
struct Rendered {
    model: anyhow::Result<(MeshData, MeshSummary)>,
    messages: Vec<Message>,
    /// `None` when `openscad` couldn't list them.
    parameters: Option<(Vec<Parameter>, Vec<ParameterSet>)>,
}

/// The parameter sets kept next to `model`: none if there is no such file.
fn read_parameter_sets(model: &Path) -> Vec<ParameterSet> {
    let path = parameter_sets_path(model);
    let Ok(json) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    parse_parameter_sets(&json)
        .map_err(|error| error.context(path.display().to_string()))
        .log_err()
        .unwrap_or_default()
}

impl EventEmitter<()> for OpenScadPreview {}

impl Focusable for OpenScadPreview {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.display.viewport().focus_handle(cx)
    }
}

impl Item for OpenScadPreview {
    type Event = ();

    fn tab_content_text(&self, _detail: usize, cx: &App) -> SharedString {
        format!("Preview {}", self.file_name(cx)).into()
    }

    fn tab_icon(&self, _window: &Window, cx: &App) -> Option<Icon> {
        FileIcons::get_icon(Path::new(&self.file_name(cx)), cx).map(Icon::from_path)
    }

    fn tab_tooltip_text(&self, cx: &App) -> Option<SharedString> {
        let path = self
            .abs_path(cx)
            .map_or_else(|| self.file_name(cx), |path| path.display().to_string());
        Some(match self.display.summary() {
            Some(summary) => format!("{path}\n{}", summary.describe()).into(),
            None => path.into(),
        })
    }

    fn to_item_events(_event: &Self::Event, _f: &mut dyn FnMut(workspace::item::ItemEvent)) {}
}

impl Render for OpenScadPreview {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let customizer = (self.show_customizer
            && !self.customizer.read(cx).parameters().is_empty())
        .then(|| self.customizer.clone());
        h_flex()
            .size_full()
            .on_action(cx.listener(|this, _: &ToggleCustomizer, _, cx| {
                this.show_customizer = !this.show_customizer;
                cx.notify();
            }))
            .child(div().flex_1().h_full().child(self.display.render(cx)))
            .children(customizer)
    }
}
