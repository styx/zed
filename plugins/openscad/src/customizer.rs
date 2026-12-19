//! The customizer: a widget for each parameter of the model, whose values
//! override the source's when the preview renders. The source text is never
//! changed.

use std::collections::{BTreeMap, HashMap};

use gpui::{
    App, ClickEvent, Context, ElementId, Entity, EventEmitter, FocusHandle, Focusable, IntoElement,
    Render, ScrollHandle, SharedString, Subscription, Window, prelude::*,
};
use ui::{
    ContextMenu, Disclosure, DropdownMenu, IconButton, IconName, IconSize, Label, LabelSize,
    Switch, ToggleState, Tooltip, prelude::*,
};
use ui_input::{ErasedEditorEvent, InputField};

use crate::parameter_sets::ParameterSet;
use crate::parameters::{
    Choice, NumberLimits, Parameter, ParameterKind, Step, Value, definitions, parse_number,
};

/// Every control has the same tab index, so Tab follows the layout.
const TAB_INDEX: isize = 0;

/// What the preview hears from the customizer.
pub enum CustomizerEvent {
    /// The overrides changed. `at_once` is false while the user types, so
    /// the render waits for a pause.
    Changed { at_once: bool },
}

/// The parameters of a model and the values the user gave them.
pub struct Customizer {
    parameters: Vec<Parameter>,
    /// Only values unlike the parameter's default. Overrides of parameters
    /// the model stops declaring are kept, so a typo in the source doesn't
    /// lose them.
    overrides: BTreeMap<String, Value>,
    parameter_sets: Vec<ParameterSet>,
    fields: HashMap<FieldKey, Field>,
    collapsed_groups: Vec<String>,
    focus_handle: FocusHandle,
    scroll_handle: ScrollHandle,
}

/// A text field: one number of a parameter, or its text.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct FieldKey {
    name: String,
    component: usize,
}

pub struct Field {
    input: Entity<InputField>,
    /// What the field holds when it is valid. The field is rewritten only
    /// when the value changes elsewhere, so typing "1.0" stays "1.0".
    shown: FieldValue,
    error: Option<SharedString>,
    _edits: Subscription,
}

impl Field {
    pub fn input(&self) -> &Entity<InputField> {
        &self.input
    }

    /// Why the field's text isn't applied.
    pub fn error(&self) -> Option<&SharedString> {
        self.error.as_ref()
    }
}

#[derive(Clone, Debug, PartialEq)]
enum FieldValue {
    Number(f64),
    Text(String),
}

impl FieldValue {
    fn text(&self) -> String {
        match self {
            FieldValue::Number(number) => number.to_string(),
            FieldValue::Text(text) => text.clone(),
        }
    }
}

impl EventEmitter<CustomizerEvent> for Customizer {}

impl Customizer {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            parameters: Vec::new(),
            overrides: BTreeMap::new(),
            parameter_sets: Vec::new(),
            fields: HashMap::new(),
            collapsed_groups: Vec::new(),
            focus_handle: cx.focus_handle(),
            scroll_handle: ScrollHandle::new(),
        }
    }

    pub fn parameters(&self) -> &[Parameter] {
        &self.parameters
    }

    pub fn parameter_sets(&self) -> &[ParameterSet] {
        &self.parameter_sets
    }

    /// What a new run of `openscad` declares. Overrides that no longer fit
    /// their parameter are dropped.
    pub fn set_parameters(
        &mut self,
        parameters: Vec<Parameter>,
        parameter_sets: Vec<ParameterSet>,
        cx: &mut Context<Self>,
    ) {
        self.overrides.retain(|name, value| {
            parameters
                .iter()
                .find(|parameter| &parameter.name == name)
                .is_none_or(|parameter| parameter.fits(value) && value != &parameter.default)
        });
        self.parameters = parameters;
        self.parameter_sets = parameter_sets;
        cx.notify();
    }

    /// The `-D` arguments the next render passes.
    pub fn definitions(&self) -> Vec<String> {
        definitions(&self.parameters, &self.overrides)
    }

    fn parameter(&self, name: &str) -> Option<&Parameter> {
        self.parameters
            .iter()
            .find(|parameter| parameter.name == name)
    }

    fn value<'a>(&'a self, parameter: &'a Parameter) -> &'a Value {
        self.overrides
            .get(&parameter.name)
            .unwrap_or(&parameter.default)
    }

    /// Gives `name` a value at once, as a checkbox or a drop-down does.
    pub fn set_value(&mut self, name: &str, value: Value, cx: &mut Context<Self>) {
        self.change(name, value, true, cx);
    }

    fn change(&mut self, name: &str, value: Value, at_once: bool, cx: &mut Context<Self>) {
        let Some(parameter) = self.parameter(name) else {
            return;
        };
        if !parameter.fits(&value) || self.value(parameter) == &value {
            return;
        }
        if value == parameter.default {
            self.overrides.remove(name);
        } else {
            self.overrides.insert(name.to_string(), value);
        }
        cx.emit(CustomizerEvent::Changed { at_once });
        cx.notify();
    }

    /// Moves a number one step, within its limits.
    pub fn step(&mut self, name: &str, step: Step, cx: &mut Context<Self>) {
        let Some(parameter) = self.parameter(name) else {
            return;
        };
        let (ParameterKind::Number(limits), Value::Number(number)) =
            (&parameter.kind, self.value(parameter))
        else {
            return;
        };
        let stepped = limits.step(*number, step);
        self.set_value(name, Value::Number(stepped), cx);
    }

    /// Gives `name` back the source's value.
    pub fn reset(&mut self, name: &str, cx: &mut Context<Self>) {
        if let Some(default) = self
            .parameter(name)
            .map(|parameter| parameter.default.clone())
        {
            self.set_value(name, default, cx);
        }
    }

    /// Takes the values of parameter set `index`; parameters it leaves out
    /// get the source's values.
    pub fn apply_set(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(set) = self.parameter_sets.get(index) else {
            return;
        };
        let overrides = set.overrides(&self.parameters);
        if overrides != self.overrides {
            self.overrides = overrides;
            cx.emit(CustomizerEvent::Changed { at_once: true });
            cx.notify();
        }
    }

    /// The text field for number `component` of `name`, or its text.
    pub fn field(&self, name: &str, component: usize) -> Option<&Field> {
        self.fields.get(&FieldKey {
            name: name.to_string(),
            component,
        })
    }

    fn field_edited(&mut self, key: &FieldKey, cx: &mut Context<Self>) {
        let Some(field) = self.fields.get(key) else {
            return;
        };
        let text = field.input.read(cx).text(cx);
        let Some(parameter) = self.parameter(&key.name) else {
            return;
        };
        let parsed = parse_field(parameter, self.value(parameter), key.component, &text);
        let input = field.input.clone();
        let error = match parsed {
            Ok((shown, value)) => {
                if let Some(field) = self.fields.get_mut(key) {
                    field.shown = shown;
                }
                self.change(&key.name, value, false, cx);
                None
            }
            Err(error) => Some(error),
        };
        if let Some(field) = self.fields.get_mut(key) {
            field.error = error.clone();
        }
        input.update(cx, |input, cx| input.set_error(error, cx));
    }

    /// Makes a field for each number and text, and makes each show its
    /// value unless the user is typing something else into it.
    fn sync_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let wanted = self
            .parameters
            .iter()
            .flat_map(|parameter| {
                field_values(parameter, self.value(parameter))
                    .into_iter()
                    .enumerate()
                    .map(|(component, value)| {
                        let key = FieldKey {
                            name: parameter.name.clone(),
                            component,
                        };
                        (key, value)
                    })
            })
            .collect::<Vec<_>>();
        self.fields
            .retain(|key, _| wanted.iter().any(|(wanted, _)| wanted == key));
        for (key, value) in wanted {
            match self.fields.get_mut(&key) {
                Some(field) if field.shown == value => {}
                Some(field) => {
                    let editor = field.input.read(cx).editor().clone();
                    editor.set_text(&value.text(), window, cx);
                    field.shown = value;
                    field.error = None;
                    field
                        .input
                        .update(cx, |input, cx| input.set_error(None::<SharedString>, cx));
                }
                None => {
                    let field = self.new_field(key.clone(), value, window, cx);
                    self.fields.insert(key, field);
                }
            }
        }
    }

    fn new_field(
        &self,
        key: FieldKey,
        value: FieldValue,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Field {
        let input = cx.new(|cx| InputField::new(window, cx, "").tab_index(TAB_INDEX));
        let editor = input.read(cx).editor().clone();
        editor.set_text(&value.text(), window, cx);
        let customizer = cx.entity().downgrade();
        let edits = editor.subscribe(
            Box::new(move |event, _, cx| {
                if event == ErasedEditorEvent::BufferEdited {
                    customizer
                        .update(cx, |customizer, cx| customizer.field_edited(&key, cx))
                        .ok();
                }
            }),
            window,
            cx,
        );
        Field {
            input,
            shown: value,
            error: None,
            _edits: edits,
        }
    }

    fn toggle_group(&mut self, group: &str, cx: &mut Context<Self>) {
        if let Some(index) = self.collapsed_groups.iter().position(|name| name == group) {
            self.collapsed_groups.remove(index);
        } else {
            self.collapsed_groups.push(group.to_string());
        }
        cx.notify();
    }
}

/// The values of a parameter's text fields: one per number, or its text.
/// Checkboxes and drop-downs have none.
fn field_values(parameter: &Parameter, value: &Value) -> Vec<FieldValue> {
    match (&parameter.kind, value) {
        (ParameterKind::Number(_), Value::Number(number)) => vec![FieldValue::Number(*number)],
        (ParameterKind::Vector(_), Value::Vector(numbers)) => {
            numbers.iter().copied().map(FieldValue::Number).collect()
        }
        (ParameterKind::Text { .. }, Value::Text(text)) => vec![FieldValue::Text(text.clone())],
        _ => Vec::new(),
    }
}

/// Reads what was typed into field `component` of `parameter`, whose value
/// is `value`: what the field holds and the parameter's new value, or why
/// it can't be used.
fn parse_field(
    parameter: &Parameter,
    value: &Value,
    component: usize,
    text: &str,
) -> Result<(FieldValue, Value), SharedString> {
    match (&parameter.kind, value) {
        (ParameterKind::Number(limits), Value::Number(_)) => {
            let number = parse_limited_number(limits, text)?;
            Ok((FieldValue::Number(number), Value::Number(number)))
        }
        (ParameterKind::Vector(limits), Value::Vector(numbers)) => {
            let number = parse_limited_number(limits, text)?;
            let mut numbers = numbers.clone();
            if let Some(slot) = numbers.get_mut(component) {
                *slot = number;
            }
            Ok((FieldValue::Number(number), Value::Vector(numbers)))
        }
        (ParameterKind::Text { max_length }, Value::Text(_)) => {
            if let Some(max_length) = max_length
                && text.chars().count() > *max_length
            {
                return Err(format!("At most {max_length} characters").into());
            }
            Ok((
                FieldValue::Text(text.to_string()),
                Value::Text(text.to_string()),
            ))
        }
        _ => Err("Not editable as text".into()),
    }
}

fn parse_limited_number(limits: &NumberLimits, text: &str) -> Result<f64, SharedString> {
    let number = parse_number(text).ok_or("Not a number")?;
    if limits.contains(number) {
        return Ok(number);
    }
    Err(limits.describe().unwrap_or_default().into())
}

impl Focusable for Customizer {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for Customizer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_fields(window, cx);
        let mut groups: Vec<(&str, Vec<&Parameter>)> = Vec::new();
        for parameter in &self.parameters {
            match groups
                .iter_mut()
                .find(|(group, _)| *group == parameter.group)
            {
                Some((_, members)) => members.push(parameter),
                None => groups.push((&parameter.group, vec![parameter])),
            }
        }
        let mut children = Vec::new();
        if !self.parameter_sets.is_empty() {
            children.push(self.render_sets(window, cx));
        }
        for (group, members) in groups {
            children.push(self.render_group(group, &members, window, cx));
        }
        v_flex()
            .id("openscad-customizer")
            .debug_selector(|| "openscad-customizer".into())
            .key_context("OpenScadCustomizer")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|_, _: &menu::SelectNext, window, cx| window.focus_next(cx)))
            .on_action(cx.listener(|_, _: &menu::SelectPrevious, window, cx| window.focus_prev(cx)))
            .w(px(280.))
            .h_full()
            .flex_none()
            .gap_2()
            .p_2()
            .border_l_1()
            .border_color(cx.theme().colors().border)
            .bg(cx.theme().colors().panel_background)
            .overflow_y_scroll()
            .track_scroll(&self.scroll_handle)
            .children(children)
    }
}

impl Customizer {
    fn render_sets(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let customizer = cx.entity().downgrade();
        let names = self
            .parameter_sets
            .iter()
            .map(|set| set.name.clone())
            .collect::<Vec<_>>();
        let menu = ContextMenu::build(window, cx, move |mut menu, _, _| {
            for (index, name) in names.into_iter().enumerate() {
                let customizer = customizer.clone();
                menu = menu.entry(name, None, move |_, cx| {
                    customizer
                        .update(cx, |customizer, cx| customizer.apply_set(index, cx))
                        .ok();
                });
            }
            menu
        });
        v_flex()
            .gap_1()
            .child(Label::new("Parameter set").size(LabelSize::Small))
            .child(with_selector(
                "openscad-parameter-sets".to_string(),
                DropdownMenu::new("openscad-parameter-sets", "Choose a set…", menu)
                    .full_width(true)
                    .tab_index(TAB_INDEX),
            ))
            .into_any_element()
    }

    fn render_group(
        &self,
        group: &str,
        members: &[&Parameter],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let collapsed = self.collapsed_groups.iter().any(|name| name == group);
        let group_name = group.to_string();
        let header = h_flex()
            .gap_1()
            .child(with_selector(
                format!("openscad-group-{group}"),
                Disclosure::new(ElementId::Name(format!("group-{group}").into()), !collapsed)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.toggle_group(&group_name, cx)
                    })),
            ))
            .child(
                Label::new(group.to_string())
                    .size(LabelSize::Small)
                    .color(Color::Muted),
            );
        let mut children = vec![header.into_any_element()];
        if !collapsed {
            for parameter in members {
                children.push(self.render_parameter(parameter, window, cx));
            }
        }
        v_flex().gap_2().children(children).into_any_element()
    }

    fn render_parameter(
        &self,
        parameter: &Parameter,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name = parameter.name.clone();
        let reset = self.overrides.contains_key(&parameter.name).then(|| {
            IconButton::new(
                SharedString::from(format!("reset-{name}")),
                IconName::RotateCcw,
            )
            .icon_size(IconSize::Small)
            .tab_index(TAB_INDEX)
            .tooltip(Tooltip::text("Reset to the Source's Value"))
            .on_click(cx.listener(move |this, _, _, cx| this.reset(&name, cx)))
        });
        let caption = parameter.caption.clone().map(|caption| {
            Label::new(caption)
                .size(LabelSize::Small)
                .color(Color::Muted)
        });
        v_flex()
            .gap_0p5()
            .pl_4()
            .child(
                h_flex()
                    .justify_between()
                    .child(Label::new(parameter.name.clone()))
                    .children(reset),
            )
            .children(caption)
            .child(self.render_widget(parameter, window, cx))
            .into_any_element()
    }

    fn render_widget(
        &self,
        parameter: &Parameter,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name = parameter.name.clone();
        let value = self.value(parameter);
        match &parameter.kind {
            ParameterKind::Toggle => {
                let checked = matches!(value, Value::Bool(true));
                with_selector(
                    format!("openscad-toggle-{name}"),
                    Switch::new(SharedString::from(format!("toggle-{name}")), checked.into())
                        .tab_index(TAB_INDEX)
                        .on_click(cx.listener(move |this, state: &ToggleState, _, cx| {
                            this.set_value(&name, Value::Bool(state.selected()), cx)
                        })),
                )
            }
            ParameterKind::Choice(choices) => self.render_choice(&name, choices, value, window, cx),
            ParameterKind::Number(_) => h_flex()
                .gap_1()
                .children(
                    self.field(&name, 0)
                        .map(|field| div().flex_1().child(field.input.clone())),
                )
                .child(self.step_button(&name, Step::Down, cx))
                .child(self.step_button(&name, Step::Up, cx))
                .into_any_element(),
            ParameterKind::Vector(_) | ParameterKind::Text { .. } => {
                let components = field_values(parameter, value).len();
                h_flex()
                    .gap_1()
                    .children(
                        (0..components)
                            .filter_map(|component| self.field(&name, component))
                            .map(|field| div().flex_1().child(field.input.clone())),
                    )
                    .into_any_element()
            }
        }
    }

    fn step_button(&self, name: &str, step: Step, cx: &mut Context<Self>) -> AnyElement {
        let (id, icon, tooltip) = match step {
            Step::Down => ("down", IconName::Dash, "Decrease"),
            Step::Up => ("up", IconName::Plus, "Increase"),
        };
        let id = format!("openscad-step-{id}-{name}");
        let name = name.to_string();
        with_selector(
            id.clone(),
            IconButton::new(SharedString::from(id), icon)
                .icon_size(IconSize::Small)
                .tab_index(TAB_INDEX)
                .tooltip(Tooltip::text(tooltip))
                .on_click(cx.listener(move |this, _, _, cx| this.step(&name, step, cx))),
        )
    }

    fn render_choice(
        &self,
        name: &str,
        choices: &[Choice],
        value: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let label = choice_label(choices, value);
        let customizer = cx.entity().downgrade();
        let choices = choices.to_vec();
        let parameter = name.to_string();
        let menu = ContextMenu::build(window, cx, move |mut menu, _, _| {
            for choice in choices {
                let customizer = customizer.clone();
                let parameter = parameter.clone();
                menu = menu.entry(choice.label, None, move |_, cx| {
                    customizer
                        .update(cx, |customizer, cx| {
                            customizer.set_value(&parameter, choice.value.clone(), cx)
                        })
                        .ok();
                });
            }
            menu
        });
        with_selector(
            format!("openscad-choice-{name}"),
            DropdownMenu::new(SharedString::from(format!("choice-{name}")), label, menu)
                .full_width(true)
                .tab_index(TAB_INDEX),
        )
    }
}

/// What a drop-down shows for `value`: its option's label, or the value
/// itself if no option has it.
fn choice_label(choices: &[Choice], value: &Value) -> String {
    choices
        .iter()
        .find(|choice| &choice.value == value)
        .map_or_else(|| value.literal(), |choice| choice.label.clone())
}

/// `element`, findable by tests through `selector`.
fn with_selector(selector: String, element: impl IntoElement) -> AnyElement {
    div()
        .debug_selector(move || selector)
        .child(element)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drop_down_shows_the_label_of_its_value() {
        let choices = [
            Choice {
                label: "small".into(),
                value: Value::Number(30.0),
            },
            Choice {
                label: "large".into(),
                value: Value::Number(70.0),
            },
        ];
        assert_eq!(choice_label(&choices, &Value::Number(70.0)), "large");
        assert_eq!(choice_label(&choices, &Value::Number(50.0)), "50");
    }
}
