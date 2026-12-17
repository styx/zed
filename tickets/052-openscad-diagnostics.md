---
id: ZSCAD-052
title: Engine diagnostics in the editor
epic: F, OpenSCAD in Zed
repo: zed
depends_on: [ZSCAD-051]
estimate: 3d
status: todo
---

## Context

OpenSCAD errors and warnings (syntax, undefined variables, assertion
failures, deprecated features, `echo` is not a diagnostic) should appear as
normal Zed diagnostics: squiggles, gutter, hover, the Diagnostics multibuffer,
`editor::GoToDiagnostic`.

Zed supports non-LSP diagnostics: `language::DiagnosticSourceKind::Other`
(`crates/language/src/diagnostic.rs`) and `LspStore::merge_diagnostic_entries`
/ `update_diagnostic_entries` (`crates/project/src/lsp_store.rs`).

## Scope

- Spike first (0.5 d): confirm how other non-LSP sources publish diagnostics
  (search callers of `DiagnosticSourceKind::Other`) and which server id /
  source name to use so they merge with, and don't clobber, `openscad-lsp`
  diagnostics. Record the finding in this ticket before implementing.
- Map `Message` → `Diagnostic` (severity, message, `source = "openscad"`,
  range from the source location; multi-file: diagnostics for included files
  go to those files).
- Clear stale diagnostics when a new job completes (also on success), and when
  the preview closes, unless `openscad.diagnostics.keep_when_closed`.
- Warnings like `WARNING: Ignoring unknown variable` with no location attach to
  the top of the root file with severity Warning, or only to the console
  (setting; default console only).

## Acceptance criteria

- A syntax error shows a squiggle at the right range within one debounce cycle
  and disappears when fixed.
- Diagnostics from `openscad-lsp` (if present) are unaffected.
- Test using the project test harness with a fake engine.
