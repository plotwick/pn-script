//! `line.*`, `label.*`, and `box.*`.
//!
//! The rules come from the user manual, pages "Lines and boxes" and "Text and shapes", and from the
//! entries of the reference manual. A setter or a `delete` with a deleted object or with `na` does
//! nothing, and a getter then gives `na`.

use std::rc::Rc;

use barscope_core::{Color, Extend, YLoc};

use super::array::ElemType;
use super::color::{DEFAULT, TRANSPARENT, named};
use super::{Action, Args, Builtin, Fault, Kind, Param, Ret};
use crate::objects::{BoxObj, LabelObj, LineObj, ObjectStore};
use crate::output::{curve, font_size, label_style};
use crate::value::Value;

const LINE: Param = Param::new("id", Kind::Elem(ElemType::Line));
const LABEL: Param = Param::new("id", Kind::Elem(ElemType::Label));
const BOX: Param = Param::new("id", Kind::Elem(ElemType::Box));

const LINE_STYLE: Kind = Kind::Member("line.style");
const LABEL_STYLE: Kind = Kind::Member("label.style");
const XLOC: Kind = Kind::Member("xloc");
const YLOC: Kind = Kind::Member("yloc");
const EXTEND: Kind = Kind::Member("extend");

const fn num(name: &'static str) -> Param {
    Param::new(name, Kind::Num)
}

/// The number of the object in the first argument. `None` means `na`.
fn id(args: &Args, kind: ElemType) -> Result<Option<u32>, Fault> {
    match (args.get(0), kind) {
        (None | Some(Value::Na), _) => Ok(None),
        (Some(Value::Line(id)), ElemType::Line)
        | (Some(Value::Label(id)), ElemType::Label)
        | (Some(Value::Box(id)), ElemType::Box) => Ok(Some(*id)),
        (Some(other), _) => {
            let (expected, found) = (kind.ty().with_article(), other.ty().with_article());
            let name = args.name;
            Err(format!("{name} needs {expected}, but this value is {found}").into())
        }
    }
}

type Found<'a, T> = Result<Option<&'a mut T>, Fault>;

fn line<'a>(store: &'a mut ObjectStore, args: &Args) -> Found<'a, LineObj> {
    Ok(id(args, ElemType::Line)?.and_then(|id| store.lines.get_mut(id)))
}

fn label<'a>(store: &'a mut ObjectStore, args: &Args) -> Found<'a, LabelObj> {
    Ok(id(args, ElemType::Label)?.and_then(|id| store.labels.get_mut(id)))
}

fn a_box<'a>(store: &'a mut ObjectStore, args: &Args) -> Found<'a, BoxObj> {
    Ok(id(args, ElemType::Box)?.and_then(|id| store.boxes.get_mut(id)))
}

/// A bar index or a time.
fn x(args: &Args, index: usize) -> Option<i64> {
    args.get(index).and_then(Value::as_int)
}

fn x_value(x: Option<i64>) -> Value {
    x.map_or(Value::Na, Value::Int)
}

fn text(args: &Args, index: usize) -> Rc<str> {
    args.text(index).unwrap_or_default()
}

/// A color argument. `na` does not show, and the default is only for an argument that is not there.
fn color(args: &Args, index: usize, default: Color) -> Color {
    args.get(index)
        .map_or(default, |color| color.as_color().unwrap_or(TRANSPARENT))
}

fn is_time(args: &Args, index: usize) -> bool {
    args.text(index).as_deref() == Some("bar_time")
}

fn extend(args: &Args, index: usize) -> Extend {
    match args.text(index).as_deref() {
        Some("left") => Extend::Left,
        Some("right") => Extend::Right,
        Some("both") => Extend::Both,
        _ => Extend::None,
    }
}

fn yloc(args: &Args, index: usize) -> YLoc {
    match args.text(index).as_deref() {
        Some("abovebar") => YLoc::AboveBar,
        Some("belowbar") => YLoc::BelowBar,
        _ => YLoc::Price,
    }
}

/// A width in pixels. Only a border can have a width of 0.
fn width(args: &Args, index: usize, min: i64) -> u8 {
    x(args, index).unwrap_or(1).clamp(min, 255) as u8
}

/// The price of a line at a bar index. The line has no ends here (reference manual, entry
/// `line.get_price`).
fn price(line: &LineObj, x: Option<i64>) -> Result<Value, Fault> {
    if line.is_time {
        let message = "line.get_price does not accept a line with xloc.bar_time";
        return Err(message.to_string().into());
    }
    let (Some(x), Some(x1), Some(x2)) = (x, line.x1, line.x2) else {
        return Ok(Value::Na);
    };
    // A vertical line gives a division by zero, and thus `na`.
    let part = (x as f64 - x1 as f64) / (x2 as f64 - x1 as f64);
    Ok(Value::num(line.y1 + (line.y2 - line.y1) * part))
}

/// A function that changes an object. `$find` gets the object from the store.
macro_rules! set {
    ($name:literal, $id:expr, $find:ident, [$($param:expr),+], |$object:ident, $args:ident| $body:expr) => {
        Builtin::new(
            $name,
            &[$id, $($param),+],
            Ret::Void,
            Action::Object(|store, _, $args| {
                if let Some($object) = $find(store, $args)? {
                    $body;
                }
                Ok(Value::Na)
            }),
        )
    };
}

/// A function that reads one property of an object.
macro_rules! get {
    ($name:literal, $id:expr, $find:ident, $ret:expr, |$object:ident| $body:expr) => {
        Builtin::new(
            $name,
            &[$id],
            $ret,
            Action::Object(|store, _, args| {
                Ok(match $find(store, args)? {
                    Some($object) => $body,
                    None => Value::Na,
                })
            }),
        )
    };
}

/// The functions `delete` and `copy` of one kind of object.
macro_rules! delete {
    ($name:literal, $id:expr, $records:ident, $kind:expr) => {
        Builtin::new(
            $name,
            &[$id],
            Ret::Void,
            Action::Object(|store, _, args| {
                if let Some(id) = id(args, $kind)? {
                    store.$records.delete(id);
                }
                Ok(Value::Na)
            }),
        )
    };
}

macro_rules! copy {
    ($name:literal, $id:expr, $records:ident, $kind:expr, $value:expr) => {
        Builtin::new(
            $name,
            &[$id],
            Ret::First,
            Action::Object(|store, _, args| {
                let copy = id(args, $kind)?.and_then(|id| store.$records.copy(id));
                Ok(copy.map_or(Value::Na, $value))
            }),
        )
    };
}

pub static FUNCTIONS: &[Builtin] = &[
    Builtin::new(
        "line.new",
        &[
            num("x1"),
            num("y1"),
            num("x2"),
            num("y2"),
            Param::optional("xloc", XLOC),
            Param::optional("extend", EXTEND),
            Param::optional("color", Kind::Color),
            Param::optional("style", LINE_STYLE),
            Param::optional("width", Kind::Num),
            Param::unsupported("force_overlay", Kind::Cond),
        ],
        Ret::Line,
        Action::Object(|store, _, args| {
            Ok(Value::Line(store.lines.add(LineObj {
                x1: x(args, 0),
                y1: args.num(1),
                x2: x(args, 2),
                y2: args.num(3),
                is_time: is_time(args, 4),
                extend: extend(args, 5),
                color: color(args, 6, DEFAULT),
                curve: curve(&text(args, 7)),
                width: width(args, 8, 1),
            })))
        }),
    ),
    set!("line.set_x1", LINE, line, [num("x")], |line, args| {
        line.x1 = x(args, 1)
    }),
    set!("line.set_y1", LINE, line, [num("y")], |line, args| {
        line.y1 = args.num(1)
    }),
    set!("line.set_x2", LINE, line, [num("x")], |line, args| {
        line.x2 = x(args, 1)
    }),
    set!("line.set_y2", LINE, line, [num("y")], |line, args| {
        line.y2 = args.num(1)
    }),
    set!(
        "line.set_xy1",
        LINE,
        line,
        [num("x"), num("y")],
        |line, args| (line.x1, line.y1) = (x(args, 1), args.num(2))
    ),
    set!(
        "line.set_xy2",
        LINE,
        line,
        [num("x"), num("y")],
        |line, args| (line.x2, line.y2) = (x(args, 1), args.num(2))
    ),
    set!(
        "line.set_xloc",
        LINE,
        line,
        [num("x1"), num("x2"), Param::new("xloc", XLOC)],
        |line, args| {
            (line.x1, line.x2) = (x(args, 1), x(args, 2));
            line.is_time = is_time(args, 3);
        }
    ),
    set!(
        "line.set_extend",
        LINE,
        line,
        [Param::new("extend", EXTEND)],
        |line, args| line.extend = extend(args, 1)
    ),
    set!(
        "line.set_color",
        LINE,
        line,
        [Param::new("color", Kind::Color)],
        |line, args| line.color = color(args, 1, TRANSPARENT)
    ),
    set!(
        "line.set_style",
        LINE,
        line,
        [Param::new("style", LINE_STYLE)],
        |line, args| line.curve = curve(&text(args, 1))
    ),
    set!(
        "line.set_width",
        LINE,
        line,
        [num("width")],
        |line, args| { line.width = width(args, 1, 1) }
    ),
    get!("line.get_x1", LINE, line, Ret::Int, |line| x_value(line.x1)),
    get!("line.get_y1", LINE, line, Ret::Float, |line| Value::num(
        line.y1
    )),
    get!("line.get_x2", LINE, line, Ret::Int, |line| x_value(line.x2)),
    get!("line.get_y2", LINE, line, Ret::Float, |line| Value::num(
        line.y2
    )),
    Builtin::new(
        "line.get_price",
        &[LINE, num("x")],
        Ret::Float,
        Action::Object(|store, _, args| match line(store, args)? {
            Some(line) => price(line, x(args, 1)),
            None => Ok(Value::Na),
        }),
    ),
    delete!("line.delete", LINE, lines, ElemType::Line),
    copy!("line.copy", LINE, lines, ElemType::Line, Value::Line),
    Builtin::new(
        "label.new",
        &[
            num("x"),
            num("y"),
            Param::optional("text", Kind::Str),
            Param::optional("xloc", XLOC),
            Param::optional("yloc", YLOC),
            Param::optional("color", Kind::Color),
            Param::optional("style", LABEL_STYLE),
            Param::optional("textcolor", Kind::Color),
            Param::optional("size", Kind::Size),
            Param::unsupported("textalign", Kind::Any),
            Param::unsupported("tooltip", Kind::Str),
            Param::unsupported("text_font_family", Kind::Any),
            Param::unsupported("force_overlay", Kind::Cond),
            Param::unsupported("text_formatting", Kind::Any),
        ],
        Ret::Label,
        Action::Object(|store, cx, args| {
            // Migration guide to version 6, section "Color changes".
            let version = cx.env.version();
            let name = if version >= 6 { "white" } else { "black" };
            let text_color = named(name, version).unwrap_or(DEFAULT);
            Ok(Value::Label(store.labels.add(LabelObj {
                x: x(args, 0),
                y: args.num(1),
                text: text(args, 2),
                is_time: is_time(args, 3),
                yloc: yloc(args, 4),
                color: color(args, 5, DEFAULT),
                style: label_style(&text(args, 6)),
                text_color: color(args, 7, text_color),
                size: font_size(&args.value(8)),
            })))
        }),
    ),
    set!("label.set_x", LABEL, label, [num("x")], |label, args| {
        label.x = x(args, 1)
    }),
    set!("label.set_y", LABEL, label, [num("y")], |label, args| {
        label.y = args.num(1)
    }),
    set!(
        "label.set_xy",
        LABEL,
        label,
        [num("x"), num("y")],
        |label, args| (label.x, label.y) = (x(args, 1), args.num(2))
    ),
    set!(
        "label.set_xloc",
        LABEL,
        label,
        [num("x"), Param::new("xloc", XLOC)],
        |label, args| (label.x, label.is_time) = (x(args, 1), is_time(args, 2))
    ),
    set!(
        "label.set_yloc",
        LABEL,
        label,
        [Param::new("yloc", YLOC)],
        |label, args| label.yloc = yloc(args, 1)
    ),
    set!(
        "label.set_text",
        LABEL,
        label,
        [Param::new("text", Kind::Str)],
        |label, args| label.text = text(args, 1)
    ),
    set!(
        "label.set_color",
        LABEL,
        label,
        [Param::new("color", Kind::Color)],
        |label, args| label.color = color(args, 1, TRANSPARENT)
    ),
    set!(
        "label.set_style",
        LABEL,
        label,
        [Param::new("style", LABEL_STYLE)],
        |label, args| label.style = label_style(&text(args, 1))
    ),
    set!(
        "label.set_textcolor",
        LABEL,
        label,
        [Param::new("textcolor", Kind::Color)],
        |label, args| label.text_color = color(args, 1, TRANSPARENT)
    ),
    set!(
        "label.set_size",
        LABEL,
        label,
        [Param::new("size", Kind::Size)],
        |label, args| label.size = font_size(&args.value(1))
    ),
    get!("label.get_x", LABEL, label, Ret::Int, |label| x_value(
        label.x
    )),
    get!("label.get_y", LABEL, label, Ret::Float, |label| Value::num(
        label.y
    )),
    get!("label.get_text", LABEL, label, Ret::Str, |label| {
        Value::Str(Rc::clone(&label.text))
    }),
    delete!("label.delete", LABEL, labels, ElemType::Label),
    copy!("label.copy", LABEL, labels, ElemType::Label, Value::Label),
    Builtin::new(
        "box.new",
        &[
            num("left"),
            num("top"),
            num("right"),
            num("bottom"),
            Param::optional("border_color", Kind::Color),
            Param::optional("border_width", Kind::Num),
            Param::optional("border_style", LINE_STYLE),
            Param::optional("extend", EXTEND),
            Param::optional("xloc", XLOC),
            Param::optional("bgcolor", Kind::Color),
            Param::optional("text", Kind::Str),
            // All box texts have one size.
            Param::optional("text_size", Kind::Size),
            Param::optional("text_color", Kind::Color),
            Param::unsupported("text_halign", Kind::Any),
            Param::unsupported("text_valign", Kind::Any),
            Param::unsupported("text_wrap", Kind::Any),
            Param::unsupported("text_font_family", Kind::Any),
            Param::unsupported("force_overlay", Kind::Cond),
            Param::unsupported("text_formatting", Kind::Any),
        ],
        Ret::Box,
        Action::Object(|store, cx, args| {
            let text_color = named("black", cx.env.version()).unwrap_or(DEFAULT);
            Ok(Value::Box(store.boxes.add(BoxObj {
                left: x(args, 0),
                top: args.num(1),
                right: x(args, 2),
                bottom: args.num(3),
                border_color: color(args, 4, DEFAULT),
                border_width: width(args, 5, 0),
                border_curve: curve(&text(args, 6)),
                extend: extend(args, 7),
                is_time: is_time(args, 8),
                bg_color: color(args, 9, DEFAULT),
                text: text(args, 10),
                text_color: color(args, 12, text_color),
            })))
        }),
    ),
    set!("box.set_left", BOX, a_box, [num("left")], |a_box, args| {
        a_box.left = x(args, 1)
    }),
    set!("box.set_top", BOX, a_box, [num("top")], |a_box, args| {
        a_box.top = args.num(1)
    }),
    set!(
        "box.set_right",
        BOX,
        a_box,
        [num("right")],
        |a_box, args| a_box.right = x(args, 1)
    ),
    set!(
        "box.set_bottom",
        BOX,
        a_box,
        [num("bottom")],
        |a_box, args| a_box.bottom = args.num(1)
    ),
    set!(
        "box.set_lefttop",
        BOX,
        a_box,
        [num("left"), num("top")],
        |a_box, args| (a_box.left, a_box.top) = (x(args, 1), args.num(2))
    ),
    set!(
        "box.set_rightbottom",
        BOX,
        a_box,
        [num("right"), num("bottom")],
        |a_box, args| (a_box.right, a_box.bottom) = (x(args, 1), args.num(2))
    ),
    set!(
        "box.set_border_color",
        BOX,
        a_box,
        [Param::new("color", Kind::Color)],
        |a_box, args| a_box.border_color = color(args, 1, TRANSPARENT)
    ),
    set!(
        "box.set_border_width",
        BOX,
        a_box,
        [num("width")],
        |a_box, args| a_box.border_width = width(args, 1, 0)
    ),
    set!(
        "box.set_border_style",
        BOX,
        a_box,
        [Param::new("style", LINE_STYLE)],
        |a_box, args| a_box.border_curve = curve(&text(args, 1))
    ),
    set!(
        "box.set_extend",
        BOX,
        a_box,
        [Param::new("extend", EXTEND)],
        |a_box, args| a_box.extend = extend(args, 1)
    ),
    set!(
        "box.set_bgcolor",
        BOX,
        a_box,
        [Param::new("color", Kind::Color)],
        |a_box, args| a_box.bg_color = color(args, 1, TRANSPARENT)
    ),
    set!(
        "box.set_text",
        BOX,
        a_box,
        [Param::new("text", Kind::Str)],
        |a_box, args| a_box.text = text(args, 1)
    ),
    set!(
        "box.set_text_color",
        BOX,
        a_box,
        [Param::new("text_color", Kind::Color)],
        |a_box, args| a_box.text_color = color(args, 1, TRANSPARENT)
    ),
    get!("box.get_left", BOX, a_box, Ret::Int, |a_box| x_value(
        a_box.left
    )),
    get!("box.get_top", BOX, a_box, Ret::Float, |a_box| Value::num(
        a_box.top
    )),
    get!("box.get_right", BOX, a_box, Ret::Int, |a_box| x_value(
        a_box.right
    )),
    get!(
        "box.get_bottom",
        BOX,
        a_box,
        Ret::Float,
        |a_box| Value::num(a_box.bottom)
    ),
    delete!("box.delete", BOX, boxes, ElemType::Box),
    copy!("box.copy", BOX, boxes, ElemType::Box, Value::Box),
];
