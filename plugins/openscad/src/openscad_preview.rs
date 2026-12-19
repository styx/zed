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
use ui::Icon;
use workspace::item::Item;

use crate::diagnostics::ModelDiagnostics;
use crate::export::OpenScad;
use crate::messages::Message;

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
    _buffer_events: Subscription,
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
        let mut preview = Self {
            display: MeshDisplay::new(cx),
            buffer,
            openscad,
            render: None,
            diagnostics: ModelDiagnostics::new(project, cx),
            _buffer_events: buffer_events,
            _clear_diagnostics: clear_diagnostics,
        };
        preview.schedule(None, cx);
        preview
    }

    pub fn buffer(&self) -> &Entity<Buffer> {
        &self.buffer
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
            let Ok((source, directory)) = this.update(cx, |this, cx| {
                this.display.set_progress(Some(Progress::Busy));
                cx.notify();
                let directory = this
                    .abs_path(cx)
                    .and_then(|path| path.parent().map(Path::to_path_buf));
                (this.buffer.read(cx).text(), directory)
            }) else {
                return;
            };
            let (rendered, messages) = cx
                .background_spawn(async move {
                    let export = openscad.export_stl(source, directory.as_deref()).await;
                    let rendered = export
                        .stl
                        .map_err(anyhow::Error::from)
                        .and_then(|stl| load_stl(stl.as_slice(), stl.len() as u64));
                    (rendered, export.messages)
                })
                .await;
            this.update(cx, |this, cx| this.finish(rendered, &messages, cx))
                .ok();
        }));
        cx.notify();
    }

    fn finish(
        &mut self,
        rendered: anyhow::Result<(MeshData, MeshSummary)>,
        messages: &[Message],
        cx: &mut Context<Self>,
    ) {
        self.render = None;
        if let Some(root) = self.abs_path(cx) {
            self.diagnostics.publish(messages, &root, cx);
        }
        let file_name = self.file_name(cx);
        // openscad reads the source from stdin, so its messages name it that.
        let rendered = rendered.map_err(|error| {
            anyhow::Error::msg(format!("{error:#}").replace("<stdin>", &file_name))
        });
        self.display
            .finish(rendered, &format!("Couldn't preview {file_name}"), cx);
        cx.notify();
    }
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
        self.display.render(cx)
    }
}
