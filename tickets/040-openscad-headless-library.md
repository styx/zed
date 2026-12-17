---
id: ZSCAD-040
title: "OpenSCAD: installable headless library target"
epic: E, OpenSCAD engine
repo: openscad
depends_on: []
estimate: 3d
status: todo
---

## Context

OpenSCAD builds its core into `OpenSCADLibInternal` (static) and links the
executable `OpenSCADExe` from it (`CMakeLists.txt:129`, `:140`).
`-DHEADLESS=ON` builds without Qt (`CMakeLists.txt:48`). The core is almost
Qt-free; Qt is referenced outside `src/gui` only by `src/openscad_gui.cc`,
`src/main_wrapper.cc`, `src/LibraryInfo.cc` and `src/utils/version_check.h`.
The Zed side needs a library it can link without pulling in `main()`, Qt or
global CLI state.

Work in the user's OpenSCAD fork on a branch `zed-library`. Keep changes
minimal and upstreamable.

## Scope

1. Verify `HEADLESS=ON` builds `OpenSCADLibInternal` with no Qt symbols
   (`nm` check script). Fix leaks if any, behind `#ifndef OPENSCAD_NOGUI`
   guards that already exist, or by moving files to the GUI source list.
2. Add option `OPENSCAD_BUILD_LIBRARY` (default OFF) that:
   - builds `OpenSCADLibInternal` with `POSITION_INDEPENDENT_CODE ON`,
   - installs it with its public include directories and an exported CMake
     package `OpenSCADCore` (`find_package(OpenSCADCore)`), listing transitive
     link dependencies (CGAL/GMP/MPFR, Manifold, Clipper2, Boost, Eigen,
     freetype, harfbuzz, fontconfig, libxml2, lib3mf, …) as `INTERFACE` links.
3. Document the required global initialisation that `openscad.cc` does before
   evaluating (font cache, `PlatformUtils`, `Builtins::instance()->initialize()`,
   `ExportFormat` registry, feature flags, `RenderSettings` backend selection),
   and expose it as a single function:
   ```cpp
   namespace openscad { void initialize_library(const LibraryOptions&); }
   ```
   placed in a new `src/core/LibraryInit.{h,cc}` that `openscad.cc` also calls,
   so it cannot drift.
4. Confirm the Manifold backend is selectable without CLI parsing.

## Acceptance criteria

- `cmake -DHEADLESS=ON -DOPENSCAD_BUILD_LIBRARY=ON` builds and installs to a
  prefix on Arch Linux with system packages; a 30-line C++ test program links
  against it with `find_package(OpenSCADCore)` and renders a cube to STL.
- `OpenSCADExe` behaviour unchanged (existing ctest suite passes).
- Patch size kept small; each change justified in the PR description.

## Out of scope

- Thread safety of the core (handled by the engine running on one dedicated
  thread, ZSCAD-042).
