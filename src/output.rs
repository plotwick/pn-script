//! The map from the output columns of a script to the `StudyOutput` of the chart.
//!
//! The chart cannot show some details, so these limits apply:
//!
//! - A `fill` has one color on all bars. It is the last color that is not `na`.
//! - `plot.style_stepline` and its variants are plain lines.
//! - The character of `plotchar`, and the text and the size of a shape, do not show.
//! - A histogram always starts at 0. `histbase` has no effect.
//! - The settings of a plot, for example `linewidth`, come from the last bar.

use barscope_core::{Cloud, Color, CurveStyle, Pane, Plot, PlotStyle, StudyOutput};

use crate::builtins::Builtin;
use crate::builtins::color::{DEFAULT, DEFAULT_LEVEL};
use crate::builtins::plot::{DISPLAY_PANE, OutputFn};
use crate::value::Value;

/// One call of a plot function in the script.
#[derive(Debug, Clone)]
pub(crate) struct OutputInfo {
    pub builtin: &'static Builtin,
    pub kind: OutputFn,
    /// The name of the plot in the output. Two plots never have the same name.
    pub name: String,
}

impl OutputInfo {
    /// The position of a parameter by its name.
    pub fn param(&self, name: &str) -> Option<usize> {
        let mut params = self.builtin.params.iter();
        params.position(|param| param.name == name)
    }
}

/// The data of one plot function call.
#[derive(Debug, Clone)]
pub(crate) struct Column {
    /// One value for each bar.
    pub values: Vec<f64>,
    /// One color for each bar, or `None` if the call has no color argument.
    pub colors: Option<Vec<Option<Color>>>,
    /// The arguments at the last bar.
    pub settings: Vec<Option<Value>>,
}

/// The declaration of the study.
#[derive(Debug, Clone, Default)]
pub(crate) struct Header {
    pub name: String,
    pub overlay: bool,
}

/// One column together with its description.
struct Entry<'a> {
    info: &'a OutputInfo,
    column: Column,
}

/// Makes the output of the study.
pub(crate) fn study(header: &Header, infos: &[OutputInfo], columns: Vec<Column>) -> StudyOutput {
    let entries = infos.iter().zip(columns);
    let entries: Vec<Entry> = entries
        .map(|(info, column)| Entry { info, column }.moved())
        .collect();
    let mut output = StudyOutput::default();
    output.name.clone_from(&header.name);
    output.pane = if header.overlay {
        Pane::Upper
    } else {
        Pane::Lower
    };
    for entry in &entries {
        match entry.info.kind {
            OutputFn::Plot => {
                let plot = entry.line();
                // On the price bars, an area down to 0 would hide the full chart.
                if entry.is_area() && !header.overlay && !plot.hidden {
                    output.clouds.push(area(&plot));
                }
                output.plots.push(plot);
            }
            OutputFn::Shape | OutputFn::Char => output.plots.push(entry.shape()),
            OutputFn::Hline => output.plots.push(entry.level()),
            OutputFn::Fill => output.clouds.extend(entry.fill(&entries)),
            OutputFn::Background => entry.bar_colors(&mut output.background_colors),
            OutputFn::BarColor => entry.bar_colors(&mut output.price_colors),
        }
    }
    output
}

impl Entry<'_> {
    fn setting(&self, name: &str) -> Option<&Value> {
        let value = self.column.settings.get(self.info.param(name)?)?.as_ref();
        value.filter(|value| !value.is_na())
    }

    /// The name of the constant that the call has for a parameter.
    fn member(&self, name: &str) -> &str {
        match self.setting(name) {
            Some(Value::Str(member)) => member,
            _ => "",
        }
    }

    /// Applies the argument `offset`. Values that go past an end are dropped.
    fn moved(mut self) -> Self {
        let offset = self.setting("offset").and_then(Value::as_int).unwrap_or(0);
        if offset != 0 {
            self.column.values = moved(&self.column.values, offset, f64::NAN);
            if let Some(colors) = &mut self.column.colors {
                *colors = moved(colors, offset, None);
            }
        }
        self
    }

    /// The index of the first bar that shows.
    fn first_bar(&self) -> usize {
        let last = self.setting("show_last").and_then(Value::as_int);
        let count = last.map(|count| usize::try_from(count).unwrap_or(0));
        count.map_or(0, |count| self.column.values.len().saturating_sub(count))
    }

    fn is_hidden(&self) -> bool {
        let display = self.setting("display").and_then(Value::as_int);
        display.is_some_and(|display| display & DISPLAY_PANE == 0)
    }

    fn is_area(&self) -> bool {
        matches!(self.member("style"), "area" | "areabr")
    }

    fn line_weight(&self) -> u8 {
        let width = self.setting("linewidth").and_then(Value::as_int);
        width.unwrap_or(1).clamp(1, 5) as u8
    }

    /// Makes a plot with the values, the colors, and the settings that all kinds have.
    fn plot(&self, values: Vec<f64>, style: PlotStyle, default_color: Color) -> Plot {
        let mut plot = Plot {
            name: self.info.name.clone(),
            values,
            style,
            curve: CurveStyle::Firm,
            line_weight: self.line_weight(),
            color: default_color,
            bar_colors: Vec::new(),
            hidden: self.is_hidden(),
            hide_title: false,
            hide_bubble: false,
        };
        let first = self.first_bar();
        plot.values[..first].fill(f64::NAN);
        let Some(colors) = &self.column.colors else {
            return plot;
        };
        for (value, color) in plot.values.iter_mut().zip(colors) {
            if color.is_none() {
                *value = f64::NAN;
            }
        }
        let mut known = colors.iter().flatten();
        if let Some(last) = known.next_back() {
            plot.color = *last;
            if known.any(|color| color != last) {
                plot.bar_colors.clone_from(colors);
            }
        }
        plot
    }

    fn line(&self) -> Plot {
        let style = match self.member("style") {
            "histogram" | "columns" => PlotStyle::Histogram,
            "circles" | "cross" => PlotStyle::Points,
            _ => PlotStyle::Line,
        };
        let mut plot = self.plot(self.column.values.clone(), style, DEFAULT);
        plot.curve = curve(self.member("linestyle"));
        plot
    }

    fn shape(&self) -> Plot {
        let is_char = self.info.kind == OutputFn::Char;
        let shape = if is_char { "" } else { self.member("style") };
        let is_absolute = self.member("location") == "absolute";
        let style = match (shape, is_absolute) {
            ("arrowup" | "triangleup" | "labelup", false) => PlotStyle::BooleanArrowUp,
            ("arrowdown" | "triangledown" | "labeldown", false) => PlotStyle::BooleanArrowDown,
            (_, false) => PlotStyle::BooleanPoints,
            ("arrowup" | "labelup", true) => PlotStyle::ArrowUp,
            ("arrowdown" | "labeldown", true) => PlotStyle::ArrowDown,
            ("triangleup" | "triangledown", true) => PlotStyle::Triangles,
            (_, true) => PlotStyle::Points,
        };
        let values = self.column.values.iter();
        let values = values.map(|value| {
            if is_absolute {
                *value
            } else {
                f64::from(u8::from(!value.is_nan() && *value != 0.0))
            }
        });
        let mut plot = self.plot(values.collect(), style, DEFAULT);
        // The value of a shape is not a price, so the title row must not show it.
        plot.hide_title = true;
        plot.hide_bubble = true;
        plot
    }

    fn level(&self) -> Plot {
        let mut plot = self.plot(self.column.values.clone(), PlotStyle::Line, DEFAULT_LEVEL);
        plot.curve = curve(self.member("linestyle"));
        plot.hide_title = true;
        plot.hide_bubble = true;
        plot
    }

    fn fill(&self, entries: &[Entry]) -> Option<Cloud> {
        if self.is_hidden() {
            return None;
        }
        let column = |index: usize| match self.column.settings.get(index)? {
            Some(Value::Plot(index) | Value::Hline(index)) => entries.get(*index as usize),
            _ => None,
        };
        // The fill also shows if the plots do not, so it uses their values before the colors.
        let mut upper = column(0)?.column.values.clone();
        let mut lower = column(1)?.column.values.clone();
        let mut color = DEFAULT;
        let first = self.first_bar();
        for index in 0..upper.len() {
            let bar_color = self.column.colors.as_ref().map(|colors| colors[index]);
            if index < first || bar_color == Some(None) {
                upper[index] = f64::NAN;
                lower[index] = f64::NAN;
            }
            color = bar_color.flatten().unwrap_or(color);
        }
        Some(Cloud {
            upper,
            lower,
            color_above: color,
            color_below: color,
            border: false,
        })
    }

    /// Adds the colors of `bgcolor` or `barcolor`. A later call covers an earlier one.
    fn bar_colors(&self, target: &mut Vec<Option<Color>>) {
        let Some(colors) = self.column.colors.as_ref().filter(|_| !self.is_hidden()) else {
            return;
        };
        target.resize(colors.len(), None);
        let first = self.first_bar();
        for (target, color) in target.iter_mut().zip(colors).skip(first) {
            *target = color.or(*target);
        }
    }
}

/// The area between a plot and 0.
fn area(plot: &Plot) -> Cloud {
    let zero = |value: &f64| if value.is_nan() { f64::NAN } else { 0.0 };
    Cloud {
        upper: plot.values.clone(),
        lower: plot.values.iter().map(zero).collect(),
        color_above: plot.color,
        color_below: plot.color,
        border: false,
    }
}

/// The reference manual gives no default for a horizontal line. A plain line is the default here.
fn curve(style: &str) -> CurveStyle {
    match style {
        "dashed" => CurveStyle::MediumDash,
        "dotted" => CurveStyle::Points,
        _ => CurveStyle::Firm,
    }
}

fn moved<T: Copy>(values: &[T], offset: i64, empty: T) -> Vec<T> {
    let from = |index: usize| {
        let source = (index as i64).checked_sub(offset)?;
        values.get(usize::try_from(source).ok()?).copied()
    };
    (0..values.len())
        .map(|index| from(index).unwrap_or(empty))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builtins::functions;

    const RED: Color = Color::rgb(255, 0, 0);
    const BLUE: Color = Color::rgb(0, 0, 255);

    /// Makes a call of a plot function with these settings.
    fn call(
        function: &str,
        kind: OutputFn,
        values: &[f64],
        settings: &[(&str, Value)],
    ) -> (OutputInfo, Column) {
        let info = OutputInfo {
            builtin: functions(function).expect(function)[0],
            kind,
            name: function.to_string(),
        };
        let mut column = Column {
            values: values.to_vec(),
            colors: None,
            settings: vec![None; info.builtin.params.len()],
        };
        for (name, value) in settings {
            column.settings[info.param(name).expect(name)] = Some(value.clone());
        }
        (info, column)
    }

    fn output(calls: Vec<(OutputInfo, Column)>) -> StudyOutput {
        let (infos, columns): (Vec<_>, Vec<_>) = calls.into_iter().unzip();
        study(&Header::default(), &infos, columns)
    }

    fn one_plot(call: (OutputInfo, Column)) -> Plot {
        output(vec![call]).plots.remove(0)
    }

    fn text(values: &[f64]) -> String {
        format!("{values:?}")
    }

    #[test]
    fn each_plot_style_has_a_chart_style() {
        let cases = [
            ("line", PlotStyle::Line),
            ("linebr", PlotStyle::Line),
            ("stepline", PlotStyle::Line),
            ("stepline_diamond", PlotStyle::Line),
            ("histogram", PlotStyle::Histogram),
            ("columns", PlotStyle::Histogram),
            ("circles", PlotStyle::Points),
            ("cross", PlotStyle::Points),
            ("area", PlotStyle::Line),
            ("areabr", PlotStyle::Line),
        ];
        for (style, expected) in cases {
            let settings = [("style", Value::str(style))];
            let plot = one_plot(call("plot", OutputFn::Plot, &[1.0], &settings));
            assert_eq!(plot.style, expected, "{style}");
            assert_eq!(plot.color, DEFAULT);
        }
    }

    #[test]
    fn an_area_has_a_cloud_down_to_zero() {
        let settings = [("style", Value::str("area"))];
        let area = call("plot", OutputFn::Plot, &[2.0, f64::NAN], &settings);
        let clouds = output(vec![area]).clouds;
        assert_eq!(clouds.len(), 1);
        assert_eq!(text(&clouds[0].upper), "[2.0, NaN]");
        assert_eq!(text(&clouds[0].lower), "[0.0, NaN]");
    }

    #[test]
    fn each_shape_has_a_chart_style() {
        let cases = [
            (
                "triangleup",
                PlotStyle::BooleanArrowUp,
                PlotStyle::Triangles,
            ),
            ("arrowup", PlotStyle::BooleanArrowUp, PlotStyle::ArrowUp),
            ("labelup", PlotStyle::BooleanArrowUp, PlotStyle::ArrowUp),
            (
                "arrowdown",
                PlotStyle::BooleanArrowDown,
                PlotStyle::ArrowDown,
            ),
            ("circle", PlotStyle::BooleanPoints, PlotStyle::Points),
        ];
        for (shape, above, absolute) in cases {
            for (location, expected) in [("abovebar", above), ("absolute", absolute)] {
                let settings = [
                    ("style", Value::str(shape)),
                    ("location", Value::str(location)),
                ];
                let values = [0.0, 7.0, f64::NAN];
                let plot = one_plot(call("plotshape", OutputFn::Shape, &values, &settings));
                assert_eq!(plot.style, expected, "{shape} {location}");
                let shown = match location {
                    "absolute" => "[0.0, 7.0, NaN]",
                    _ => "[0.0, 1.0, 0.0]",
                };
                assert_eq!(text(&plot.values), shown);
            }
        }
    }

    #[test]
    fn a_char_is_a_point() {
        let plot = one_plot(call("plotchar", OutputFn::Char, &[1.0], &[]));
        assert_eq!(plot.style, PlotStyle::BooleanPoints);
    }

    #[test]
    fn a_level_has_a_dash_pattern() {
        let cases = [
            ("solid", CurveStyle::Firm),
            ("dashed", CurveStyle::MediumDash),
            ("dotted", CurveStyle::Points),
        ];
        for (style, expected) in cases {
            let settings = [("linestyle", Value::str(style))];
            let plot = one_plot(call("hline", OutputFn::Hline, &[50.0; 2], &settings));
            assert_eq!(plot.curve, expected, "{style}");
            assert_eq!(plot.values, [50.0; 2]);
            assert_eq!(plot.color, DEFAULT_LEVEL);
        }
    }

    #[test]
    fn a_color_that_changes_goes_to_the_bars() {
        let mut same = call("plot", OutputFn::Plot, &[1.0, 2.0], &[]);
        same.1.colors = Some(vec![Some(RED); 2]);
        let plot = one_plot(same);
        assert_eq!((plot.color, plot.bar_colors.len()), (RED, 0));

        let mut changes = call("plot", OutputFn::Plot, &[1.0, 2.0, 3.0], &[]);
        changes.1.colors = Some(vec![Some(RED), None, Some(BLUE)]);
        let plot = one_plot(changes);
        assert_eq!(plot.bar_colors, [Some(RED), None, Some(BLUE)]);
        assert_eq!(text(&plot.values), "[1.0, NaN, 3.0]");
    }

    #[test]
    fn an_offset_moves_the_values() {
        for (offset, expected) in [(1, "[NaN, 1.0, 2.0]"), (-2, "[3.0, NaN, NaN]")] {
            let settings = [("offset", Value::Int(offset))];
            let values = [1.0, 2.0, 3.0];
            let plot = one_plot(call("plot", OutputFn::Plot, &values, &settings));
            assert_eq!(text(&plot.values), expected);
        }
    }

    #[test]
    fn show_last_and_display_hide_values() {
        let settings = [
            ("show_last", Value::Int(1)),
            ("display", Value::Int(0)),
            ("linewidth", Value::Int(9)),
        ];
        let plot = one_plot(call("plot", OutputFn::Plot, &[1.0, 2.0], &settings));
        assert_eq!(text(&plot.values), "[NaN, 2.0]");
        assert!(plot.hidden);
        assert_eq!(plot.line_weight, 5);
        // `display.all - display.status_line`
        let settings = [("display", Value::Int(7))];
        assert!(!one_plot(call("plot", OutputFn::Plot, &[1.0], &settings)).hidden);
    }

    #[test]
    fn a_fill_is_a_cloud_with_the_last_color() {
        let settings = [("plot1", Value::Plot(0)), ("plot2", Value::Plot(1))];
        let mut fill = call("fill", OutputFn::Fill, &[f64::NAN; 3], &settings);
        fill.1.colors = Some(vec![Some(RED), Some(BLUE), None]);
        let output = output(vec![
            call("plot", OutputFn::Plot, &[1.0, 2.0, 3.0], &[]),
            call("plot", OutputFn::Plot, &[4.0, 5.0, 6.0], &[]),
            fill,
        ]);
        let cloud = &output.clouds[0];
        assert_eq!(text(&cloud.upper), "[1.0, 2.0, NaN]");
        assert_eq!(text(&cloud.lower), "[4.0, 5.0, NaN]");
        assert_eq!((cloud.color_above, cloud.color_below), (BLUE, BLUE));
    }

    #[test]
    fn a_later_bar_color_covers_an_earlier_one() {
        let mut first = call("bgcolor", OutputFn::Background, &[f64::NAN; 2], &[]);
        first.1.colors = Some(vec![Some(RED), None]);
        let mut second = first.clone();
        second.1.colors = Some(vec![Some(BLUE), None]);
        let mut bars = call("barcolor", OutputFn::BarColor, &[f64::NAN; 2], &[]);
        bars.1.colors = Some(vec![None, Some(RED)]);
        let output = output(vec![first, second, bars]);
        assert_eq!(output.background_colors, [Some(BLUE), None]);
        assert_eq!(output.price_colors, [None, Some(RED)]);
    }
}
