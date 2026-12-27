//! Helpers that run a script on a small set of bars.

// Each test file uses only some of the helpers.
#![allow(dead_code)]

use pinescript::PineEngine;
use study_core::{
    Bar, BarSeries, CompileOptions, DataContext, Diagnostic, DiagnosticCode, InputValue,
    InputValues, ScriptEngine, SeriesRequest, StudyOutput, TimeFrame,
};

pub const NAN: f64 = f64::NAN;

/// 2025-01-06 00:00 in New York, a Monday.
pub const MONDAY: i64 = 1_736_139_600_000;
const DAY: i64 = 24 * 60 * 60 * 1000;

pub struct Data(pub BarSeries);

impl DataContext for Data {
    fn primary(&self) -> &BarSeries {
        &self.0
    }

    fn series(&self, _req: &SeriesRequest) -> Option<&BarSeries> {
        None
    }

    fn tick_size(&self) -> f64 {
        0.01
    }
}

/// Daily bars with four equal prices and a volume of 100.
pub fn daily(closes: &[f64]) -> Data {
    let closes = closes.iter().enumerate();
    let bars = closes.map(|(index, &close)| Bar {
        time: MONDAY + index as i64 * DAY,
        open: close,
        high: close,
        low: close,
        close,
        volume: 100.0,
        vwap: None,
    });
    Data(BarSeries {
        symbol: "TEST".to_string(),
        timeframe: TimeFrame::Day,
        bars: bars.collect(),
    })
}

pub fn run_on(
    source: &str,
    data: &dyn DataContext,
    inputs: &[(&str, InputValue)],
) -> Result<StudyOutput, Vec<Diagnostic>> {
    let options = CompileOptions {
        name: "Test",
        library: None,
    };
    let inputs = inputs.iter().cloned();
    let inputs: InputValues = inputs
        .map(|(name, value)| (name.to_string(), value))
        .collect();
    PineEngine.compile(source, &options)?.run(data, &inputs)
}

/// Runs a script that must have no error.
#[track_caller]
pub fn run(source: &str, closes: &[f64]) -> StudyOutput {
    run_on(source, &daily(closes), &[]).unwrap_or_else(|errors| panic!("{source}: {errors:?}"))
}

/// Adds the first lines that each script must have. The text of `body` starts on line 3.
pub fn script(version: u32, body: &str) -> String {
    format!("//@version={version}\nindicator(\"T\")\n{body}")
}

/// The errors of a script on three bars.
#[track_caller]
pub fn errors(source: &str) -> Vec<Diagnostic> {
    run_on(source, &daily(&[1.0, 2.0, 3.0]), &[]).expect_err(source)
}

/// Asserts that a script has exactly one error, at this position and with this message.
#[track_caller]
pub fn one_error(source: &str, code: DiagnosticCode, line: u32, column: u32, message: &str) {
    let errors = errors(source).into_iter();
    let errors: Vec<_> = errors
        .map(|e| (e.code, e.line, e.column, e.message))
        .collect();
    let expected = (code, line, column, message.to_string());
    assert_eq!(errors, [expected], "{source}");
}

/// Compares values with a tolerance of 1e-9. NaN is equal to NaN.
#[track_caller]
pub fn assert_values(actual: &[f64], expected: &[f64], what: &str) {
    let same = |(a, b): (&f64, &f64)| a == b || (a.is_nan() && b.is_nan()) || (a - b).abs() < 1e-9;
    assert!(
        actual.len() == expected.len() && actual.iter().zip(expected).all(same),
        "{what}: {actual:?} is not {expected:?}"
    );
}

/// Compares `plot(<expression>)` on closes from 10 to 14, for one version.
#[track_caller]
pub fn assert_plot(version: u32, body: &str, expected: &[f64]) {
    let source = script(version, body);
    let output = run(&source, &[10.0, 11.0, 12.0, 13.0, 14.0]);
    assert_values(&output.plots[0].values, expected, &source);
}
