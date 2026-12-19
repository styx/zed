---
id: ZSCAD-052
title: OpenSCAD errors and warnings in the editor
epic: F, OpenSCAD in Zed
repo: zed
depends_on: [ZSCAD-051]
estimate: 2d
status: done
---

## Context

OpenSCAD's errors and warnings (syntax errors, unknown variables and
modules, failed assertions, deprecated features) should appear as normal Zed
diagnostics: squiggles, gutter, hover, the Diagnostics multibuffer,
`editor::GoToDiagnostic`. `echo` output is not a diagnostic (that is the
console, 054).

The preview (051) runs `openscad -o - --export-format binstl -` with the
buffer on stdin and the file's directory as the working directory. Today it
throws its standard error away except for the failure message.

## What `openscad` prints (2026.11-RC1, checked by hand)

One message per line, `GROUP: text`, the location at the end:

```
ECHO: "hi"
WARNING: Ignoring unknown variable "zz" in file <stdin>, line 2
WARNING: Ignoring unknown variable "nope" in file sub/bad.scad, line 1
WARNING: "x" was assigned on line 1 but was overwritten in file <stdin>, line 2
ERROR: Parser error: syntax error in file broken.scad, line 1
ERROR: Assertion 'false' failed: "boom" in file <stdin>, line 1
TRACE: called by 'assert' in file <stdin>, line 1
WARNING: Can't open import file '/abs/nope.stl', import() at line 2
Current top level object is empty.
```

- Groups (`printutils.cc`): `ECHO`, `WARNING`, `ERROR`, `TRACE`,
  `DEPRECATED`, `FONT-WARNING`, `EXPORT-WARNING`, `EXPORT-ERROR`,
  `PARSER-ERROR`. Lines without a group (cache statistics, "Can't parse
  file", the render summary) are plain output.
- Locations (`AST.cc`, `Location::toRelativeString`): `in file <path>, line
  N`, the path relative to the working directory (the root file's
  directory), or absolute for library files; `<stdin>` is the buffer
  itself. Only a line, never a column. `on line N` (no file) and
  `location unknown` cannot be placed, nor can `import() at line N`.
- Errors in an included file stop the run (`include`) or not (`use`), and
  name that file.

## Spike: how a non-LSP source publishes diagnostics

- Nothing in Zed publishes `DiagnosticSourceKind::Other` diagnostics yet
  except tests. `LspStore::update_diagnostic_entries(server_id, abs_path,
  result_id, version, entries, cx)` is the public entry point: it updates
  the open buffer (or keeps them for when the file opens), the worktree
  summary and emits `DiagnosticsUpdated`. Files outside every worktree are
  skipped with a warning in the log.
- Diagnostics are stored per `(path, LanguageServerId)` and replaced whole
  per server. A preview takes its own id from
  `LanguageRegistry::next_language_server_id()` (what prettier and Copilot
  do), so `openscad-lsp`'s diagnostics, under its own id, are never
  touched, and two previews that include the same file don't clobber each
  other. `clear_unregistered_diagnostics` keeps `Other` diagnostics.
- `version: None` means "the buffer as it is now". That is right for the
  root buffer: an edit drops the running render (051), so a finished run
  always saw the current text. Included files are read from disk:
  `is_disk_based: true` makes Zed shift them over unsaved edits.
- `Diagnostic::group_id` must not collide with a language server's: hover
  and the Diagnostics view look groups up across all servers of a buffer.
  LSP group ids come from a private counter in `LspStore`, so this ticket
  makes it reachable: `LspStore::next_diagnostic_group_id()`.

## Design

- `messages.rs`: `Message { kind, text, location }`, `MessageKind::{Error,
  Warning, Trace, Echo, Output}`, `Location { file, line }` with
  `SourceFile::{Root, Path(PathBuf)}` so `<stdin>` can't leak out. Pure
  `parse_messages(stderr) -> Vec<Message>`; 054 reuses it.
- `export.rs`: `export_stl` returns `Export { stl: Result<Vec<u8>,
  ExportError>, messages }`: the messages also on success and on failure.
- `diagnostics.rs`: pure `diagnostics_by_file(messages, root) ->
  BTreeMap<PathBuf, Vec<FileDiagnostic>>` (errors and warnings with a
  location; relative paths against the root's directory; the whole line).
  `ModelDiagnostics` (owned by the preview: the project, its server id, the
  files it published last) publishes a finished run's diagnostics and
  clears the files that no longer have any; dropping the preview clears
  them all. Files outside the project's worktrees are left to the console.
- A run that is superseded publishes nothing; a run that finishes publishes,
  also when it succeeds with no messages, so fixed errors disappear. A
  missing `openscad` clears them.

Not done, on purpose (KISS, decided 2026-12-18; settings are 057's):
no `keep_when_closed` setting (closing the preview clears its diagnostics),
and messages without a location go only to the console, not to the top of
the root file.

## Touches existing code

- `crates/project/src/lsp_store.rs`: `pub fn next_diagnostic_group_id`
  (local stores only), so non-LSP sources get group ids that don't collide.
- `crates/project/src/lsp_store.rs`: `update_diagnostic_entries` is no
  longer behind `feature = "test-support"`. It was the only public way to
  publish diagnostics for a path, and the plugin's tests passed only
  because its dev-dependency turns that feature on; Zed itself did not
  build (found on 2026-12-19). Check plugins with `cargo check -p <crate>`
  (no test targets) as well as their tests.

## Acceptance criteria

- A syntax error shows a squiggle on the right line within one debounce
  cycle and disappears when fixed.
- A warning in an included file shows in that file.
- Closing the preview removes its diagnostics.
- Diagnostics from other servers (`openscad-lsp`) are unaffected.

## Tests

- Unit: `parse_messages` on the forms above; `diagnostics_by_file`
  (severity, root and relative and absolute files, unplaceable messages
  dropped).
- Project tests with the fake `openscad` on a real temp dir: error →
  diagnostic on line 2 with source `openscad`; fixed → gone; included-file
  warning; closing clears; another server's diagnostic survives.

## Out of scope

- The console (054), settings (057), TRACE as related information.

## Status

Done.

- Tests: `cargo test -p openscad --lib` (27). New: the parser (5) and the
  mapping (3) as unit tests; with the fake `openscad` (its source lines
  starting with `say ` go to stderr): a syntax error marks line 2 and goes
  away when fixed; warnings land in the files they name (relative to the
  root), echoes and `import() at line N` don't, and fixed files clear;
  closing the preview clears its diagnostics and keeps another server's.
  The real-`openscad` test now also checks a warning in a `use`d file and a
  syntax error on the buffer's own line.
- Quality: every function under CRAP 10 (highest `diagnostics_by_file`,
  8), dryer clean, mutator 13 of 13 sites killed in `messages.rs`,
  `diagnostics.rs` and `export.rs`. `./script/clippy -p openscad -p
  project` clean.
- Remote projects publish nothing (`as_local_mut` is `None`); previews are
  local-only anyway.
