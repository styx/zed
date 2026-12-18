---
id: ZSCAD-041
title: "openscad_sys: build and cxx bridge"
epic: E, OpenSCAD engine
repo: zed
depends_on: [ZSCAD-040]
estimate: 6d
status: todo
---

## Context

Rust needs a narrow, safe-to-wrap API over the OpenSCAD core. `cxx` is the
standard choice for C++ interop: type-checked on both sides, no hand-written
`extern "C"` glue, supports `std::string`, `std::vector`, `std::unique_ptr`
and Rust callbacks.

## Scope

Crate `plugins/openscad/openscad_sys` (`[lib] path = "src/openscad_sys.rs"`,
`links = "openscad"`).

### Build (`build.rs`)

- Locate OpenSCAD in this order:
  1. `OPENSCAD_CORE_DIR` (installed prefix from ZSCAD-040) → `find_package` via
     `cmake` crate's config or `pkg-config` if we add a `.pc` file,
  2. `OPENSCAD_SOURCE_DIR` → build `OpenSCADLibInternal` with the `cmake` crate
     (`HEADLESS=ON`, `OPENSCAD_BUILD_LIBRARY=ON`, `Release`), cached in
     `OUT_DIR`.
  Fail with an actionable message listing both variables if neither is set.
- Only on Linux/FreeBSD. On other targets, `build.rs` does nothing and the
  crate exports a stub module whose functions return `Unsupported`.
- `rerun-if-env-changed` for both variables; `rerun-if-changed` for the shim.

### C++ shim (`src/shim/engine.{h,cc}`)

Thin C++ facade owned by this crate (bridge below is a sketch; result
structs such as `ParseResult`/`RenderResult` are defined alongside), so the OpenSCAD fork needs no API
additions beyond ZSCAD-040:

```rust
#[cxx::bridge(namespace = "zed_openscad")]
mod ffi {
    struct SourceLocation { file: String, first_line: u32, first_column: u32, last_line: u32, last_column: u32 }
    enum Severity { Error, Warning, Trace, Echo, Deprecated }
    struct Message { severity: Severity, text: String, location: SourceLocation, has_location: bool }
    struct ParameterJson { json: String }          // customizer parameter set, OpenSCAD's own JSON schema
    struct MeshPart { positions: Vec<f32>, indices: Vec<u32>, colors: Vec<f32>, node_ids: Vec<u32> }
    struct NodeInfo { id: u32, parent: u32, name: String, location: SourceLocation, modifier: u8 }

    extern "Rust" {
        type JobSink;                          // progress, messages, cancellation
        fn report_progress(self: &mut JobSink, fraction: f32);
        fn report_message(self: &mut JobSink, message: Message);
        fn is_cancelled(self: &JobSink) -> bool;
    }
    unsafe extern "C++" {
        include!("openscad_sys/src/shim/engine.h");
        type Engine;
        fn new_engine(options: &EngineOptions) -> Result<UniquePtr<Engine>>;
        fn parse(self: Pin<&mut Engine>, path: &str, source: &str, sink: &mut JobSink) -> Result<ParseResult>;
        fn parameters(self: &Engine) -> ParameterJson;
        fn evaluate(self: Pin<&mut Engine>, overrides: &ParameterJson, sink: &mut JobSink) -> Result<EvaluateResult>;
        fn render(self: Pin<&mut Engine>, sink: &mut JobSink) -> Result<RenderResult>; // Vec<MeshPart>, Vec<NodeInfo>
        fn export(self: Pin<&mut Engine>, format: &str, path: &str, sink: &mut JobSink) -> Result<()>;
    }
}
```

- Every C++ exception becomes `Err` (cxx does this for `Result`); the shim
  catches `ProgressCancelException` explicitly and maps it to a distinguishable
  "cancelled" error string.
- Cancellation wired through OpenSCAD's progress callback
  (`progress_report_prep` / `ProgressCancelException`).
- Messages captured by installing an output handler (`set_output_handler`)
  for the duration of a job, restored afterwards.
- `node_ids` per triangle: carry `AbstractNode::index()` through to the
  output mesh; investigate the cleanest point (colour-per-node already flows
  through `PolySet`/Manifold colour handling; reuse that mechanism).
- `Engine` keeps `GeometryCache`/`CGALCache` alive between jobs.

## Acceptance criteria

- `cargo test -p openscad_sys` (Linux, with OpenSCAD available) parses,
  evaluates and renders `cube(10);` with the Manifold backend; triangle count
  12; node ids resolve to `cube` at line 1.
- Syntax error returns a `Message` with correct line/column.
- Cancelling a long `minkowski()` returns "cancelled" within 200 ms.
- On macOS/Windows, the crate builds and every call returns `Unsupported`.
- `cargo build` without the env vars fails with the documented message, and
  only when the `openscad` feature of `zed_plugins` is enabled (crate is not
  built otherwise).
