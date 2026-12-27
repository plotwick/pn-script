//! The built-in variables, and the small functions with no namespace.

use std::cell::OnceCell;

use study_core::{Bar, BarSeries, TimeFrame};

use super::array::{ElemType, Heap};
use super::{Action, Builtin, Kind, Param, Ret, ta, time};
use crate::value::{Ty, Value};

/// The data of one run.
pub(crate) struct Market<'a> {
    pub series: &'a BarSeries,
    pub tick_size: f64,
    pub version: u32,
    pub zone: chrono_tz::Tz,
    pub live: Option<study_core::LiveBar>,
    /// The memory of the arrays.
    pub heap: Heap,
    /// The columns of `ta.obv` and `ta.vwap`. The first use calculates them.
    obv: OnceCell<Vec<f64>>,
    vwap: OnceCell<Vec<f64>>,
}

impl<'a> Market<'a> {
    pub fn new(series: &'a BarSeries, tick_size: f64, version: u32) -> Self {
        Self {
            series,
            tick_size,
            version,
            zone: chrono_tz::America::New_York,
            live: None,
            heap: Heap::default(),
            obv: OnceCell::new(),
            vwap: OnceCell::new(),
        }
    }
}

/// The data of one run at one bar.
#[derive(Clone, Copy)]
pub(crate) struct Env<'a> {
    pub market: &'a Market<'a>,
    pub bar: usize,
}

impl<'a> Env<'a> {
    pub fn bar_at(self, index: usize) -> &'a Bar {
        &self.market.series.bars[index]
    }

    pub fn current(self) -> &'a Bar {
        self.bar_at(self.bar)
    }

    pub fn tick_size(self) -> f64 {
        self.market.tick_size
    }

    pub fn version(self) -> u32 {
        self.market.version
    }

    pub fn timeframe(self) -> TimeFrame {
        self.market.series.timeframe
    }

    /// The number of the calendar day in New York.
    pub fn day(self) -> f64 {
        time::day_number(self)
    }

    fn live(self) -> Option<study_core::LiveBar> {
        self.market.live.filter(|_| self.bar == self.last())
    }

    fn last(self) -> usize {
        self.market.series.bars.len() - 1
    }
}

/// A variable of the language. Its history is the value at an earlier bar.
#[derive(Debug)]
pub(crate) struct Var {
    pub name: &'static str,
    pub ty: Ty,
    pub read: fn(Env) -> Value,
    /// True for a price that an input can select.
    pub is_source: bool,
}

const fn source(name: &'static str, read: fn(Env) -> Value) -> Var {
    Var {
        name,
        ty: Ty::Float,
        read,
        is_source: true,
    }
}

const fn var(name: &'static str, ty: Ty, read: fn(Env) -> Value) -> Var {
    Var {
        name,
        ty,
        read,
        is_source: false,
    }
}

/// A batch treats every bar as historical. A live update also supplies the state
/// of the newest bar.
static VARS: &[Var] = &[
    source("open", |env| Value::num(env.current().open)),
    source("high", |env| Value::num(env.current().high)),
    source("low", |env| Value::num(env.current().low)),
    source("close", |env| Value::num(env.current().close)),
    source("volume", |env| Value::num(env.current().volume)),
    source("hl2", |env| {
        let bar = env.current();
        Value::num((bar.high + bar.low) / 2.0)
    }),
    source("hlc3", |env| {
        let bar = env.current();
        Value::num((bar.high + bar.low + bar.close) / 3.0)
    }),
    source("ohlc4", |env| {
        let bar = env.current();
        Value::num((bar.open + bar.high + bar.low + bar.close) / 4.0)
    }),
    source("hlcc4", |env| {
        let bar = env.current();
        Value::num((bar.high + bar.low + bar.close + bar.close) / 4.0)
    }),
    var("time", Ty::Int, |env| Value::Int(env.current().time)),
    var("time_close", Ty::Int, |env| {
        time::close_time(env.current().time, env.timeframe(), env.market.zone)
    }),
    var("bar_index", Ty::Int, |env| Value::Int(env.bar as i64)),
    var("last_bar_index", Ty::Int, |env| {
        Value::Int(env.last() as i64)
    }),
    var("last_bar_time", Ty::Int, |env| {
        Value::Int(env.bar_at(env.last()).time)
    }),
    var("year", Ty::Int, time::year),
    var("month", Ty::Int, time::month),
    var("weekofyear", Ty::Int, time::week_of_year),
    var("dayofmonth", Ty::Int, time::day_of_month),
    var("dayofweek", Ty::Int, time::day_of_week),
    var("hour", Ty::Int, time::hour),
    var("minute", Ty::Int, time::minute),
    var("second", Ty::Int, time::second),
    var("barstate.isfirst", Ty::Bool, |env| {
        Value::Bool(env.bar == 0)
    }),
    var("barstate.islast", Ty::Bool, |env| {
        Value::Bool(env.bar == env.last())
    }),
    var("barstate.islastconfirmedhistory", Ty::Bool, |env| {
        Value::Bool(env.bar + usize::from(env.market.live.is_some()) == env.last())
    }),
    var("barstate.ishistory", Ty::Bool, |env| {
        Value::Bool(env.live().is_none())
    }),
    var("barstate.isrealtime", Ty::Bool, |env| {
        Value::Bool(env.live().is_some())
    }),
    var("barstate.isnew", Ty::Bool, |env| {
        Value::Bool(env.live().is_none_or(|b| b.first))
    }),
    var("barstate.isconfirmed", Ty::Bool, |env| {
        Value::Bool(env.live().is_none_or(|b| b.confirmed))
    }),
    var("syminfo.ticker", Ty::Str, |env| {
        Value::str(&env.market.series.symbol)
    }),
    var("syminfo.tickerid", Ty::Str, |env| {
        Value::str(&env.market.series.symbol)
    }),
    var("syminfo.mintick", Ty::Float, |env| {
        Value::num(env.tick_size())
    }),
    var("syminfo.timezone", Ty::Str, |env| {
        Value::str(env.market.zone.name())
    }),
    var("timeframe.period", Ty::Str, |env| {
        Value::str(&time::period(env.timeframe(), env.version()))
    }),
    var("timeframe.multiplier", Ty::Int, |env| {
        Value::Int(match env.timeframe() {
            TimeFrame::Min(count) => i64::from(count),
            TimeFrame::Hour(count) => i64::from(count) * 60,
            _ => 1,
        })
    }),
    var("timeframe.isminutes", Ty::Bool, |env| {
        Value::Bool(is_intraday(env))
    }),
    var("timeframe.isintraday", Ty::Bool, |env| {
        Value::Bool(is_intraday(env))
    }),
    var("timeframe.isdwm", Ty::Bool, |env| {
        Value::Bool(!is_intraday(env))
    }),
    var("timeframe.isdaily", Ty::Bool, |env| {
        Value::Bool(env.timeframe() == TimeFrame::Day)
    }),
    var("timeframe.isweekly", Ty::Bool, |env| {
        Value::Bool(env.timeframe() == TimeFrame::Week)
    }),
    var("timeframe.ismonthly", Ty::Bool, |env| {
        Value::Bool(env.timeframe() == TimeFrame::Month)
    }),
    var("ta.tr", Ty::Float, |env| Value::num(ta::tr(env))),
    var("ta.obv", Ty::Float, |env| {
        let column = env.market.obv.get_or_init(|| ta::obv_column(env.market));
        Value::num(column[env.bar])
    }),
    var("ta.vwap", Ty::Float, |env| {
        let column = env.market.vwap.get_or_init(|| ta::vwap_column(env.market));
        Value::num(column[env.bar])
    }),
];

fn is_intraday(env: Env) -> bool {
    matches!(env.timeframe(), TimeFrame::Min(_) | TimeFrame::Hour(_))
}

pub fn find(name: &str) -> Option<&'static Var> {
    VARS.iter().find(|var| var.name == name)
}

/// The names of the prices that an input can select, for example `close`.
pub fn source_names() -> impl Iterator<Item = &'static str> {
    let sources = VARS.iter().filter(|var| var.is_source);
    sources.map(|var| var.name)
}

/// The names of all variables, for example `close` and `barstate.islast`.
pub(crate) fn names() -> impl Iterator<Item = &'static str> {
    VARS.iter().map(|var| var.name)
}

const ANY: &[Param] = &[Param::new("x", Kind::Any)];
const NUM: &[Param] = &[Param::new("x", Kind::Num)];
const LINE: &[Param] = &[Param::new("x", Kind::Elem(ElemType::Line))];
const LABEL: &[Param] = &[Param::new("x", Kind::Elem(ElemType::Label))];
const BOX: &[Param] = &[Param::new("x", Kind::Elem(ElemType::Box))];

/// A function that gives a type to `na`.
const fn cast(name: &'static str, params: &'static [Param], ret: Ret) -> Builtin {
    Builtin::pure(name, params, ret, |_, args| Ok(args.value(0)))
}

pub static FUNCTIONS: &[Builtin] = &[
    Builtin::pure("na", ANY, Ret::Bool, |_, args| {
        Ok(Value::Bool(args.value(0).is_na()))
    }),
    Builtin::pure(
        "nz",
        &[
            Param::new("source", Kind::Any),
            Param::optional("replacement", Kind::Any),
        ],
        Ret::FirstTwo,
        |_, args| {
            let value = args.value(0);
            Ok(if value.is_na() {
                args.get(1).cloned().unwrap_or(Value::Int(0))
            } else {
                value
            })
        },
    ),
    Builtin::series(
        "fixnan",
        &[Param::new("source", Kind::Any)],
        Ret::First,
        |cx, args| {
            let value = args.get(0).filter(|value| !value.is_na()).cloned();
            let last = cx.value_back(value, 0)?;
            Ok(last.map_or(Value::Na, |(_, value)| value))
        },
    ),
    Builtin::pure("int", NUM, Ret::Int, |_, args| {
        Ok(args.value(0).as_int().map_or(Value::Na, Value::Int))
    }),
    Builtin::pure("float", NUM, Ret::Float, |_, args| {
        Ok(Value::num(args.num(0)))
    }),
    // This cast is the only one from a number to a bool in version 6.
    Builtin::pure("bool", ANY, Ret::Bool, |_, args| {
        Ok(Value::Bool(args.cond(0)))
    }),
    Builtin::pure(
        "string",
        &[Param::new("x", Kind::Str)],
        Ret::Str,
        |_, args| Ok(args.value(0)),
    ),
    Builtin::pure(
        "color",
        &[Param::new("x", Kind::Color)],
        Ret::Color,
        |_, args| Ok(args.value(0)),
    ),
    cast("line", LINE, Ret::Line),
    cast("label", LABEL, Ret::Label),
    cast("box", BOX, Ret::Box),
    // This crate has no alerts for scripts.
    Builtin::new(
        "alert",
        &[
            Param::new("message", Kind::Str),
            Param::optional("freq", Kind::Member("alert.freq")),
        ],
        Ret::Void,
        Action::Ignored,
    ),
    Builtin::new(
        "alertcondition",
        &[
            Param::new("condition", Kind::Cond),
            Param::optional("title", Kind::Str),
            Param::optional("message", Kind::Str),
        ],
        Ret::Void,
        Action::Ignored,
    ),
    // This crate keeps the full history of each series, so a limit is not necessary.
    Builtin::new(
        "max_bars_back",
        &[Param::new("var", Kind::Any), Param::new("num", Kind::Num)],
        Ret::Void,
        Action::Ignored,
    ),
    Builtin::series(
        "runtime.error",
        &[Param::new("message", Kind::Str)],
        Ret::Void,
        |_, args| {
            let message = args.text(0);
            Err(message
                .map_or_else(String::new, |message| message.to_string())
                .into())
        },
    ),
];
