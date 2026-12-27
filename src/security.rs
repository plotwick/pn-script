//! `request.security`: finds the series of each call, and gives each chart bar its secondary bar.
//!
//! The rules come from the user manual, page "Other timeframes and data". This module is public
//! only for its tests.

use study_core::{
    BarSeries, DataContext, DiagnosticCode, InputValues, SeriesRequest, Span, TimeFrame,
};

use crate::builtins::input::Setting;
use crate::builtins::time::period_number;
use crate::eval::{EvalError, setting};
use crate::program::Program;
use crate::value::Value;

/// The error for a symbol or a time frame that can change from bar to bar.
pub(crate) const NOT_CONSTANT: &str = "request.security needs a constant symbol and time frame";

/// The secondary bar of a chart bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Owner {
    /// The last secondary bar that starts at the chart bar or before it.
    pub index: usize,
    /// True if the secondary bar is complete at the end of the chart bar.
    pub is_complete: bool,
}

/// Finds the secondary bar of each chart bar. `None` is a chart bar before all secondary bars.
///
/// For days, weeks, and months, a secondary bar has all chart bars of its calendar period in New
/// York. Providers do not agree on the time of a daily bar, so a comparison of times is not safe.
/// An intraday bar has the chart bars from its time to its time plus its length.
///
/// A secondary bar is complete at the last of its chart bars. The last chart bar thus always has
/// the current value, as a live bar has on TradingView. A chart bar after the end of its secondary
/// bar has a complete one too: the other symbol then has no newer bar.
pub fn owners(chart: &BarSeries, secondary: &BarSeries) -> Vec<Option<Owner>> {
    owners_in_zone(chart, secondary, chrono_tz::America::New_York)
}

fn owners_in_zone(
    chart: &BarSeries,
    secondary: &BarSeries,
    zone: chrono_tz::Tz,
) -> Vec<Option<Owner>> {
    let timeframe = secondary.timeframe;
    let is_intraday = matches!(timeframe, TimeFrame::Min(_) | TimeFrame::Hour(_));
    let length = if is_intraday {
        i64::from(timeframe.minutes()) * 60_000
    } else {
        1
    };
    let position = |time: i64, bars: TimeFrame| {
        if is_intraday {
            time
        } else {
            period_number(time, bars, timeframe, zone)
        }
    };
    let starts = secondary.bars.iter();
    let starts: Vec<i64> = starts.map(|bar| position(bar.time, timeframe)).collect();
    // The index of the secondary bar, and true if the chart bar is inside it.
    let places = chart.bars.iter().map(|bar| {
        let at = position(bar.time, chart.timeframe);
        let index = starts
            .partition_point(|start| *start <= at)
            .checked_sub(1)?;
        Some((index, at - starts[index] < length))
    });
    let places: Vec<Option<(usize, bool)>> = places.collect();
    let owners = places.iter().enumerate().map(|(bar, place)| {
        let (index, is_inside) = (*place)?;
        let next = places.get(bar + 1).copied().flatten();
        Some(Owner {
            index,
            is_complete: !is_inside || next != Some((index, true)),
        })
    });
    owners.collect()
}

/// Selects the secondary bar that gives the value of each chart bar. `None` is `na`.
///
/// With `lookahead_off`, a value shows only when its bar is complete, and before that the chart
/// has the value of the bar before (section "lookahead"). With `gaps_on`, a value shows only at the
/// chart bar where it is new (section "gaps").
pub fn merge(owners: &[Option<Owner>], gaps_on: bool, lookahead_on: bool) -> Vec<Option<usize>> {
    let mut last = None;
    let sources = owners.iter().enumerate().map(|(bar, owner)| {
        let shows_owner = owner.is_some_and(|owner| lookahead_on || owner.is_complete);
        let source = owner.and_then(|owner| {
            if shows_owner {
                Some(owner.index)
            } else {
                owner.index.checked_sub(1)
            }
        });
        // A bar that was complete before the start of the chart is not new at the first chart bar.
        let is_new = if bar == 0 {
            shows_owner
        } else {
            source != last
        };
        last = source;
        source.filter(|_| is_new || !gaps_on)
    });
    sources.collect()
}

/// Where the symbol or the time frame of a request comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ContextArg {
    Chart,
    Literal(String),
    /// An index in `Program::inputs`.
    Input(u32),
}

/// One written call of `request.security`.
#[derive(Debug)]
pub(crate) struct RequestSite {
    pub symbol: ContextArg,
    pub timeframe: ContextArg,
    pub gaps_on: bool,
    pub lookahead_on: bool,
    pub timeframe_span: Span,
    pub span: Span,
}

/// Finds the series that a call needs with these inputs.
pub(crate) fn resolve(
    site: &RequestSite,
    program: &Program,
    inputs: &InputValues,
) -> Result<SeriesRequest, EvalError> {
    let text = |arg: &ContextArg| {
        Ok(match arg {
            ContextArg::Chart => String::new(),
            ContextArg::Literal(text) => text.clone(),
            ContextArg::Input(index) => {
                let info = &program.inputs[*index as usize];
                match setting(info, inputs, program.version)? {
                    Setting::Const(Value::Str(text)) => text.to_string(),
                    _ => String::new(),
                }
            }
        })
    };
    let symbol = normalize_symbol(&text(&site.symbol)?);
    let timeframe = parse_timeframe(&text(&site.timeframe)?).map_err(|message| EvalError {
        code: DiagnosticCode::Unsupported,
        message,
        span: site.timeframe_span,
    })?;
    Ok(SeriesRequest {
        // An empty symbol is the symbol of the chart (section "request.security()").
        symbol: Some(symbol).filter(|symbol| !symbol.is_empty()),
        timeframe,
    })
}

/// Reads a time frame of Pine Script. `None` is the time frame of the chart.
///
/// The form comes from the page "Timeframes", section "Timeframe string specifications". There is
/// no unit for hours, and the largest count of minutes is 1440, which is one day.
pub(crate) fn parse_timeframe(text: &str) -> Result<Option<TimeFrame>, String> {
    let count = || {
        let is_number = !text.starts_with('0') && text.bytes().all(|b| b.is_ascii_digit());
        is_number.then(|| text.parse::<u32>().ok())?
    };
    Ok(Some(match text {
        "" => return Ok(None),
        "D" | "1D" => TimeFrame::Day,
        "W" | "1W" => TimeFrame::Week,
        "M" | "1M" => TimeFrame::Month,
        _ => match count() {
            Some(1440) => TimeFrame::Day,
            Some(count @ 1..1440) if count % 60 == 0 => TimeFrame::Hour(count / 60),
            Some(count @ 1..1440) => TimeFrame::Min(count),
            _ => return Err(format!("the time frame '{text}' is not supported")),
        },
    }))
}

/// Removes the exchange: `NASDAQ:AAPL` becomes `AAPL`.
pub(crate) fn normalize_symbol(text: &str) -> String {
    let symbol = text.rsplit(':').next().unwrap_or(text);
    symbol.trim().to_ascii_uppercase()
}

/// What a call does in the run on one secondary series.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    /// The call needs this series, so the run records the value of its expression.
    Record,
    /// The call needs the series of the run that it is in, so it only gives the value of its
    /// expression.
    Inherit,
    /// The call needs a different series and gives `na`.
    Other,
}

/// One series, and the calls that need it.
pub(crate) struct Group<'a> {
    pub series: &'a BarSeries,
    /// The role of each call in `Program::requests`.
    pub roles: Vec<Role>,
}

/// The secondary runs that a script needs before its run on the chart.
#[derive(Default)]
pub(crate) struct Plan<'a> {
    pub groups: Vec<Group<'a>>,
    /// The secondary bar for each chart bar, for each call in `Program::requests`.
    pub sources: Vec<Vec<Option<usize>>>,
}

impl<'a> Plan<'a> {
    pub fn new(
        program: &Program,
        data: &'a dyn DataContext,
        inputs: &InputValues,
    ) -> Result<Self, EvalError> {
        let chart = data.primary();
        let mut requests = Vec::new();
        let mut plan = Plan::default();
        // The request of each group. Two calls can name the same series in different ways.
        let mut keys: Vec<SeriesRequest> = Vec::new();
        let mut owners_of: Vec<Vec<Option<Owner>>> = Vec::new();
        for site in &program.requests {
            let request = resolve(site, program, inputs)?;
            let key = relative(&request, chart);
            let index = match keys.iter().position(|other| *other == key) {
                Some(index) => index,
                None => {
                    let series = find_series(site, &request, &key, data)?;
                    owners_of.push(owners_in_zone(
                        chart,
                        series,
                        crate::eval::zone(data, series)?,
                    ));
                    plan.groups.push(Group {
                        series,
                        roles: vec![Role::Other; program.requests.len()],
                    });
                    keys.push(key);
                    keys.len() - 1
                }
            };
            plan.groups[index].roles[requests.len()] = Role::Record;
            plan.sources
                .push(merge(&owners_of[index], site.gaps_on, site.lookahead_on));
            requests.push(request);
        }
        if program.header.has_dynamic_requests {
            // Section "Nested requests": the symbol and the time frame of the chart are those of
            // the run that the call is in.
            for group in &mut plan.groups {
                for (role, request) in group.roles.iter_mut().zip(&requests) {
                    if *role == Role::Other && relative(request, group.series) == CHART {
                        *role = Role::Inherit;
                    }
                }
            }
        }
        Ok(plan)
    }
}

/// The request for the series that the script runs on.
const CHART: SeriesRequest = SeriesRequest {
    symbol: None,
    timeframe: None,
};

/// The request without the parts that are equal to those of `series`.
fn relative(request: &SeriesRequest, series: &BarSeries) -> SeriesRequest {
    let SeriesRequest { symbol, timeframe } = request;
    let is_other = |symbol: &&String| !symbol.eq_ignore_ascii_case(&series.symbol);
    let is_longer = |timeframe: &TimeFrame| timeframe.minutes() != series.timeframe.minutes();
    SeriesRequest {
        symbol: symbol.as_ref().filter(is_other).cloned(),
        timeframe: timeframe.filter(is_longer),
    }
}

/// Finds the bars for a request. The host does not load a series that is equal to the chart.
fn find_series<'a>(
    site: &RequestSite,
    request: &SeriesRequest,
    key: &SeriesRequest,
    data: &'a dyn DataContext,
) -> Result<&'a BarSeries, EvalError> {
    let chart = data.primary();
    let timeframe = request.timeframe.unwrap_or(chart.timeframe);
    let error = |code, message| EvalError {
        code,
        message,
        span: site.span,
    };
    if timeframe.minutes() < chart.timeframe.minutes() {
        let message = "request.security needs a time frame equal to or higher than the chart";
        return Err(error(DiagnosticCode::Unsupported, message.to_string()));
    }
    if *key == CHART {
        return Ok(chart);
    }
    data.series(request).ok_or_else(|| {
        let symbol = request.symbol.as_deref().unwrap_or(&chart.symbol);
        let message = format!("data for {symbol} {timeframe} is not loaded");
        error(DiagnosticCode::Runtime, message)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::check;
    use crate::parser::parse;
    use study_core::InputValue;

    #[test]
    fn a_time_frame_is_minutes_or_a_letter() {
        use TimeFrame::{Day, Hour, Min, Month, Week};
        let cases = [
            ("", None),
            ("D", Some(Day)),
            ("1D", Some(Day)),
            ("W", Some(Week)),
            ("1W", Some(Week)),
            ("M", Some(Month)),
            ("1M", Some(Month)),
            ("1", Some(Min(1))),
            ("5", Some(Min(5))),
            ("90", Some(Min(90))),
            ("60", Some(Hour(1))),
            ("240", Some(Hour(4))),
            ("1440", Some(Day)),
        ];
        for (text, expected) in cases {
            assert_eq!(parse_timeframe(text), Ok(expected), "{text}");
        }
        let refused = [
            "2D", "3M", "30S", "S", "1T", "100R", "1H", "d", "0", "060", "1441", "-5", " 5", "x",
        ];
        for text in refused {
            let message = format!("the time frame '{text}' is not supported");
            assert_eq!(parse_timeframe(text), Err(message));
        }
    }

    #[test]
    fn a_symbol_loses_its_exchange() {
        assert_eq!(normalize_symbol("AAPL"), "AAPL");
        assert_eq!(normalize_symbol("NASDAQ:AAPL"), "AAPL");
        assert_eq!(normalize_symbol("nasdaq:brk.b"), "BRK.B");
        assert_eq!(normalize_symbol(""), "");
    }

    /// Resolves the one request of a script.
    fn request(arguments: &str, inputs: &[(&str, &str)]) -> Result<SeriesRequest, String> {
        let source = format!(
            "//@version=6\nindicator(\"T\")\ntf = input.timeframe(\"D\", \"TF\")\n\
             sym = input.symbol(\"\", \"Symbol\")\nplot(request.security({arguments}, close))"
        );
        let program = check(&parse(&source).0, &source, "T").unwrap();
        let inputs = inputs.iter().map(|(name, value)| {
            let value = InputValue::Text(value.to_string());
            (name.to_string(), value)
        });
        let site = &program.requests[0];
        resolve(site, &program, &inputs.collect()).map_err(|error| error.message)
    }

    fn series(symbol: Option<&str>, timeframe: Option<TimeFrame>) -> SeriesRequest {
        SeriesRequest {
            symbol: symbol.map(str::to_string),
            timeframe,
        }
    }

    #[test]
    fn the_symbol_and_the_time_frame_come_from_the_chart_a_text_or_an_input() {
        let day = Some(TimeFrame::Day);
        let chart = request("syminfo.tickerid, timeframe.period", &[]);
        assert_eq!(chart, Ok(CHART));
        assert_eq!(request("\"\", \"\"", &[]), Ok(CHART));
        let literal = request("\"NYSE:IBM\", \"D\"", &[]);
        assert_eq!(literal, Ok(series(Some("IBM"), day)));
        assert_eq!(request("syminfo.ticker, tf", &[]), Ok(series(None, day)));
        assert_eq!(request("sym, tf", &[]), Ok(series(None, day)));
        let inputs = [("TF", "W"), ("symbol", "AMEX:SPY")];
        let week = Some(TimeFrame::Week);
        assert_eq!(request("sym, tf", &inputs), Ok(series(Some("SPY"), week)));
        let error = request("sym, tf", &[("TF", "30S")]);
        let message = "the time frame '30S' is not supported";
        assert_eq!(error, Err(message.to_string()));
    }
}
