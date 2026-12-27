//! `ta.*`. Each call site has its own state.
//!
//! The entry of a function in the reference manual usually shows the same calculation in Pine
//! Script, and that text is the rule here. Three cases have no such text:
//!
//! - `ta.dmi` uses the directional movement of Wilder, with `ta.rma` as the average.
//! - `ta.highestbars` and `ta.lowestbars` give the newest bar if two bars have the same value.
//! - `ta.pivothigh` and `ta.pivotlow` accept an equal value on the left side and not on the right
//!   side, so a flat top has one pivot.
//!
//! A result with no value is NaN here, and it becomes `na`.

use std::cmp::Ordering;

use super::math::sum;
use super::vars::{Env, Market};
use super::{Args, Builtin, Cx, Fault, Kind, Param, Ret};
use crate::value::{Value, compare_numbers};

type Result = std::result::Result<Value, Fault>;

const LENGTH: &[Param] = &[Param::new("length", Kind::Num)];
const SOURCE: &[Param] = &[Param::new("source", Kind::Num)];
const SOURCE_LENGTH: &[Param] = &[
    Param::new("source", Kind::Num),
    Param::new("length", Kind::Num),
];
/// Some functions use the name `series` for the source.
const SERIES_LENGTH: &[Param] = &[
    Param::new("series", Kind::Num),
    Param::new("length", Kind::Num),
];
const SOURCE_LENGTH_BIASED: &[Param] = &[
    Param::new("source", Kind::Num),
    Param::new("length", Kind::Num),
    Param::optional("biased", Kind::Cond),
];
const CHANGE: &[Param] = &[
    Param::new("source", Kind::Num),
    Param::optional("length", Kind::Num),
];
const TWO_SOURCES: &[Param] = &[
    Param::new("source1", Kind::Num),
    Param::new("source2", Kind::Num),
];
const PIVOT: &[Param] = &[
    Param::new("leftbars", Kind::Num),
    Param::new("rightbars", Kind::Num),
];
const SOURCE_PIVOT: &[Param] = &[
    Param::new("source", Kind::Num),
    Param::new("leftbars", Kind::Num),
    Param::new("rightbars", Kind::Num),
];

pub static FUNCTIONS: &[Builtin] = &[
    average("ta.sma", sma),
    average("ta.ema", ema),
    average("ta.rma", rma),
    average("ta.wma", wma),
    average("ta.vwma", |cx, source, length| {
        let volume = cx.env.current().volume;
        sma(cx, source * volume, length) / sma(cx, volume, length)
    }),
    average("ta.hma", |cx, source, length| {
        let half = wma(cx, source, (length / 2).max(1));
        let full = wma(cx, source, length);
        wma(cx, 2.0 * half - full, length.isqrt())
    }),
    average("ta.rsi", |cx, source, length| {
        let change = change(cx, source, 1);
        // `f64::max` ignores NaN, and `math.max` does not.
        let part = |value: f64| {
            if value.is_nan() {
                value
            } else {
                value.max(0.0)
            }
        };
        let up = rma(cx, part(change), length);
        let down = rma(cx, part(-change), length);
        if down == 0.0 {
            100.0
        } else {
            100.0 - 100.0 / (1.0 + up / down)
        }
    }),
    average("ta.dev", |cx, source, length| {
        bar_window(cx, source, length, |values| {
            let mean = mean(values);
            let sum: f64 = values.iter().map(|(_, v)| (v - mean).abs()).sum();
            sum / values.len() as f64
        })
    }),
    average("ta.cci", |cx, source, length| {
        bar_window(cx, source, length, |values| {
            let mean = mean(values);
            let sum: f64 = values.iter().map(|(_, v)| (v - mean).abs()).sum();
            let deviation = sum / values.len() as f64;
            (values[values.len() - 1].1 - mean) / (0.015 * deviation)
        })
    }),
    average("ta.highest", |cx, source, length| {
        best(cx, source, length, f64::gt).0
    }),
    average("ta.lowest", |cx, source, length| {
        best(cx, source, length, f64::lt).0
    }),
    Builtin::series("ta.highest", LENGTH, Ret::Float, |cx, args| {
        let (high, length) = (cx.env.current().high, args.length(0)?);
        Ok(Value::num(best(cx, high, length, f64::gt).0))
    }),
    Builtin::series("ta.lowest", LENGTH, Ret::Float, |cx, args| {
        let (low, length) = (cx.env.current().low, args.length(0)?);
        Ok(Value::num(best(cx, low, length, f64::lt).0))
    }),
    Builtin::series("ta.highestbars", SOURCE_LENGTH, Ret::Int, |cx, args| {
        let (source, length) = (args.num(0), args.length(1)?);
        Ok(best(cx, source, length, f64::gt).1)
    }),
    Builtin::series("ta.lowestbars", SOURCE_LENGTH, Ret::Int, |cx, args| {
        let (source, length) = (args.num(0), args.length(1)?);
        Ok(best(cx, source, length, f64::lt).1)
    }),
    Builtin::series("ta.highestbars", LENGTH, Ret::Int, |cx, args| {
        let (high, length) = (cx.env.current().high, args.length(0)?);
        Ok(best(cx, high, length, f64::gt).1)
    }),
    Builtin::series("ta.lowestbars", LENGTH, Ret::Int, |cx, args| {
        let (low, length) = (cx.env.current().low, args.length(0)?);
        Ok(best(cx, low, length, f64::lt).1)
    }),
    Builtin::series("ta.stdev", SOURCE_LENGTH_BIASED, Ret::Float, |cx, args| {
        Ok(Value::num(variance(cx, args)?.sqrt()))
    }),
    Builtin::series(
        "ta.variance",
        SOURCE_LENGTH_BIASED,
        Ret::Float,
        |cx, args| Ok(Value::num(variance(cx, args)?)),
    ),
    Builtin::series(
        "ta.macd",
        &[
            Param::new("source", Kind::Num),
            Param::new("fastlen", Kind::Num),
            Param::new("slowlen", Kind::Num),
            Param::new("siglen", Kind::Num),
        ],
        Ret::Floats(3),
        |cx, args| {
            let source = args.num(0);
            let fast = ema(cx, source, args.length(1)?);
            let slow = ema(cx, source, args.length(2)?);
            let line = fast - slow;
            let signal = ema(cx, line, args.length(3)?);
            Ok(floats(&[line, signal, line - signal]))
        },
    ),
    Builtin::series(
        "ta.bb",
        &[
            Param::new("series", Kind::Num),
            Param::new("length", Kind::Num),
            Param::new("mult", Kind::Num),
        ],
        Ret::Floats(3),
        |cx, args| {
            let (source, length) = (args.num(0), args.length(1)?);
            let basis = sma(cx, source, length);
            let deviation = args.num(2) * squares(cx, source, length, true).sqrt();
            Ok(floats(&[basis, basis + deviation, basis - deviation]))
        },
    ),
    Builtin::series(
        "ta.stoch",
        &[
            Param::new("source", Kind::Num),
            Param::new("high", Kind::Num),
            Param::new("low", Kind::Num),
            Param::new("length", Kind::Num),
        ],
        Ret::Float,
        |cx, args| {
            let length = args.length(3)?;
            let (highest, _) = best(cx, args.num(1), length, f64::gt);
            let (lowest, _) = best(cx, args.num(2), length, f64::lt);
            let part = (args.num(0) - lowest) / (highest - lowest);
            // `fixnan`: a missing value keeps the last result.
            Ok(Value::num(last_valid(cx, 100.0 * part)))
        },
    ),
    // The reference manual says that these three functions give `na` for a `na` value.
    Builtin::series("ta.change", CHANGE, Ret::First, |cx, args| {
        let (source, length) = (args.value(0), change_length(args)?);
        if let Value::Int(now) = source {
            let before = cx.value_back(Some(source), length)?;
            return Ok(match before {
                Some((_, Value::Int(before))) => Value::Int(now.wrapping_sub(before)),
                Some((_, before)) => Value::num(now as f64 - before.as_f64()),
                None => Value::Na,
            });
        }
        let before = cx.value_back(Some(source.clone()), length)?;
        let before = before.map_or(f64::NAN, |(_, before)| before.as_f64());
        Ok(Value::num(source.as_f64() - before))
    }),
    Builtin::series(
        "ta.change",
        &[
            Param::new("source", Kind::Cond),
            Param::optional("length", Kind::Num),
        ],
        Ret::Bool,
        |cx, args| {
            let (source, length) = (args.value(0), change_length(args)?);
            let before = cx.value_back(Some(source.clone()), length)?;
            let before = before.map_or(Value::Na, |(_, before)| before);
            Ok(match (source, before) {
                (Value::Bool(now), Value::Bool(before)) => Value::Bool(now != before),
                _ if cx.env.version() >= 6 => Value::Bool(false),
                _ => Value::Na,
            })
        },
    ),
    average("ta.mom", change),
    average("ta.roc", |cx, source, length| {
        let change = change(cx, source, length);
        100.0 * change / (source - change)
    }),
    Builtin::series("ta.crossover", TWO_SOURCES, Ret::Bool, |cx, args| {
        Ok(Value::Bool(crossed(cx, args).0))
    }),
    Builtin::series("ta.crossunder", TWO_SOURCES, Ret::Bool, |cx, args| {
        Ok(Value::Bool(crossed(cx, args).1))
    }),
    Builtin::series("ta.cross", TWO_SOURCES, Ret::Bool, |cx, args| {
        let (over, under) = crossed(cx, args);
        Ok(Value::Bool(over || under))
    }),
    Builtin::series(
        "ta.tr",
        &[Param::new("handle_na", Kind::Cond)],
        Ret::Float,
        |cx, args| Ok(Value::num(true_range(cx.env, args.cond(0)))),
    ),
    Builtin::series("ta.atr", LENGTH, Ret::Float, |cx, args| {
        let range = true_range(cx.env, true);
        Ok(Value::num(rma(cx, range, args.length(0)?)))
    }),
    Builtin::series("ta.cum", SOURCE, Ret::Float, |cx, args| {
        Ok(Value::num(cumulative(cx, args.num(0))))
    }),
    Builtin::series(
        "ta.valuewhen",
        &[
            Param::new("condition", Kind::Cond),
            Param::new("source", Kind::Any),
            Param::new("occurrence", Kind::Num),
        ],
        Ret::Second,
        |cx, args| {
            let occurrence = args.count(2, "occurrence", 0)?;
            let source = args.cond(0).then(|| args.value(1));
            let found = cx.value_back(source, occurrence)?;
            Ok(found.map_or(Value::Na, |(_, value)| value))
        },
    ),
    Builtin::series(
        "ta.barssince",
        &[Param::new("condition", Kind::Cond)],
        Ret::Int,
        |cx, args| {
            // This is a count of calls. They are the bars, if the call runs on each bar.
            let track = cx.track();
            let last = cx.back(track, 0);
            let count = if args.cond(0) { 0.0 } else { last + 1.0 };
            cx.push(track, count);
            Ok(if count.is_nan() {
                Value::Na
            } else {
                Value::Int(count as i64)
            })
        },
    ),
    Builtin::series("ta.rising", SOURCE_LENGTH, Ret::Bool, |cx, args| {
        trend(cx, args, f64::gt)
    }),
    Builtin::series("ta.falling", SOURCE_LENGTH, Ret::Bool, |cx, args| {
        trend(cx, args, f64::lt)
    }),
    Builtin::series(
        "ta.linreg",
        &[
            Param::new("source", Kind::Num),
            Param::new("length", Kind::Num),
            Param::new("offset", Kind::Num),
        ],
        Ret::Float,
        |cx, args| {
            let (source, length) = (args.num(0), args.length(1)?);
            let track = cx.track_with(source);
            let values = cx.window(track, length);
            Ok(values.map_or(Value::Na, |values| {
                Value::num(regression(values, args.num(2)))
            }))
        },
    ),
    Builtin::series("ta.vwap", SOURCE, Ret::Float, |cx, args| {
        Ok(Value::num(vwap(cx, args.num(0), None).0))
    }),
    Builtin::series(
        "ta.vwap",
        &[
            Param::new("source", Kind::Num),
            Param::new("anchor", Kind::Cond),
        ],
        Ret::Float,
        |cx, args| Ok(Value::num(vwap(cx, args.num(0), Some(args.cond(1))).0)),
    ),
    Builtin::series(
        "ta.vwap",
        &[
            Param::new("source", Kind::Num),
            Param::new("anchor", Kind::Cond),
            Param::new("stdev_mult", Kind::Num),
        ],
        Ret::Floats(3),
        |cx, args| {
            let (value, deviation) = vwap(cx, args.num(0), Some(args.cond(1)));
            let band = args.num(2) * deviation;
            Ok(floats(&[value, value + band, value - band]))
        },
    ),
    Builtin::series("ta.pivothigh", PIVOT, Ret::Float, |cx, args| {
        let high = cx.env.current().high;
        pivot(cx, args, high, 0, f64::gt)
    }),
    Builtin::series("ta.pivothigh", SOURCE_PIVOT, Ret::Float, |cx, args| {
        pivot(cx, args, args.num(0), 1, f64::gt)
    }),
    Builtin::series("ta.pivotlow", PIVOT, Ret::Float, |cx, args| {
        let low = cx.env.current().low;
        pivot(cx, args, low, 0, f64::lt)
    }),
    Builtin::series("ta.pivotlow", SOURCE_PIVOT, Ret::Float, |cx, args| {
        pivot(cx, args, args.num(0), 1, f64::lt)
    }),
    Builtin::series(
        "ta.supertrend",
        &[
            Param::new("factor", Kind::Num),
            Param::new("atrPeriod", Kind::Num),
        ],
        Ret::Floats(2),
        |cx, args| {
            let length = args.count(1, "ATR period", 1)?;
            Ok(supertrend(cx, args.num(0), length))
        },
    ),
    Builtin::series(
        "ta.dmi",
        &[
            Param::new("diLength", Kind::Num),
            Param::new("adxSmoothing", Kind::Num),
        ],
        Ret::Floats(3),
        |cx, args| {
            let length = args.count(0, "DI length", 1)?;
            let smoothing = args.count(1, "ADX smoothing", 1)?;
            Ok(dmi(cx, length, smoothing))
        },
    ),
    Builtin::series("ta.mfi", SERIES_LENGTH, Ret::Float, |cx, args| {
        let (source, length) = (args.num(0), args.length(1)?);
        let volume = cx.env.current().volume;
        let change = change(cx, source, 1);
        // A comparison with NaN is false, so the first bar is in both sums.
        let up = if change <= 0.0 { 0.0 } else { source };
        let down = if change >= 0.0 { 0.0 } else { source };
        let up = sum(cx, volume * up, length);
        let down = sum(cx, volume * down, length);
        Ok(Value::num(100.0 - 100.0 / (1.0 + up / down)))
    }),
];

/// A function that has a source and a length, and gives a number.
type Average = fn(&mut Cx, f64, usize) -> f64;

const fn average(name: &'static str, run: Average) -> Builtin {
    Builtin::new(name, SOURCE_LENGTH, Ret::Float, super::Action::Average(run))
}

fn floats(values: &[f64]) -> Value {
    Value::Tuple(values.iter().map(|value| Value::num(*value)).collect())
}

fn mean(values: &[(usize, f64)]) -> f64 {
    let sum: f64 = values.iter().map(|(_, value)| value).sum();
    sum / values.len() as f64
}

/// Calculates on the last `length` values that are not `na`.
fn window(cx: &mut Cx, source: f64, length: usize, f: impl Fn(&[(usize, f64)]) -> f64) -> f64 {
    let track = cx.track_valid(source);
    cx.window(track, length).map_or(f64::NAN, f)
}

/// Calculates on the values of the last `length` calls. One `na` value gives `na`.
fn bar_window(cx: &mut Cx, source: f64, length: usize, f: impl Fn(&[(usize, f64)]) -> f64) -> f64 {
    let track = cx.track_with(source);
    cx.window(track, length).map_or(f64::NAN, f)
}

fn sma(cx: &mut Cx, source: f64, length: usize) -> f64 {
    window(cx, source, length, mean)
}

fn ema(cx: &mut Cx, source: f64, length: usize) -> f64 {
    smooth(cx, source, length, 2.0 / (length as f64 + 1.0))
}

fn rma(cx: &mut Cx, source: f64, length: usize) -> f64 {
    smooth(cx, source, length, 1.0 / length as f64)
}

/// An exponential average. The first value is the simple average of the first `length` values that
/// are not `na`. A `na` source gives `na`, and it does not change the average.
///
/// The reference manual shows an `ema` that starts with the source, but TradingView does not do this
/// (2026-12-26).
fn smooth(cx: &mut Cx, source: f64, length: usize, alpha: f64) -> f64 {
    let first = sma(cx, source, length);
    let track = cx.track();
    let last = cx.back(track, 0);
    let next = if source.is_nan() {
        last
    } else if last.is_nan() {
        first
    } else {
        alpha * source + (1.0 - alpha) * last
    };
    cx.push(track, next);
    if source.is_nan() { f64::NAN } else { next }
}

/// For a `na` source, the window has the last value that is not `na`, and the result is `na`. The
/// first result needs `length` values that are not `na`.
fn wma(cx: &mut Cx, source: f64, length: usize) -> f64 {
    let is_ready = !sma(cx, source, length).is_nan();
    let filled = last_valid(cx, source);
    let track = cx.track_with(filled);
    if source.is_nan() || !is_ready {
        return f64::NAN;
    }
    cx.window(track, length).map_or(f64::NAN, |values| {
        // The oldest value has the weight 1.
        let weighted = values.iter().enumerate();
        let sum: f64 = weighted.map(|(index, (_, v))| v * (index + 1) as f64).sum();
        let count = values.len() as f64;
        sum / (count * (count + 1.0) / 2.0)
    })
}

fn variance(cx: &mut Cx, args: &Args) -> std::result::Result<f64, Fault> {
    let biased = args.get(2).is_none() || args.cond(2);
    Ok(squares(cx, args.num(0), args.length(1)?, biased))
}

/// The mean of the squared distances from the mean. If it is not biased, the divisor is one less.
fn squares(cx: &mut Cx, source: f64, length: usize, biased: bool) -> f64 {
    window(cx, source, length, |values| {
        let mean = mean(values);
        let sum: f64 = values.iter().map(|(_, v)| (v - mean) * (v - mean)).sum();
        let count = values.len() - usize::from(!biased);
        sum / count as f64
    })
}

/// The best value of a window, and its distance from the current bar as 0 or a negative number.
///
/// The window has the last `length` values that are not `na`. After the first `length` bars of the
/// chart it can have fewer values, but one or more.
fn best(
    cx: &mut Cx,
    source: f64,
    length: usize,
    is_better: fn(&f64, &f64) -> bool,
) -> (f64, Value) {
    let is_ready = cx.env.bar >= length - 1;
    let track = cx.track_valid(source);
    let bar = cx.env.bar as i64;
    let values = cx.window_up_to(track, length);
    if !is_ready {
        return (f64::NAN, Value::Na);
    }
    let newest_first = values.iter().rev().copied();
    let better = |best: (usize, f64), next: (usize, f64)| {
        if is_better(&next.1, &best.1) {
            next
        } else {
            best
        }
    };
    let found = newest_first.reduce(better);
    found.map_or((f64::NAN, Value::Na), |(at, value)| {
        (value, Value::Int(at as i64 - bar))
    })
}

fn change_length(args: &Args) -> std::result::Result<usize, Fault> {
    match args.get(1) {
        Some(_) => args.length(1),
        None => Ok(1),
    }
}

/// The difference from the value `length` calls before. A `na` value gives `na`.
fn change(cx: &mut Cx, source: f64, length: usize) -> f64 {
    let track = cx.track_with(source);
    source - cx.back(track, length)
}

/// Tells if the first source crossed over, or under, the second one.
fn crossed(cx: &mut Cx, args: &Args) -> (bool, bool) {
    // `fixnan`: a missing value keeps the last one.
    let (a, b) = (last_valid(cx, args.num(0)), last_valid(cx, args.num(1)));
    let (a_track, b_track) = (cx.track_with(a), cx.track_with(b));
    let now = compare_numbers(a, b);
    let before = compare_numbers(cx.back(a_track, 1), cx.back(b_track, 1));
    let over = now == Some(Ordering::Greater) && before.is_some_and(Ordering::is_le);
    let under = now == Some(Ordering::Less) && before.is_some_and(Ordering::is_ge);
    (over, under)
}

fn true_range(env: Env, handle_na: bool) -> f64 {
    let bar = env.current();
    let range = bar.high - bar.low;
    match env.bar.checked_sub(1) {
        Some(before) => {
            let close = env.bar_at(before).close;
            range
                .max((bar.high - close).abs())
                .max((bar.low - close).abs())
        }
        None if handle_na => range,
        None => f64::NAN,
    }
}

/// The sum of all values. A `na` value gives `na`, and it does not change the sum.
fn cumulative(cx: &mut Cx, source: f64) -> f64 {
    let track = cx.track();
    let last = cx.back(track, 0);
    let next = match (last.is_nan(), source.is_nan()) {
        (_, true) => last,
        (true, false) => source,
        (false, false) => last + source,
    };
    cx.push(track, next);
    if source.is_nan() { f64::NAN } else { next }
}

/// Tells if each of the last `length` values is better than the value before it.
fn trend(cx: &mut Cx, args: &Args, is_better: fn(&f64, &f64) -> bool) -> Result {
    let (source, length) = (args.num(0), args.length(1)?);
    let track = cx.track_valid(source);
    let values = cx.window(track, length.saturating_add(1));
    Ok(Value::Bool(values.is_some_and(|values| {
        let mut pairs = values.windows(2);
        pairs.all(|pair| is_better(&pair[1].1, &pair[0].1))
    })))
}

/// The value of the line of least squares, `offset` bars before the last value.
fn regression(values: &[(usize, f64)], offset: f64) -> f64 {
    let count = values.len() as f64;
    let mean_x = (count - 1.0) / 2.0;
    let mean_y = mean(values);
    let (mut products, mut squares) = (0.0, 0.0);
    for (index, (_, y)) in values.iter().enumerate() {
        let x = index as f64 - mean_x;
        products += x * (y - mean_y);
        squares += x * x;
    }
    // One value has no line, so the result is NaN.
    let slope = products / squares;
    mean_y + slope * (count - 1.0 - offset - mean_x)
}

/// The average price by volume since the last anchor, and its standard deviation. With no anchor
/// argument, it starts again on each new day in New York.
fn vwap(cx: &mut Cx, source: f64, anchor: Option<bool>) -> (f64, f64) {
    let volume = cx.env.current().volume;
    let days = cx.track();
    let last_day = cx.back(days, 0);
    let day = cx.env.day();
    cx.push(days, day);
    let is_start = anchor.unwrap_or(day != last_day);
    let mut add = |value: f64| {
        let track = cx.track();
        let last = cx.back(track, 0);
        let next = if is_start { value } else { last + value };
        cx.push(track, next);
        next
    };
    let volumes = add(volume);
    let mean = add(source * volume) / volumes;
    let squares = add(source * source * volume) / volumes;
    // A small rounding error can make the variance negative.
    (mean, (squares - mean * mean).max(0.0).sqrt())
}

fn pivot(
    cx: &mut Cx,
    args: &Args,
    source: f64,
    first: usize,
    is_better: fn(&f64, &f64) -> bool,
) -> Result {
    let left = args.count(first, "left bars", 0)?;
    let right = args.count(first + 1, "right bars", 0)?;
    let track = cx.track_with(source);
    let length = left.saturating_add(right).saturating_add(1);
    let Some(values) = cx.window(track, length) else {
        return Ok(Value::Na);
    };
    let center = values[left].1;
    let is_pivot = values[..left].iter().all(|(_, v)| !is_better(v, &center))
        && values[left + 1..]
            .iter()
            .all(|(_, v)| is_better(&center, v));
    Ok(if is_pivot {
        Value::num(center)
    } else {
        Value::Na
    })
}

/// This is the calculation of the reference manual, line by line. The bands are 0 on the first
/// bar, because `nz` changes the missing bands before it into 0.
fn supertrend(cx: &mut Cx, factor: f64, length: usize) -> Value {
    let bar = cx.env.current();
    let close_before = match cx.env.bar.checked_sub(1) {
        Some(before) => cx.env.bar_at(before).close,
        None => f64::NAN,
    };
    let middle = (bar.high + bar.low) / 2.0;
    let range = true_range(cx.env, true);
    let atr = rma(cx, range, length);
    let [atrs, lowers, uppers, trends] = [cx.track(), cx.track(), cx.track(), cx.track()];
    let atr_before = cx.back(atrs, 0);
    let nz = |value: f64| if value.is_nan() { 0.0 } else { value };
    let lower_before = nz(cx.back(lowers, 0));
    let upper_before = nz(cx.back(uppers, 0));
    let trend_before = cx.back(trends, 0);

    let mut lower = middle - factor * atr;
    if !(lower > lower_before || close_before < lower_before) {
        lower = lower_before;
    }
    let mut upper = middle + factor * atr;
    if !(upper < upper_before || close_before > upper_before) {
        upper = upper_before;
    }
    let is_down = if atr_before.is_nan() {
        true
    } else if compare_numbers(trend_before, upper_before) == Some(Ordering::Equal) {
        !matches!(compare_numbers(bar.close, upper), Some(Ordering::Greater))
    } else {
        matches!(compare_numbers(bar.close, lower), Some(Ordering::Less))
    };
    let trend = if is_down { upper } else { lower };
    cx.push(atrs, atr);
    cx.push(lowers, lower);
    cx.push(uppers, upper);
    cx.push(trends, trend);
    let direction = Value::Int(if is_down { 1 } else { -1 });
    Value::Tuple([Value::num(trend), direction].into())
}

fn dmi(cx: &mut Cx, length: usize, smoothing: usize) -> Value {
    let bar = cx.env.current();
    let (mut up, mut down) = (f64::NAN, f64::NAN);
    if let Some(before) = cx.env.bar.checked_sub(1) {
        let before = cx.env.bar_at(before);
        let (rise, fall) = (bar.high - before.high, before.low - bar.low);
        // The comparison has the tolerance of the operators. A rounding error must not select one of
        // two equal movements.
        let is_more = |a: f64, b: f64| compare_numbers(a, b) == Some(Ordering::Greater);
        let is_up = is_more(rise, fall) && is_more(rise, 0.0);
        let is_down = is_more(fall, rise) && is_more(fall, 0.0);
        up = if is_up { rise } else { 0.0 };
        down = if is_down { fall } else { 0.0 };
    }
    let range = true_range(cx.env, false);
    let range = rma(cx, range, length);
    let plus = 100.0 * rma(cx, up, length) / range;
    let minus = 100.0 * rma(cx, down, length) / range;
    // `fixnan`: a range of 0 keeps the last value.
    let (plus, minus) = (last_valid(cx, plus), last_valid(cx, minus));
    let total = plus + minus;
    let total = if total == 0.0 { 1.0 } else { total };
    let adx = 100.0 * rma(cx, (plus - minus).abs() / total, smoothing);
    floats(&[plus, minus, adx])
}

fn last_valid(cx: &mut Cx, value: f64) -> f64 {
    let value = if value.is_finite() { value } else { f64::NAN };
    let track = cx.track_valid(value);
    cx.back(track, 0)
}

/// The variable `ta.obv` at each bar.
pub(super) fn obv_column(market: &Market) -> Vec<f64> {
    column(market, |cx| {
        let bar = cx.env.current();
        let change = change(cx, bar.close, 1);
        let sign = if change == 0.0 { 0.0 } else { change.signum() };
        cumulative(cx, sign * bar.volume)
    })
}

/// The variable `ta.vwap` at each bar. Its source is `hlc3`.
pub(super) fn vwap_column(market: &Market) -> Vec<f64> {
    column(market, |cx| {
        let bar = cx.env.current();
        vwap(cx, (bar.high + bar.low + bar.close) / 3.0, None).0
    })
}

/// The variable `ta.tr` at the current bar.
pub(super) fn tr(env: Env) -> f64 {
    true_range(env, false)
}

fn column(market: &Market, f: impl Fn(&mut Cx) -> f64) -> Vec<f64> {
    let mut state = super::State::default();
    let bars = 0..market.series.bars.len();
    bars.map(|bar| f(&mut Cx::new(Env { market, bar }, &mut state)))
        .collect()
}
