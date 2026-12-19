//! Previews of real files, rendered by a fake `openscad` (`test_data/
//! fake-openscad`) or, where it is installed, the real one.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpu_viewport::glam::Vec3;
use gpu_viewport::{Aabb, Camera};
use gpui::{Focusable as _, TestAppContext, VisualTestContext};
use language::{Diagnostic, DiagnosticEntry, DiagnosticSeverity, PointUtf16, Unclipped};
use mesh_viewer::{MeshSummary, Progress};
use project::Project;
use workspace::item::Item as _;
use workspace::{AppState, MultiWorkspace, OpenOptions, SaveIntent};

use super::*;
use crate::customizer::Customizer;
use crate::openscad_preview::DEBOUNCE;
use crate::parameters::{NumberLimits, Parameter, ParameterKind, Step, Value};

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

    /// Types `text` into the preview's buffer and waits for its render.
    fn render_text(&mut self, preview: &Entity<OpenScadPreview>, text: &str) {
        self.set_text(preview, text);
        self.cx.executor().advance_clock(DEBOUNCE);
        self.wait_for_render(preview);
    }

    fn project(&mut self) -> Entity<Project> {
        self.workspace
            .read_with(self.cx, |workspace, _| workspace.project().clone())
    }

    /// The (row, severity, message, source) of each diagnostic in `name`.
    async fn diagnostics(
        &mut self,
        name: &str,
    ) -> Vec<(u32, DiagnosticSeverity, String, Option<String>)> {
        let path = self.path(name);
        let open = self
            .project()
            .update(self.cx, |project, cx| project.open_local_buffer(path, cx));
        let buffer = open.await.expect("the file opens");
        self.cx.run_until_parked();
        buffer.read_with(self.cx, |buffer, _| {
            let snapshot = buffer.snapshot();
            snapshot
                .diagnostics_in_range::<_, PointUtf16>(0..snapshot.len(), false)
                .map(|entry| {
                    (
                        entry.range.start.row,
                        entry.diagnostic.severity,
                        entry.diagnostic.message.to_string(),
                        entry.diagnostic.source.clone(),
                    )
                })
                .collect()
        })
    }

    async fn close(&mut self, preview: Entity<OpenScadPreview>) {
        let id = preview.entity_id();
        let weak_preview = preview.downgrade();
        drop(preview);
        let pane = self
            .workspace
            .read_with(self.cx, |workspace, _| workspace.active_pane().clone());
        pane.update_in(self.cx, |pane, window, cx| {
            pane.close_item_by_id(id, SaveIntent::Skip, window, cx)
        })
        .await
        .expect("the preview closes");
        self.cx.run_until_parked();
        assert!(weak_preview.upgrade().is_none(), "the preview is gone");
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
        self.log_lines("runs.log")
    }

    /// The lines the fake openscad logged to `name`.
    fn log_lines(&self, name: &str) -> Vec<String> {
        std::fs::read_to_string(self.path(name))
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

/// A diagnostic from a preview, as `TestWorkspace::diagnostics` lists it.
fn from_openscad(
    row: u32,
    severity: DiagnosticSeverity,
    message: &str,
) -> (u32, DiagnosticSeverity, String, Option<String>) {
    let source = Some("openscad".to_string());
    (row, severity, message.to_string(), source)
}

#[gpui::test]
async fn a_syntax_error_marks_its_line_until_fixed(cx: &mut TestAppContext) {
    let mut test = test_workspace(&[("model.scad", "cube")], fake_openscad(), cx).await;
    let preview = test.preview("model.scad").await;
    assert_eq!(test.diagnostics("model.scad").await, []);

    test.render_text(&preview, "error\ncube(;");
    assert_eq!(
        test.diagnostics("model.scad").await,
        [from_openscad(
            1,
            DiagnosticSeverity::ERROR,
            "Parser error: syntax error"
        )]
    );

    test.render_text(&preview, "cube");
    assert_eq!(test.diagnostics("model.scad").await, []);
}

#[gpui::test]
async fn warnings_go_to_the_files_they_name(cx: &mut TestAppContext) {
    let files = [
        ("model.scad", "cube"),
        ("part.scad", "module part() {\n  cube(nope);\n}\n"),
        ("other.scad", "x = 1;\n"),
    ];
    let mut test = test_workspace(&files, fake_openscad(), cx).await;
    let preview = test.preview("model.scad").await;

    test.render_text(
        &preview,
        "cube\n\
         say ECHO: \"not a diagnostic\"\n\
         say WARNING: Ignoring unknown variable \"nope\" in file part.scad, line 2\n\
         say WARNING: Ignoring unknown module 'part' in file <stdin>, line 3\n\
         say WARNING: Can't open import file 'nope.stl', import() at line 2\n\
         say WARNING: \"x\" was assigned on line 1 but was overwritten in file other.scad, line 1",
    );
    assert_eq!(
        test.diagnostics("model.scad").await,
        [from_openscad(
            2,
            DiagnosticSeverity::WARNING,
            "Ignoring unknown module 'part'"
        )]
    );
    assert_eq!(
        test.diagnostics("part.scad").await,
        [from_openscad(
            1,
            DiagnosticSeverity::WARNING,
            "Ignoring unknown variable \"nope\""
        )]
    );
    assert_eq!(
        test.diagnostics("other.scad").await,
        [from_openscad(
            0,
            DiagnosticSeverity::WARNING,
            "\"x\" was assigned on line 1 but was overwritten"
        )]
    );

    test.render_text(
        &preview,
        "cube\nsay WARNING: Ignoring unknown variable \"nope\" in file part.scad, line 2",
    );
    assert_eq!(test.diagnostics("model.scad").await, []);
    assert_eq!(
        test.diagnostics("part.scad").await,
        [from_openscad(
            1,
            DiagnosticSeverity::WARNING,
            "Ignoring unknown variable \"nope\""
        )]
    );
    assert_eq!(
        test.diagnostics("other.scad").await,
        [],
        "fixed files clear"
    );
}

#[gpui::test]
async fn closing_the_preview_clears_only_its_diagnostics(cx: &mut TestAppContext) {
    let mut test = test_workspace(&[("model.scad", "cube")], fake_openscad(), cx).await;
    let preview = test.preview("model.scad").await;
    let path = test.path("model.scad");
    let project = test.project();
    test.cx.update(|_, cx| {
        let language_server = project.read(cx).languages().next_language_server_id();
        let entry = DiagnosticEntry::new(
            Unclipped(PointUtf16::new(0, 0))..Unclipped(PointUtf16::new(0, 4)),
            Diagnostic {
                source: Some("openscad-lsp".to_string()),
                severity: DiagnosticSeverity::HINT,
                message: "from a language server".into(),
                is_primary: true,
                ..Diagnostic::default()
            },
        );
        project.read(cx).lsp_store().update(cx, |store, cx| {
            store
                .update_diagnostic_entries(language_server, path, None, None, vec![entry], cx)
                .expect("the diagnostic is published")
        });
    });
    let language_server = (
        0,
        DiagnosticSeverity::HINT,
        "from a language server".to_string(),
        Some("openscad-lsp".to_string()),
    );

    test.render_text(&preview, "error\ncube(;");
    assert_eq!(
        test.diagnostics("model.scad").await,
        [
            language_server.clone(),
            from_openscad(1, DiagnosticSeverity::ERROR, "Parser error: syntax error")
        ]
    );

    test.close(preview).await;
    assert_eq!(test.diagnostics("model.scad").await, [language_server]);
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
    let preview = test.only_preview();
    let pid = test.slow_process();

    test.close(preview).await;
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
async fn the_real_openscad_renders_includes_and_imports_and_marks_errors(cx: &mut TestAppContext) {
    let openscad = OpenScad::from_env();
    if which::which(openscad.binary()).is_err() {
        eprintln!("skipped: openscad isn't installed");
        return;
    }
    let mut test = test_workspace(
        &[
            ("lib.scad", "module thing() cube(2);\n"),
            ("model.scad", "cube(1);\n"),
            ("warn.scad", "module warn() {\n  cube(nope);\n}\n"),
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

    test.render_text(&preview, "use <warn.scad>\necho(1);\nwarn();\n");
    assert_eq!(test.diagnostics("model.scad").await, []);
    assert_eq!(
        test.diagnostics("warn.scad").await,
        [from_openscad(
            1,
            DiagnosticSeverity::WARNING,
            "Ignoring unknown variable \"nope\""
        )]
    );

    test.render_text(&preview, "cube(1);\nsphere(;\n");
    assert_eq!(
        test.error(&preview).as_deref(),
        Some("Couldn't preview model.scad: Parser error: syntax error in file model.scad, line 2")
    );
    assert_eq!(
        test.diagnostics("model.scad").await,
        [from_openscad(
            1,
            DiagnosticSeverity::ERROR,
            "Parser error: syntax error"
        )]
    );
    assert_eq!(test.diagnostics("warn.scad").await, []);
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
        .export_stl("cube();".to_string(), None, &[])
        .await
        .stl
        .expect_err("a data file doesn't run");
    assert_eq!(
        error.to_string(),
        format!(
            "couldn't run `{}`: Permission denied (os error 13)",
            not_executable.display()
        )
    );
}

/// A model the fake `openscad` renders as a cube, declaring `count` (3 to 8,
/// step 1, in group Holders), `center` (a checkbox), `size` (a vector) and
/// `label` (text of at most 5 characters) and `shape` (a drop-down).
const PARAMETRIC: &str = r#"cube
param {"name":"count","caption":"How many","group":"Holders","initial":7.0,"min":3.0,"max":8.0,"step":1.0,"type":"number"}
param {"name":"center","group":"Holders","initial":true,"type":"boolean"}
param {"name":"size","group":"Shape","initial":[1.0,2.0],"type":"number"}
param {"name":"label","group":"Shape","initial":"hi","maxLength":5,"type":"string"}
param {"name":"shape","group":"Shape","initial":"round","options":[{"name":"Round","value":"round"},{"name":"Square","value":"square"}],"type":"string"}"#;

impl TestWorkspace<'_> {
    fn customizer(&mut self, preview: &Entity<OpenScadPreview>) -> Entity<Customizer> {
        preview.read_with(self.cx, |preview, _| preview.customizer().clone())
    }

    /// The `-D` arguments of the last render.
    fn last_definitions(&self) -> String {
        self.log_lines("definitions.log")
            .pop()
            .expect("a render ran")
    }

    /// Changes the customizer as a click would, and waits for the render
    /// that starts at once.
    fn click(
        &mut self,
        preview: &Entity<OpenScadPreview>,
        change: impl FnOnce(&mut Customizer, &mut Context<Customizer>),
    ) {
        let customizer = self.customizer(preview);
        customizer.update(self.cx, change);
        self.wait_for_render(preview);
    }

    /// Clicks the element tests find through `selector`.
    fn click_on(&mut self, selector: &'static str) {
        let bounds = self
            .cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} is shown"));
        self.cx
            .simulate_click(bounds.center(), gpui::Modifiers::none());
        self.cx.run_until_parked();
    }

    /// Opens the drop-down found through `selector` and confirms `entry`
    /// (`menu::SelectFirst` or `menu::SelectLast`).
    fn pick(&mut self, selector: &'static str, entry: impl gpui::Action) {
        self.click_on(selector);
        // The menu takes focus two frames after it opens.
        for _ in 0..2 {
            self.cx.update(|window, cx| window.simulate_next_frame(cx));
            self.cx.run_until_parked();
        }
        self.cx.dispatch_action(entry);
        self.cx.dispatch_action(menu::Confirm);
    }

    /// Types `text` into a field of parameter `name`.
    fn type_into(
        &mut self,
        preview: &Entity<OpenScadPreview>,
        name: &str,
        component: usize,
        text: &str,
    ) {
        let customizer = self.customizer(preview);
        let field = customizer
            .read_with(self.cx, |customizer, _| {
                customizer
                    .field(name, component)
                    .map(|field| field.input().clone())
            })
            .expect("the parameter has a field");
        self.cx.update(|window, cx| {
            let editor = field.read(cx).editor().clone();
            editor.set_text(text, window, cx)
        });
        self.cx.run_until_parked();
    }

    fn field_error(&mut self, preview: &Entity<OpenScadPreview>, name: &str) -> Option<String> {
        let customizer = self.customizer(preview);
        customizer.read_with(self.cx, |customizer, _| {
            customizer
                .field(name, 0)
                .and_then(|field| field.error().map(|error| error.to_string()))
        })
    }
}

#[gpui::test]
async fn the_customizer_shows_the_model_parameters(cx: &mut TestAppContext) {
    let mut test = test_workspace(&[("model.scad", PARAMETRIC)], fake_openscad(), cx).await;
    let preview = test.preview("model.scad").await;

    let customizer = test.customizer(&preview);
    let names = customizer.read_with(test.cx, |customizer, _| {
        customizer
            .parameters()
            .iter()
            .map(|parameter| parameter.name.clone())
            .collect::<Vec<_>>()
    });
    assert_eq!(names, ["count", "center", "size", "label", "shape"]);
    assert!(test.cx.debug_bounds("openscad-customizer").is_some());
    assert!(
        test.cx.debug_bounds("openscad-parameter-sets").is_none(),
        "no model.json, no sets"
    );
    assert_eq!(test.last_definitions(), "", "the source's values");

    test.render_text(&preview, "cube");
    assert!(
        test.cx.debug_bounds("openscad-customizer").is_none(),
        "a model without parameters has no customizer"
    );
}

#[gpui::test]
async fn discrete_changes_render_at_once_and_reset_restores_the_source(cx: &mut TestAppContext) {
    let mut test = test_workspace(&[("model.scad", PARAMETRIC)], fake_openscad(), cx).await;
    let preview = test.preview("model.scad").await;

    test.click_on("openscad-toggle-center");
    test.wait_for_render(&preview);
    assert_eq!(test.last_definitions(), "center=false");

    test.click(&preview, |customizer, cx| {
        customizer.step("count", Step::Up, cx)
    });
    assert_eq!(test.last_definitions(), "count=8 center=false");
    let runs = test.runs().len();
    let customizer = test.customizer(&preview);
    customizer.update(test.cx, |customizer, cx| {
        customizer.step("count", Step::Up, cx)
    });
    test.cx.run_until_parked();
    assert_eq!(test.runs().len(), runs, "8 is the maximum: nothing changed");

    test.click(&preview, |customizer, cx| customizer.reset("count", cx));
    assert_eq!(test.last_definitions(), "center=false");
    test.click(&preview, |customizer, cx| {
        customizer.set_value("center", Value::Bool(true), cx)
    });
    assert_eq!(
        test.last_definitions(),
        "",
        "the source's value is no override"
    );

    let text = preview.read_with(test.cx, |preview, cx| preview.buffer().read(cx).text());
    assert_eq!(text, PARAMETRIC, "the source never changes");
}

#[gpui::test]
async fn typed_values_render_after_the_pause_unless_invalid(cx: &mut TestAppContext) {
    let mut test = test_workspace(&[("model.scad", PARAMETRIC)], fake_openscad(), cx).await;
    let preview = test.preview("model.scad").await;

    test.type_into(&preview, "count", 0, "5");
    test.type_into(&preview, "size", 1, "4.5");
    test.type_into(&preview, "label", 0, r#"a "b""#);
    assert_eq!(
        test.log_lines("definitions.log").len(),
        1,
        "typing hasn't paused yet"
    );
    test.cx.executor().advance_clock(DEBOUNCE);
    test.wait_for_render(&preview);
    assert_eq!(
        test.last_definitions(),
        r#"count=5 size=[1, 4.5] label="a \"b\"""#
    );

    test.type_into(&preview, "count", 0, "12");
    assert_eq!(
        test.field_error(&preview, "count").as_deref(),
        Some("Between 3 and 8")
    );
    test.type_into(&preview, "label", 0, "too long");
    test.type_into(&preview, "size", 0, "x");
    test.cx.executor().advance_clock(DEBOUNCE);
    test.cx.run_until_parked();
    assert_eq!(
        test.log_lines("definitions.log").len(),
        2,
        "invalid values aren't applied"
    );

    test.type_into(&preview, "count", 0, "6");
    assert_eq!(test.field_error(&preview, "count"), None);
    test.cx.executor().advance_clock(DEBOUNCE);
    test.wait_for_render(&preview);
    assert_eq!(
        test.last_definitions(),
        r#"count=6 size=[1, 4.5] label="a \"b\"""#
    );

    test.click(&preview, |customizer, cx| customizer.reset("count", cx));
    let customizer = test.customizer(&preview);
    let field = customizer
        .read_with(test.cx, |customizer, _| {
            customizer
                .field("count", 0)
                .map(|field| field.input().clone())
        })
        .expect("a field");
    assert_eq!(
        field.read_with(test.cx, |field, cx| field.text(cx)),
        "7",
        "the field follows the reset"
    );
}

#[gpui::test]
async fn the_step_buttons_and_tab_work_from_the_ui(cx: &mut TestAppContext) {
    let mut test = test_workspace(&[("model.scad", PARAMETRIC)], fake_openscad(), cx).await;
    let preview = test.preview("model.scad").await;

    let down = test
        .cx
        .debug_bounds("openscad-step-down-count")
        .expect("a step button");
    test.cx
        .simulate_click(down.center(), gpui::Modifiers::none());
    test.wait_for_render(&preview);
    assert_eq!(test.last_definitions(), "count=6");

    let customizer = test.customizer(&preview);
    let (count, size) = customizer.read_with(test.cx, |customizer, _| {
        let input = |name| {
            customizer
                .field(name, 0)
                .map(|field| field.input().clone())
                .expect("a field")
        };
        (input("count"), input("size"))
    });
    test.cx.update(|window, cx| {
        let focus = count.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    });
    for _ in 0..4 {
        test.cx.dispatch_action(menu::SelectNext);
    }
    let focused_size = test
        .cx
        .update(|window, cx| size.read(cx).focus_handle(cx).contains_focused(window, cx));
    assert!(
        focused_size,
        "tab goes from count past its buttons and the checkbox to size"
    );
}

#[gpui::test]
async fn a_drop_down_picks_an_option(cx: &mut TestAppContext) {
    let mut test = test_workspace(&[("model.scad", PARAMETRIC)], fake_openscad(), cx).await;
    let preview = test.preview("model.scad").await;

    test.pick("openscad-choice-shape", menu::SelectLast);
    test.wait_for_render(&preview);
    assert_eq!(test.last_definitions(), r#"shape="square""#);
}

#[gpui::test]
async fn groups_collapse(cx: &mut TestAppContext) {
    let mut test = test_workspace(&[("model.scad", PARAMETRIC)], fake_openscad(), cx).await;
    test.preview("model.scad").await;
    assert!(test.cx.debug_bounds("openscad-step-up-count").is_some());

    let holders = test
        .cx
        .debug_bounds("openscad-group-Holders")
        .expect("a group header");
    test.cx
        .simulate_click(holders.center(), gpui::Modifiers::none());
    test.cx.run_until_parked();
    assert!(test.cx.debug_bounds("openscad-step-up-count").is_none());
    assert!(test.cx.debug_bounds("openscad-choice-shape").is_some());

    let holders = test
        .cx
        .debug_bounds("openscad-group-Holders")
        .expect("a group header");
    test.cx
        .simulate_click(holders.center(), gpui::Modifiers::none());
    test.cx.run_until_parked();
    assert!(test.cx.debug_bounds("openscad-step-up-count").is_some());
}

#[gpui::test]
async fn a_parameter_set_applies_its_values(cx: &mut TestAppContext) {
    let sets = r#"{"parameterSets": {
        "Big": {"count": "8", "center": "true", "size": "[3, 4]", "label": "big"},
        "Default": {"count": "7"}
    }, "fileFormatVersion": "1"}"#;
    let mut test = test_workspace(
        &[("model.scad", PARAMETRIC), ("model.json", sets)],
        fake_openscad(),
        cx,
    )
    .await;
    let preview = test.preview("model.scad").await;
    let customizer = test.customizer(&preview);
    let names = customizer.read_with(test.cx, |customizer, _| {
        customizer
            .parameter_sets()
            .iter()
            .map(|set| set.name.clone())
            .collect::<Vec<_>>()
    });
    assert_eq!(names, ["Big", "Default"]);

    test.pick("openscad-parameter-sets", menu::SelectFirst);
    test.wait_for_render(&preview);
    assert_eq!(
        test.last_definitions(),
        r#"count=8 size=[3, 4] label="big""#
    );
    test.pick("openscad-parameter-sets", menu::SelectLast);
    test.wait_for_render(&preview);
    assert_eq!(test.last_definitions(), "");
}

#[gpui::test]
async fn a_syntax_error_keeps_the_parameters_and_overrides(cx: &mut TestAppContext) {
    let mut test = test_workspace(&[("model.scad", PARAMETRIC)], fake_openscad(), cx).await;
    let preview = test.preview("model.scad").await;
    test.click(&preview, |customizer, cx| {
        customizer.step("count", Step::Down, cx)
    });

    test.render_text(&preview, "error\ncube(;");
    let customizer = test.customizer(&preview);
    let count = customizer.read_with(test.cx, |customizer, _| customizer.parameters().len());
    assert_eq!(count, 5);
    assert_eq!(test.last_definitions(), "count=6");
}

#[gpui::test]
async fn toggling_hides_and_shows_the_customizer(cx: &mut TestAppContext) {
    let mut test = test_workspace(&[("model.scad", PARAMETRIC)], fake_openscad(), cx).await;
    let preview = test.preview("model.scad").await;
    test.cx.update(|window, cx| {
        let focus = preview.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    });

    test.cx.dispatch_action(ToggleCustomizer);
    test.cx.run_until_parked();
    assert!(test.cx.debug_bounds("openscad-customizer").is_none());
    test.cx.dispatch_action(ToggleCustomizer);
    test.cx.run_until_parked();
    assert!(test.cx.debug_bounds("openscad-customizer").is_some());
}

/// The installed `openscad` lists the customizer parameters and renders
/// their overrides.
#[gpui::test]
async fn the_real_openscad_customizes_a_model(cx: &mut TestAppContext) {
    let openscad = OpenScad::from_env();
    if which::which(openscad.binary()).is_err() {
        eprintln!("skipped: openscad isn't installed");
        return;
    }
    let model = "/* [Size] */\n// Edge length\nsize = 10; // [1:20]\ncube(size);\n";
    let mut test = test_workspace(&[("model.scad", model)], openscad, cx).await;
    let preview = test.preview("model.scad").await;
    assert_eq!(
        test.summary(&preview).map(|summary| summary.bounds.max.x),
        Some(10.)
    );
    let customizer = test.customizer(&preview);
    let parameters =
        customizer.read_with(test.cx, |customizer, _| customizer.parameters().to_vec());
    assert_eq!(
        parameters,
        [Parameter {
            name: "size".into(),
            caption: Some("Edge length".into()),
            group: "Size".into(),
            default: Value::Number(10.),
            kind: ParameterKind::Number(NumberLimits {
                min: Some(1.),
                max: Some(20.),
                step: Some(1.),
            }),
        }]
    );

    test.click(&preview, |customizer, cx| {
        customizer.set_value("size", Value::Number(2.), cx)
    });
    assert_eq!(
        test.summary(&preview).map(|summary| summary.bounds.max.x),
        Some(2.)
    );
}
