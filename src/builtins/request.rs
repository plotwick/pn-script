//! `request.security`. The other functions of the namespace need data that this crate does not have.

use super::{Action, Builtin, Kind, Param, Ret};

pub static FUNCTIONS: &[Builtin] = &[Builtin::new(
    "request.security",
    &[
        Param::new("symbol", Kind::Str),
        Param::new("timeframe", Kind::Str),
        Param::new("expression", Kind::Requested),
        Param::optional("gaps", Kind::Member("barmerge.gaps")),
        Param::optional("lookahead", Kind::Member("barmerge.lookahead")),
        Param::unsupported("ignore_invalid_symbol", Kind::Cond),
        Param::unsupported("currency", Kind::Str),
        Param::unsupported("calc_bars_count", Kind::Num),
    ],
    Ret::Third,
    Action::Request,
)];
