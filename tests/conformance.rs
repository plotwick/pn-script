//! Runs the conformance suite: self-written scripts with values that are calculated by hand.
//!
//! `conformance/manifest.toml` has the list of the cases.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use barscope_core::{
    BarSeries, CompileOptions, Diagnostic, InputValue, InputValues, Pane, ScriptEngine,
    StudyOutput, read_bars_csv,
};
use barscope_pine::{PineEngine, version};
use common::Data;
use serde::Deserialize;

/// Each of these areas must have `MIN_PER_AREA` scripts or more.
const REQUIRED_AREAS: [&str; 5] = ["v5", "v6", "input", "ta", "math"];
const MIN_PER_AREA: usize = 4;
const MIN_TOTAL: usize = 30;

/// The largest difference between a value and the expected value.
const TOLERANCE: f64 = 1e-9;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    script: Vec<Case>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    path: String,
    areas: Vec<String>,
    bars: String,
    #[serde(default = "default_symbol")]
    symbol: String,
    #[serde(default = "default_timeframe")]
    timeframe: String,
    #[serde(default)]
    inputs: BTreeMap<String, Input>,
    expect: Expect,
}

fn default_symbol() -> String {
    "TEST".to_string()
}

fn default_timeframe() -> String {
    "1d".to_string()
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Input {
    Bool(bool),
    Number(f64),
    Text(String),
}

/// A case has plots, or a diagnostic if the script must fail.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Expect {
    pane: Option<String>,
    #[serde(default)]
    plots: BTreeMap<String, Vec<f64>>,
    #[serde(default)]
    styles: BTreeMap<String, String>,
    diagnostic: Option<Position>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Position {
    code: String,
    line: u32,
    column: u32,
}

fn folder() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/conformance")
}

fn manifest() -> Manifest {
    let text = std::fs::read_to_string(folder().join("manifest.toml")).unwrap();
    toml::from_str(&text).unwrap()
}

fn source(case: &Case) -> String {
    let path = folder().join(&case.path);
    std::fs::read_to_string(path).unwrap_or_else(|error| panic!("{}: {error}", case.path))
}

fn run(source: &str, data: &Data, inputs: &InputValues) -> Result<StudyOutput, Vec<Diagnostic>> {
    let options = CompileOptions {
        name: "Test",
        library: None,
    };
    PineEngine.compile(source, &options)?.run(data, inputs)
}

/// Runs one case. The error tells what is wrong.
fn check(case: &Case) -> Result<(), String> {
    let source = source(case);
    let bars = read_bars_csv(&folder().join(&case.bars))?.bars;
    let data = Data(BarSeries {
        symbol: case.symbol.clone(),
        timeframe: case.timeframe.parse().map_err(|error| format!("{error}"))?,
        bars,
    });
    let inputs = case.inputs.iter().map(|(name, value)| {
        let value = match value {
            Input::Bool(value) => InputValue::Bool(*value),
            Input::Number(value) => InputValue::Number(*value),
            Input::Text(text) => InputValue::Text(text.clone()),
        };
        (name.clone(), value)
    });
    let result = run(&source, &data, &inputs.collect());
    let output = match (&case.expect.diagnostic, result) {
        (None, Ok(output)) => output,
        (None, Err(errors)) => return Err(format!("{errors:?}")),
        (Some(_), Ok(_)) => return Err("the script has no error".to_string()),
        (Some(expected), Err(errors)) => {
            let first = &errors[0];
            let actual = (format!("{:?}", first.code), first.line, first.column);
            let expected = (expected.code.clone(), expected.line, expected.column);
            return if actual == expected {
                Ok(())
            } else {
                Err(format!("the error is {actual:?} and not {expected:?}"))
            };
        }
    };
    let pane = match output.pane {
        Pane::Upper => "upper",
        Pane::Lower => "lower",
        Pane::Volume => "volume",
    };
    if let Some(expected) = &case.expect.pane
        && expected != pane
    {
        return Err(format!("the pane is {pane} and not {expected}"));
    }
    let find = |name: &String| {
        let mut plots = output.plots.iter();
        let plot = plots.find(|plot| plot.name == *name);
        plot.ok_or_else(|| format!("there is no plot '{name}'"))
    };
    for (name, expected) in &case.expect.plots {
        compare(&find(name)?.values, expected)
            .map_err(|error| format!("plot '{name}': {error}"))?;
    }
    for (name, expected) in &case.expect.styles {
        let actual = format!("{:?}", find(name)?.style);
        if actual != *expected {
            return Err(format!(
                "plot '{name}': the style is {actual} and not {expected}"
            ));
        }
    }
    Ok(())
}

/// Compares two columns. NaN is equal to NaN.
fn compare(actual: &[f64], expected: &[f64]) -> Result<(), String> {
    if actual.len() != expected.len() {
        let (actual, expected) = (actual.len(), expected.len());
        return Err(format!("it has {actual} values and not {expected}"));
    }
    for (bar, (actual, expected)) in actual.iter().zip(expected).enumerate() {
        let is_equal = match (actual.is_nan(), expected.is_nan()) {
            (false, false) => (actual - expected).abs() <= TOLERANCE,
            (a, b) => a == b,
        };
        if !is_equal {
            return Err(format!("bar {bar} is {actual} and not {expected}"));
        }
    }
    Ok(())
}

/// The areas that have too few scripts, and the total if it is too small.
fn missing(areas: &[Vec<String>]) -> Vec<String> {
    let mut missing = Vec::new();
    for area in REQUIRED_AREAS {
        let has_area = |areas: &&Vec<String>| areas.iter().any(|other| other == area);
        let count = areas.iter().filter(has_area).count();
        if count < MIN_PER_AREA {
            missing.push(format!(
                "area \"{area}\" has {count} scripts, needs {MIN_PER_AREA}"
            ));
        }
    }
    if areas.len() < MIN_TOTAL {
        let count = areas.len();
        missing.push(format!("the suite has {count} scripts, needs {MIN_TOTAL}"));
    }
    missing
}

#[test]
fn each_script_gives_the_expected_values() {
    let mut failures = Vec::new();
    for case in manifest().script {
        if let Err(message) = check(&case) {
            failures.push(format!("{}: {message}", case.path));
        }
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

#[test]
fn the_suite_has_enough_scripts_for_each_area() {
    let areas: Vec<_> = manifest().script.into_iter().map(|c| c.areas).collect();
    assert_eq!(missing(&areas), [""; 0]);
}

#[test]
fn a_suite_with_too_few_scripts_is_an_error() {
    let mut areas: Vec<Vec<String>> = Vec::new();
    for area in REQUIRED_AREAS {
        areas.extend((0..MIN_TOTAL).map(|_| vec![area.to_string()]));
    }
    assert_eq!(missing(&areas), [""; 0]);
    areas.retain(|areas| areas[0] != "ta");
    areas.push(vec!["ta".to_string()]);
    assert_eq!(missing(&areas), ["area \"ta\" has 1 scripts, needs 4"]);
    areas.truncate(3);
    assert!(missing(&areas).contains(&"the suite has 3 scripts, needs 30".to_string()));
}

#[test]
fn a_wrong_value_is_an_error() {
    let expected = [1.0, f64::NAN, 3.0];
    assert_eq!(compare(&[1.0, f64::NAN, 3.0 + 1e-10], &expected), Ok(()));
    let error = compare(&[1.0, f64::NAN, 3.000_001], &expected);
    assert_eq!(error, Err("bar 2 is 3.000001 and not 3".to_string()));
    assert!(compare(&[1.0, 2.0, 3.0], &expected).is_err());
    assert!(compare(&[1.0], &expected).is_err());
}

#[test]
fn the_manifest_agrees_with_the_script_files() {
    let files = std::fs::read_dir(folder().join("scripts")).unwrap();
    let files: BTreeSet<String> = files
        .map(|file| format!("scripts/{}", file.unwrap().file_name().to_string_lossy()))
        .collect();
    let cases = manifest().script;
    let paths: BTreeSet<String> = cases.iter().map(|case| case.path.clone()).collect();
    assert_eq!(files, paths);
    assert_eq!(cases.len(), paths.len(), "a script is in two cases");
    for case in &cases {
        let source = source(case);
        assert!(
            source.starts_with("// "),
            "{} has no calculation",
            case.path
        );
        let versions: Vec<_> = case.areas.iter().filter(|a| a.starts_with('v')).collect();
        let expected = version(&source).map(|version| format!("v{version}"));
        assert_eq!(
            versions,
            expected.iter().collect::<Vec<_>>(),
            "{}",
            case.path
        );
        let has_plots = !case.expect.plots.is_empty();
        assert!(
            has_plots != case.expect.diagnostic.is_some(),
            "{} expects nothing",
            case.path
        );
    }
}
