//! OpenSCAD's parameter sets: named values for the customizer, kept in a
//! JSON file named like the model (`model.scad` → `model.json`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::Context as _;
use serde::Deserialize;

use crate::parameters::{Parameter, Value};

/// One named set of values.
#[derive(Clone, Debug, PartialEq)]
pub struct ParameterSet {
    pub name: String,
    /// Parameter name → value, as OpenSCAD writes them: all strings.
    values: BTreeMap<String, String>,
}

/// Where OpenSCAD keeps the parameter sets of `model`.
pub fn parameter_sets_path(model: &Path) -> PathBuf {
    model.with_extension("json")
}

/// The sets of a parameter set file, in the file's order.
pub fn parse_parameter_sets(json: &str) -> anyhow::Result<Vec<ParameterSet>> {
    let file: SetsFile =
        serde_json::from_str(json).context("not an OpenSCAD parameter set file")?;
    Ok(file
        .parameter_sets
        .into_iter()
        .map(|(name, values)| ParameterSet { name, values })
        .collect())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetsFile {
    #[serde(default)]
    parameter_sets: indexmap::IndexMap<String, BTreeMap<String, String>>,
}

impl ParameterSet {
    /// The values of this set that `parameters` can take and that differ
    /// from their defaults.
    pub fn overrides(&self, parameters: &[Parameter]) -> BTreeMap<String, Value> {
        parameters
            .iter()
            .filter_map(|parameter| {
                let value = parameter.parse_set_value(self.values.get(&parameter.name)?)?;
                (value != parameter.default).then(|| (parameter.name.clone(), value))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parameters::{NumberLimits, ParameterKind};

    // Shortened from OpenSCAD's examples/Parametric/candleStand.json.
    const CANDLE_STAND: &str = r#"{
        "parameterSets": {
            "Medium Size": {"count": "7", "centerCandle": "true", "length": "50"},
            "small": {"count": "5", "centerCandle": "false", "length": "30", "unknown": "1"}
        },
        "fileFormatVersion": "1"
    }"#;

    #[test]
    fn sets_keep_the_order_of_the_file() {
        let names = parse_parameter_sets(CANDLE_STAND)
            .unwrap()
            .into_iter()
            .map(|set| set.name)
            .collect::<Vec<_>>();
        assert_eq!(names, ["Medium Size", "small"]);
        assert_eq!(parse_parameter_sets("{}").unwrap(), []);
        assert!(parse_parameter_sets(r#"{"parameterSets": {"a": {"b": 1}}}"#).is_err());
    }

    #[test]
    fn a_set_overrides_the_values_unlike_the_defaults() {
        let parameter = |name: &str, default: Value, kind: ParameterKind| Parameter {
            name: name.into(),
            caption: None,
            group: "Parameters".into(),
            default,
            kind,
        };
        let parameters = [
            parameter(
                "count",
                Value::Number(7.0),
                ParameterKind::Number(NumberLimits::default()),
            ),
            parameter("centerCandle", Value::Bool(true), ParameterKind::Toggle),
            parameter(
                "length",
                Value::Number(50.0),
                ParameterKind::Number(NumberLimits::default()),
            ),
        ];
        let sets = parse_parameter_sets(CANDLE_STAND).unwrap();
        assert_eq!(sets[0].overrides(&parameters), BTreeMap::new());
        assert_eq!(
            sets[1].overrides(&parameters),
            BTreeMap::from([
                ("count".to_string(), Value::Number(5.0)),
                ("centerCandle".to_string(), Value::Bool(false)),
                ("length".to_string(), Value::Number(30.0)),
            ])
        );
    }

    #[test]
    fn the_file_is_named_like_the_model() {
        assert_eq!(
            parameter_sets_path(Path::new("/models/candleStand.scad")),
            Path::new("/models/candleStand.json")
        );
    }
}
