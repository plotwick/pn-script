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
            value => Value::num(value.as_f64().abs()),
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
        let sum: f64 = (0..args.values.len()).map(|index| args.num(index)).sum();
        Ok(Value::num(sum / args.values.len() as f64))
    })
    .variadic(),
    Builtin::pure("math.round", NUMBER, Ret::Int, |_, args| {
        Ok(to_int(round_half_up(args.num(0))))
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
            Ok(Value::num(round_half_up(args.num(0) * scale) / scale))
        },
    ),
    Builtin::pure("math.floor", NUMBER, Ret::Int, |_, args| {
        Ok(to_int(args.num(0).floor()))
    }),
    Builtin::pure("math.ceil", NUMBER, Ret::Int, |_, args| {
        Ok(to_int(args.num(0).ceil()))
    }),
    Builtin::series("math.round_to_mintick", NUMBER, Ret::Float, |cx, args| {
        Ok(Value::num(round_to_tick(args.num(0), cx.env.tick_size())))
    }),
    Builtin::pure("math.sign", NUMBER, Ret::Float, |_, args| {
        let value = args.num(0);
        Ok(Value::num(if value == 0.0 { 0.0 } else { value.signum() }))
    }),
    Builtin::pure("math.sqrt", NUMBER, Ret::Float, |_, args| {
        Ok(Value::num(args.num(0).sqrt()))
    }),
    Builtin::pure("math.exp", NUMBER, Ret::Float, |_, args| {
        Ok(Value::num(args.num(0).exp()))
    }),
    Builtin::pure("math.log", NUMBER, Ret::Float, |_, args| {
        Ok(Value::num(args.num(0).ln()))
    }),
    Builtin::pure("math.log10", NUMBER, Ret::Float, |_, args| {
        Ok(Value::num(args.num(0).log10()))
    }),
    Builtin::pure(
        "math.pow",
        &[
            Param::new("base", Kind::Num),
            Param::new("exponent", Kind::Num),
        ],
        Ret::Float,
        |_, args| {
            let (base, exponent) = (args.num(0), args.num(1));
            // `powf` gives 1 for some calculations with NaN.
            let is_na = base.is_nan() || exponent.is_nan();
            Ok(if is_na {
                Value::Na
            } else {
                Value::num(base.powf(exponent))
            })
        },
    ),
    Builtin::pure("math.sin", ANGLE, Ret::Float, |_, args| {
        Ok(Value::num(args.num(0).sin()))
    }),
    Builtin::pure("math.cos", ANGLE, Ret::Float, |_, args| {
        Ok(Value::num(args.num(0).cos()))
    }),
    Builtin::pure("math.tan", ANGLE, Ret::Float, |_, args| {
        Ok(Value::num(args.num(0).tan()))
    }),
    Builtin::pure("math.asin", ANGLE, Ret::Float, |_, args| {
        Ok(Value::num(args.num(0).asin()))
    }),
    Builtin::pure("math.acos", ANGLE, Ret::Float, |_, args| {
        Ok(Value::num(args.num(0).acos()))
    }),
    Builtin::pure("math.atan", ANGLE, Ret::Float, |_, args| {
        Ok(Value::num(args.num(0).atan()))
    }),
    Builtin::pure(
        "math.todegrees",
        &[Param::new("radians", Kind::Num)],
        Ret::Float,
        |_, args| Ok(Value::num(args.num(0).to_degrees())),
    ),
    Builtin::pure(
        "math.toradians",
        &[Param::new("degrees", Kind::Num)],
        Ret::Float,
        |_, args| Ok(Value::num(args.num(0).to_radians())),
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
            Ok(Value::num(sum(cx, args.num(0), length)))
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
        if value.is_na() {
            return Ok(Value::Na);
        }
        if is_better(value.as_f64(), best.as_f64()) {
            best = value;
        }
    }
    Ok(best)
}

/// Rounds to an integer, and a tie goes up.
fn round_half_up(value: f64) -> f64 {
    let floor = value.floor();
    // `(value + 0.5).floor()` is wrong for the largest value below 0.5.
    if value - floor >= 0.5 {
        floor + 1.0
    } else {
        floor
    }
}

/// Rounds to a price step, and a tie goes up.
pub(super) fn round_to_tick(value: f64, tick: f64) -> f64 {
    // The quotient of 1.15 and 0.01 is a little less than 115. Nine decimals remove this error.
    let steps = round_half_up((value / tick * 1e9).round() / 1e9);
    // 1 / 0.01 is exactly 100, and a division by 100 gives the number that is nearest to the price.
    let per_unit = (1.0 / tick).round();
    if (per_unit * tick - 1.0).abs() < 1e-12 {
        steps / per_unit
    } else {
        steps * tick
    }
}

fn to_int(value: f64) -> Value {
    if value.is_nan() {
        Value::Na
    } else {
        Value::Int(value as i64)
    }
}
