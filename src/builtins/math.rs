//! `math.*`.

use std::f64::consts;

use super::{Args, Builtin, Cx, Fault, Kind, Param, Ret};
use crate::value::{Const, Ty, Value};

type Result = std::result::Result<Value, Fault>;

const NUMBER: &[Param] = &[Param::new("number", Kind::Num)];
const ANGLE: &[Param] = &[Param::new("angle", Kind::Num)];
const NUMBERS: &[Param] = &[
    Param::new("number0", Kind::Num),
    Param::new("number1", Kind::Num),
];

pub static FUNCTIONS: &[Builtin] = &[
    Builtin::pure("math.abs", NUMBER, Ret::Num, |_, args| {
        Ok(match args.value(0) {
            Value::Int(value) => Value::Int(value.saturating_abs()),
            value => Value::operator_result(value.operand().abs()),
        })
    }),
    Builtin::pure("math.max", NUMBERS, Ret::Num, |_, args| {
        extreme(args, |a, b| a > b)
    })
    .variadic(),
    Builtin::pure("math.min", NUMBERS, Ret::Num, |_, args| {
        extreme(args, |a, b| a < b)
    })
    .variadic(),
    Builtin::pure("math.avg", NUMBERS, Ret::Float, |_, args| {
        let sum: f64 = (0..args.values.len())
            .map(|index| args.operand(index))
            .sum();
        Ok(Value::operator_result(sum / args.values.len() as f64))
    })
    .variadic(),
    Builtin::pure("math.round", NUMBER, Ret::Int, |_, args| {
        // A tie goes away from 0: TradingView gives -3 for -2.5.
        Ok(to_int(args.operand(0).round()))
    }),
    Builtin::pure(
        "math.round",
        &[
            Param::new("number", Kind::Num),
            Param::new("precision", Kind::Num),
        ],
        Ret::Float,
        |_, args| {
            let decimals = args.count(1, "precision", 0)?.min(16) as i32;
            let scale = 10f64.powi(decimals);
            Ok(Value::operator_result(
                (args.operand(0) * scale).round() / scale,
            ))
        },
    ),
    Builtin::pure("math.floor", NUMBER, Ret::Int, |_, args| {
        Ok(to_int(args.operand(0).floor()))
    }),
    Builtin::pure("math.ceil", NUMBER, Ret::Int, |_, args| {
        Ok(to_int(args.operand(0).ceil()))
    }),
    Builtin::series("math.round_to_mintick", NUMBER, Ret::Float, |cx, args| {
        Ok(Value::operator_result(round_to_tick(
            args.num(0),
            cx.env.tick_size(),
        )))
    }),
    Builtin::pure("math.sign", NUMBER, Ret::Float, |_, args| {
        let value = args.operand(0);
        Ok(Value::operator_result(if value == 0.0 {
            0.0
        } else {
            value.signum()
        }))
    }),
    Builtin::pure("math.sqrt", NUMBER, Ret::Float, |_, args| {
        Ok(Value::operator_result(args.operand(0).sqrt()))
    }),
    Builtin::pure("math.exp", NUMBER, Ret::Float, |_, args| {
        Ok(Value::operator_result(args.operand(0).exp()))
    }),
    Builtin::pure("math.log", NUMBER, Ret::Float, |_, args| {
        Ok(Value::operator_result(args.operand(0).ln()))
    }),
    Builtin::pure("math.log10", NUMBER, Ret::Float, |_, args| {
        Ok(Value::operator_result(args.operand(0).log10()))
    }),
    Builtin::pure(
        "math.pow",
        &[
            Param::new("base", Kind::Num),
            Param::new("exponent", Kind::Num),
        ],
        Ret::Float,
        |_, args| {
            let (base, exponent) = (args.operand(0), args.operand(1));
            // `powf` gives 1 for some calculations with NaN.
            let is_na = base.is_nan() || exponent.is_nan();
            Ok(if is_na {
                Value::Na
            } else {
                Value::operator_result(base.powf(exponent))
            })
        },
    ),
    Builtin::pure("math.sin", ANGLE, Ret::Float, |_, args| {
        Ok(Value::operator_result(args.operand(0).sin()))
    }),
    Builtin::pure("math.cos", ANGLE, Ret::Float, |_, args| {
        Ok(Value::operator_result(args.operand(0).cos()))
    }),
    Builtin::pure("math.tan", ANGLE, Ret::Float, |_, args| {
        Ok(Value::operator_result(args.operand(0).tan()))
    }),
    Builtin::pure("math.asin", ANGLE, Ret::Float, |_, args| {
        Ok(Value::operator_result(args.operand(0).asin()))
    }),
    Builtin::pure("math.acos", ANGLE, Ret::Float, |_, args| {
        Ok(Value::operator_result(args.operand(0).acos()))
    }),
    Builtin::pure("math.atan", ANGLE, Ret::Float, |_, args| {
        Ok(Value::operator_result(args.operand(0).atan()))
    }),
    Builtin::pure(
        "math.todegrees",
        &[Param::new("radians", Kind::Num)],
        Ret::Float,
        |_, args| Ok(Value::operator_result(args.operand(0).to_degrees())),
    ),
    Builtin::pure(
        "math.toradians",
        &[Param::new("degrees", Kind::Num)],
        Ret::Float,
        |_, args| Ok(Value::operator_result(args.operand(0).to_radians())),
    ),
    Builtin::series(
        "math.sum",
        &[
            Param::new("source", Kind::Num),
            Param::new("length", Kind::Num),
        ],
        Ret::Float,
        |cx, args| {
            let length = args.length(1)?;
            Ok(Value::operator_result(sum(cx, args.num(0), length)))
        },
    ),
];

pub fn constant(name: &str) -> Option<(Const, Ty)> {
    let value = match name {
        "math.pi" => consts::PI,
        "math.e" => consts::E,
        "math.phi" => consts::GOLDEN_RATIO,
        "math.rphi" => consts::GOLDEN_RATIO - 1.0,
        _ => return None,
    };
    Some((Const::Float(value), Ty::Float))
}

/// The sum of the last `length` values that are not `na`, or NaN if there are not so many.
pub(super) fn sum(cx: &mut Cx, value: f64, length: usize) -> f64 {
    let track = cx.track_valid(value);
    let window = cx.window(track, length);
    window.map_or(f64::NAN, |window| window.iter().map(|(_, v)| v).sum())
}

/// The largest or the smallest argument. One `na` argument gives `na`.
fn extreme(args: &Args, is_better: fn(f64, f64) -> bool) -> Result {
    let mut best = args.value(0);
    for index in 0..args.values.len() {
        let value = args.value(index);
        if matches!(value, Value::Na) {
            return Ok(value);
        }
        if is_better(value.operand(), best.operand()) {
            best = value;
        }
    }
    Ok(best)
}

/// Rounds to a price step.
pub(super) fn round_to_tick(value: f64, tick: f64) -> f64 {
    // The quotient of 1.15 and 0.01 is a little less than 115. Nine decimals remove this error.
    let steps = ((value / tick * 1e9).round() / 1e9).round();
    // 1 / 0.01 is exactly 100, and a division by 100 gives the number that is nearest to the price.
    let per_unit = (1.0 / tick).round();
    if (per_unit * tick - 1.0).abs() < 1e-12 {
        steps / per_unit
    } else {
        steps * tick
    }
}

fn to_int(value: f64) -> Value {
    if value.is_finite() {
        Value::Int(value as i64)
    } else {
        Value::Na
    }
}
