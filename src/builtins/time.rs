//! Dates and times in the exchange zone or a zone chosen by the script.
//!
//! Providers do not agree on the time of a daily bar. Midnight in New York and midnight in UTC are
//! both correct, and `bar_time` gives the same date for them.

use chrono::{
    DateTime, Datelike, FixedOffset, Months, NaiveDate, NaiveDateTime, NaiveTime, Offset,
    TimeDelta, TimeZone, Timelike,
};
use chrono_tz::Tz;
use study_core::TimeFrame;

use super::vars::Env;
use super::{Args, Builtin, Cx, Fault, Kind, Param, Ret};
use crate::value::{Const, Ty, Value};

type Result = std::result::Result<Value, Fault>;

/// Each function has the time as the first argument, and an optional time zone.
const PARTS: &[Param] = &[
    Param::new("time", Kind::Num),
    Param::optional("timezone", Kind::Str),
];

pub static FUNCTIONS: &[Builtin] = &[
    Builtin::series("year", PARTS, Ret::Int, |cx, args| part(cx, args, get_year)),
    Builtin::series("month", PARTS, Ret::Int, |cx, args| {
        part(cx, args, get_month)
    }),
    Builtin::series("weekofyear", PARTS, Ret::Int, |cx, args| {
        part(cx, args, get_week)
    }),
    Builtin::series("dayofmonth", PARTS, Ret::Int, |cx, args| {
        part(cx, args, get_day)
    }),
    Builtin::series("dayofweek", PARTS, Ret::Int, |cx, args| {
        part(cx, args, get_weekday)
    }),
    Builtin::series("hour", PARTS, Ret::Int, |cx, args| part(cx, args, get_hour)),
    Builtin::series("minute", PARTS, Ret::Int, |cx, args| {
        part(cx, args, get_minute)
    }),
    Builtin::series("second", PARTS, Ret::Int, |cx, args| {
        part(cx, args, get_second)
    }),
    Builtin::pure(
        "timestamp",
        &[Param::new("dateString", Kind::Str)],
        Ret::Int,
        |_, args| {
            let Some(text) = args.text(0) else {
                return Ok(Value::Na);
            };
            let time = parse_date(&text);
            time.map(Value::Int)
                .ok_or_else(|| format!("'{text}' is not a date that timestamp can read").into())
        },
    ),
    Builtin::series(
        "timestamp",
        &[
            Param::new("year", Kind::Num),
            Param::new("month", Kind::Num),
            Param::new("day", Kind::Num),
            Param::optional("hour", Kind::Num),
            Param::optional("minute", Kind::Num),
            Param::optional("second", Kind::Num),
        ],
        Ret::Int,
        |cx, args| Ok(from_parts(args, 0, Zone::Named(cx.env.market.zone))),
    ),
    Builtin::pure(
        "timestamp",
        &[
            Param::new("timezone", Kind::Str),
            Param::new("year", Kind::Num),
            Param::new("month", Kind::Num),
            Param::new("day", Kind::Num),
            Param::optional("hour", Kind::Num),
            Param::optional("minute", Kind::Num),
            Param::optional("second", Kind::Num),
        ],
        Ret::Int,
        |_, args| Ok(from_parts(args, 1, zone(args, 0)?)),
    ),
];

pub fn constant(name: &str) -> Option<(Const, Ty)> {
    const DAYS: [&str; 7] = [
        "sunday",
        "monday",
        "tuesday",
        "wednesday",
        "thursday",
        "friday",
        "saturday",
    ];
    let day = name.strip_prefix("dayofweek.")?;
    let index = DAYS.iter().position(|other| *other == day)?;
    Some((Const::Int(index as i64 + 1), Ty::Int))
}

pub fn year(env: Env) -> Value {
    of_bar(env, get_year)
}

pub fn month(env: Env) -> Value {
    of_bar(env, get_month)
}

pub fn week_of_year(env: Env) -> Value {
    of_bar(env, get_week)
}

pub fn day_of_month(env: Env) -> Value {
    of_bar(env, get_day)
}

pub fn day_of_week(env: Env) -> Value {
    of_bar(env, get_weekday)
}

pub fn hour(env: Env) -> Value {
    of_bar(env, get_hour)
}

pub fn minute(env: Env) -> Value {
    of_bar(env, get_minute)
}

pub fn second(env: Env) -> Value {
    of_bar(env, get_second)
}

/// The local date and time of a bar.
///
/// A bar of a day or more at midnight in UTC has the UTC date. In New York that time is in the
/// evening of the day before, and no provider starts a daily bar there.
fn bar_time(time: i64, timeframe: TimeFrame, zone: Tz) -> Option<NaiveDateTime> {
    if is_utc_day(time, timeframe) {
        return Some(DateTime::from_timestamp_millis(time)?.naive_utc());
    }
    Zone::Named(zone).local(time)
}

fn is_utc_day(time: i64, timeframe: TimeFrame) -> bool {
    const DAY: i64 = 24 * 60 * 60 * 1000;
    let is_intraday = matches!(timeframe, TimeFrame::Min(_) | TimeFrame::Hour(_));
    !is_intraday && time.rem_euclid(DAY) == 0
}

/// The number of the calendar day of the current bar.
pub fn day_number(env: Env) -> f64 {
    let local = bar_time(env.current().time, env.timeframe(), env.market.zone);
    local.map_or(f64::NAN, |local| f64::from(local.num_days_from_ce()))
}

/// The number of the calendar day, week, or month that contains a bar. `bars` is the time frame of
/// the bar. A week starts on Monday. An impossible time gives 0.
pub fn period_number(time: i64, bars: TimeFrame, period: TimeFrame, zone: Tz) -> i64 {
    bar_time(time, bars, zone).map_or(0, |local| match period {
        TimeFrame::Month => i64::from(local.year()) * 12 + i64::from(local.month0()),
        // Day 1 is a Monday.
        TimeFrame::Week => i64::from((local.num_days_from_ce() - 1).div_euclid(7)),
        _ => i64::from(local.num_days_from_ce()),
    })
}

/// The name of a time frame: minutes as digits, or a letter for a longer one.
///
/// The letter has a multiplier only in version 6 (migration guide to version 6, section "The
/// timeframe.period variable").
pub fn period(timeframe: TimeFrame, version: u32) -> String {
    let letter = match timeframe {
        TimeFrame::Min(count) => return count.to_string(),
        TimeFrame::Hour(count) => return (u64::from(count) * 60).to_string(),
        TimeFrame::Day => "D",
        TimeFrame::Week => "W",
        TimeFrame::Month => "M",
    };
    if version >= 6 {
        format!("1{letter}")
    } else {
        letter.to_string()
    }
}

/// The end of a bar. This crate has no session data, so a bar of a day, a week, or a month ends at
/// the end of that calendar period in the exchange zone.
pub fn close_time(time: i64, timeframe: TimeFrame, zone: Tz) -> Value {
    let minutes = match timeframe {
        TimeFrame::Min(count) => i64::from(count),
        TimeFrame::Hour(count) => i64::from(count) * 60,
        _ => {
            let zone = Zone::Named(zone);
            let end = zone.local(time).and_then(|local| match timeframe {
                TimeFrame::Month => local.checked_add_months(Months::new(1)),
                TimeFrame::Week => local.checked_add_signed(TimeDelta::days(7)),
                _ => local.checked_add_signed(TimeDelta::days(1)),
            });
            let end = end.and_then(|end| zone.utc(end));
            return end.map_or(Value::Na, Value::Int);
        }
    };
    time.checked_add(minutes * 60_000)
        .map_or(Value::Na, Value::Int)
}

type Get = fn(NaiveDateTime) -> i64;

fn get_year(local: NaiveDateTime) -> i64 {
    i64::from(local.year())
}

fn get_month(local: NaiveDateTime) -> i64 {
    i64::from(local.month())
}

fn get_week(local: NaiveDateTime) -> i64 {
    i64::from(local.iso_week().week())
}

fn get_day(local: NaiveDateTime) -> i64 {
    i64::from(local.day())
}

fn get_weekday(local: NaiveDateTime) -> i64 {
    i64::from(local.weekday().number_from_sunday())
}

fn get_hour(local: NaiveDateTime) -> i64 {
    i64::from(local.hour())
}

fn get_minute(local: NaiveDateTime) -> i64 {
    i64::from(local.minute())
}

fn get_second(local: NaiveDateTime) -> i64 {
    i64::from(local.second())
}

fn of_bar(env: Env, get: Get) -> Value {
    let local = bar_time(env.current().time, env.timeframe(), env.market.zone);
    local.map_or(Value::Na, |local| Value::Int(get(local)))
}

fn part(cx: &Cx, args: &Args, get: Get) -> Result {
    let time = args.value(0).as_int();
    let local = if args.get(1).is_some() {
        let zone = zone(args, 1)?;
        time.and_then(|time| zone.local(time))
    } else {
        // `dayofweek(time)` must agree with `dayofweek`. The check pass has no bars.
        let series = cx.env.market.series;
        let first = series.bars.first();
        let has_utc_days = first.is_some_and(|bar| is_utc_day(bar.time, series.timeframe));
        time.and_then(|time| match has_utc_days {
            true => bar_time(time, series.timeframe, cx.env.market.zone),
            false => Zone::Named(cx.env.market.zone).local(time),
        })
    };
    Ok(local.map_or(Value::Na, |local| Value::Int(get(local))))
}

#[derive(Clone, Copy)]
enum Zone {
    Named(Tz),
    Fixed(FixedOffset),
}

impl Zone {
    fn local(self, time: i64) -> Option<NaiveDateTime> {
        let utc = DateTime::from_timestamp_millis(time)?.naive_utc();
        let offset = match self {
            Self::Named(zone) => zone.offset_from_utc_datetime(&utc).fix(),
            Self::Fixed(zone) => zone,
        };
        // `naive_local` panics if the local time is out of range and the UTC time is not.
        utc.checked_add_offset(offset)
    }

    fn utc(self, local: NaiveDateTime) -> Option<i64> {
        let at = |local: NaiveDateTime| match self {
            Self::Named(zone) => {
                let time = zone.from_local_datetime(&local).earliest()?;
                Some(time.timestamp_millis())
            }
            Self::Fixed(zone) => {
                let time = zone.from_local_datetime(&local).earliest()?;
                Some(time.timestamp_millis())
            }
        };
        // The hour that daylight saving time skips does not exist. The hour after it does.
        at(local).or_else(|| at(local.checked_add_signed(TimeDelta::hours(1))?))
    }
}

fn zone(args: &Args, index: usize) -> std::result::Result<Zone, Fault> {
    let text = args.text(index).unwrap_or_default();
    parse_zone(&text).ok_or_else(|| format!("'{text}' is not a time zone").into())
}

/// Reads `America/New_York`, `UTC`, `GMT+5`, or `UTC-03:30`.
fn parse_zone(text: &str) -> Option<Zone> {
    let offset = text
        .strip_prefix("UTC")
        .or_else(|| text.strip_prefix("GMT"));
    match offset {
        Some("") => Some(Zone::Fixed(FixedOffset::east_opt(0)?)),
        Some(offset) => parse_offset(offset).map(Zone::Fixed),
        None => text.parse().ok().map(Zone::Named),
    }
}

/// Reads `+5`, `+05`, `+0530`, or `+05:30`.
fn parse_offset(text: &str) -> Option<FixedOffset> {
    let (sign, digits) = match text.split_at_checked(1)? {
        ("+", digits) => (1, digits),
        ("-", digits) => (-1, digits),
        _ => return None,
    };
    let (hours, minutes) = match digits.split_once(':') {
        Some(parts) => parts,
        None if digits.len() == 4 => digits.split_at_checked(2)?,
        None => (digits, "0"),
    };
    let (hours, minutes) = (parse_digits(hours)?, parse_digits(minutes)?);
    if hours > 14 || minutes > 59 {
        return None;
    }
    FixedOffset::east_opt(sign * (hours * 3600 + minutes * 60) as i32)
}

/// Reads one or two digits.
fn parse_digits(text: &str) -> Option<u32> {
    let is_number = matches!(text.len(), 1 | 2) && text.bytes().all(|b| b.is_ascii_digit());
    is_number.then(|| text.parse().ok())?
}

/// Makes a time from the parts. A part that is too large goes into the next part: day 32 of
/// January is February 1.
fn from_parts(args: &Args, first: usize, zone: Zone) -> Value {
    let part = |index: usize, default: i64| match args.get(first + index) {
        None => Some(default),
        // The limit keeps the calculations below inside the range of `i64`.
        Some(value) => value.as_int().filter(|part| part.unsigned_abs() < 1 << 40),
    };
    let time = || {
        let months = part(0, 0)? * 12 + part(1, 1)? - 1;
        let year = i32::try_from(months.div_euclid(12)).ok()?;
        let start = NaiveDate::from_ymd_opt(year, months.rem_euclid(12) as u32 + 1, 1)?;
        let hours = (part(2, 1)? - 1) * 24 + part(3, 0)?;
        let seconds = (hours * 60 + part(4, 0)?) * 60 + part(5, 0)?;
        let local = start
            .and_time(NaiveTime::MIN)
            .checked_add_signed(TimeDelta::try_seconds(seconds)?)?;
        zone.utc(local)
    };
    time().map_or(Value::Na, Value::Int)
}

/// Reads a date as the reference manual shows it: ISO 8601, for example `2020-02-20T15:30+02:00`,
/// or with a month name, for example `20 Feb 2020 15:30 GMT+0200`. The default time zone is UTC.
fn parse_date(text: &str) -> Option<i64> {
    let is_iso = text.as_bytes().get(4) == Some(&b'-');
    let (date, time, zone) = if is_iso {
        parse_iso(text)?
    } else {
        parse_words(text)?
    };
    zone.utc(date.and_time(time))
}

type DateParts = (NaiveDate, NaiveTime, Zone);

fn parse_iso(text: &str) -> Option<DateParts> {
    let date: NaiveDate = text.get(..10)?.parse().ok()?;
    let utc = Zone::Fixed(FixedOffset::east_opt(0)?);
    let rest = &text[10..];
    if rest.is_empty() {
        return Some((date, NaiveTime::MIN, utc));
    }
    let rest = rest.strip_prefix(['T', ' '])?;
    if let Some(time) = rest.strip_suffix('Z') {
        return Some((date, parse_time(time)?, utc));
    }
    match rest.find(['+', '-']) {
        Some(sign) => {
            let zone = Zone::Fixed(parse_offset(&rest[sign..])?);
            Some((date, parse_time(rest[..sign].trim_end())?, zone))
        }
        None => Some((date, parse_time(rest)?, utc)),
    }
}

/// Reads `15:30` or `15:30:05`.
fn parse_time(text: &str) -> Option<NaiveTime> {
    let mut parts = text.split(':');
    let (hour, minute) = (parse_digits(parts.next()?)?, parse_digits(parts.next()?)?);
    let second = match parts.next() {
        // A fraction of a second is not important here.
        Some(second) => parse_digits(second.split('.').next()?)?,
        None => 0,
    };
    let time = NaiveTime::from_hms_opt(hour, minute, second)?;
    parts.next().is_none().then_some(time)
}

fn parse_words(text: &str) -> Option<DateParts> {
    const MONTHS: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    let (mut year, mut month, mut day) = (None, None, None);
    let mut time = NaiveTime::MIN;
    let mut zone = Zone::Fixed(FixedOffset::east_opt(0)?);
    for word in text.split_whitespace() {
        // The name of the weekday has no effect.
        if word.ends_with(',') && word.starts_with(|c: char| c.is_alphabetic()) {
            continue;
        }
        let word = word.trim_end_matches(',');
        let is_number = word.bytes().all(|b| b.is_ascii_digit());
        if word.contains(':') && word.starts_with(|c: char| c.is_ascii_digit()) {
            time = parse_time(word)?;
        } else if is_number && word.len() == 4 {
            year = Some(word.parse().ok()?);
        } else if is_number {
            day = Some(parse_digits(word)?);
        } else if let Some(other) = parse_offset(word) {
            zone = Zone::Fixed(other);
        } else if word.starts_with("GMT") || word.starts_with("UTC") {
            zone = parse_zone(word)?;
        } else {
            let name = word.get(..3)?.to_ascii_lowercase();
            month = Some(MONTHS.iter().position(|other| *other == name)? as u32 + 1);
        }
    }
    let date = NaiveDate::from_ymd_opt(year?, month?, day?)?;
    Some((date, time, zone))
}
