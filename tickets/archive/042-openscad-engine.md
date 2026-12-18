---
id: ZSCAD-042
title: "openscad_engine: safe async engine"
epic: E, OpenSCAD engine
repo: zed
depends_on: [ZSCAD-041]
estimate: 5d
status: todo
---

## Context

The OpenSCAD core uses process-wide state (builtins, font cache, output
handlers, caches) and is not thread-safe. Zed needs an async, cancellable,
GPUI-friendly API, with no FFI types leaking out.

## Scope

Crate `plugins/openscad/openscad_engine`, no GPUI dependency (pure Rust +
`futures`), so it is testable on its own and reusable outside Zed.

```rust
pub struct EngineHandle { /* sender to the worker thread */ }

impl EngineHandle {
    pub fn spawn(options: EngineOptions) -> Result<Self>;
    pub fn submit(&self, request: JobRequest) -> Job; // returns immediately
}

pub struct JobRequest {
    pub document: DocumentId,       // one engine serves many documents
    pub path: PathBuf,              // for include/use resolution and messages
    pub source: Arc<str>,           // buffer text, not the file on disk
    pub overrides: ParameterSet,    // customizer values
    pub kind: JobKind,              // Preview | Render | Export { format, destination }
}

pub struct Job {
    pub events: mpsc::Receiver<JobEvent>, // Progress(f32), Message(Message), Parameters(ParameterSchema)
    pub result: oneshot::Receiver<Result<JobOutput, JobError>>,
    cancel: CancelToken,                  // Drop cancels the job
}

pub enum JobError { Cancelled, Syntax(Vec<Message>), Evaluation(Vec<Message>), Unsupported, Internal(anyhow::Error) }

pub struct JobOutput {
    pub meshes: Vec<ColoredMesh>,           // ready for gpu_viewport::MeshData
    pub nodes: NodeTable,                   // node id → kind, name, source range, modifier
    pub messages: Vec<Message>,
    pub timings: Timings,
}
```

- One dedicated worker thread owns the `Engine`. Requests for the same
  `document` supersede older queued or running ones (latest wins, older is
  cancelled), which gives debounce-friendly behaviour.
- Include/use resolution: read files from disk, except files currently open
  with unsaved changes, which come from an optional `SourceOverlay` the caller
  supplies (so editing a library file re-renders dependants without saving).
  Report the dependency list in `JobOutput` so the caller can watch them.
- `ParameterSet`/`ParameterSchema` are Rust types mirroring OpenSCAD's
  customizer JSON (groups, ranges, step, enum options, descriptions), parsed
  with `serde`.
- If the worker panics or the C++ side aborts a job, restart the worker and
  fail the job with `Internal`. (Process isolation is a follow-up option if
  crashes in the core turn out to be frequent: run the same API in a helper
  process over a pipe. Keep the API shaped so that swap is invisible.)

## Acceptance criteria

- 100 rapid submissions for one document yield one completed job (the last)
  and 99 `Cancelled`.
- Unsaved overlay for an included file is used.
- Unit tests with a fake engine behind a trait (`EngineBackend`) so the
  scheduling logic is tested without C++; integration tests with the real
  backend `#[ignore]`d unless `OPENSCAD_CORE_DIR` is set.
