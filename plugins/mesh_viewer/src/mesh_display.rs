//! What every mesh preview shows: a viewport holding the last mesh that
//! loaded, a progress bar while the next one is on its way, and why the last
//! attempt failed. Where meshes come from is up to the item that owns it.

use std::io::Read;
use std::time::Duration;

use anyhow::Context as _;
use gpu_viewport::glam::Vec3;
use gpu_viewport::{Aabb, Camera, MeshData, MeshHandle, Scene, Viewport};
use gpui::{Animation, AnimationExt as _, App, AppContext as _, Entity, SharedString};
use ui::{ProgressBar, prelude::*};

use crate::stl;

/// How long the busy bar's segment takes to cross the preview.
const BUSY_CYCLE: Duration = Duration::from_millis(1200);

/// A viewport showing one mesh at a time, with the state around it. Its
/// owner calls `cx.notify()` after changing it, and renders it with
/// [`MeshDisplay::render`].
pub struct MeshDisplay {
    viewport: Entity<Viewport>,
    /// The last mesh that loaded, kept on screen while the next one loads
    /// or after it fails.
    shown: Option<ShownMesh>,
    /// Why the last attempt failed, until one succeeds.
    error: Option<SharedString>,
    progress: Option<Progress>,
}

#[derive(Clone, Copy, Debug)]
struct ShownMesh {
    handle: MeshHandle,
    summary: MeshSummary,
}

/// How far the next mesh has got.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Progress {
    /// A fraction from 0 to 1.
    Fraction(f32),
    /// Something is running, but nobody knows how long it takes.
    Busy,
}

/// What a tab tooltip says about a mesh.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeshSummary {
    pub triangles: usize,
    pub bounds: Aabb,
}

impl MeshSummary {
    pub fn of(mesh: &MeshData) -> Option<Self> {
        Some(Self {
            triangles: mesh.indices.len() / 3,
            bounds: Aabb::enclosing(mesh.positions.iter().copied().map(Vec3::from))?,
        })
    }

    pub fn describe(&self) -> String {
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

/// Parses `len` bytes of STL from `reader` and summarises the mesh. Run it
/// off the main thread: a 200 MB file takes a while, and its summary tens of
/// milliseconds.
pub fn load_stl(reader: impl Read, len: u64) -> anyhow::Result<(MeshData, MeshSummary)> {
    let mesh = stl::parse(reader, len)?;
    let summary = MeshSummary::of(&mesh).context("the file holds no triangles")?;
    Ok((mesh, summary))
}

impl MeshDisplay {
    pub fn new(cx: &mut App) -> Self {
        Self {
            viewport: cx.new(|cx| Viewport::new(Scene::new(), Camera::default(), cx)),
            shown: None,
            error: None,
            progress: None,
        }
    }

    pub fn viewport(&self) -> &Entity<Viewport> {
        &self.viewport
    }

    /// The mesh on screen, if one has loaded.
    pub fn summary(&self) -> Option<MeshSummary> {
        self.shown.map(|shown| shown.summary)
    }

    /// Why the last attempt failed, until one succeeds.
    pub fn error(&self) -> Option<&SharedString> {
        self.error.as_ref()
    }

    pub fn progress(&self) -> Option<Progress> {
        self.progress
    }

    pub fn set_progress(&mut self, progress: Option<Progress>) {
        self.progress = progress;
    }

    /// Ends an attempt: shows its mesh, or keeps the last one and says
    /// "<failure>: <why>". Either way the progress bar goes away.
    pub fn finish(
        &mut self,
        result: anyhow::Result<(MeshData, MeshSummary)>,
        failure: &str,
        cx: &mut App,
    ) {
        self.progress = None;
        self.error = match result.and_then(|(mesh, summary)| self.show(mesh, summary, cx)) {
            Ok(()) => None,
            Err(error) => Some(format!("{failure}: {error:#}").into()),
        };
    }

    /// Puts `mesh` on screen. The first mesh frames the camera; later ones
    /// keep the view the user has.
    fn show(&mut self, mesh: MeshData, summary: MeshSummary, cx: &mut App) -> anyhow::Result<()> {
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

    pub fn render(&self, cx: &App) -> impl IntoElement {
        div()
            .id("mesh-display")
            .debug_selector(|| "mesh-display".into())
            .size_full()
            .relative()
            .bg(cx.theme().colors().editor_background)
            .child(self.viewport.clone())
            .when_some(self.progress, |this, progress| {
                this.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .w_full()
                        .child(render_progress(progress, cx)),
                )
            })
            .when_some(self.error.clone(), |this, error| {
                this.child(self.render_error(error))
            })
    }

    fn render_error(&self, error: SharedString) -> impl IntoElement {
        let centred = self.shown.is_none();
        div()
            .debug_selector(|| "mesh-display-error".into())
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

fn render_progress(progress: Progress, cx: &App) -> AnyElement {
    match progress {
        Progress::Fraction(fraction) => {
            ProgressBar::new("mesh-display-progress", fraction, 1., cx).into_any_element()
        }
        Progress::Busy => div()
            .debug_selector(|| "mesh-display-busy".into())
            .relative()
            .w_full()
            .h_0p5()
            .overflow_hidden()
            .child(
                div()
                    .absolute()
                    .top_0()
                    .h_full()
                    .w(relative(0.25))
                    .bg(cx.theme().status().info)
                    .with_animation(
                        "mesh-display-busy-segment",
                        Animation::new(BUSY_CYCLE).repeat(),
                        |segment, delta| segment.left(relative(delta)),
                    ),
            )
            .into_any_element(),
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// What loading a 200 MB binary STL (4 M triangles) costs: the summary
    /// runs on the background executor, inserting on the main thread. Run
    /// with `cargo test --release -p mesh_viewer --lib -- --ignored
    /// --nocapture main_thread`.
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

    #[test]
    fn an_empty_model_is_an_error() {
        let empty_binary_stl = [0_u8; 84];
        let error = load_stl(&empty_binary_stl[..], 84).expect_err("no triangles");
        assert_eq!(error.to_string(), "the file holds no triangles");
    }
}
