//! Previews of real files, rendered by a fake `openscad` (`test_data/
//! fake-openscad`) or, where it is installed, the real one.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpu_viewport::glam::Vec3;
use gpu_viewport::{Aabb, Camera};
use gpui::{Focusable as _, TestAppContext, VisualTestContext, WeakEntity};
use mesh_viewer::{MeshSummary, Progress};
use project::Project;
use workspace::item::Item as _;
use workspace::{AppState, MultiWorkspace, OpenOptions, SaveIntent};

use super::*;
use crate::openscad_preview::DEBOUNCE;

/// How long the tests wait for a real process before giving up.
const PATIENCE: Duration = Duration::from_secs(10);

fn fake_openscad() -> OpenScad {
    OpenScad::new(Path::new(env!("CARGO_MANIFEST_DIR")).join("test_data/fake-openscad"))
}

fn cube() -> MeshSummary {
    MeshSummary {
        triangles: 12,
        bounds: Aabb {
            min: Vec3::ZERO,
            max: Vec3::ONE,
        },
    }
}

struct TestWorkspace<'a> {
    workspace: Entity<Workspace>,
    directory: tempfile::TempDir,
    cx: &'a mut VisualTestContext,
}

/// A workspace on a real directory holding `files` (name → text), whose
/// previews run `openscad`.
async fn test_workspace<'a>(
    files: &[(&str, &str)],
    openscad: OpenScad,
    cx: &'a mut TestAppContext,
) -> TestWorkspace<'a> {
    // openscad is a real process: wait for it rather than call it a deadlock.
    cx.executor().allow_parking();
    cx.update(|cx| {
        AppState::test(cx);
        editor::init(cx);
        crate::init(openscad, cx);
    });
    let directory = tempfile::tempdir().expect("a temporary directory");
    for (name, text) in files {
        std::fs::write(directory.path().join(name), text).expect("the file is written");
    }
    let fs = fs::RealFs::new(None, cx.executor());
    let project = Project::test(fs, [directory.path()], cx).await;
    let (multi_workspace, cx) =
        cx.add_window_view(|window, cx| MultiWorkspace::test_new(project, window, cx));
    let workspace =
        multi_workspace.read_with(cx, |multi_workspace, _| multi_workspace.workspace().clone());
    TestWorkspace {
        workspace,
        directory,
        cx,
    }
}

impl TestWorkspace<'_> {
    fn path(&self, name: &str) -> PathBuf {
        self.directory.path().join(name)
    }

    async fn open(&mut self, name: &str) -> Box<dyn ItemHandle> {
        let path = self.path(name);
        let open = self.workspace.update_in(self.cx, |workspace, window, cx| {
            workspace.open_abs_path(path, OpenOptions::default(), window, cx)
        });
        let item = open.await.expect("the file opens");
        self.cx.run_until_parked();
        item
    }

    /// Opens `name` and its preview, and waits for the first render.
    async fn preview(&mut self, name: &str) -> Entity<OpenScadPreview> {
        self.open(name).await;
        self.cx.dispatch_action(OpenPreview);
        let preview = self.only_preview();
        self.wait_for_render(&preview);
        preview
    }

    fn previews(&mut self) -> Vec<Entity<OpenScadPreview>> {
        self.workspace.read_with(self.cx, |workspace, cx| {
            workspace
                .panes()
                .iter()
                .flat_map(|pane| pane.read(cx).items_of_type::<OpenScadPreview>())
                .collect()
        })
    }

    fn only_preview(&mut self) -> Entity<OpenScadPreview> {
        let previews = self.previews();
        assert_eq!(previews.len(), 1, "one preview is open");
        previews[0].clone()
    }

    fn wait_until(&mut self, what: &str, mut done: impl FnMut(&mut VisualTestContext) -> bool) {
        let start = Instant::now();
        loop {
            self.cx.run_until_parked();
            if done(self.cx) {
                return;
            }
            assert!(start.elapsed() < PATIENCE, "waited too long for {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Waits for the render that is running: the pause must be over.
    fn wait_for_render(&mut self, preview: &Entity<OpenScadPreview>) {
        self.wait_until("the render", |cx| {
            !preview.read_with(cx, |preview, _| preview.is_rendering())
        });
    }

    fn set_text(&mut self, preview: &Entity<OpenScadPreview>, text: &str) {
        preview.update(self.cx, |preview, cx| {
            preview
                .buffer()
                .update(cx, |buffer, cx| buffer.set_text(text, cx))
        });
        self.cx.run_until_parked();
    }

    fn summary(&mut self, preview: &Entity<OpenScadPreview>) -> Option<MeshSummary> {
        preview.read_with(self.cx, |preview, _| preview.display().summary())
    }

    fn error(&mut self, preview: &Entity<OpenScadPreview>) -> Option<String> {
        preview.read_with(self.cx, |preview, _| {
            preview.display().error().map(|error| error.to_string())
        })
    }

    fn camera(&mut self, preview: &Entity<OpenScadPreview>) -> Camera {
        preview.read_with(self.cx, |preview, cx| {
            preview.display().viewport().read(cx).camera()
        })
    }

    /// The sources openscad was run on, in order.
    fn runs(&self) -> Vec<String> {
        std::fs::read_to_string(self.path("runs.log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    }

    /// Waits for a `slow` render to start, and returns its process id.
    fn slow_process(&mut self) -> u32 {
        let pid_file = self.path("pid");
        self.wait_until("openscad to start", |_| {
            std::fs::read_to_string(&pid_file).is_ok_and(|pid| pid.ends_with('\n'))
        });
        let pid = std::fs::read_to_string(&pid_file).expect("the pid file");
        pid.trim().parse().expect("a process id")
    }

    fn wait_for_exit(&mut self, pid: u32) {
        self.wait_until("openscad to be killed", |_| !is_running(pid));
    }
}

/// Whether process `pid` exists and hasn't exited.
fn is_running(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| !stat.contains(") Z "))
}

#[gpui::test]
async fn the_eye_button_previews_scad_files(cx: &mut TestAppContext) {
    let mut test = test_workspace(
        &[("model.scad", "cube"), ("notes.txt", "Notes")],
        fake_openscad(),
        cx,
    )
    .await;
    let notes = test.open("notes.txt").await;
    let model = test.open("model.scad").await;
    let provider = test.cx.update(|_, cx| {
        assert!(preview_registry::provider_for(notes.as_ref(), cx).is_none());
        preview_registry::provider_for(model.as_ref(), cx).expect("OpenSCAD has a preview")
    });
    assert_eq!(provider.id(), "openscad-preview");
    assert_eq!(provider.tooltip(), "Preview OpenSCAD Model");
    assert_eq!(provider.open_action().name(), "openscad::OpenPreview");

    test.workspace.update_in(test.cx, |workspace, window, cx| {
        preview_registry::open_preview(
            provider.as_ref(),
            model.as_ref(),
            PreviewPlacement::InPane,
            workspace,
            window,
            cx,
        )
    });
    let preview = test.only_preview();
    test.wait_for_render(&preview);

    assert_eq!(test.summary(&preview), Some(cube()));
    assert_eq!(test.error(&preview), None);
    assert_eq!(test.camera(&preview), Camera::framing(cube().bounds));
    assert_eq!(
        test.runs(),
        ["cube"],
        "openscad runs in the file's directory"
    );
    let tooltip = format!(
        "{}\n12 triangles, 1 × 1 × 1",
        test.path("model.scad").display()
    );
    test.cx.update(|window, cx| {
        assert!(preview.focus_handle(cx).contains_focused(window, cx));
        let preview = preview.read(cx);
        assert_eq!(preview.tab_content_text(0, cx), "Preview model.scad");
        assert_eq!(preview.tab_tooltip_text(cx).expect("tooltip"), tooltip);
    });
}

#[gpui::test]
async fn the_action_ignores_other_files(cx: &mut TestAppContext) {
    let mut test = test_workspace(&[("notes.txt", "Notes")], fake_openscad(), cx).await;
    test.open("notes.txt").await;

    test.cx.dispatch_action(OpenPreview);
    test.cx.dispatch_action(OpenPreviewToTheSide);

    assert!(test.previews().is_empty());
}

#[gpui::test]
async fn opening_again_reuses_the_preview_and_to_the_side_splits(cx: &mut TestAppContext) {
    let mut test = test_workspace(&[("model.scad", "cube")], fake_openscad(), cx).await;
    test.open("model.scad").await;
    test.cx.dispatch_action(OpenPreviewToTheSide);
    let panes = test
        .workspace
        .read_with(test.cx, |workspace, _| workspace.panes().len());
    assert_eq!(panes, 2, "the preview opens in a split");

    test.workspace.update_in(test.cx, |workspace, window, cx| {
        let first_pane = workspace.panes()[0].clone();
        window.focus(&first_pane.focus_handle(cx), cx);
    });
    test.cx.dispatch_action(OpenPreviewToTheSide);

    let preview = test.only_preview();
    test.wait_for_render(&preview);
    assert_eq!(test.runs(), ["cube"], "the open preview is reused");
}

#[gpui::test]
async fn typing_renders_once_after_the_pause_and_keeps_the_camera(cx: &mut TestAppContext) {
    let mut test = test_workspace(&[("model.scad", "cube")], fake_openscad(), cx).await;
    let preview = test.preview("model.scad").await;
    let moved = Camera::default()
        .orbit(1., 0.2)
        .pan([30., 10.].into(), 400.);
    preview.update(test.cx, |preview, cx| {
        preview
            .display()
            .viewport()
            .update(cx, |viewport, cx| viewport.set_camera(moved, cx))
    });

    test.set_text(&preview, "tri");
    test.cx.executor().advance_clock(DEBOUNCE / 2);
    test.set_text(&preview, "triangle");
    test.cx.executor().advance_clock(DEBOUNCE / 2);
    test.cx.run_until_parked();
    assert_eq!(test.runs(), ["cube"], "typing hasn't paused yet");
    assert_eq!(test.summary(&preview), Some(cube()));

    test.cx.executor().advance_clock(DEBOUNCE / 2);
    test.wait_for_render(&preview);

    assert_eq!(test.runs(), ["cube", "triangle"]);
    assert_eq!(
        test.summary(&preview),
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
async fn saving_renders_without_waiting(cx: &mut TestAppContext) {
    let mut test = test_workspace(&[("model.scad", "cube")], fake_openscad(), cx).await;
    let preview = test.preview("model.scad").await;

    test.set_text(&preview, "triangle");
    let buffer = preview.read_with(test.cx, |preview, _| preview.buffer().clone());
    test.workspace
        .update(test.cx, |workspace, cx| {
            workspace
                .project()
                .update(cx, |project, cx| project.save_buffer(buffer, cx))
        })
        .await
        .expect("the file saves");
    test.wait_for_render(&preview);

    assert_eq!(test.runs(), ["cube", "triangle"]);
    assert_eq!(
        test.summary(&preview).map(|summary| summary.triangles),
        Some(1)
    );
}

#[gpui::test]
async fn an_error_names_the_file_and_line_and_keeps_the_model(cx: &mut TestAppContext) {
    let mut test = test_workspace(&[("model.scad", "cube")], fake_openscad(), cx).await;
    let preview = test.preview("model.scad").await;

    test.set_text(&preview, "error\ncube(;");
    test.cx.executor().advance_clock(DEBOUNCE);
    test.wait_for_render(&preview);

    assert_eq!(
        test.error(&preview).as_deref(),
        Some("Couldn't preview model.scad: Parser error: syntax error in file model.scad, line 2")
    );
    assert_eq!(test.summary(&preview), Some(cube()));
    let preview_bounds = test.cx.debug_bounds("mesh-display").expect("rendered");
    let error_bounds = test
        .cx
        .debug_bounds("mesh-display-error")
        .expect("rendered");
    assert_eq!(
        error_bounds.bottom(),
        preview_bounds.bottom(),
        "the error sits below the model"
    );

    test.set_text(&preview, "cube");
    test.cx.executor().advance_clock(DEBOUNCE);
    test.wait_for_render(&preview);
    assert_eq!(test.error(&preview), None);
}

#[gpui::test]
async fn an_edit_kills_the_running_openscad(cx: &mut TestAppContext) {
    let mut test = test_workspace(&[], fake_openscad(), cx).await;
    let source = format!("slow {}", test.path("pid").display());
    std::fs::write(test.path("model.scad"), &source).expect("the file is written");
    test.open("model.scad").await;
    test.cx.dispatch_action(OpenPreview);
    let preview = test.only_preview();
    let pid = test.slow_process();
    assert_eq!(
        preview.read_with(test.cx, |preview, _| preview.display().progress()),
        Some(Progress::Busy)
    );
    assert!(test.cx.debug_bounds("mesh-display-busy").is_some());

    test.set_text(&preview, "cube");
    test.wait_for_exit(pid);
    assert_eq!(
        preview.read_with(test.cx, |preview, _| preview.display().progress()),
        None,
        "nothing runs while typing pauses"
    );
    test.cx.executor().advance_clock(DEBOUNCE);
    test.wait_for_render(&preview);

    assert_eq!(test.runs(), [source.as_str(), "cube"]);
    assert_eq!(test.summary(&preview), Some(cube()));
    assert!(test.cx.debug_bounds("mesh-display-busy").is_none());
}

#[gpui::test]
async fn closing_the_preview_kills_the_running_openscad(cx: &mut TestAppContext) {
    let mut test = test_workspace(&[], fake_openscad(), cx).await;
    let source = format!("slow {}", test.path("pid").display());
    std::fs::write(test.path("model.scad"), &source).expect("the file is written");
    test.open("model.scad").await;
    test.cx.dispatch_action(OpenPreview);
    let preview: WeakEntity<OpenScadPreview> = test.only_preview().downgrade();
    let pid = test.slow_process();

    let pane = test
        .workspace
        .read_with(test.cx, |workspace, _| workspace.active_pane().clone());
    pane.update_in(test.cx, |pane, window, cx| {
        let id = preview.entity_id();
        pane.close_item_by_id(id, SaveIntent::Skip, window, cx)
    })
    .await
    .expect("the preview closes");
    test.cx.run_until_parked();

    assert!(preview.upgrade().is_none(), "the preview is gone");
    test.wait_for_exit(pid);
}

#[gpui::test]
async fn a_missing_openscad_says_how_to_install_it(cx: &mut TestAppContext) {
    let missing = OpenScad::new("/nonexistent/openscad");
    let mut test = test_workspace(&[("model.scad", "cube();")], missing, cx).await;
    let preview = test.preview("model.scad").await;

    assert_eq!(
        test.error(&preview).as_deref(),
        Some(
            "Couldn't preview model.scad: `/nonexistent/openscad` isn't installed. \
             Install OpenSCAD from https://openscad.org/downloads.html, \
             or set OPENSCAD_BINARY to the program's path"
        )
    );
    assert!(test.cx.debug_bounds("mesh-display-error").is_some());
}

/// The installed `openscad`, through `OPENSCAD_BINARY` or `PATH`: includes
/// and relative imports resolve against the file's directory, even with
/// unsaved changes.
#[gpui::test]
async fn the_real_openscad_renders_includes_and_imports(cx: &mut TestAppContext) {
    let openscad = OpenScad::from_env();
    if which::which(openscad.binary()).is_err() {
        eprintln!("skipped: openscad isn't installed");
        return;
    }
    let mut test = test_workspace(
        &[
            ("lib.scad", "module thing() cube(2);\n"),
            ("model.scad", "cube(1);\n"),
        ],
        openscad,
        cx,
    )
    .await;
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("test_data/cube.stl"),
        test.path("part.stl"),
    )
    .expect("the fixture is copied");
    let preview = test.preview("model.scad").await;
    assert_eq!(
        test.summary(&preview).map(|summary| summary.triangles),
        Some(12)
    );

    test.set_text(
        &preview,
        "include <lib.scad>\nthing();\ntranslate([5, 0, 0]) import(\"part.stl\");\n",
    );
    test.cx.executor().advance_clock(DEBOUNCE);
    test.wait_for_render(&preview);

    assert_eq!(test.error(&preview), None);
    let summary = test.summary(&preview).expect("a model");
    assert_eq!(summary.triangles, 24, "both cubes");
    assert_eq!(summary.bounds.max.x, 6.);

    test.set_text(&preview, "cube(1);\nsphere(;\n");
    test.cx.executor().advance_clock(DEBOUNCE);
    test.wait_for_render(&preview);
    assert_eq!(
        test.error(&preview).as_deref(),
        Some("Couldn't preview model.scad: Parser error: syntax error in file model.scad, line 2")
    );
}

#[gpui::test]
async fn the_plugin_registers_itself(cx: &mut TestAppContext) {
    let plugin = OpenScadPlugin;
    assert_eq!(plugin.id(), "openscad");
    assert_eq!(plugin.display_name(), "OpenSCAD");
    cx.update(|cx| {
        AppState::test(cx);
        plugin.init(cx);
        assert!(cx.has_global::<preview_registry::PreviewRegistry>());
        assert_eq!(cx.global::<Program>().0, OpenScad::from_env());
    });
}

#[gpui::test]
async fn a_program_that_cannot_run_says_why(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let not_executable = Path::new(env!("CARGO_MANIFEST_DIR")).join("test_data/cube.stl");
    let error = OpenScad::new(&not_executable)
        .export_stl("cube();".to_string(), None)
        .await
        .expect_err("a data file doesn't run");
    assert_eq!(
        error.to_string(),
        format!(
            "couldn't run `{}`: Permission denied (os error 13)",
            not_executable.display()
        )
    );
}
