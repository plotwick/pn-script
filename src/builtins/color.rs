//! `color.*`.

use study_core::Color;

use super::{Builtin, Kind, Param, Ret};
use crate::value::{Const, Ty, Value};

/// The name, the value in version 5, and the value in version 6, if it is different.
///
/// The values come from the entries `color.*` of the reference manual of each version. The table on
/// the page "Colors" of the user manual has an older value for `color.blue`.
const NAMED: &[(&str, u32, Option<u32>)] = &[
    ("aqua", 0x00BCD4, None),
    ("black", 0x363A45, None),
    ("blue", 0x2962FF, None),
    ("fuchsia", 0xE040FB, None),
    ("gray", 0x787B86, None),
    ("green", 0x4CAF50, None),
    ("lime", 0x00E676, None),
    ("maroon", 0x880E4F, None),
    ("navy", 0x311B92, None),
    ("olive", 0x808000, None),
    ("orange", 0xFF9800, None),
    ("purple", 0x9C27B0, None),
    ("red", 0xFF5252, Some(0xF23645)),
    ("silver", 0xB2B5BE, None),
    ("teal", 0x00897B, Some(0x089981)),
    ("white", 0xFFFFFF, None),
    ("yellow", 0xFFEB3B, Some(0xFDD835)),
];

/// The color of a plot with no `color` argument.
pub const DEFAULT: Color = from_hex(0x2962FF);

/// The color of a horizontal line with no `color` argument.
pub const DEFAULT_LEVEL: Color = from_hex(0x787B86);

/// `na` as a color.
pub const TRANSPARENT: Color = Color {
    r: 0,
    g: 0,
    b: 0,
    a: 0,
};

const COLOR: &[Param] = &[Param::new("color", Kind::Color)];

pub static FUNCTIONS: &[Builtin] = &[
    Builtin::pure(
        "color.new",
        &[
            Param::new("color", Kind::Color),
            Param::new("transp", Kind::Num),
        ],
        Ret::Color,
        |_, args| {
            let color = args.value(0).as_color();
            Ok(color.map_or(Value::Na, |color| {
                Value::Color(Color {
                    a: alpha(args.num(1)),
                    ..color
                })
            }))
        },
    ),
    Builtin::pure(
        "color.rgb",
        &[
            Param::new("red", Kind::Num),
            Param::new("green", Kind::Num),
            Param::new("blue", Kind::Num),
            Param::optional("transp", Kind::Num),
        ],
        Ret::Color,
        |_, args| {
            let channels = [args.num(0), args.num(1), args.num(2)];
            if channels.iter().any(|channel| channel.is_nan()) {
                return Ok(Value::Na);
            }
            let [r, g, b] = channels.map(|channel| channel.round().clamp(0.0, 255.0) as u8);
            let a = alpha(args.num_or(3, 0.0));
            Ok(Value::Color(Color { r, g, b, a }))
        },
    ),
    Builtin::pure("color.r", COLOR, Ret::Float, |_, args| {
        Ok(channel(&args.value(0), |color| f64::from(color.r)))
    }),
    Builtin::pure("color.g", COLOR, Ret::Float, |_, args| {
        Ok(channel(&args.value(0), |color| f64::from(color.g)))
    }),
    Builtin::pure("color.b", COLOR, Ret::Float, |_, args| {
        Ok(channel(&args.value(0), |color| f64::from(color.b)))
    }),
    // The alpha has 256 steps, so the result is rounded to give the argument of `color.new` back.
    Builtin::pure("color.t", COLOR, Ret::Float, |_, args| {
        Ok(channel(&args.value(0), |color| {
            (100.0 - f64::from(color.a) / 255.0 * 100.0).round()
        }))
    }),
    Builtin::pure(
        "color.from_gradient",
        &[
            Param::new("value", Kind::Num),
            Param::new("bottom_value", Kind::Num),
            Param::new("top_value", Kind::Num),
            Param::new("bottom_color", Kind::Color),
            Param::new("top_color", Kind::Color),
        ],
        Ret::Color,
        |_, args| {
            let (value, bottom, top) = (args.num(0), args.num(1), args.num(2));
            if value.is_nan() || bottom.is_nan() || top.is_nan() {
                return Ok(Value::Na);
            }
            // A value outside the range gets the color at the nearest end.
            let part = if value <= bottom {
                0.0
            } else if value >= top {
                1.0
            } else {
                (value - bottom) / (top - bottom)
            };
            let color = |index: usize| args.value(index).as_color().unwrap_or(TRANSPARENT);
            let (from, to) = (color(3), color(4));
            let mix = |from: u8, to: u8| {
                let (from, to) = (f64::from(from), f64::from(to));
                // TradingView removes the fraction.
                (from + (to - from) * part) as u8
            };
            Ok(Value::Color(Color {
                r: mix(from.r, to.r),
                g: mix(from.g, to.g),
                b: mix(from.b, to.b),
                a: mix(from.a, to.a),
            }))
        },
    ),
];

pub fn constant(name: &str, version: u32) -> Option<(Const, Ty)> {
    let color = named(name.strip_prefix("color.")?, version)?;
    Some((Const::Color(color), Ty::Color))
}

/// Finds a color by its name, for example `red`.
pub fn named(name: &str, version: u32) -> Option<Color> {
    let mut named = NAMED.iter();
    let (_, v5, v6) = named.find(|(other, ..)| other.eq_ignore_ascii_case(name))?;
    let hex = if version >= 6 { v6.unwrap_or(*v5) } else { *v5 };
    Some(from_hex(hex))
}

const fn from_hex(hex: u32) -> Color {
    Color::rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// Changes a transparency from 0 to 100 into an alpha from 255 to 0.
fn alpha(transp: f64) -> u8 {
    // `na` gives no transparency.
    let transp = if transp.is_nan() { 0.0 } else { transp };
    ((100.0 - transp.clamp(0.0, 100.0)) / 100.0 * 255.0).round() as u8
}

fn channel(value: &Value, read: fn(Color) -> f64) -> Value {
    let color = value.as_color();
    color.map_or(Value::Na, |color| Value::num(read(color)))
}
