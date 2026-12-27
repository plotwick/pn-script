//! The built-in functions and constants. Each family has one table in its own file.
//!
//! The parameter names, their order, and the rules come from the public reference manual of
//! version 5 and version 6.

pub(crate) mod array;
pub(crate) mod color;
pub(crate) mod input;
pub(crate) mod math;
pub(crate) mod objects;
pub(crate) mod plot;
pub(crate) mod request;
pub(crate) mod ta;
mod table;
pub(crate) mod text;
pub(crate) mod time;
pub(crate) mod vars;

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::LazyLock;

use study_core::DiagnosticCode;

use crate::objects::ObjectStore;
use crate::value::{Const, Ty, Value};
use array::{ElemType, Items, text_weight};
use vars::Env;

/// What a parameter accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Num,
    /// A bool. Version 5 also accepts a number.
    Cond,
    Str,
    Color,
    Any,
    /// A constant of this family.
    Member(&'static str),
    Plot,
    Hline,
    Table,
    /// A list in brackets, for example `["a", "b"]`.
    Options,
    Array(Items),
    /// A value that can be an item of an array of this type. `Elem(Line)` is also the kind for the
    /// line of a function such as `line.delete`.
    Elem(ElemType),
    /// An item for the array in the first argument.
    Item,
    /// A constant of the family `size`. Version 6 also accepts a number of points.
    Size,
    /// The expression of `request.security`, which can also be a tuple.
    Requested,
}

#[derive(Debug)]
pub(crate) struct Param {
    pub name: &'static str,
    pub kind: Kind,
    pub required: bool,
    /// True if this crate knows the parameter but cannot use it.
    pub is_unsupported: bool,
}

impl Param {
    pub const fn new(name: &'static str, kind: Kind) -> Self {
        Self {
            name,
            kind,
            required: true,
            is_unsupported: false,
        }
    }

    pub const fn optional(name: &'static str, kind: Kind) -> Self {
        Self {
            name,
            kind,
            required: false,
            is_unsupported: false,
        }
    }

    /// An optional parameter that this crate cannot use. Its argument can only be `false` or `na`.
    pub const fn unsupported(name: &'static str, kind: Kind) -> Self {
        Self {
            name,
            kind,
            required: false,
            is_unsupported: true,
        }
    }
}

/// The type of the result.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Ret {
    Void,
    Int,
    Float,
    Bool,
    Str,
    Color,
    /// `Int` if all arguments are integers. If not, `Float`.
    Num,
    /// The type of the first argument.
    First,
    /// The type of the second argument.
    Second,
    /// The type of the third argument.
    Third,
    /// The common type of the first two arguments.
    FirstTwo,
    Plot,
    Hline,
    /// A tuple of this many floats.
    Floats(usize),
    Array(ElemType),
    /// The array of `array.from`, if one of the arguments has a type that is known.
    ArrayFrom(ElemType),
    /// The type of the items of the array in the first argument.
    Item,
    Line,
    Label,
    Box,
    Table,
}

impl Ret {
    pub fn ty(self, args: &[Option<Ty>]) -> Ty {
        let arg = |index: usize| args.get(index).cloned().flatten().unwrap_or(Ty::Na);
        match self {
            Self::Void => Ty::Void,
            Self::Int => Ty::Int,
            Self::Float => Ty::Float,
            Self::Bool => Ty::Bool,
            Self::Str => Ty::Str,
            Self::Color => Ty::Color,
            Self::Plot => Ty::Plot,
            Self::Hline => Ty::Hline,
            Self::Num => {
                let mut args = args.iter().flatten();
                if args.all(|ty| *ty == Ty::Int) {
                    Ty::Int
                } else {
                    Ty::Float
                }
            }
            Self::First => arg(0),
            Self::Second => arg(1),
            Self::Third => arg(2),
            Self::FirstTwo => arg(0).join(arg(1)),
            Self::Floats(count) => Ty::Tuple(vec![Ty::Float; count]),
            Self::Array(elem) => Ty::Array(elem),
            Self::ArrayFrom(elem) => {
                let mut args = args.iter().flatten();
                if args.all(|ty| *ty == Ty::Unknown) {
                    Ty::Unknown
                } else {
                    Ty::Array(elem)
                }
            }
            Self::Item => match arg(0) {
                Ty::Array(elem) => elem.ty(),
                _ => Ty::Unknown,
            },
            Self::Line => Ty::Line,
            Self::Label => Ty::Label,
            Self::Box => Ty::Box,
            Self::Table => Ty::Table,
        }
    }
}

/// A failure of a built-in function. The evaluator adds the position and the bar.
#[derive(Debug)]
pub(crate) struct Fault {
    pub code: DiagnosticCode,
    pub message: String,
}

impl Fault {
    pub fn unsupported(feature: &str) -> Self {
        Self {
            code: DiagnosticCode::Unsupported,
            message: format!("{feature} is not supported"),
        }
    }
}

impl From<String> for Fault {
    fn from(message: String) -> Self {
        Self {
            code: DiagnosticCode::Runtime,
            message,
        }
    }
}

pub(crate) type Run = fn(&mut Cx, &Args) -> Result<Value, Fault>;

pub(crate) type ObjectRun = fn(&mut ObjectStore, &mut Cx, &Args) -> Result<Value, Fault>;

/// What a call does.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Action {
    /// The result depends only on the arguments, so constant arguments give a constant.
    Pure(Run),
    /// The result depends on the bar, or on the calls at the bars before.
    Series(Run),
    /// The same, for a function of a source and a length.
    Average(fn(&mut Cx, f64, usize) -> f64),
    /// The call reads or changes the lines, the labels, or the boxes of the run.
    Object(ObjectRun),
    Alert,
    /// The arguments are checked, and the call then does nothing.
    Ignored,
    /// The `indicator` declaration.
    Indicator,
    Input(input::InputFn),
    Output(plot::OutputFn),
    /// `request.security`.
    Request,
    /// A signature that this crate cannot run. The text names the feature.
    Unsupported(&'static str),
}

/// One signature of a function. A function with overloads has more than one entry.
#[derive(Debug)]
pub(crate) struct Builtin {
    pub name: &'static str,
    pub params: &'static [Param],
    /// True if the last parameter accepts more than one argument.
    pub variadic: bool,
    pub ret: Ret,
    pub action: Action,
}

impl Builtin {
    pub const fn pure(name: &'static str, params: &'static [Param], ret: Ret, run: Run) -> Self {
        Self::new(name, params, ret, Action::Pure(run))
    }

    pub const fn series(name: &'static str, params: &'static [Param], ret: Ret, run: Run) -> Self {
        Self::new(name, params, ret, Action::Series(run))
    }

    pub const fn new(
        name: &'static str,
        params: &'static [Param],
        ret: Ret,
        action: Action,
    ) -> Self {
        Self {
            name,
            params,
            variadic: false,
            ret,
            action,
        }
    }

    pub const fn variadic(self) -> Self {
        Self {
            variadic: true,
            ..self
        }
    }
}

/// The values of the arguments, in the order of the parameters. `None` is an argument that the
/// call does not have.
pub(crate) struct Args<'a> {
    pub name: &'static str,
    pub values: &'a [Option<Value>],
}

impl Args<'_> {
    pub fn get(&self, index: usize) -> Option<&Value> {
        self.values.get(index)?.as_ref()
    }

    pub fn value(&self, index: usize) -> Value {
        self.get(index).cloned().unwrap_or(Value::Na)
    }

    /// The number, or NaN if there is no number.
    pub fn num(&self, index: usize) -> f64 {
        self.get(index).map_or(f64::NAN, Value::as_f64)
    }

    /// The same for a `math.*` function, which can calculate with an infinite value.
    pub fn operand(&self, index: usize) -> f64 {
        self.get(index).map_or(f64::NAN, Value::operand)
    }

    pub fn num_or(&self, index: usize, default: f64) -> f64 {
        self.get(index).map_or(default, Value::as_f64)
    }

    pub fn text(&self, index: usize) -> Option<Rc<str>> {
        match self.get(index)? {
            Value::Str(text) => Some(Rc::clone(text)),
            _ => None,
        }
    }

    pub fn cond(&self, index: usize) -> bool {
        let value = self.get(index).and_then(Value::as_condition);
        value.unwrap_or(false)
    }

    /// An integer that must be `min` or more.
    pub fn count(&self, index: usize, what: &str, min: i64) -> Result<usize, Fault> {
        let value = self.get(index).and_then(Value::as_int);
        match value {
            Some(value) if value >= min => Ok(value as usize),
            _ => {
                let value = value.map_or("na".to_string(), |value| value.to_string());
                let name = self.name;
                Err(format!("the {what} of {name} must be {min} or more, but it is {value}").into())
            }
        }
    }

    /// The length of a window.
    pub fn length(&self, index: usize) -> Result<usize, Fault> {
        self.count(index, "length", 1)
    }
}

/// The values of one series inside a function, with the bar of each value.
///
/// If a call runs more than one time on a bar, for example in a loop, the last value of the bar
/// stays (user manual, page "Execution model", section "Time series in scopes").
#[derive(Debug, Clone)]
struct Track<T>(Vec<(usize, T)>);

/// The state of one call site. A function takes its tracks in the same order at each call.
#[derive(Debug, Default, Clone)]
pub(crate) struct State {
    nums: Vec<Track<f64>>,
    values: Vec<Track<Value>>,
    next_num: usize,
    next_value: usize,
}

impl State {
    pub fn kept_values(&mut self) -> impl Iterator<Item = &mut Value> {
        self.values
            .iter_mut()
            .flat_map(|track| track.0.iter_mut().map(|(_, v)| v))
    }
}

/// The index of a track of numbers.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Nums(usize);

/// The context of a call.
pub(crate) struct Cx<'a> {
    pub env: Env<'a>,
    /// The count of values that the call reads in its windows.
    pub work: u64,
    state: &'a mut State,
}

impl<'a> Cx<'a> {
    pub fn new(env: Env<'a>, state: &'a mut State) -> Self {
        state.next_num = 0;
        state.next_value = 0;
        Self {
            env,
            work: 0,
            state,
        }
    }

    /// Takes the next track of numbers. It has the values of the bars before the current bar.
    pub fn track(&mut self) -> Nums {
        let index = self.state.next_num;
        self.state.next_num += 1;
        if index == self.state.nums.len() {
            self.state.nums.push(Track(Vec::new()));
        }
        let track = &mut self.state.nums[index].0;
        track.pop_if(|(bar, _)| *bar == self.env.bar);
        Nums(index)
    }

    pub fn push(&mut self, track: Nums, value: f64) {
        self.state.nums[track.0].0.push((self.env.bar, value));
    }

    /// Takes a track and adds the value of the current bar.
    pub fn track_with(&mut self, value: f64) -> Nums {
        let track = self.track();
        self.push(track, value);
        track
    }

    /// Takes a track and adds the value of the current bar, if it is not `na`.
    ///
    /// The reference manual says for most of the averages that they ignore `na` values and
    /// calculate on `length` values that are not `na`.
    pub fn track_valid(&mut self, value: f64) -> Nums {
        let track = self.track();
        if !value.is_nan() {
            self.push(track, value);
        }
        track
    }

    /// The value `offset` places before the last one, or NaN.
    pub fn back(&self, track: Nums, offset: usize) -> f64 {
        let values = &self.state.nums[track.0].0;
        let index = values.len().checked_sub(offset + 1);
        index.map_or(f64::NAN, |index| values[index].1)
    }

    /// The last `length` values, oldest first, or `None` if there are not so many.
    pub fn window(&mut self, track: Nums, length: usize) -> Option<&[(usize, f64)]> {
        let values = &self.state.nums[track.0].0;
        let window = values.get(values.len().checked_sub(length)?..)?;
        self.work += length as u64;
        Some(window)
    }

    /// The last `length` values, or all values if there are not so many.
    pub fn window_up_to(&mut self, track: Nums, length: usize) -> &[(usize, f64)] {
        let values = &self.state.nums[track.0].0;
        let window = &values[values.len().saturating_sub(length)..];
        self.work += window.len() as u64;
        window
    }

    /// Adds a value to the next track of values, if there is one. Gives the value `offset` places
    /// before the last one, and its bar.
    ///
    /// A string that stays in the track counts as memory of the run.
    pub fn value_back(
        &mut self,
        value: Option<Value>,
        offset: usize,
    ) -> Result<Option<(usize, Value)>, Fault> {
        let heap = &self.env.market.heap;
        let index = self.state.next_value;
        self.state.next_value += 1;
        if index == self.state.values.len() {
            self.state.values.push(Track(Vec::new()));
        }
        let track = &mut self.state.values[index].0;
        if let Some((_, old)) = track.pop_if(|(bar, _)| *bar == self.env.bar) {
            heap.shrink(text_weight(&old));
        }
        if let Some(value) = value {
            heap.grow(text_weight(&value), "strings")?;
            track.push((self.env.bar, value));
        }
        let index = track.len().checked_sub(offset.saturating_add(1));
        Ok(index.map(|index| track[index].clone()))
    }
}

/// All signatures by the name of the function.
static FUNCTIONS: LazyLock<HashMap<&str, Vec<&Builtin>>> = LazyLock::new(|| {
    let families = [
        array::FUNCTIONS,
        color::FUNCTIONS,
        input::FUNCTIONS,
        math::FUNCTIONS,
        objects::FUNCTIONS,
        plot::FUNCTIONS,
        request::FUNCTIONS,
        ta::FUNCTIONS,
        table::FUNCTIONS,
        text::FUNCTIONS,
        time::FUNCTIONS,
        vars::FUNCTIONS,
    ];
    let mut functions: HashMap<&str, Vec<&Builtin>> = HashMap::new();
    for function in families.into_iter().flatten() {
        functions.entry(function.name).or_default().push(function);
    }
    functions
});

/// The signatures of a function, for example of `ta.sma`.
pub(crate) fn functions(name: &str) -> Option<&'static [&'static Builtin]> {
    FUNCTIONS.get(name).map(Vec::as_slice)
}

/// The value and the type of a constant, for example of `color.red`.
pub(crate) fn constant(name: &str, version: u32) -> Option<(Const, Ty)> {
    color::constant(name, version)
        .or_else(|| math::constant(name))
        .or_else(|| time::constant(name))
        .or_else(|| plot::constant(name))
        .or_else(|| text::constant(name))
}

/// The namespaces that this crate does not have at all.
const NAMESPACES: &[&str] = &[
    "library", "linefill", "log", "map", "matrix", "polyline", "strategy",
];

/// The namespaces that this crate has only a part of, and single names.
const PARTS: &[&str] = &[
    "array",
    "ask",
    "barmerge",
    "barstate",
    "bid",
    "box",
    "chart",
    "currency",
    "dividends",
    "earnings",
    "extend",
    "font",
    "footprint",
    "input",
    "label",
    "line",
    "math",
    "order",
    "plotarrow",
    "table",
    "position",
    "request",
    "session",
    "splits",
    "str",
    "syminfo",
    "ta",
    "text",
    "ticker",
    "time_tradingday",
    "timeframe",
    "timenow",
    "volume_row",
    "xloc",
    "yloc",
];

/// The first parts of all built-in names with a dot, for example `color` of `color.red`.
static ALL_NAMESPACES: LazyLock<HashSet<&str>> = LazyLock::new(|| {
    // These namespaces have only constants, so no function and no variable names them.
    let constants = ["dayofweek", "display", "format"].into_iter();
    let constants = constants.chain(plot::constant_namespaces());
    let names = FUNCTIONS.keys().copied().chain(vars::names());
    let used = names.filter_map(|name| Some(name.split_once('.')?.0));
    let parts = PARTS.iter().copied().filter(|name| !is_single(name));
    let others = NAMESPACES.iter().copied().chain(parts);
    constants.chain(used).chain(others).collect()
});

/// True for the first part of a built-in name with a dot, also if this crate has nothing of it.
pub(crate) fn is_namespace(name: &str) -> bool {
    ALL_NAMESPACES.contains(name)
}

/// The feature that a name belongs to, or `None` if Pine Script has no such name.
///
/// The feature is the namespace if this crate has nothing of it. If not, it is the full name.
pub(crate) fn unsupported_feature(name: &str) -> Option<String> {
    let namespace = name.split('.').next().unwrap_or(name);
    if NAMESPACES.contains(&namespace) {
        return Some(namespace.to_string());
    }
    if name.starts_with("chart.point") {
        return Some("chart.point".to_string());
    }
    let is_part = PARTS.contains(&namespace) && (name.contains('.') || is_single(name));
    is_part.then(|| name.to_string())
}

/// True for a name in `PARTS` that is not a namespace.
fn is_single(name: &str) -> bool {
    name.starts_with("plot") || matches!(name, "ask" | "bid" | "time_tradingday" | "timenow")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_name_with_a_dot_has_a_namespace() {
        let names = vars::names().chain(FUNCTIONS.keys().copied());
        for name in names {
            if let Some((namespace, _)) = name.split_once('.') {
                assert!(is_namespace(namespace), "{name}");
            }
        }
        for name in ["color", "dayofweek", "display", "format", "shape", "table"] {
            assert!(is_namespace(name), "{name}");
        }
        for name in ["close", "bid", "plotbar", "point", "abovebar", ""] {
            assert!(!is_namespace(name), "{name}");
        }
    }
}
