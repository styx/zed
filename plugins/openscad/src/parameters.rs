//! The customizer parameters of a model, as `openscad --export-format param`
//! reports them, and the values that override them.

use std::collections::BTreeMap;

use anyhow::Context as _;
use serde::Deserialize;

/// One top-level variable the customizer shows.
#[derive(Clone, Debug, PartialEq)]
pub struct Parameter {
    pub name: String,
    pub caption: Option<String>,
    pub group: String,
    /// The value in the source. It always fits `kind`.
    pub default: Value,
    pub kind: ParameterKind,
}

/// Which widget a parameter gets.
#[derive(Clone, Debug, PartialEq)]
pub enum ParameterKind {
    Toggle,
    Number(NumberLimits),
    /// 1 to 4 numbers, as many as the default has.
    Vector(NumberLimits),
    /// One of a list of numbers or strings, all of the default's kind.
    Choice(Vec<Choice>),
    Text {
        max_length: Option<usize>,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NumberLimits {
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub step: Option<f64>,
}

/// Which way a step button moves a number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Down,
    Up,
}

impl NumberLimits {
    /// Whether `number` is within the limits.
    pub fn contains(&self, number: f64) -> bool {
        self.min.is_none_or(|min| number >= min) && self.max.is_none_or(|max| number <= max)
    }

    /// The range, as the field's error says it: `None` if there is none.
    pub fn describe(&self) -> Option<String> {
        match (self.min, self.max) {
            (Some(min), Some(max)) => Some(format!("Between {min} and {max}")),
            (Some(min), None) => Some(format!("At least {min}")),
            (None, Some(max)) => Some(format!("At most {max}")),
            (None, None) => None,
        }
    }

    /// `number` moved one step (1 if the parameter has none) and kept
    /// within the limits, without the rounding noise of adding decimals.
    pub fn step(&self, number: f64, step: Step) -> f64 {
        let size = self.step.filter(|size| *size > 0.0).unwrap_or(1.0);
        let stepped = match step {
            Step::Down => number - size,
            Step::Up => number + size,
        };
        let scale = 10f64.powi(decimals(size).max(decimals(number)));
        let rounded = (stepped * scale).round() / scale;
        let rounded = self.min.map_or(rounded, |min| rounded.max(min));
        self.max.map_or(rounded, |max| rounded.min(max))
    }
}

/// How many decimals `number` is written with.
fn decimals(number: f64) -> i32 {
    let text = number.to_string();
    text.split_once('.')
        .map_or(0, |(_, decimals)| decimals.len() as i32)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub label: String,
    pub value: Value,
}

/// A value of a parameter: what the source says or what the user picked.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Bool(bool),
    Number(f64),
    Vector(Vec<f64>),
    Text(String),
}

pub fn parse_parameters(json: &str) -> anyhow::Result<Vec<Parameter>> {
    let export: RawExport =
        serde_json::from_str(json).context("openscad printed parameters Zed can't read")?;
    Ok(export
        .parameters
        .into_iter()
        .filter_map(RawParameter::parse)
        .collect())
}

/// The longest vector the customizer shows, as in OpenSCAD.
const MAX_VECTOR_LENGTH: usize = 4;

#[derive(Deserialize)]
struct RawExport {
    parameters: Vec<RawParameter>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawParameter {
    name: String,
    caption: Option<String>,
    group: String,
    initial: serde_json::Value,
    #[serde(rename = "type")]
    kind: String,
    min: Option<f64>,
    max: Option<f64>,
    step: Option<f64>,
    options: Option<Vec<RawChoice>>,
    max_length: Option<usize>,
}

#[derive(Deserialize)]
struct RawChoice {
    name: String,
    value: serde_json::Value,
}

impl RawParameter {
    /// The parameter, unless it is of a kind Zed doesn't know.
    fn parse(self) -> Option<Parameter> {
        let default = Value::from_json(&self.initial)?;
        let limits = NumberLimits {
            min: self.min,
            max: self.max,
            step: self.step,
        };
        let kind = match (self.kind.as_str(), &default, self.options) {
            ("boolean", Value::Bool(_), None) => ParameterKind::Toggle,
            ("number" | "string", _, Some(options)) => {
                ParameterKind::Choice(parse_choices(options)?)
            }
            ("number", Value::Number(_), None) => ParameterKind::Number(limits),
            ("number", Value::Vector(_), None) => ParameterKind::Vector(limits),
            ("string", Value::Text(_), None) => ParameterKind::Text {
                max_length: self.max_length,
            },
            _ => return None,
        };
        let parameter = Parameter {
            name: self.name,
            caption: self.caption,
            group: self.group,
            default,
            kind,
        };
        parameter.fits(&parameter.default).then_some(parameter)
    }
}

fn parse_choices(options: Vec<RawChoice>) -> Option<Vec<Choice>> {
    options
        .into_iter()
        .map(|option| {
            Some(Choice {
                label: option.name,
                value: Value::from_json(&option.value)?,
            })
        })
        .collect()
}

impl Parameter {
    /// Whether `value` can stand for this parameter.
    pub fn fits(&self, value: &Value) -> bool {
        match (&self.kind, value) {
            (ParameterKind::Toggle, Value::Bool(_))
            | (ParameterKind::Number(_), Value::Number(_))
            | (ParameterKind::Text { .. }, Value::Text(_)) => true,
            (ParameterKind::Vector(_), Value::Vector(numbers)) => {
                (1..=MAX_VECTOR_LENGTH).contains(&numbers.len())
            }
            (ParameterKind::Choice(choices), Value::Number(_) | Value::Text(_)) => {
                choices.iter().all(|choice| same_kind(&choice.value, value))
            }
            _ => false,
        }
    }

    /// Reads a value of an OpenSCAD parameter set, where every value is a
    /// string.
    pub fn parse_set_value(&self, text: &str) -> Option<Value> {
        let value = match &self.default {
            Value::Bool(_) => Value::Bool(text.trim().parse().ok()?),
            Value::Number(_) => Value::Number(parse_number(text)?),
            Value::Vector(default) => Value::Vector(parse_vector(text, default.len())?),
            Value::Text(_) => Value::Text(text.to_string()),
        };
        self.fits(&value).then_some(value)
    }
}

/// `[1, 2]`, if it has `length` numbers.
fn parse_vector(text: &str, length: usize) -> Option<Vec<f64>> {
    let numbers = text
        .trim()
        .strip_prefix('[')?
        .strip_suffix(']')?
        .split(',')
        .map(parse_number)
        .collect::<Option<Vec<_>>>()?;
    (numbers.len() == length).then_some(numbers)
}

/// A finite number, as typed or as a parameter set has it.
pub fn parse_number(text: &str) -> Option<f64> {
    text.trim()
        .parse::<f64>()
        .ok()
        .filter(|number| number.is_finite())
}

fn same_kind(a: &Value, b: &Value) -> bool {
    std::mem::discriminant(a) == std::mem::discriminant(b)
}

impl Value {
    fn from_json(json: &serde_json::Value) -> Option<Self> {
        Some(match json {
            serde_json::Value::Bool(value) => Value::Bool(*value),
            serde_json::Value::Number(number) => Value::Number(number.as_f64()?),
            serde_json::Value::String(text) => Value::Text(text.clone()),
            serde_json::Value::Array(items) => Value::Vector(
                items
                    .iter()
                    .map(serde_json::Value::as_f64)
                    .collect::<Option<_>>()?,
            ),
            serde_json::Value::Null | serde_json::Value::Object(_) => return None,
        })
    }

    /// The value as an OpenSCAD literal.
    pub fn literal(&self) -> String {
        match self {
            Value::Bool(value) => value.to_string(),
            Value::Number(number) => number.to_string(),
            Value::Vector(numbers) => {
                let numbers = numbers.iter().map(f64::to_string).collect::<Vec<_>>();
                format!("[{}]", numbers.join(", "))
            }
            Value::Text(text) => {
                let escaped = text.replace('\\', "\\\\").replace('"', "\\\"");
                format!("\"{escaped}\"")
            }
        }
    }
}

/// The `-D` arguments for the overrides of parameters the model declares.
pub fn definitions(parameters: &[Parameter], overrides: &BTreeMap<String, Value>) -> Vec<String> {
    parameters
        .iter()
        .filter_map(|parameter| {
            let value = overrides.get(&parameter.name)?;
            Some(format!("{}={}", parameter.name, value.literal()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn number(name: &str, default: f64, limits: NumberLimits) -> Parameter {
        Parameter {
            name: name.into(),
            caption: None,
            group: "Parameters".into(),
            default: Value::Number(default),
            kind: ParameterKind::Number(limits),
        }
    }

    #[test]
    fn every_parameter_form_gets_its_widget() {
        // What openscad 2026.11-RC1 prints for each customizer form.
        let json = r#"{"parameters":[
            {"caption":"a slider","group":"Drop","initial":5.0,"max":10.0,"min":0.0,"name":"s","step":1.0,"type":"number"},
            {"group":"Drop","initial":3.0,"name":"sp","step":0.5,"type":"number"},
            {"caption":"labelled","group":"Drop","initial":1.0,"name":"ln","options":[{"name":"one","value":1.0},{"name":"two","value":2.0}],"type":"number"},
            {"group":"Drop","initial":"Hi","name":"m","options":[{"name":"Hi","value":"Hi"},{"name":"Bye","value":"Bye"}],"type":"string"},
            {"group":"Drop","initial":"ab","maxLength":8,"name":"tx","type":"string"},
            {"group":"Drop","initial":"free","name":"free","type":"string"},
            {"group":"Drop","initial":[1.0,2.0,3.0,4.0],"max":10.0,"min":0.0,"name":"v4","step":1.0,"type":"number"},
            {"group":"Global","initial":false,"name":"b","type":"boolean"}
        ],"title":"<stdin>"}"#;
        let parameters = parse_parameters(json).unwrap();
        let kinds = parameters
            .iter()
            .map(|parameter| (parameter.name.as_str(), &parameter.kind))
            .collect::<Vec<_>>();
        let slider = NumberLimits {
            min: Some(0.0),
            max: Some(10.0),
            step: Some(1.0),
        };
        assert_eq!(
            kinds,
            [
                ("s", &ParameterKind::Number(slider)),
                (
                    "sp",
                    &ParameterKind::Number(NumberLimits {
                        step: Some(0.5),
                        ..NumberLimits::default()
                    })
                ),
                (
                    "ln",
                    &ParameterKind::Choice(vec![
                        Choice {
                            label: "one".into(),
                            value: Value::Number(1.0)
                        },
                        Choice {
                            label: "two".into(),
                            value: Value::Number(2.0)
                        },
                    ])
                ),
                (
                    "m",
                    &ParameterKind::Choice(vec![
                        Choice {
                            label: "Hi".into(),
                            value: Value::Text("Hi".into())
                        },
                        Choice {
                            label: "Bye".into(),
                            value: Value::Text("Bye".into())
                        },
                    ])
                ),
                (
                    "tx",
                    &ParameterKind::Text {
                        max_length: Some(8)
                    }
                ),
                ("free", &ParameterKind::Text { max_length: None }),
                ("v4", &ParameterKind::Vector(slider)),
                ("b", &ParameterKind::Toggle),
            ]
        );
        assert_eq!(parameters[0].caption.as_deref(), Some("a slider"));
        assert_eq!(parameters[0].group, "Drop");
        assert_eq!(parameters[0].default, Value::Number(5.0));
        assert_eq!(parameters[1].caption, None);
        assert_eq!(
            parameters[6].default,
            Value::Vector(vec![1.0, 2.0, 3.0, 4.0])
        );
        assert_eq!(parameters[7].group, "Global");
        assert_eq!(parameters[7].default, Value::Bool(false));
    }

    #[test]
    fn parameters_whose_default_does_not_fit_are_left_out() {
        let json = r#"{"parameters":[
            {"group":"G","initial":"text","name":"wrong_type","type":"number"},
            {"group":"G","initial":[],"name":"empty_vector","type":"number"},
            {"group":"G","initial":[1,2,3,4,5],"name":"long_vector","type":"number"},
            {"group":"G","initial":1.0,"name":"mixed_options","options":[{"name":"a","value":"a"}],"type":"number"},
            {"group":"G","initial":1.0,"name":"future","type":"colour"},
            {"group":"G","initial":true,"name":"kept","type":"boolean"}
        ]}"#;
        let names = parse_parameters(json)
            .unwrap()
            .into_iter()
            .map(|parameter| parameter.name)
            .collect::<Vec<_>>();
        assert_eq!(names, ["kept"]);
        assert!(parse_parameters("not json").is_err());
    }

    #[test]
    fn literals_read_back_as_the_same_value() {
        assert_eq!(Value::Bool(true).literal(), "true");
        assert_eq!(Value::Number(7.0).literal(), "7");
        assert_eq!(Value::Number(-0.25).literal(), "-0.25");
        assert_eq!(Value::Vector(vec![1.0, 2.5]).literal(), "[1, 2.5]");
        assert_eq!(
            Value::Text(r#"say "hi" \ bye"#.into()).literal(),
            r#""say \"hi\" \\ bye""#
        );
    }

    #[test]
    fn set_values_are_read_by_the_parameter_type() {
        let toggle = Parameter {
            kind: ParameterKind::Toggle,
            default: Value::Bool(false),
            ..number("b", 0.0, NumberLimits::default())
        };
        assert_eq!(toggle.parse_set_value("true"), Some(Value::Bool(true)));
        assert_eq!(toggle.parse_set_value("yes"), None);
        assert!(!toggle.fits(&Value::Number(1.0)), "a number is no boolean");

        let count = number("count", 7.0, NumberLimits::default());
        assert_eq!(count.parse_set_value(" 9 "), Some(Value::Number(9.0)));
        assert_eq!(count.parse_set_value("inf"), None);
        assert_eq!(count.parse_set_value("nine"), None);

        let size = Parameter {
            kind: ParameterKind::Vector(NumberLimits::default()),
            default: Value::Vector(vec![1.0, 2.0]),
            ..count.clone()
        };
        assert_eq!(
            size.parse_set_value("[3, 4.5]"),
            Some(Value::Vector(vec![3.0, 4.5]))
        );
        assert_eq!(size.parse_set_value("[3]"), None);
        assert_eq!(size.parse_set_value("3, 4"), None);

        let message = Parameter {
            kind: ParameterKind::Text { max_length: None },
            default: Value::Text("hi".into()),
            ..count.clone()
        };
        assert_eq!(
            message.parse_set_value("Happy Birthday!"),
            Some(Value::Text("Happy Birthday!".into()))
        );

        let size_choice = Parameter {
            kind: ParameterKind::Choice(vec![Choice {
                label: "large".into(),
                value: Value::Number(70.0),
            }]),
            ..count
        };
        assert_eq!(size_choice.parse_set_value("50"), Some(Value::Number(50.0)));
    }

    #[test]
    fn steps_stay_within_the_limits_without_rounding_noise() {
        let limits = NumberLimits {
            min: Some(0.0),
            max: Some(1.0),
            step: Some(0.1),
        };
        assert_eq!(limits.step(0.2, Step::Up), 0.3);
        assert_eq!(limits.step(0.3, Step::Down), 0.2);
        assert_eq!(limits.step(0.95, Step::Up), 1.0);
        assert_eq!(limits.step(0.05, Step::Down), 0.0);
        assert_eq!(limits.step(0.25, Step::Up), 0.35);
        assert_eq!(NumberLimits::default().step(7.0, Step::Up), 8.0);
        let zero_step = NumberLimits {
            step: Some(0.0),
            ..NumberLimits::default()
        };
        assert_eq!(zero_step.step(-2.0, Step::Down), -3.0);

        assert!(limits.contains(0.0) && limits.contains(1.0));
        assert!(!limits.contains(-0.1) && !limits.contains(1.1));
        assert!(NumberLimits::default().contains(-1e9));

        assert_eq!(limits.describe().as_deref(), Some("Between 0 and 1"));
        let at_least = NumberLimits {
            min: Some(2.5),
            ..NumberLimits::default()
        };
        assert_eq!(at_least.describe().as_deref(), Some("At least 2.5"));
        let at_most = NumberLimits {
            max: Some(-1.0),
            ..NumberLimits::default()
        };
        assert_eq!(at_most.describe().as_deref(), Some("At most -1"));
        assert_eq!(NumberLimits::default().describe(), None);
    }

    #[test]
    fn only_declared_parameters_are_defined() {
        let parameters = [number("a", 1.0, NumberLimits::default())];
        let overrides = BTreeMap::from([
            ("a".to_string(), Value::Number(2.0)),
            ("gone".to_string(), Value::Number(3.0)),
        ]);
        assert_eq!(definitions(&parameters, &overrides), ["a=2"]);
    }
}
