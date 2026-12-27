//! The merge rule of `request.security` on small series that are made by hand.
//!
//! A value here is the index of the secondary bar that a chart bar shows.

use pinescript::security::{merge, owners};
use study_core::{Bar, BarSeries, TimeFrame};

const HOUR: i64 = 60 * 60 * 1000;
const DAY: i64 = 24 * HOUR;

/// 2025-01-06 00:00 in New York, a Monday.
const MONDAY: i64 = 1_736_139_600_000;

fn series(timeframe: TimeFrame, times: &[i64]) -> BarSeries {
    let bars = times.iter().map(|&time| Bar {
        time,
        open: 1.0,
        high: 1.0,
        low: 1.0,
        close: 1.0,
        volume: 1.0,
        vwap: None,
    });
    BarSeries {
        symbol: "TEST".to_string(),
        timeframe,
        bars: bars.collect(),
    }
}

/// Hourly bars from 10:00 on each day, as `(day, count)`. Day 0 is the Monday.
fn hours(days: &[(i64, i64)]) -> BarSeries {
    let times = days.iter().flat_map(|&(day, count)| {
        (0..count).map(move |hour| MONDAY + day * DAY + (10 + hour) * HOUR)
    });
    series(TimeFrame::Hour(1), &times.collect::<Vec<_>>())
}

/// Daily bars at midnight.
fn days(days: &[i64]) -> BarSeries {
    let times: Vec<i64> = days.iter().map(|day| MONDAY + day * DAY).collect();
    series(TimeFrame::Day, &times)
}

/// The result of one mode. A dot is `na`.
#[track_caller]
fn assert_merge(
    chart: &BarSeries,
    secondary: &BarSeries,
    (gaps_on, lookahead_on): (bool, bool),
    expected: &str,
) {
    let sources = merge(&owners(chart, secondary), gaps_on, lookahead_on);
    let text = |source: &Option<usize>| source.map_or(".".to_string(), |index| index.to_string());
    let actual: Vec<String> = sources.iter().map(text).collect();
    let mode = format!("gaps_on {gaps_on}, lookahead_on {lookahead_on}");
    assert_eq!(actual.join(" "), expected, "{mode}");
}

const DEFAULT: (bool, bool) = (false, false);
const GAPS: (bool, bool) = (true, false);
const LOOKAHEAD: (bool, bool) = (false, true);
const BOTH: (bool, bool) = (true, true);

#[test]
fn a_daily_value_shows_at_the_last_hour_of_its_day() {
    let (chart, daily) = (hours(&[(0, 4), (1, 4)]), days(&[0, 1]));
    assert_merge(&chart, &daily, DEFAULT, ". . . 0 0 0 0 1");
    assert_merge(&chart, &daily, GAPS, ". . . 0 . . . 1");
    assert_merge(&chart, &daily, LOOKAHEAD, "0 0 0 0 1 1 1 1");
    assert_merge(&chart, &daily, BOTH, "0 . . . 1 . . .");
}

#[test]
fn the_last_chart_bar_has_the_value_of_a_bar_that_is_not_complete() {
    let (chart, daily) = (hours(&[(0, 4), (1, 2)]), days(&[0, 1]));
    assert_merge(&chart, &daily, DEFAULT, ". . . 0 0 1");
    assert_merge(&chart, &daily, GAPS, ". . . 0 . 1");
}

#[test]
fn a_week_starts_on_monday() {
    // Two weeks of 5 days. The weekend has no bars.
    let chart = days(&[0, 1, 2, 3, 4, 7, 8, 9, 10, 11]);
    let weekly = series(TimeFrame::Week, &[MONDAY, MONDAY + 7 * DAY]);
    assert_merge(&chart, &weekly, DEFAULT, ". . . . 0 0 0 0 0 1");
    assert_merge(&chart, &weekly, LOOKAHEAD, "0 0 0 0 0 1 1 1 1 1");
    // The Monday is a holiday, so the first bar of week 2 is on Tuesday.
    let chart = days(&[3, 4, 8, 9]);
    assert_merge(&chart, &weekly, DEFAULT, ". 0 0 1");
    let late = series(TimeFrame::Week, &[MONDAY, MONDAY + 8 * DAY]);
    assert_merge(&chart, &late, DEFAULT, ". 0 0 1");
}

#[test]
fn a_month_can_end_on_a_weekend() {
    // Day 25 is Friday, January 31. The next bar is on Monday, February 3.
    let chart = days(&[24, 25, 28, 29]);
    let monthly = series(TimeFrame::Month, &[MONDAY - 5 * DAY, MONDAY + 26 * DAY]);
    assert_merge(&chart, &monthly, DEFAULT, ". 0 0 1");
    assert_merge(&chart, &monthly, BOTH, "0 . 1 .");
}

#[test]
fn a_chart_bar_before_the_first_secondary_bar_has_no_value() {
    let (chart, daily) = (hours(&[(0, 2), (1, 2), (2, 2)]), days(&[1, 2]));
    assert_merge(&chart, &daily, DEFAULT, ". . . 0 0 1");
    assert_merge(&chart, &daily, LOOKAHEAD, ". . 0 0 1 1");
    assert_merge(&chart, &days(&[]), DEFAULT, ". . . . . .");
    assert_merge(&hours(&[]), &daily, DEFAULT, "");
}

#[test]
fn a_bar_from_before_the_chart_is_not_new() {
    let (chart, daily) = (hours(&[(1, 2), (2, 2)]), days(&[0, 1, 2]));
    assert_merge(&chart, &daily, DEFAULT, "0 1 1 2");
    assert_merge(&chart, &daily, GAPS, ". 1 . 2");
}

#[test]
fn the_time_of_a_daily_bar_is_not_important() {
    // The chart has bars from 04:00, and the provider stamps the day at 09:30.
    let day = |day: i64| [4, 8, 12].map(|hour| MONDAY + day * DAY + hour * HOUR);
    let chart = series(TimeFrame::Hour(4), &[day(0), day(1)].concat());
    let stamps = [0, 1].map(|day| MONDAY + day * DAY + 19 * HOUR / 2);
    let daily = series(TimeFrame::Day, &stamps);
    assert_merge(&chart, &daily, DEFAULT, ". . 0 0 0 1");
    assert_merge(&chart, &daily, LOOKAHEAD, "0 0 0 1 1 1");
}

#[test]
fn a_change_of_the_clock_does_not_move_a_day() {
    // The clock changes on Sunday, March 9, 2025, which is day 62. In UTC, the days after it
    // start one hour earlier.
    let daily = series(
        TimeFrame::Day,
        &[MONDAY + 60 * DAY, MONDAY + 63 * DAY - HOUR],
    );
    let times = [
        60 * DAY + 10 * HOUR,
        60 * DAY + 11 * HOUR,
        63 * DAY - HOUR,
        63 * DAY,
    ];
    let chart = series(TimeFrame::Hour(1), &times.map(|time| MONDAY + time));
    assert_merge(&chart, &daily, DEFAULT, ". 0 0 1");
}

#[test]
fn the_last_value_stays_if_the_other_symbol_has_no_bar() {
    // The same time frame, and hour 2 is missing.
    let chart = hours(&[(0, 5)]);
    let times = [10, 11, 13, 14].map(|hour| MONDAY + hour * HOUR);
    let other = series(TimeFrame::Hour(1), &times);
    assert_merge(&chart, &other, DEFAULT, "0 1 1 2 3");
    assert_merge(&chart, &other, LOOKAHEAD, "0 1 1 2 3");
    assert_merge(&chart, &other, GAPS, "0 1 . 2 3");
    assert_merge(&chart, &other, BOTH, "0 1 . 2 3");
    // Day 1 is missing.
    let (chart, daily) = (hours(&[(0, 2), (1, 2), (2, 2)]), days(&[0, 2]));
    assert_merge(&chart, &daily, DEFAULT, ". 0 0 0 0 1");
}

#[test]
fn a_value_is_not_late_if_the_next_hour_of_the_other_symbol_is_missing() {
    // A chart with half hours. The other symbol has the hours 10 and 12.
    let times: Vec<i64> = (0..6).map(|i| MONDAY + 10 * HOUR + i * HOUR / 2).collect();
    let chart = series(TimeFrame::Min(30), &times);
    let other = series(
        TimeFrame::Hour(1),
        &[10, 12].map(|hour| MONDAY + hour * HOUR),
    );
    // The hour 10 is complete at bar 1, and not at the end of the hour 11.
    assert_merge(&chart, &other, DEFAULT, ". 0 0 0 0 1");
    assert_merge(&chart, &other, GAPS, ". 0 . . . 1");
    assert_merge(&chart, &other, LOOKAHEAD, "0 0 0 0 1 1");
}

#[test]
fn an_owner_tells_if_its_bar_is_complete() {
    let owners = owners(&hours(&[(0, 2), (1, 1)]), &days(&[0, 1]));
    let owners: Vec<_> = owners
        .into_iter()
        .map(|owner| owner.map(|owner| (owner.index, owner.is_complete)))
        .collect();
    assert_eq!(owners, [Some((0, false)), Some((0, true)), Some((1, true))]);
}
