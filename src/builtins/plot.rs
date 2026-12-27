//! `indicator`, the plot functions, and their constants. `output.rs` has the map to the chart.

use super::{Action, Builtin, Kind, Param, Ret};
use crate::value::{Const, Ty};

/// The function that makes an output column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OutputFn {
    Plot,
    Candle,
    Bar,
    Shape,
    Char,
    Hline,
    Fill,
    Background,
    BarColor,
}

/// `display.pane`: the bit for the chart itself.
pub(crate) const DISPLAY_PANE: i64 = 1;

const fn output(name: &'static str, params: &'static [Param], ret: Ret, kind: OutputFn) -> Builtin {
    Builtin::new(name, params, ret, Action::Output(kind))
}

const DISPLAY: Kind = Kind::Member("display");

pub static FUNCTIONS: &[Builtin] = &[
    Builtin::new(
        "indicator",
        &[
            Param::new("title", Kind::Str),
            Param::optional("shorttitle", Kind::Str),
            Param::optional("overlay", Kind::Cond),
            Param::optional("format", Kind::Str),
            Param::optional("precision", Kind::Num),
            Param::optional("scale", Kind::Member("scale")),
            Param::optional("max_bars_back", Kind::Num),
            Param::optional("timeframe", Kind::Str),
            Param::optional("timeframe_gaps", Kind::Cond),
            Param::optional("explicit_plot_zorder", Kind::Cond),
            Param::optional("max_lines_count", Kind::Num),
            Param::optional("max_labels_count", Kind::Num),
            Param::optional("max_boxes_count", Kind::Num),
            Param::optional("calc_bars_count", Kind::Num),
            Param::optional("max_polylines_count", Kind::Num),
            Param::optional("dynamic_requests", Kind::Cond),
            Param::optional("behind_chart", Kind::Cond),
        ],
        Ret::Void,
        Action::Indicator,
    ),
    output(
        "plotcandle",
        &[
            Param::new("open", Kind::Num),
            Param::new("high", Kind::Num),
            Param::new("low", Kind::Num),
            Param::new("close", Kind::Num),
            Param::optional("title", Kind::Str),
            Param::optional("color", Kind::Color),
            Param::optional("wickcolor", Kind::Color),
            Param::optional("editable", Kind::Cond),
            Param::optional("show_last", Kind::Num),
            Param::optional("bordercolor", Kind::Color),
            Param::optional("display", DISPLAY),
            Param::optional("format", Kind::Str),
            Param::optional("precision", Kind::Num),
            Param::unsupported("force_overlay", Kind::Cond),
        ],
        Ret::Void,
        OutputFn::Candle,
    ),
    output(
        "plotbar",
        &[
            Param::new("open", Kind::Num),
            Param::new("high", Kind::Num),
            Param::new("low", Kind::Num),
            Param::new("close", Kind::Num),
            Param::optional("title", Kind::Str),
            Param::optional("color", Kind::Color),
            Param::optional("editable", Kind::Cond),
            Param::optional("show_last", Kind::Num),
            Param::optional("display", DISPLAY),
            Param::optional("format", Kind::Str),
            Param::optional("precision", Kind::Num),
            Param::unsupported("force_overlay", Kind::Cond),
        ],
        Ret::Void,
        OutputFn::Bar,
    ),
    output(
        "plot",
        &[
            Param::new("series", Kind::Num),
            Param::optional("title", Kind::Str),
            Param::optional("color", Kind::Color),
            Param::optional("linewidth", Kind::Num),
            Param::optional("style", Kind::Member("plot.style")),
            Param::optional("trackprice", Kind::Cond),
            Param::optional("histbase", Kind::Num),
            Param::optional("offset", Kind::Num),
            Param::optional("join", Kind::Cond),
            Param::optional("editable", Kind::Cond),
            Param::optional("show_last", Kind::Num),
            Param::optional("display", DISPLAY),
            Param::optional("format", Kind::Str),
            Param::optional("precision", Kind::Num),
            Param::unsupported("force_overlay", Kind::Cond),
            Param::optional("linestyle", Kind::Member("plot.linestyle")),
        ],
        Ret::Plot,
        OutputFn::Plot,
    ),
    output(
        "plotshape",
        &[
            Param::new("series", Kind::Any),
            Param::optional("title", Kind::Str),
            Param::optional("style", Kind::Member("shape")),
            Param::optional("location", Kind::Member("location")),
            Param::optional("color", Kind::Color),
            Param::optional("offset", Kind::Num),
            Param::optional("text", Kind::Str),
            Param::optional("textcolor", Kind::Color),
            Param::optional("editable", Kind::Cond),
            Param::optional("size", Kind::Member("size")),
            Param::optional("show_last", Kind::Num),
            Param::optional("display", DISPLAY),
            Param::optional("format", Kind::Str),
            Param::optional("precision", Kind::Num),
            Param::unsupported("force_overlay", Kind::Cond),
        ],
        Ret::Void,
        OutputFn::Shape,
    ),
    output(
        "plotchar",
        &[
            Param::new("series", Kind::Any),
            Param::optional("title", Kind::Str),
            Param::optional("char", Kind::Str),
            Param::optional("location", Kind::Member("location")),
            Param::optional("color", Kind::Color),
            Param::optional("offset", Kind::Num),
            Param::optional("text", Kind::Str),
            Param::optional("textcolor", Kind::Color),
            Param::optional("editable", Kind::Cond),
            Param::optional("size", Kind::Member("size")),
            Param::optional("show_last", Kind::Num),
            Param::optional("display", DISPLAY),
            Param::optional("format", Kind::Str),
            Param::optional("precision", Kind::Num),
            Param::unsupported("force_overlay", Kind::Cond),
        ],
        Ret::Void,
        OutputFn::Char,
    ),
    output(
        "hline",
        &[
            Param::new("price", Kind::Num),
            Param::optional("title", Kind::Str),
            Param::optional("color", Kind::Color),
            Param::optional("linestyle", Kind::Member("hline.style")),
            Param::optional("linewidth", Kind::Num),
            Param::optional("editable", Kind::Cond),
            Param::optional("display", DISPLAY),
        ],
        Ret::Hline,
        OutputFn::Hline,
    ),
    output(
        "fill",
        &[
            Param::new("plot1", Kind::Plot),
            Param::new("plot2", Kind::Plot),
            Param::optional("color", Kind::Color),
            Param::optional("title", Kind::Str),
            Param::optional("editable", Kind::Cond),
            Param::optional("show_last", Kind::Num),
            Param::optional("fillgaps", Kind::Cond),
            Param::optional("display", DISPLAY),
        ],
        Ret::Void,
        OutputFn::Fill,
    ),
    output(
        "fill",
        &[
            Param::new("hline1", Kind::Hline),
            Param::new("hline2", Kind::Hline),
            Param::optional("color", Kind::Color),
            Param::optional("title", Kind::Str),
            Param::optional("editable", Kind::Cond),
            Param::optional("fillgaps", Kind::Cond),
            Param::optional("display", DISPLAY),
        ],
        Ret::Void,
        OutputFn::Fill,
    ),
    Builtin::new(
        "fill",
        &[
            Param::new("plot1", Kind::Plot),
            Param::new("plot2", Kind::Plot),
            Param::new("top_value", Kind::Num),
            Param::new("bottom_value", Kind::Num),
            Param::new("top_color", Kind::Color),
            Param::new("bottom_color", Kind::Color),
            Param::optional("title", Kind::Str),
            Param::optional("display", DISPLAY),
            Param::optional("fillgaps", Kind::Cond),
            Param::optional("editable", Kind::Cond),
        ],
        Ret::Void,
        Action::Unsupported("fill with a gradient"),
    ),
    output("bgcolor", BAR_COLORS, Ret::Void, OutputFn::Background),
    output("barcolor", BAR_COLORS, Ret::Void, OutputFn::BarColor),
];

const BAR_COLORS: &[Param] = &[
    Param::new("color", Kind::Color),
    Param::optional("offset", Kind::Num),
    Param::optional("editable", Kind::Cond),
    Param::optional("show_last", Kind::Num),
    Param::optional("title", Kind::Str),
    Param::optional("display", DISPLAY),
    Param::unsupported("force_overlay", Kind::Cond),
];

/// The constants of each family. The value of a constant is its name.
const FAMILIES: &[(&str, &[&str])] = &[
    (
        "plot.style",
        &[
            "line",
            "linebr",
            "stepline",
            "stepline_diamond",
            "steplinebr",
            "histogram",
            "cross",
            "area",
            "areabr",
            "columns",
            "circles",
        ],
    ),
    (
        "position",
        &[
            "top_left",
            "top_center",
            "top_right",
            "middle_left",
            "middle_center",
            "middle_right",
            "bottom_left",
            "bottom_center",
            "bottom_right",
        ],
    ),
    (
        "text",
        &[
            "align_left",
            "align_center",
            "align_right",
            "align_top",
            "align_bottom",
        ],
    ),
    ("plot.linestyle", &["solid", "dashed", "dotted"]),
    ("hline.style", &["solid", "dashed", "dotted"]),
    (
        "shape",
        &[
            "xcross",
            "cross",
            "circle",
            "triangleup",
            "triangledown",
            "flag",
            "arrowup",
            "arrowdown",
            "square",
            "diamond",
            "labelup",
            "labeldown",
        ],
    ),
    (
        "location",
        &["abovebar", "belowbar", "top", "bottom", "absolute"],
    ),
    (
        "size",
        &["auto", "tiny", "small", "normal", "large", "huge"],
    ),
    ("scale", &["right", "left", "none"]),
    ("xloc", &["bar_index", "bar_time"]),
    ("yloc", &["price", "abovebar", "belowbar"]),
    ("extend", &["none", "left", "right", "both"]),
    ("order", &["ascending", "descending"]),
    (
        "line.style",
        &[
            "solid",
            "dotted",
            "dashed",
            "arrow_left",
            "arrow_right",
            "arrow_both",
        ],
    ),
    (
        "label.style",
        &[
            "none",
            "xcross",
            "cross",
            "triangleup",
            "triangledown",
            "flag",
            "circle",
            "arrowup",
            "arrowdown",
            "label_up",
            "label_down",
            "label_left",
            "label_right",
            "label_lower_left",
            "label_lower_right",
            "label_upper_left",
            "label_upper_right",
            "label_center",
            "square",
            "diamond",
            "text_outline",
        ],
    ),
    ("barmerge.gaps", &["on", "off"]),
    ("barmerge.lookahead", &["on", "off"]),
    ("alert.freq", &["all", "once_per_bar", "once_per_bar_close"]),
];

/// The first part of each family name, for example `hline` of `hline.style`.
pub fn constant_namespaces() -> impl Iterator<Item = &'static str> {
    let families = FAMILIES.iter().map(|(family, _)| *family);
    families.filter_map(|family| family.split('.').next())
}

pub fn constant(name: &str) -> Option<(Const, Ty)> {
    if let Some(place) = name.strip_prefix("display.") {
        // The places are bits, because a script can add them.
        let bits = match place {
            "none" => 0,
            "pane" => DISPLAY_PANE,
            "data_window" => 2,
            "price_scale" => 4,
            "status_line" => 8,
            "all" => 15,
            _ => return None,
        };
        return Some((Const::Int(bits), Ty::Member("display")));
    }
    FAMILIES.iter().find_map(|(family, members)| {
        // The name is `shape.flag`, but `plot.style_line`.
        let separator = if family.contains('.') { '_' } else { '.' };
        let member = name.strip_prefix(family)?.strip_prefix(separator)?;
        let is_known = members.contains(&member);
        is_known.then(|| (Const::Str(member.into()), Ty::Member(family)))
    })
}
