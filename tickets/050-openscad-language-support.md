---
id: ZSCAD-050
title: Language support (grammar, LSP)
epic: F, OpenSCAD in Zed
repo: zed
depends_on: []
estimate: 2d
status: todo
---

## Context

Per `CONTRIBUTING.md`, new languages belong in extensions, not in core.
Language extensions with only a grammar, queries and config need no custom
Rust/WASM code. The `.scad` language must exist for the preview provider to
match buffers (`language().name() == "OpenSCAD"`).

## Scope

- Check the Zed extension registry for an existing OpenSCAD extension. If one
  exists and is maintained, use it and contribute fixes there. Otherwise add
  `extensions/openscad` in this branch (installable as a dev extension):
  - tree-sitter grammar: pick a maintained `tree-sitter-openscad`; pin by rev,
  - queries: `highlights.scm`, `brackets.scm`, `indents.scm`, `outline.scm`
    (modules/functions in the outline panel), `textobjects.scm`,
    `injections.scm` none,
  - `config.toml`: `path_suffixes = ["scad"]`, line comment `//`, block
    comment, auto-closing pairs, tab size 4.
- LSP: evaluate `openscad-lsp` (Rust, completion, hover, goto definition,
  formatting). If adopted, the extension launches it (this needs the small
  standard WASM extension shim; acceptable since it is upstream tooling, and
  it does not affect the native plugin).
- Snippets for common modules (`module`, `function`, `for`, `difference`,
  `translate`).

## Acceptance criteria

- `.scad` files are highlighted, outlined, and indent correctly.
- Language name used by the preview provider is a shared constant in
  `openscad_preview`.
