//! Runtime values, and the rules for arithmetic, comparisons, and conversions.

use std::rc::Rc;
use std::sync::Arc;

use study_core::Color;

use crate::ast::BinOp;
use crate::builtins::array::{ArrayRef, ElemType};

/// A value of a running script.
///
/// A `Float` is never NaN. The result of an operator can be infinite, for example `7 / 0`. As on
/// TradingView, such a value is `na` for each function, but `1 / (7 / 0)` is 0 and `7 / 0 > 5` is
/// true.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Value {
    Na,
    Int(i64),
    Float(f64),
    Bool(bool),
    /// A string, or the name of a constant such as `plot.style_line`.
    Str(Rc<str>),
    Color(Color),
    Tuple(Rc<[Value]>),
    /// The index of an output column that `plot` made.
    Plot(u32),
    /// The index of an output column that `hline` made.
    Hline(u32),
    /// Two variables can have the same array.
    Array(ArrayRef),
    /// The number of a line in the `ObjectStore`.
    Line(u32),
    Label(u32),
    Box(u32),
    Table(u32),
}

/// A value of a compiled script. It has no `Rc`, so that a script can go to a different thread.
/// All copies of a string share one text.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Const {
    Na,
    Int(i64),
    Float(f64),
    Bool(bool),
    Str(Arc<str>),
    Color(Color),
}

impl Const {
    pub fn value(&self) -> Value {
        match self {
            Self::Na => Value::Na,
            Self::Int(value) => Value::Int(*value),
            Self::Float(value) => Value::Float(*value),
            Self::Bool(value) => Value::Bool(*value),
            Self::Str(text) => Value::str(text),
            Self::Color(color) => Value::Color(*color),
        }
    }

    /// Tuples, plots, arrays, and objects have no constant.
    pub fn from_value(value: &Value) -> Option<Self> {
        Some(match value {
            Value::Na => Self::Na,
            Value::Int(value) => Self::Int(*value),
            Value::Float(value) => Self::Float(*value),
            Value::Bool(value) => Self::Bool(*value),
            Value::Str(text) => Self::Str((&**text).into()),
            Value::Color(color) => Self::Color(*color),
            Value::Tuple(_)
            | Value::Plot(_)
            | Value::Hline(_)
            | Value::Array(_)
            | Value::Line(_)
            | Value::Label(_)
            | Value::Box(_)
            | Value::Table(_) => return None,
        })
    }
}

/// The limit for the length of a string, in bytes. The value comes from the release notes of Pine
/// Script. Without a limit, a loop that doubles a string could use all memory.
pub(crate) const MAX_TEXT: usize = 40_960;

/// The error for a string that is too long.
pub(crate) fn text_limit() -> String {
    format!("a string has more than {MAX_TEXT} bytes")
}

impl Value {
    /// Makes a number. NaN and the infinities become `Na`.
    pub fn num(value: f64) -> Self {
        if value.is_finite() {
            Self::Float(value)
        } else {
            Self::Na
        }
    }

    /// The result of an operator or of a `math.*` function. Only NaN becomes `Na`.
    pub fn operator_result(value: f64) -> Self {
        if value.is_nan() {
            Self::Na
        } else {
            Self::Float(value)
        }
    }

    pub fn str(text: &str) -> Self {
        Self::Str(text.into())
    }

    pub fn is_too_long(&self) -> bool {
        matches!(self, Self::Str(text) if text.len() > MAX_TEXT)
    }

    /// The work for a function or an operator that reads or makes this value, in evaluated
    /// expressions. Only a long string is more work than the call itself.
    #[inline]
    pub fn text_work(&self) -> u64 {
        match self {
            Self::Str(text) => text.len() as u64 / 16,
            _ => 0,
        }
    }

    pub fn is_na(&self) -> bool {
        match self {
            Self::Na => true,
            Self::Float(value) => value.is_infinite(),
            _ => false,
        }
    }

    /// The type of the value. A constant of a family, for example `size.small`, is a string here.
    pub fn ty(&self) -> Ty {
        match self {
            Self::Na => Ty::Na,
            Self::Int(_) => Ty::Int,
            Self::Float(_) => Ty::Float,
            Self::Bool(_) => Ty::Bool,
            Self::Str(_) => Ty::Str,
            Self::Color(_) => Ty::Color,
            Self::Tuple(items) => Ty::Tuple(items.iter().map(Self::ty).collect()),
            Self::Plot(_) => Ty::Plot,
            Self::Hline(_) => Ty::Hline,
            Self::Array(array) => Ty::Array(array.borrow().elem()),
            Self::Line(_) => Ty::Line,
            Self::Label(_) => Ty::Label,
            Self::Box(_) => Ty::Box,
            Self::Table(_) => Ty::Table,
        }
    }

    /// The number, or NaN if the value is `na` or not a number. `true` is 1 and `false` is 0.
    pub fn as_f64(&self) -> f64 {
        let value = self.operand();
        if value.is_finite() { value } else { f64::NAN }
    }

    /// The same for an operator or a `math.*` function, which can calculate with an infinite value.
    pub fn operand(&self) -> f64 {
        match self {
            Self::Int(value) => *value as f64,
            Self::Float(value) => *value,
            Self::Bool(value) => f64::from(u8::from(*value)),
            _ => f64::NAN,
        }
    }

    /// The integer part of the number, or `None` if the value is not a number.
    pub fn as_int(&self) -> Option<i64> {
        match self {
            Self::Int(value) => Some(*value),
            Self::Float(value) if value.is_finite() => Some(*value as i64),
            _ => None,
        }
    }

    pub fn as_color(&self) -> Option<Color> {
        match self {
            Self::Color(color) => Some(*color),
            _ => None,
        }
    }

    /// The value as a condition. `Na` is false. A number is true if it is not 0, which only
    /// version 5 permits: the caller refuses a number in version 6. `None` is not a condition.
    pub fn as_condition(&self) -> Option<bool> {
        match self {
            Self::Na => Some(false),
            Self::Bool(value) => Some(*value),
            Self::Int(value) => Some(*value != 0),
            Self::Float(value) => Some(value.is_finite() && *value != 0.0),
            _ => None,
        }
    }
}

/// The type of an expression, as far as the check pass knows it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum Ty {
    /// The expression has an error that is already in the list, so no rule applies to it.
    Error,
    /// A parameter with no type, for example. The run then finds out if the value is correct.
    Unknown,
    /// `na` with no other type.
    Na,
    Void,
    Int,
    Float,
    Bool,
    Str,
    Color,
    /// A constant of a family, for example `plot.style`.
    Member(&'static str),
    Plot,
    Hline,
    Tuple(Vec<Ty>),
    Array(ElemType),
    Line,
    Label,
    Box,
    Table,
}

impl Ty {
    pub fn is_num(&self) -> bool {
        matches!(self, Self::Int | Self::Float)
    }

    /// True if no rule can be sure about this type.
    pub fn is_open(&self) -> bool {
        matches!(self, Self::Error | Self::Unknown | Self::Na)
    }

    /// The type of a structure that gives a value of `self` or of `other`.
    pub fn join(self, other: Self) -> Self {
        match (self, other) {
            (a, b) if a == b => a,
            (Self::Error, _) | (_, Self::Error) => Self::Error,
            (Self::Na, b) => b,
            (a, Self::Na) => a,
            (Self::Int, Self::Float) | (Self::Float, Self::Int) => Self::Float,
            (Self::Tuple(a), Self::Tuple(b)) if a.len() == b.len() => {
                Self::Tuple(a.into_iter().zip(b).map(|(a, b)| a.join(b)).collect())
            }
            _ => Self::Unknown,
        }
    }

    /// The name of the type in a message.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Error | Self::Unknown => "unknown",
            Self::Na => "na",
            Self::Void => "void",
            Self::Int => "int",
            Self::Float => "float",
            Self::Bool => "bool",
            Self::Str => "string",
            Self::Color => "color",
            Self::Member(_) => "constant",
            Self::Plot => "plot",
            Self::Hline => "hline",
            Self::Tuple(_) => "tuple",
            Self::Array(elem) => elem.array_name(),
            Self::Line => "line",
            Self::Label => "label",
            Self::Box => "box",
            Self::Table => "table",
        }
    }

    /// The name of the type with its article, for a message.
    pub fn with_article(&self) -> String {
        match self {
            Self::Na => "na".to_string(),
            Self::Void => "a call with no value".to_string(),
            Self::Unknown | Self::Error => "an unknown value".to_string(),
            Self::Int | Self::Hline | Self::Array(_) => format!("an {}", self.name()),
            other => format!("a {}", other.name()),
        }
    }
}

/// Two numbers are equal if their difference is not more than this.
///
/// The user manual, page "Type system", says that the operators round to nine decimals. But on
/// TradingView `0.0000000001 > 0` is false and `1.0000000001 > 1` is true, because the difference in
/// the second one is a little more than this value (2026-12-26).
const TOLERANCE: f64 = 1e-10;

/// Compares two numbers as the comparison operators do. NaN gives `None`, and so do two infinite
/// values with the same sign.
pub(crate) fn compare_numbers(a: f64, b: f64) -> Option<std::cmp::Ordering> {
    let difference = a - b;
    if difference.abs() <= TOLERANCE {
        Some(std::cmp::Ordering::Equal)
    } else {
        difference.partial_cmp(&0.0)
    }
}

/// The result of an arithmetic operator. `None` means that the operator does not accept the types.
pub(crate) fn arithmetic(op: BinOp, a: &Value, b: &Value) -> Option<Value> {
    use Value::{Float, Int, Na, Str};
    Some(match (a, b) {
        (Str(a), Str(b)) if op == BinOp::Add => Value::str(&format!("{a}{b}")),
        (Na, Na | Int(_) | Float(_)) | (Int(_) | Float(_), Na) => Na,
        (Na, Str(_)) | (Str(_), Na) if op == BinOp::Add => Na,
        (Int(a), Int(b)) => int_arithmetic(op, *a, *b)
            .unwrap_or_else(|| Value::operator_result(float_arithmetic(op, *a as f64, *b as f64))),
        (Int(_) | Float(_), Int(_) | Float(_)) => {
            Value::operator_result(float_arithmetic(op, a.operand(), b.operand()))
        }
        _ => return None,
    })
}

/// `None` means that the result is not an integer, or that it is too large.
fn int_arithmetic(op: BinOp, a: i64, b: i64) -> Option<Value> {
    let result = match op {
        BinOp::Add => a.checked_add(b),
        BinOp::Sub => a.checked_sub(b),
        BinOp::Mul => a.checked_mul(b),
        BinOp::Rem if b == 0 => return Some(Value::Na),
        BinOp::Rem => a.checked_rem(b),
        // A division of two series gives a fraction in version 5 and in version 6.
        _ => None,
    };
    result.map(Value::Int)
}

fn float_arithmetic(op: BinOp, a: f64, b: f64) -> f64 {
    match op {
        BinOp::Add => a + b,
        BinOp::Sub => a - b,
        BinOp::Mul => a * b,
        BinOp::Div => a / b,
        // The result has the sign of `a`. The user manual, page "Operators", says that the modulo
        // rounds the quotient down, but TradingView gives -3 for `-7 % 4` (2026-12-26).
        BinOp::Rem => a % b,
        _ => f64::NAN,
    }
}

/// The division of two `const int` values in version 5, which has no fraction.
pub(crate) fn const_int_division(a: i64, b: i64) -> Value {
    a.checked_div(b).map_or(Value::Na, Value::Int)
}

/// The result of a comparison. A comparison with `na` is always false, also `!=` (user manual,
/// page "Type system", section "na value"). `None` means that the types do not agree.
pub(crate) fn compare(op: BinOp, a: &Value, b: &Value) -> Option<bool> {
    use std::cmp::Ordering;
    if matches!(a, Value::Na) || matches!(b, Value::Na) {
        return Some(false);
    }
    let equality = |same: bool| match op {
        BinOp::Eq => Some(same),
        BinOp::Ne => Some(!same),
        _ => None,
    };
    let ordering = match (a, b) {
        (Value::Int(a), Value::Int(b)) => a.cmp(b),
        (Value::Int(_) | Value::Float(_), Value::Int(_) | Value::Float(_)) => {
            let is_equality = matches!(op, BinOp::Eq | BinOp::Ne);
            match compare_numbers(a.operand(), b.operand()) {
                // An infinite value has an order, but it is not equal or different.
                Some(ordering) if !(is_equality && (a.is_na() || b.is_na())) => ordering,
                _ => return Some(false),
            }
        }
        (Value::Bool(a), Value::Bool(b)) => return equality(a == b),
        (Value::Str(a), Value::Str(b)) => return equality(a == b),
        (Value::Color(a), Value::Color(b)) => return equality(a == b),
        // The operators `==` and `!=` accept each type (reference manual). An array and an object
        // are equal only to themselves.
        (Value::Array(a), Value::Array(b)) => return equality(Rc::ptr_eq(a, b)),
        (Value::Line(a), Value::Line(b))
        | (Value::Label(a), Value::Label(b))
        | (Value::Table(a), Value::Table(b))
        | (Value::Box(a), Value::Box(b)) => return equality(a == b),
        // Version 5 changes a number into a bool here.
        (Value::Bool(a), b @ (Value::Int(_) | Value::Float(_)))
        | (b @ (Value::Int(_) | Value::Float(_)), Value::Bool(a)) => {
            return equality(Some(*a) == b.as_condition());
        }
        _ => return None,
    };
    Some(match op {
        BinOp::Eq => ordering == Ordering::Equal,
        BinOp::Ne => ordering != Ordering::Equal,
        BinOp::Lt => ordering == Ordering::Less,
        BinOp::Le => ordering != Ordering::Greater,
        BinOp::Gt => ordering == Ordering::Greater,
        BinOp::Ge => ordering != Ordering::Less,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use Value::{Bool, Float, Int, Na};

    #[test]
    fn an_int_and_a_float_give_a_float() {
        assert_eq!(arithmetic(BinOp::Add, &Int(1), &Int(2)), Some(Int(3)));
        let sum = arithmetic(BinOp::Add, &Int(1), &Float(2.0));
        assert_eq!(sum, Some(Float(3.0)));
        // The product is more than `i64::MAX`.
        let product = arithmetic(BinOp::Mul, &Int(1 << 40), &Int(1 << 40));
        assert_eq!(product, Some(Float(2f64.powi(80))));
    }

    #[test]
    fn a_calculation_with_na_gives_na() {
        for op in [BinOp::Add, BinOp::Sub, BinOp::Mul, BinOp::Div, BinOp::Rem] {
            assert_eq!(arithmetic(op, &Na, &Int(2)), Some(Na));
            assert_eq!(arithmetic(op, &Float(2.0), &Na), Some(Na));
        }
        assert_eq!(arithmetic(BinOp::Div, &Int(0), &Int(0)), Some(Na));
        assert_eq!(arithmetic(BinOp::Rem, &Int(1), &Int(0)), Some(Na));
    }

    #[test]
    fn a_division_has_a_fraction_if_it_is_not_between_two_constants_of_version_5() {
        assert_eq!(arithmetic(BinOp::Div, &Int(5), &Int(2)), Some(Float(2.5)));
        assert_eq!(const_int_division(5, 2), Int(2));
        assert_eq!(const_int_division(-5, 2), Int(-2));
        assert_eq!(const_int_division(5, 0), Na);
    }

    #[test]
    fn a_remainder_has_the_sign_of_the_dividend() {
        // These values come from TradingView.
        for (a, b, rest) in [(7, 4, 3), (-7, 4, -3), (7, -4, 3), (-7, -4, -3)] {
            assert_eq!(arithmetic(BinOp::Rem, &Int(a), &Int(b)), Some(Int(rest)));
        }
        let rest = arithmetic(BinOp::Rem, &Float(-7.5), &Int(4));
        assert_eq!(rest, Some(Float(-3.5)));
        assert_eq!(arithmetic(BinOp::Rem, &Float(7.5), &Int(0)), Some(Na));
    }

    #[test]
    fn a_division_by_zero_is_na_but_an_operator_can_use_it() {
        // These values come from TradingView.
        let infinite = arithmetic(BinOp::Div, &Int(7), &Int(0)).unwrap();
        assert!(infinite.is_na() && infinite.as_f64().is_nan());
        assert_eq!(infinite.as_int(), None);
        let inverse = arithmetic(BinOp::Div, &Int(1), &infinite);
        assert_eq!(inverse, Some(Float(0.0)));
        assert_eq!(compare(BinOp::Gt, &infinite, &Int(5)), Some(true));
        assert_eq!(compare(BinOp::Le, &Int(5), &infinite), Some(true));
        assert_eq!(compare(BinOp::Ne, &infinite, &Int(5)), Some(false));
        assert_eq!(compare(BinOp::Ge, &infinite, &infinite), Some(false));
        assert_eq!(arithmetic(BinOp::Rem, &Int(5), &infinite), Some(Float(5.0)));
        assert_eq!(arithmetic(BinOp::Mul, &infinite, &Int(0)), Some(Na));
    }

    #[test]
    fn only_a_string_agrees_with_a_string() {
        let text = Value::str("a");
        let sum = arithmetic(BinOp::Add, &text, &Value::str("b"));
        assert_eq!(sum, Some(Value::str("ab")));
        assert_eq!(arithmetic(BinOp::Add, &text, &Int(1)), None);
        assert_eq!(arithmetic(BinOp::Sub, &text, &text), None);
        assert_eq!(arithmetic(BinOp::Add, &Bool(true), &Int(1)), None);
        assert_eq!(compare(BinOp::Lt, &text, &text), None);
        assert_eq!(compare(BinOp::Eq, &text, &text), Some(true));
    }

    #[test]
    fn a_comparison_with_na_is_false() {
        for op in [BinOp::Eq, BinOp::Ne, BinOp::Lt, BinOp::Ge] {
            assert_eq!(compare(op, &Na, &Int(1)), Some(false));
            assert_eq!(compare(op, &Na, &Na), Some(false));
        }
    }

    #[test]
    fn a_comparison_has_a_tolerance() {
        let sum = Float(0.1 + 0.2);
        assert_eq!(compare(BinOp::Eq, &sum, &Float(0.3)), Some(true));
        assert_eq!(compare(BinOp::Gt, &sum, &Float(0.3)), Some(false));
        let near = Float(1.00000001);
        assert_eq!(compare(BinOp::Eq, &near, &Int(1)), Some(false));
        // These values come from TradingView.
        for (a, b, is_more) in [
            (1.0 + 1e-10, 1.0, true),
            (1.0 + 1e-11, 1.0, false),
            (1e-10, 0.0, false),
            (1e-9, 0.0, true),
        ] {
            assert_eq!(
                compare(BinOp::Gt, &Float(a), &Float(b)),
                Some(is_more),
                "{a}"
            );
            assert_eq!(
                compare(BinOp::Eq, &Float(a), &Float(b)),
                Some(!is_more),
                "{a}"
            );
        }
        let large = compare(BinOp::Lt, &Float(1e300), &Float(1e301));
        assert_eq!(large, Some(true));
    }

    #[test]
    fn a_condition_can_be_na_or_a_number() {
        assert_eq!(Na.as_condition(), Some(false));
        assert_eq!(Int(2).as_condition(), Some(true));
        assert_eq!(Float(0.0).as_condition(), Some(false));
        assert_eq!(Value::str("x").as_condition(), None);
    }
}
