//! The preview item: one STL file in a 3D viewport, reloaded when the file
//! changes on disk.

use std::io::{Seek, SeekFrom};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context as _;
use file_icons::FileIcons;
use fs::Fs;
use futures::StreamExt;
use futures::channel::mpsc;
use gpu_viewport::glam::Vec3;
use gpu_viewport::{Aabb, Camera, MeshData, MeshHandle, Scene, Viewport};
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, ParentElement, Render,
    SharedString, Styled, Task, Window,
};
use ui::{Icon, ProgressBar, prelude::*};
use workspace::item::Item;

use crate::progress::ProgressReader;
use crate::stl;

/// How long the file watcher waits for a burst of writes to settle.
const WATCH_LATENCY: Duration = Duration::from_millis(100);

/// A 3D preview of one STL file.
pub struct MeshPreview {
    path: Arc<Path>,
    fs: Arc<dyn Fs>,
    viewport: Entity<Viewport>,
    /// The last mesh that loaded, kept on screen while a reload runs or
    /// after one fails.
    shown: Option<ShownMesh>,
    /// Why the last load failed, until one succeeds.
    error: Option<SharedString>,
    load: Option<Load>,
    _watch: Task<()>,
}

#[derive(Clone, Copy, Debug)]
struct ShownMesh {
    handle: MeshHandle,
    summary: MeshSummary,
}

/// What the tab tooltip says about a mesh.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeshSummary {
    pub triangles: usize,
    pub bounds: Aabb,
}

impl MeshSummary {
    fn of(mesh: &MeshData) -> Option<Self> {
        Some(Self {
            triangles: mesh.indices.len() / 3,
            bounds: Aabb::enclosing(mesh.positions.iter().copied().map(Vec3::from))?,
        })
    }

    fn describe(&self) -> String {
        let size = self.bounds.max - self.bounds.min;
        format!(
            "{} triangles, {} × {} × {}",
            group_thousands(self.triangles),
            format_length(size.x),
            format_length(size.y),
            format_length(size.z),
        )
    }
}

/// A load in progress. Dropping it cancels the parse.
struct Load {
    /// From 0 to 1.
    progress: f32,
    _tasks: [Task<()>; 2],
}

impl MeshPreview {
    pub fn new(path: PathBuf, fs: Arc<dyn Fs>, cx: &mut Context<Self>) -> Self {
        let path: Arc<Path> = path.into();
        let mut preview = Self {
            viewport: cx.new(|cx| Viewport::new(Scene::new(), Camera::default(), cx)),
            _watch: Self::watch(path.clone(), fs.clone(), cx),
            path,
            fs,
            shown: None,
            error: None,
            load: None,
        };
        preview.reload(cx);
        preview
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn viewport(&self) -> &Entity<Viewport> {
        &self.viewport
    }

    /// The mesh on screen, if one has loaded.
    pub fn summary(&self) -> Option<MeshSummary> {
        self.shown.map(|shown| shown.summary)
    }

    /// Why the last load failed, until one succeeds.
    pub fn error(&self) -> Option<&SharedString> {
        self.error.as_ref()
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
                    if let Some(load) = &mut this.load {
                        load.progress = fraction;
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
            this.update(cx, |this, cx| this.finish_load(mesh, cx)).ok();
        });
        self.load = Some(Load {
            progress: 0.,
            _tasks: [follow_progress, finish],
        });
        cx.notify();
    }

    fn finish_load(
        &mut self,
        loaded: anyhow::Result<(MeshData, MeshSummary)>,
        cx: &mut Context<Self>,
    ) {
        self.load = None;
        self.error = match loaded.and_then(|(mesh, summary)| self.show(mesh, summary, cx)) {
            Ok(()) => None,
            Err(error) => Some(format!("Couldn't open {}: {error:#}", self.file_name()).into()),
        };
        cx.notify();
    }

    /// Puts `mesh` on screen. The first mesh frames the camera; later ones
    /// keep the view the user has.
    fn show(
        &mut self,
        mesh: MeshData,
        summary: MeshSummary,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let shown = self.shown;
        let handle = self
            .viewport
            .update(cx, |viewport, cx| -> anyhow::Result<_> {
                let handle = match shown {
                    Some(shown) => {
                        viewport.update_scene(cx, |scene| scene.update_mesh(shown.handle, mesh))?;
                        shown.handle
                    }
                    None => {
                        let handle = viewport.update_scene(cx, |scene| scene.insert_mesh(mesh))?;
                        viewport.set_camera(Camera::framing(summary.bounds), cx);
                        handle
                    }
                };
                Ok(handle)
            })?;
        self.shown = Some(ShownMesh { handle, summary });
        Ok(())
    }

    fn render_error(&self, error: SharedString) -> impl IntoElement {
        let centred = self.shown.is_none();
        div()
            .debug_selector(|| "mesh-preview-error".into())
            .absolute()
            .left_0()
            .w_full()
            .p_4()
            .when(centred, |this| this.top_0().h_full())
            .when(!centred, |this| this.bottom_0())
            .flex()
            .items_center()
            .justify_center()
            .child(Label::new(error).color(Color::Error))
    }
}

/// Reads and parses the STL file at `path`, calling `report` with the
/// fraction read so far. Summarises the mesh here too, off the main thread:
/// that takes tens of milliseconds for a 200 MB file.
async fn read_stl(
    fs: Arc<dyn Fs>,
    path: Arc<Path>,
    report: impl FnMut(f32) -> ControlFlow<()>,
) -> anyhow::Result<(MeshData, MeshSummary)> {
    let mut file = fs.open_sync(&path).await?;
    let len = file.seek(SeekFrom::End(0))?;
    file.rewind()?;
    let mesh = stl::parse(ProgressReader::new(file, len, report), len)?;
    let summary = MeshSummary::of(&mesh).context("the file holds no triangles")?;
    Ok((mesh, summary))
}

/// `1234567` as `1,234,567`.
fn group_thousands(count: usize) -> String {
    let digits = count.to_string();
    let mut grouped = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

/// A length with at most three decimals and no trailing zeros.
fn format_length(length: f32) -> String {
    let text = format!("{length:.3}");
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

impl EventEmitter<()> for MeshPreview {}

impl Focusable for MeshPreview {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.viewport.focus_handle(cx)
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
        div()
            .id("mesh-preview")
            .debug_selector(|| "mesh-preview".into())
            .size_full()
            .relative()
            .bg(cx.theme().colors().editor_background)
            .child(self.viewport.clone())
            .when_some(self.load.as_ref(), |this, load| {
                this.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .w_full()
                        .child(ProgressBar::new(
                            "mesh-preview-progress",
                            load.progress,
                            1.,
                            cx,
                        )),
                )
            })
            .when_some(self.error.clone(), |this, error| {
                this.child(self.render_error(error))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What loading a 200 MB binary STL (4 M triangles) costs: the summary
    /// runs on the background executor, inserting on the main thread. Run with `cargo test --release -p mesh_viewer --lib --
    /// --ignored --nocapture main_thread`.
    #[test]
    #[ignore = "a measurement, not a check"]
    fn main_thread_work_for_a_200_mb_file() {
        let triangles = 4_000_000;
        let positions: Vec<[f32; 3]> = (0..triangles * 3)
            .map(|index| [index as f32, (index % 7) as f32, (index % 13) as f32])
            .collect();
        let mesh = MeshData {
            positions,
            indices: (0..triangles as u32 * 3).collect(),
            ..MeshData::default()
        };

        let start = std::time::Instant::now();
        let summary = MeshSummary::of(&mesh).expect("a mesh");
        let summarised = start.elapsed();
        let mut scene = Scene::new();
        scene.insert_mesh(mesh).expect("a valid mesh");
        let inserted = start.elapsed() - summarised;

        eprintln!(
            "{} triangles: summary {summarised:?}, insert {inserted:?}",
            summary.triangles
        );
    }

    #[test]
    fn counts_and_lengths_read_easily() {
        assert_eq!(group_thousands(0), "0");
        assert_eq!(group_thousands(999), "999");
        assert_eq!(group_thousands(1000), "1,000");
        assert_eq!(group_thousands(1_234_567), "1,234,567");
        assert_eq!(format_length(120.), "120");
        assert_eq!(format_length(0.25), "0.25");
        assert_eq!(format_length(1. / 3.), "0.333");
    }
}
