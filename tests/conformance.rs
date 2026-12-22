//! Runs the conformance suite: self-written scripts with values that are calculated by hand.
//!
//! `conformance/manifest.toml` has the list of the cases.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use barscope_core::{
    BarSeries, Color, CompileOptions, DataContext, Diagnostic, DrawObject, InputValue, InputValues,
    Pane, ScriptEngine, SeriesRequest, StudyOutput, XCoord, read_bars_csv,
};
use barscope_pine::{PineEngine, version};
use serde::Deserialize;

/// Each of these areas must have `MIN_PER_AREA` scripts or more.
const REQUIRED_AREAS: [&str; 10] = [
    "v5",
    "v6",
    "input",
    "ta",
    "math",
    "array",
    "line",
    "label",
    "box",
    "request.security",
];
const MIN_PER_AREA: usize = 4;
const MIN_TOTAL: usize = 60;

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
    inputs: BTreeMap<String, Field>,
    /// The bars for `request.security`. The script gets no other series.
    #[serde(default)]
    series: Vec<Secondary>,
    expect: Expect,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Secondary {
    /// An empty symbol is the symbol of the chart.
    symbol: String,
    timeframe: String,
    bars: String,
}

/// The chart of a case and its secondary series.
struct Data {
    chart: BarSeries,
    others: Vec<BarSeries>,
}

impl DataContext for Data {
    fn primary(&self) -> &BarSeries {
        &self.chart
    }

    fn series(&self, req: &SeriesRequest) -> Option<&BarSeries> {
        let symbol = req.symbol.as_ref().unwrap_or(&self.chart.symbol);
        let timeframe = req.timeframe.unwrap_or(self.chart.timeframe);
        let mut others = self.others.iter();
        others.find(|other| other.symbol == *symbol && other.timeframe == timeframe)
    }

    fn tick_size(&self) -> f64 {
        0.01
    }
}

fn default_symbol() -> String {
    "TEST".to_string()
}

fn default_timeframe() -> String {
    "1d".to_string()
}

/// The value of an input or of a property of an object.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged)]
enum Field {
    Bool(bool),
    Number(f64),
    Text(String),
}

/// A case has plots or objects, or a diagnostic if the script must fail.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Expect {
    pane: Option<String>,
    #[serde(default)]
    plots: BTreeMap<String, Vec<f64>>,
    #[serde(default)]
    styles: BTreeMap<String, String>,
    /// An empty list means that the output must have no object.
    objects: Option<Vec<BTreeMap<String, Field>>>,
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
    let read = |symbol: &str, timeframe: &str, bars: &str| {
        Ok::<_, String>(BarSeries {
            symbol: symbol.to_string(),
            timeframe: timeframe.parse().map_err(|error| format!("{error}"))?,
            bars: read_bars_csv(&folder().join(bars))?.bars,
        })
    };
    let others = case.series.iter().map(|other| {
        let is_chart = other.symbol.is_empty();
        let symbol = if is_chart {
            &case.symbol
        } else {
            &other.symbol
        };
        read(symbol, &other.timeframe, &other.bars)
    });
    let data = Data {
        chart: read(&case.symbol, &case.timeframe, &case.bars)?,
        others: others.collect::<Result<_, _>>()?,
    };
    let inputs = case.inputs.iter().map(|(name, value)| {
        let value = match value {
            Field::Bool(value) => InputValue::Bool(*value),
            Field::Number(value) => InputValue::Number(*value),
            Field::Text(text) => InputValue::Text(text.clone()),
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
    if let Some(expected) = &case.expect.objects {
        compare_objects(&output.objects, expected)?;
    }
    Ok(())
}

/// Compares the objects in order, but only the fields that `expected` has.
fn compare_objects(
    actual: &[DrawObject],
    expected: &[BTreeMap<String, Field>],
) -> Result<(), String> {
    if actual.len() != expected.len() {
        let (actual, expected) = (actual.len(), expected.len());
        return Err(format!("there are {actual} objects and not {expected}"));
    }
    for (index, (actual, expected)) in actual.iter().zip(expected).enumerate() {
        if !expected.contains_key("kind") {
            return Err(format!(
                "object {index}: the manifest does not state the kind"
            ));
        }
        let actual = fields(actual);
        // A wrong kind explains all other differences.
        let names = expected.keys().filter(|name| *name != "kind");
        for name in std::iter::once("kind").chain(names.map(String::as_str)) {
            let Some(value) = actual.get(name) else {
                return Err(format!("object {index} has no field '{name}'"));
            };
            let is_equal = match (value, &expected[name]) {
                (Field::Number(a), Field::Number(b)) => (a - b).abs() <= TOLERANCE,
                (a, b) => a == b,
            };
            if !is_equal {
                let expected = &expected[name];
                return Err(format!(
                    "object {index}: {name} is {value} and not {expected}"
                ));
            }
        }
    }
    Ok(())
}

impl std::fmt::Display for Field {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Bool(value) => write!(f, "{value}"),
            Self::Number(value) => write!(f, "{value}"),
            Self::Text(text) => write!(f, "{text}"),
        }
    }
}

/// All properties of an object, with the names of the manifest.
fn fields(object: &DrawObject) -> BTreeMap<&'static str, Field> {
    let x = |x: &XCoord| match x {
        XCoord::BarIndex(value) | XCoord::Time(value) => Field::Number(*value as f64),
    };
    let is_time = |x: &XCoord| Field::Bool(matches!(x, XCoord::Time(_)));
    let number = |value: &f64| Field::Number(*value);
    let width = |value: &u8| Field::Number(f64::from(*value));
    let text = |text: &str| Field::Text(text.to_string());
    let name = |value: &dyn std::fmt::Debug| Field::Text(format!("{value:?}"));
    let color =
        |Color { r, g, b, a }: &Color| Field::Text(format!("#{r:02X}{g:02X}{b:02X}{a:02X}"));
    let fields = match object {
        DrawObject::Line {
            x1,
            y1,
            x2,
            y2,
            extend,
            color: line_color,
            curve,
            width: line_width,
        } => vec![
            ("kind", text("line")),
            ("x_is_time", is_time(x1)),
            ("x1", x(x1)),
            ("y1", number(y1)),
            ("x2", x(x2)),
            ("y2", number(y2)),
            ("extend", text(&format!("{extend:?}").to_lowercase())),
            ("color", color(line_color)),
            ("style", name(curve)),
            ("width", width(line_width)),
        ],
        DrawObject::Label {
            x: label_x,
            y,
            yloc,
            text: label_text,
            color: label_color,
            text_color,
            style,
            size,
        } => vec![
            ("kind", text("label")),
            ("x_is_time", is_time(label_x)),
            ("x", x(label_x)),
            ("y", number(y)),
            ("yloc", name(yloc)),
            ("text", text(label_text)),
            ("color", color(label_color)),
            ("text_color", color(text_color)),
            ("style", name(style)),
            ("size", name(size)),
        ],
        DrawObject::Box {
            left,
            top,
            right,
            bottom,
            extend,
            border_color,
            border_width,
            border_curve,
            bg_color,
            text: box_text,
            text_color,
        } => vec![
            ("kind", text("box")),
            ("x_is_time", is_time(left)),
            ("left", x(left)),
            ("top", number(top)),
            ("right", x(right)),
            ("bottom", number(bottom)),
            ("extend", text(&format!("{extend:?}").to_lowercase())),
            ("border_color", color(border_color)),
            ("border_width", width(border_width)),
            ("border_style", name(border_curve)),
            ("bg_color", color(bg_color)),
            ("text", text(box_text)),
            ("text_color", color(text_color)),
        ],
    };
    fields.into_iter().collect()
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
    assert!(missing(&areas).contains(&"the suite has 3 scripts, needs 60".to_string()));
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
fn a_wrong_object_names_its_index_and_its_field() {
    let line = |x2| DrawObject::Line {
        x1: XCoord::BarIndex(0),
        y1: 10.0,
        x2: XCoord::BarIndex(x2),
        y2: 19.0,
        extend: Default::default(),
        color: Color::rgb(0, 0, 0),
        curve: Default::default(),
        width: 1,
    };
    let expected = |fields: &[(&str, Field)]| -> BTreeMap<String, Field> {
        let fields = fields.iter().cloned();
        fields
            .map(|(name, value)| (name.to_string(), value))
            .collect()
    };
    let kind = |kind: &str| ("kind", Field::Text(kind.to_string()));
    let good = expected(&[kind("line"), ("x2", Field::Number(9.0))]);
    let cases = [
        (vec![line(9)], Ok(())),
        (vec![line(8)], Err("object 0: x2 is 8 and not 9")),
        (vec![], Err("there are 0 objects and not 1")),
    ];
    for (actual, result) in cases {
        let result = result.map_err(str::to_string);
        assert_eq!(
            compare_objects(&actual, std::slice::from_ref(&good)),
            result
        );
    }
    let error = compare_objects(&[line(9)], &[expected(&[kind("box")])]);
    assert_eq!(error, Err("object 0: kind is line and not box".to_string()));
    let unknown = expected(&[kind("line"), ("x3", Field::Number(9.0))]);
    let error = compare_objects(&[line(9)], &[unknown]);
    assert_eq!(error, Err("object 0 has no field 'x3'".to_string()));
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
        let has_output = !case.expect.plots.is_empty() || case.expect.objects.is_some();
        assert!(
            has_output != case.expect.diagnostic.is_some(),
            "{} expects nothing",
            case.path
        );
    }
}
