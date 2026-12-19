---
id: ZSCAD-053
title: Customizer
epic: F, OpenSCAD in Zed
repo: zed
depends_on: [ZSCAD-051]
estimate: 2d
status: done
---

## Context

OpenSCAD's customizer turns specially commented top-level variables into
widgets, and saves named parameter sets to `<file>.json` next to the model.
Changing a widget re-renders the model without touching the source.

Rewritten on 2026-12-19 for the `openscad` command line (the first version
was written for the dropped engine library). Decided with the user then
(KISS): the customizer lives inside the preview, not in a dock panel;
parameter sets are only loaded, not saved, renamed or deleted; no "write
values to source"; no slider widget.

## What `openscad` gives (2026.11-RC1, checked by hand)

- `openscad -o - --export-format param -` prints the parameters of the
  source on stdin as one line of JSON, in about 0.1 s (it only parses):

  ```json
  {"parameters": [{"name": "count", "caption": "Number of holders",
    "group": "Holders", "initial": 7.0, "min": 3.0, "max": 14.0,
    "step": 1.0, "type": "number"}, …], "title": "<stdin>"}
  ```

  `type` is `number`, `boolean` or `string`. A number's `initial` is a
  number or an array of 1 to 4 numbers (a vector); `min`, `max`, `step` are
  optional. `options` (`[{"name", "value"}]`) makes a drop-down of numbers
  or strings. A string may have `maxLength`. `caption` is optional. Groups
  come from `/* [Name] */` comments, `Parameters` when there is none;
  `[Hidden]` parameters and values that aren't literals (expressions, 5+
  element or mixed vectors) are left out by `openscad`, so Zed never sees
  them.
- `-D name=value` overrides a variable (any OpenSCAD expression). It also
  changes what the param export reports as `initial`, so defaults come from
  a run without `-D`. An invalid `-D` expression is reported as a syntax
  error in `<stdin>` on a line past the end, so Zed must only ever pass
  literals it wrote itself.
- Parameter sets (`<file>.json`, the model's name with `.json`):

  ```json
  {"parameterSets": {"small": {"count": "7", "centerCandle": "true",
    "Message": "Happy Birthday!", "size": "[1, 2]"}},
   "fileFormatVersion": "1"}
  ```

  Every value is a string, read by the parameter's type: strings are not
  quoted.

## Design

- `parameters.rs` (pure): `parse_parameters(json) -> Result<Vec<Parameter>>`.
  `Parameter { name, caption, group, default: Value, kind }`,
  `ParameterKind::{Toggle, Number(NumberLimits), Vector(NumberLimits),
  Choice(Vec<Choice>), Text { max_length }}`,
  `Value::{Bool, Number, Vector, Text}`. Parsing checks the default fits the
  kind, so a widget never meets a value it can't show. `Value::literal()`
  writes the OpenSCAD literal (`-D` argument; strings escaped).
  `Parameter::parse_set_value(&str)` reads a parameter-set string.
  Parameters a model doesn't declare any more are not passed as `-D`.
- `parameter_sets.rs` (pure): `parse_parameter_sets(json) ->
  Result<Vec<ParameterSet>>` in file order.
- `export.rs`: `export_stl` takes the `-D` definitions;
  `export_parameters(source, directory)` runs the param export. The preview
  runs both at once on each render, and reads `<file>.json` (missing = no
  sets). A failed param export (a syntax error) keeps the parameters shown.
- `customizer.rs`: `Customizer` view, owned by the preview: the parameters,
  the overrides (name → value, only values unlike the default), one text
  field per number, vector component or text, collapsed groups, the sets.
  It is the only writer of the overrides; it emits `CustomizerEvent::Changed
  { at_once }` and the preview reads `definitions()` when it renders.
  Typing in a field renders after the usual pause; a checkbox, a drop-down,
  a step button, a reset or a set renders at once.
- Widgets from `ui` and `ui_input`: `Switch` (booleans; `Checkbox` can't
  take keyboard focus), `DropdownMenu`
  (options, parameter sets), `InputField` (numbers, each vector component,
  text) with −/+ buttons on numbers that move by `step` (1 if none) and stay
  within `min`..`max`. A value that doesn't parse or is out of range marks
  the field and isn't applied. Groups collapse with a `Disclosure`; captions
  are muted text; an overridden parameter has a reset button.
- Layout: the customizer is a scrollable column on the right of the preview,
  shown when the model has parameters. `openscad::ToggleCustomizer` hides
  and shows it.

## Touches existing code

None.

## Acceptance criteria

- Every parameter form in `examples/Parametric/` (and the forms above:
  slider range, step, labelled options, `maxLength`, vectors, booleans)
  shows a widget with its default.
- Changing a value re-renders with `-D name=value`; reset returns to the
  source's value; the buffer text never changes.
- Picking a set from a `<file>.json` written by OpenSCAD applies its values.
- Tab moves through the fields top to bottom.

## Tests

- Unit: `parse_parameters` on the forms above (and rejects a default that
  doesn't fit); `literal` (escaping, integers, vectors);
  `parse_set_value`; `parse_parameter_sets` keeps file order.
- With the fake `openscad` (now also answering the param export from source
  lines starting with `param `, and logging `-D` arguments): the customizer
  shows the parameters; a checkbox, a step button, typing, reset and a set
  each re-render with the right `-D`; a syntax error keeps the parameters.
- With the real `openscad` (skipped when missing): the parameters of a model
  like `examples/Parametric/candleStand.scad`, and an override changing the
  rendered size.

## Out of scope

- Saving, renaming, deleting parameter sets; writing values back to the
  source; a slider widget; a dock panel; settings (057).

## Implementation notes

- Each render runs `openscad` twice at once (STL with the `-D` overrides,
  param export without them) and reads `<file>.json`; dropping the render
  kills both. A model that doesn't parse keeps the parameters shown and
  its overrides.
- Overrides hold only values unlike the default; giving a parameter its
  source value removes the override. Overrides of parameters the source
  stops declaring are kept (a typo shouldn't lose them) but not passed;
  overrides that no longer fit their parameter's type are dropped.
- Text fields are created and kept in step with the values in
  `Customizer::render` (that is where a `Window` is): a field is rewritten
  only when its value changed elsewhere (reset, step, set, new source), so
  "1.0" typed stays "1.0". An invalid entry shows an error under the field
  ("Not a number", "Between 3 and 8", "At most 5 characters") and changes
  nothing.
- Step buttons round to the decimals of the step and the value (0.2 + 0.1
  is 0.3) and clamp to the limits.
- Tab: every control has tab index 0; the customizer turns
  `menu::SelectNext`/`SelectPrevious` (Tab, Shift-Tab, and Up/Down in a
  field) into `focus_next`/`focus_prev`. Group disclosures are mouse-only.
- Picking a parameter set replaces all overrides with the set's values that
  differ from the defaults; a value the parameter can't take is skipped.
  A missing or unreadable `<file>.json` means no sets; a malformed one is
  logged.
- Tests that open a `DropdownMenu` must step two frames
  (`window.simulate_next_frame`) before the menu has focus.

## Status

Done.

- Tests: `cargo test -p openscad --lib` (47). New unit tests: parameter
  parsing (every form, rejected defaults), literals, set values, steps and
  limits, parameter set files, drop-down labels. With the fake `openscad`:
  the customizer shows the parameters (and hides without any or on
  `ToggleCustomizer`); the switch, a step button, reset and the source's
  value render at once with the right `-D`, the buffer unchanged; typing
  renders after the pause, invalid entries are refused with a message and
  the field follows a reset; Tab goes through the controls in order; a
  drop-down and a parameter set are picked through their menus; groups
  collapse; a syntax error keeps the parameters and overrides. With the
  real `openscad`: the parameters of a commented model, and an override
  changing the rendered size.
- Quality: every function under CRAP 10 (highest `parse_field` and
  `RawParameter::parse`, 9); dryer clean; mutator: `parameters.rs` 13/14,
  `parameter_sets.rs` 1/1, `export.rs` 4/4, `customizer.rs` 26/28,
  `openscad_preview.rs` 6/6 after removing a log-only branch. Survivors:
  `decimals` returning 1 for integers (equivalent: integer steps on
  integers stay integers at any scale), the sets drop-down's `full_width`
  and a disclosure's open/closed icon (presentation only).
  `./script/clippy -p openscad` clean.
- Not checked by hand in a running Zed: opening the preview needs input
  sent to a focused Zed window.
