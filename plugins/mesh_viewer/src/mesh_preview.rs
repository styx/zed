//! The preview item: one STL file in a 3D viewport, reloaded when the file
//! changes on disk.

use std::io::{Seek, SeekFrom};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use file_icons::FileIcons;
use fs::Fs;
use futures::StreamExt;
use futures::channel::mpsc;
use gpu_viewport::{MeshData, Viewport};
use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement,
    Render, SharedString, Task, Window,
};
use ui::Icon;
use workspace::item::Item;

use crate::mesh_display::{MeshDisplay, MeshSummary, Progress, load_stl};
use crate::progress::ProgressReader;

/// How long the file watcher waits for a burst of writes to settle.
const WATCH_LATENCY: Duration = Duration::from_millis(100);

/// A 3D preview of one STL file.
pub struct MeshPreview {
    path: Arc<Path>,
    fs: Arc<dyn Fs>,
    display: MeshDisplay,
    /// The load in progress. Dropping it cancels the parse.
    load: Option<[Task<()>; 2]>,
    _watch: Task<()>,
}

impl MeshPreview {
    pub fn new(path: PathBuf, fs: Arc<dyn Fs>, cx: &mut Context<Self>) -> Self {
        let path: Arc<Path> = path.into();
        let mut preview = Self {
            display: MeshDisplay::new(cx),
            _watch: Self::watch(path.clone(), fs.clone(), cx),
            path,
            fs,
            load: None,
        };
        preview.reload(cx);
        preview
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn viewport(&self) -> &Entity<Viewport> {
        self.display.viewport()
    }

    /// The mesh on screen, if one has loaded.
    pub fn summary(&self) -> Option<MeshSummary> {
        self.display.summary()
    }

    /// Why the last load failed, until one succeeds.
    pub fn error(&self) -> Option<&SharedString> {
        self.display.error()
    }

    pub fn is_loading(&self) -> bool {
        self.load.is_some()
    }

    fn file_name(&self) -> String {
        self.path.file_name().map_or_else(
            || self.path.display().to_string(),
            |name| name.to_string_lossy().into_owned(),
        )
    }

    /// Reloads whenever the file is written. Watches the directory, so
    /// editors that save by renaming a new file into place are seen too.
    fn watch(path: Arc<Path>, fs: Arc<dyn Fs>, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            let Some(directory) = path.parent() else {
                return;
            };
            let (mut events, _watcher) = fs.watch(directory, WATCH_LATENCY).await;
            while let Some(events) = events.next().await {
                if !events.iter().any(|event| *event.path == *path) {
                    continue;
                }
                if this.update(cx, |this, cx| this.reload(cx)).is_err() {
                    break;
                }
            }
        })
    }

    /// Parses the file on the background executor, replacing (and so
    /// cancelling) any load still running.
    fn reload(&mut self, cx: &mut Context<Self>) {
        let (progress_sender, mut progress) = mpsc::unbounded();
        let parse = cx.background_spawn(read_stl(self.fs.clone(), self.path.clone(), {
            move |fraction| match progress_sender.unbounded_send(fraction) {
                Ok(()) => ControlFlow::Continue(()),
                Err(_) => ControlFlow::Break(()),
            }
        }));
        let follow_progress = cx.spawn(async move |this, cx| {
            while let Some(fraction) = progress.next().await {
                let updated = this.update(cx, |this, cx| {
                    if this.load.is_some() {
                        this.display
                            .set_progress(Some(Progress::Fraction(fraction)));
                        cx.notify();
                    }
                });
                if updated.is_err() {
                    break;
                }
            }
        });
        let finish = cx.spawn(async move |this, cx| {
            let mesh = parse.await;
            this.update(cx, |this, cx| {
                this.load = None;
                let failure = format!("Couldn't open {}", this.file_name());
                this.display.finish(mesh, &failure, cx);
                cx.notify();
            })
            .ok();
        });
        self.load = Some([follow_progress, finish]);
        self.display.set_progress(Some(Progress::Fraction(0.)));
        cx.notify();
    }
}

/// Reads and parses the STL file at `path`, calling `report` with the
/// fraction read so far.
async fn read_stl(
    fs: Arc<dyn Fs>,
    path: Arc<Path>,
    report: impl FnMut(f32) -> ControlFlow<()>,
) -> anyhow::Result<(MeshData, MeshSummary)> {
    let mut file = fs.open_sync(&path).await?;
    let len = file.seek(SeekFrom::End(0))?;
    file.rewind()?;
    load_stl(ProgressReader::new(file, len, report), len)
}

impl EventEmitter<()> for MeshPreview {}

impl Focusable for MeshPreview {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.display.viewport().focus_handle(cx)
    }
}

impl Item for MeshPreview {
    type Event = ();

    fn tab_content_text(&self, _detail: usize, _cx: &App) -> SharedString {
        format!("Preview {}", self.file_name()).into()
    }

    fn tab_icon(&self, _window: &Window, cx: &App) -> Option<Icon> {
        FileIcons::get_icon(&self.path, cx).map(Icon::from_path)
    }

    fn tab_tooltip_text(&self, _cx: &App) -> Option<SharedString> {
        let path = self.path.display();
        Some(match self.summary() {
            Some(summary) => format!("{path}\n{}", summary.describe()).into(),
            None => path.to_string().into(),
        })
    }

    fn to_item_events(_event: &Self::Event, _f: &mut dyn FnMut(workspace::item::ItemEvent)) {}
}

impl Render for MeshPreview {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.display.render(cx)
    }
}
