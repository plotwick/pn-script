//! `str.*`.

use super::array::{self, ElemType};
use super::math::round_to_tick;
use super::{Args, Builtin, Cx, Fault, Kind, Param, Ret};
use crate::value::{Const, MAX_TEXT, Ty, Value, text_limit};

type Result = std::result::Result<Value, Fault>;

const SOURCE: &[Param] = &[Param::new("source", Kind::Str)];
const STRING: &[Param] = &[Param::new("string", Kind::Str)];
const SOURCE_STR: &[Param] = &[
    Param::new("source", Kind::Str),
    Param::new("str", Kind::Str),
];

/// The text of `na`.
const NA: &str = "NaN";

/// The limit for the decimals of a pattern.
const MAX_DECIMALS: usize = 30;

pub static FUNCTIONS: &[Builtin] = &[
    Builtin::series(
        "str.tostring",
        &[
            Param::new("value", Kind::Any),
            Param::optional("format", Kind::Str),
        ],
        Ret::Str,
        to_string,
    ),
    Builtin::pure(
        "str.format",
        &[
            Param::new("formatString", Kind::Str),
            Param::new("arg0", Kind::Any),
        ],
        Ret::Str,
        |_, args| {
            let Some(pattern) = args.text(0) else {
                return Ok(Value::Na);
            };
            Ok(Value::str(&format(&pattern, args)?))
        },
    )
    .variadic(),
    Builtin::pure("str.length", STRING, Ret::Int, |_, args| {
        let text = args.text(0);
        Ok(text.map_or(Value::Na, |text| Value::Int(text.chars().count() as i64)))
    }),
    Builtin::pure("str.contains", SOURCE_STR, Ret::Bool, |_, args| {
        test(args, |text, part| text.contains(part))
    }),
    Builtin::pure("str.startswith", SOURCE_STR, Ret::Bool, |_, args| {
        test(args, |text, part| text.starts_with(part))
    }),
    Builtin::pure("str.endswith", SOURCE_STR, Ret::Bool, |_, args| {
        test(args, |text, part| text.ends_with(part))
    }),
    Builtin::pure("str.upper", SOURCE, Ret::Str, |_, args| {
        let text = args.text(0);
        Ok(text.map_or(Value::Na, |text| Value::str(&text.to_uppercase())))
    }),
    Builtin::pure("str.lower", SOURCE, Ret::Str, |_, args| {
        let text = args.text(0);
        Ok(text.map_or(Value::Na, |text| Value::str(&text.to_lowercase())))
    }),
    Builtin::pure(
        "str.replace_all",
        &[
            Param::new("source", Kind::Str),
            Param::new("target", Kind::Str),
            Param::new("replacement", Kind::Str),
        ],
        Ret::Str,
        |_, args| {
            let texts = (args.text(0), args.text(1), args.text(2));
            let (Some(text), Some(from), Some(to)) = texts else {
                return Ok(Value::Na);
            };
            // The result can be much longer than the limit, so this check comes before it exists.
            let count = text.matches(&*from).count();
            if text.len() - count * from.len() + count * to.len() > MAX_TEXT {
                return Err(text_limit().into());
            }
            Ok(Value::str(&text.replace(&*from, &to)))
        },
    ),
    Builtin::pure(
        "str.substring",
        &[
            Param::new("source", Kind::Str),
            Param::new("begin_pos", Kind::Num),
            Param::optional("end_pos", Kind::Num),
        ],
        Ret::Str,
        |_, args| {
            let Some(text) = args.text(0) else {
                return Ok(Value::Na);
            };
            let length = text.chars().count();
            let begin = args.count(1, "begin position", 0)?;
            let end = match args.get(2) {
                Some(_) => args.count(2, "end position", 0)?,
                None => length,
            };
            if begin > end || end > length {
                let message = format!(
                    "str.substring cannot read the positions {begin} to {end} of a string of \
                     length {length}"
                );
                return Err(message.into());
            }
            let part: String = text.chars().skip(begin).take(end - begin).collect();
            Ok(Value::str(&part))
        },
    ),
    Builtin::pure("str.tonumber", STRING, Ret::Float, |_, args| {
        let text = args.text(0).unwrap_or_default();
        let text = text.trim();
        // `parse` also accepts words such as `inf`.
        let is_number = text
            .bytes()
            .all(|b| b.is_ascii_digit() || b"+-.eE".contains(&b));
        let value = text.parse().ok().filter(|_| is_number);
        Ok(Value::num(value.unwrap_or(f64::NAN)))
    }),
    Builtin::series(
        "str.split",
        &[
            Param::new("string", Kind::Str),
            Param::new("separator", Kind::Str),
        ],
        Ret::Array(ElemType::Str),
        |cx, args| {
            let text = args.text(0).unwrap_or_default();
            match args.text(1).filter(|separator| !separator.is_empty()) {
                Some(separator) => array::of_texts(cx, text.split(&*separator)),
                // `split` would give an empty string before the first and after the last character.
                None => array::of_texts(cx, text.split("").filter(|part| !part.is_empty())),
            }
        },
    ),
];

/// The default format of a number. The user manual, page "Strings", shows 8 decimals, but TradingView
/// gives 10 (2026-12-26).
const DEFAULT_PATTERN: &str = "#.##########";

/// The formats are strings, so that a script can use them and patterns in the same way.
pub fn constant(name: &str) -> Option<(Const, Ty)> {
    let format = name.strip_prefix("format.")?;
    let names = ["inherit", "mintick", "percent", "price", "volume"];
    let is_known = names.contains(&format);
    is_known.then(|| (Const::Str(format.into()), Ty::Str))
}

fn test(args: &Args, test: fn(&str, &str) -> bool) -> Result {
    let (text, part) = (args.text(0), args.text(1));
    let both = text.zip(part);
    Ok(Value::Bool(
        both.is_some_and(|(text, part)| test(&text, &part)),
    ))
}

fn to_string(cx: &mut Cx, args: &Args) -> Result {
    let value = args.value(0);
    let format = args.text(1);
    let number = match &value {
        value if value.is_na() => return Ok(Value::str(NA)),
        Value::Int(_) | Value::Float(_) => value.as_f64(),
        Value::Str(_) => return Ok(value),
        Value::Bool(value) => return Ok(Value::str(if *value { "true" } else { "false" })),
        Value::Array(_) => return Err(Fault::unsupported("str.tostring with an array")),
        _ => {
            return Err("str.tostring accepts a number, a bool, or a string"
                .to_string()
                .into());
        }
    };
    let text = match format.as_deref() {
        None => pattern(number, DEFAULT_PATTERN),
        Some("mintick") => {
            let tick = cx.env.tick_size();
            let decimals = tick_decimals(tick);
            decimal(round_to_tick(number, tick), decimals, decimals, 1, false)
        }
        Some("percent") => format!("{}%", decimal(number, 2, 2, 1, false)),
        Some(name @ ("inherit" | "price" | "volume")) => {
            return Err(Fault::unsupported(&format!(
                "str.tostring with format.{name}"
            )));
        }
        Some(format) => pattern(number, format),
    };
    Ok(Value::str(&text))
}

/// Joins the items of an array. A number has the default format of `str.tostring`.
pub(super) fn join(items: &[Value], separator: &str) -> Result {
    let mut result = String::new();
    for (index, item) in items.iter().enumerate() {
        if index > 0 {
            result.push_str(separator);
        }
        match item {
            Value::Str(text) => result.push_str(text),
            item if item.is_na() => result.push_str(NA),
            number => result.push_str(&pattern(number.as_f64(), DEFAULT_PATTERN)),
        }
        // Without this check, a large array could use all memory.
        if result.len() > MAX_TEXT {
            return Err(text_limit().into());
        }
    }
    Ok(Value::str(&result))
}

/// The count of decimals of the price step.
fn tick_decimals(tick: f64) -> usize {
    let is_whole = |decimals: &usize| {
        let steps = tick * 10f64.powi(*decimals as i32);
        steps > 0.5 && (steps - steps.round()).abs() < 1e-6
    };
    (0..10).find(is_whole).unwrap_or(10)
}

/// The number with `decimals` decimals. A tie goes up, and the tie is in the shortest decimal form of
/// the number: 100.95 becomes 101.0, although its binary value is a little less.
fn rounded(value: f64, decimals: usize) -> String {
    let text = value.to_string();
    let (whole, fraction) = text.split_once('.').unwrap_or((&text, ""));
    if fraction.len() <= decimals {
        return format!("{value:.decimals$}");
    }
    let mut digits: Vec<u8> = [whole, &fraction[..decimals]].concat().into_bytes();
    if fraction.as_bytes()[decimals] >= b'5' {
        // Add 1 to the last digit, with a carry.
        let nines = digits.iter().rev().take_while(|digit| **digit == b'9');
        let start = digits.len() - nines.count();
        digits[start..].fill(b'0');
        match start.checked_sub(1) {
            Some(index) => digits[index] += 1,
            None => digits.insert(0, b'1'),
        }
    }
    let mut text: String = digits.into_iter().map(char::from).collect();
    if decimals > 0 {
        text.insert(text.len() - decimals, '.');
    }
    text
}

/// Formats a number with `min` to `max` decimals and with `integers` or more digits before them.
fn decimal(value: f64, min: usize, max: usize, integers: usize, group: bool) -> String {
    let text = rounded(value.abs(), max);
    let (whole, fraction) = text.split_once('.').unwrap_or((&text, ""));
    let mut fraction = fraction;
    while fraction.len() > min && fraction.ends_with('0') {
        fraction = &fraction[..fraction.len() - 1];
    }
    let is_zero = text.bytes().all(|b| matches!(b, b'0' | b'.'));
    let mut whole = whole.to_string();
    if integers == 0 && whole == "0" && !fraction.is_empty() {
        whole.clear();
    }
    while whole.len() < integers {
        whole.insert(0, '0');
    }
    if group {
        let mut index = whole.len();
        while index > 3 {
            index -= 3;
            whole.insert(index, ',');
        }
    }
    let sign = if value < 0.0 && !is_zero { "-" } else { "" };
    let dot = if fraction.is_empty() { "" } else { "." };
    format!("{sign}{whole}{dot}{fraction}")
}

/// Formats a number with a pattern such as `#.##`, `0.00`, or `#,###.0 USD`.
///
/// `0` is a digit that always shows, and `#` is a digit that shows if it is not a zero at the end.
/// A `%` after the digits multiplies the number by 100.
fn pattern(value: f64, pattern: &str) -> String {
    let is_digit = |c: char| matches!(c, '#' | '0' | ',' | '.');
    let Some(start) = pattern.find(is_digit) else {
        return pattern.to_string();
    };
    let rest = &pattern[start..];
    let end = rest.find(|c| !is_digit(c)).unwrap_or(rest.len());
    let (digits, suffix) = rest.split_at(end);
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    let zeros = |text: &str| text.bytes().filter(|b| *b == b'0').count();
    // More decimals than this have no information, and the formatter has a limit too.
    let max = fraction
        .bytes()
        .filter(|b| matches!(b, b'0' | b'#'))
        .count();
    let max = max.min(MAX_DECIMALS);
    let min = zeros(fraction).min(max);
    let value = if suffix.starts_with('%') {
        value * 100.0
    } else {
        value
    };
    // `#.##` shows 0.5 as `0.5` in the examples of the reference manual.
    let integers = zeros(whole).max(1);
    let number = decimal(value, min, max, integers, whole.contains(','));
    format!("{}{number}{suffix}", &pattern[..start])
}

/// Replaces the placeholders `{0}` and `{0,number,#.#}`.
///
/// The user manual, page "Strings", section "Formatting strings", has the rules: text between
/// single quotes is not a placeholder, and two single quotes give one.
fn format(text: &str, args: &Args) -> std::result::Result<String, Fault> {
    let mut result = String::new();
    let mut chars = text.chars().peekable();
    let mut is_quoted = false;
    while let Some(c) = chars.next() {
        match c {
            '\'' if chars.next_if_eq(&'\'').is_some() => result.push('\''),
            '\'' => is_quoted = !is_quoted,
            '{' if !is_quoted => {
                let mut placeholder = String::new();
                loop {
                    match chars.next() {
                        Some('}') => break,
                        Some(c) => placeholder.push(c),
                        None => {
                            let message = "the format string has a '{' with no '}'";
                            return Err(message.to_string().into());
                        }
                    }
                }
                result.push_str(&placeholder_text(&placeholder, args)?);
            }
            _ => result.push(c),
        }
        // Many placeholders for one long string could use all memory.
        if result.len() > MAX_TEXT {
            return Err(text_limit().into());
        }
    }
    Ok(result)
}

fn placeholder_text(placeholder: &str, args: &Args) -> std::result::Result<String, Fault> {
    let mut parts = placeholder.splitn(3, ',').map(str::trim);
    let index = parts.next().and_then(|index| index.parse::<usize>().ok());
    let value = index.and_then(|index| args.get(index.checked_add(1)?));
    let Some(value) = value else {
        return Err(format!("the format string has no value for '{{{placeholder}}}'").into());
    };
    let (kind, style) = (parts.next(), parts.next());
    if let Some(kind @ ("date" | "time")) = kind {
        return Err(Fault::unsupported(&format!("str.format with a {kind}")));
    }
    let number = match value {
        value if value.is_na() => return Ok(NA.to_string()),
        Value::Int(_) | Value::Float(_) => value.as_f64(),
        Value::Str(text) => return Ok(text.to_string()),
        Value::Bool(value) => return Ok(value.to_string()),
        _ => {
            return Err("str.format accepts numbers, bools, and strings"
                .to_string()
                .into());
        }
    };
    Ok(match style {
        None => decimal(number, 0, 3, 1, true),
        Some("integer") => decimal(number, 0, 0, 1, true),
        Some("currency") => {
            let sign = if number < 0.0 { "-" } else { "" };
            format!("{sign}${}", decimal(number.abs(), 2, 2, 1, true))
        }
        Some("percent") => format!("{}%", decimal(number * 100.0, 0, 0, 1, true)),
        Some(style) => pattern(number, style),
    })
}
