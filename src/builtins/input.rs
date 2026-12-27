//! `input` and `input.*`, and the map to the inputs of the study.

use study_core::{Color, InputDecl, InputKind, InputValue, InputValues, Span};

use super::vars::{self, Var};
use super::{Action, Builtin, Kind, Param, Ret, color};
use crate::lexer::parse_color;
use crate::value::{Const, Value};

/// The function that makes an input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InputFn {
    /// `input`, which selects the type from the default value.
    Any,
    Int,
    Float,
    Bool,
    Text,
    Source,
    Color,
    Timeframe,
    Symbol,
}

/// The parameters that have no effect in this crate.
macro_rules! rest {
    () => {
        rest!(;)
    };
    ($($first:expr),*;) => {
        &[
            $($first,)*
            Param::optional("tooltip", Kind::Str),
            Param::optional("inline", Kind::Str),
            Param::optional("group", Kind::Str),
            Param::optional("confirm", Kind::Cond),
            Param::optional("display", Kind::Member("display")),
            Param::optional("active", Kind::Cond),
        ]
    };
}

const fn input(name: &'static str, params: &'static [Param], ret: Ret, kind: InputFn) -> Builtin {
    Builtin::new(name, params, ret, Action::Input(kind))
}

const INPUT: &[Param] = &[
    Param::new("defval", Kind::Any),
    Param::optional("title", Kind::Str),
    Param::optional("tooltip", Kind::Str),
    Param::optional("inline", Kind::Str),
    Param::optional("group", Kind::Str),
    Param::optional("display", Kind::Member("display")),
    Param::optional("active", Kind::Cond),
];

const RANGE: &[Param] = rest!(
    Param::new("defval", Kind::Num),
    Param::optional("title", Kind::Str),
    Param::optional("minval", Kind::Num),
    Param::optional("maxval", Kind::Num),
    Param::optional("step", Kind::Num);
);

const NUMBER_OPTIONS: &[Param] = rest!(
    Param::new("defval", Kind::Num),
    Param::optional("title", Kind::Str),
    Param::new("options", Kind::Options);
);

const TEXT: &[Param] = rest!(
    Param::new("defval", Kind::Str),
    Param::optional("title", Kind::Str),
    Param::optional("options", Kind::Options);
);

const BOOL: &[Param] = rest!(
    Param::new("defval", Kind::Cond),
    Param::optional("title", Kind::Str);
);

const COLOR: &[Param] = rest!(
    Param::new("defval", Kind::Color),
    Param::optional("title", Kind::Str);
);

const SYMBOL: &[Param] = rest!(
    Param::new("defval", Kind::Str),
    Param::optional("title", Kind::Str);
);

const SOURCE: &[Param] = &[
    Param::new("defval", Kind::Num),
    Param::optional("title", Kind::Str),
    Param::optional("tooltip", Kind::Str),
    Param::optional("inline", Kind::Str),
    Param::optional("group", Kind::Str),
    Param::optional("display", Kind::Member("display")),
    Param::optional("active", Kind::Cond),
    Param::optional("confirm", Kind::Cond),
];

pub static FUNCTIONS: &[Builtin] = &[
    input("input", INPUT, Ret::First, InputFn::Any),
    input("input.int", RANGE, Ret::Int, InputFn::Int),
    input("input.int", NUMBER_OPTIONS, Ret::Int, InputFn::Int),
    input("input.float", RANGE, Ret::Float, InputFn::Float),
    input("input.float", NUMBER_OPTIONS, Ret::Float, InputFn::Float),
    input("input.bool", BOOL, Ret::Bool, InputFn::Bool),
    input("input.string", TEXT, Ret::Str, InputFn::Text),
    input("input.source", SOURCE, Ret::Float, InputFn::Source),
    input("input.color", COLOR, Ret::Color, InputFn::Color),
    input("input.timeframe", TEXT, Ret::Str, InputFn::Timeframe),
    input("input.symbol", SYMBOL, Ret::Str, InputFn::Symbol),
];

/// The value of an input: a constant, or a price.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Setting<T> {
    Const(T),
    Source(&'static Var),
}

/// One input of a script.
#[derive(Debug, Clone)]
pub(crate) struct InputInfo {
    pub decl: InputDecl,
    pub default: Setting<Const>,
    pub min: Option<f64>,
    pub max: Option<f64>,
    /// Empty if each value is correct.
    pub options: Vec<Const>,
    pub span: Span,
}

/// The type of the input and the text form of its default.
pub(crate) fn declaration(
    name: String,
    kind: InputFn,
    default: &Setting<Const>,
    options: &[Const],
) -> InputDecl {
    let constant = |family: &str| InputKind::Constant(family.to_string());
    let input_kind = match (kind, default) {
        (_, Setting::Source(_)) => InputKind::Price,
        (InputFn::Timeframe, _) => constant("timeframe"),
        (InputFn::Symbol, _) => constant("symbol"),
        (InputFn::Float, _) | (_, Setting::Const(Const::Float(_) | Const::Na)) => InputKind::Number,
        (_, Setting::Const(Const::Int(_))) => InputKind::Integer,
        (_, Setting::Const(Const::Bool(_))) => InputKind::Bool,
        (_, Setting::Const(Const::Color(_))) => constant("color"),
        (_, Setting::Const(Const::Str(_))) if options.is_empty() => InputKind::Text,
        (_, Setting::Const(Const::Str(_))) => {
            InputKind::Enum(options.iter().filter_map(text).collect())
        }
    };
    let default = match default {
        Setting::Source(var) => InputValue::Text(var.name.to_string()),
        Setting::Const(value) => match value {
            Const::Int(value) => InputValue::Number(*value as f64),
            Const::Float(value) => InputValue::Number(*value),
            Const::Bool(value) => InputValue::Bool(*value),
            Const::Str(text) => InputValue::Text(text.to_string()),
            Const::Color(color) => InputValue::Text(color_text(*color)),
            Const::Na => InputValue::Number(f64::NAN),
        },
    };
    InputDecl {
        name,
        kind: input_kind,
        default,
    }
}

fn text(value: &Const) -> Option<String> {
    match value {
        Const::Str(text) => Some(text.to_string()),
        _ => None,
    }
}

/// `#RRGGBB`, or `#RRGGBBAA` if the color is transparent.
fn color_text(color: Color) -> String {
    let Color { r, g, b, a } = color;
    let alpha = if a == 255 {
        String::new()
    } else {
        format!("{a:02X}")
    };
    format!("#{r:02X}{g:02X}{b:02X}{alpha}")
}

/// Finds the value of an input for one run. The error names the input.
pub(crate) fn resolve(
    info: &InputInfo,
    inputs: &InputValues,
    version: u32,
) -> Result<Setting<Value>, String> {
    let name = &info.decl.name;
    // The application and the command line accept a name in any case.
    let find = || inputs.iter().find(|(k, _)| k.eq_ignore_ascii_case(name));
    let new = inputs.get(name).or_else(|| find().map(|(_, value)| value));
    let Some(new) = new else {
        return Ok(match &info.default {
            Setting::Const(value) => Setting::Const(value.value()),
            Setting::Source(var) => Setting::Source(var),
        });
    };
    let wrong = |what: &str| format!("the input '{name}' must be {what}");
    let value = match (&info.decl.kind, new) {
        (InputKind::Price, InputValue::Text(text)) => {
            let var = vars::find(text).filter(|var| var.is_source);
            let var = var.ok_or_else(|| wrong("the name of a price, for example close"))?;
            return Ok(Setting::Source(var));
        }
        (InputKind::Integer, InputValue::Number(value))
            if value.fract() == 0.0 && value.abs() < 2f64.powi(53) =>
        {
            Value::Int(*value as i64)
        }
        (InputKind::Number, InputValue::Number(value)) if value.is_finite() => Value::Float(*value),
        (InputKind::Bool, InputValue::Bool(value)) => Value::Bool(*value),
        (InputKind::Constant(family), InputValue::Text(text)) if family == "color" => {
            let name = text.strip_prefix("color.").unwrap_or(text);
            let color = parse_color(text).or_else(|| color::named(name, version));
            Value::Color(color.ok_or_else(|| wrong("a color, for example #FF9800"))?)
        }
        (InputKind::Text | InputKind::Enum(_) | InputKind::Constant(_), InputValue::Text(text)) => {
            Value::str(text)
        }
        (InputKind::Price, _) => return Err(wrong("the name of a price")),
        (InputKind::Integer, _) => return Err(wrong("an integer")),
        (InputKind::Number, _) => return Err(wrong("a number")),
        (InputKind::Bool, _) => return Err(wrong("true or false")),
        _ => return Err(wrong("a text")),
    };
    let number = value.as_f64();
    if let Some(min) = info.min.filter(|min| number < *min) {
        return Err(wrong(&format!("{min} or more, but it is {number}")));
    }
    if let Some(max) = info.max.filter(|max| number > *max) {
        return Err(wrong(&format!("{max} or less, but it is {number}")));
    }
    let is_option = |option: &Const| match (option.value(), &value) {
        (Value::Str(option), Value::Str(value)) => option == *value,
        (option, _) => option.as_f64() == number,
    };
    if !info.options.is_empty() && !info.options.iter().any(is_option) {
        return Err(wrong("one of its options"));
    }
    Ok(Setting::Const(value))
}
