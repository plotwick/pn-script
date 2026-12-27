//! Hand-calculated intrabar and rollback cases.
mod common;
use common::{assert_values, daily, run, script};
use pn_script::PineEngine;
use std::sync::Arc;
use study_core::{
    Color, CompileOptions, CompiledScript, InputValues, LiveBar, LoadedData, ScriptEngine,
    TimeFrame,
};

fn compile(body: &str) -> Box<dyn CompiledScript> {
    PineEngine
        .compile(
            &script(6, body),
            &CompileOptions {
                name: "test",
                library: None,
            },
        )
        .unwrap()
}
fn tick(values: &[f64], sequence: u64, first: bool, confirmed: bool) -> LoadedData {
    LoadedData::new(Arc::new(daily(values).0), vec![]).with_live_bar(Some(LiveBar {
        sequence,
        first,
        confirmed,
    }))
}

#[test]
fn live_updates_rollback_and_commit() {
    let mut live = compile(
        "varip int ticks = 0
if barstate.isnew
    ticks := 0
ticks += 1
var float sum = 0
sum += close
plot(ticks)
plot(sum)
plot(barstate.isconfirmed ? 1 : 0)
plot(barstate.isrealtime ? 1 : 0)
plot(barstate.islastconfirmedhistory ? 1 : 0)
plot(ta.sma(close,2))
plot(barstate.ishistory ? 1 : 0)",
    )
    .start_live()
    .unwrap();
    let mut update = |d| live.update(&d, &InputValues::new()).unwrap().plots;
    let a = update(tick(&[10., 12.], 1, true, false));
    assert_values(&a[0].values, &[1., 1.], "first tick");
    assert_values(&a[2].values, &[1., 0.], "confirmation");
    assert_values(&a[3].values, &[0., 1.], "live");
    assert_values(&a[4].values, &[1., 0.], "last history");
    assert_values(&a[6].values, &[1., 0.], "history");
    for _ in 0..2 {
        let b = update(tick(&[10., 14.], 2, false, false));
        assert_values(&b[0].values, &[1., 2.], "same update is idempotent");
        assert_values(&b[1].values, &[10., 24.], "normal var rolls back");
        assert_eq!(b[5].values[1], 12.);
    }
    let c = update(tick(&[10., 16.], 3, false, true));
    assert_values(&c[0].values, &[1., 3.], "closing update");
    assert_values(&c[2].values, &[1., 1.], "confirmed");
    let d = update(tick(&[10., 16., 20.], 4, true, false));
    assert_values(&d[0].values, &[1., 3., 1.], "retain elapsed realtime");
    assert_values(&d[1].values, &[10., 26., 46.], "commit");
    assert_eq!(d[5].values[2], 18.);
    let e = update(tick(&[11., 16., 21.], 5, false, false));
    assert_eq!(e[1].values[2], 48.);
}

#[test]
fn mutable_arrays_and_user_functions_are_isolated() {
    let mut live = compile(
        "count() =>
    varip int n = 0
    n += 1
    n
var a = array.new_float()
varip b = array.new_float()
array.push(a, close)
array.push(b, close)
plot(array.size(a))
plot(array.size(b))
plot(count())
plot(count())",
    )
    .start_live()
    .unwrap();
    let inputs = InputValues::new();
    for i in 1..=4 {
        let out = live
            .update(&tick(&[10., 11. + i as f64], i, i == 1, false), &inputs)
            .unwrap();
        assert_eq!(out.plots[0].values[1], 2.);
        for p in &out.plots[1..] {
            assert_eq!(p.values[1], 1. + i as f64);
        }
    }
}

#[test]
fn metadata_and_live_alert_support_reach_the_host() {
    let mut series = daily(&[1.]).0;
    series.timeframe = TimeFrame::Hour(1);
    let mut data = LoadedData::new(Arc::new(series), vec![]);
    data.set_instrument("TEST", 0.25, "Asia/Tokyo").unwrap();
    let script = compile(
        "plot(syminfo.mintick)\nplot(hour)\nplot(hour(time))\nalert(\"X\")\nalertcondition(true)",
    );
    let out = script.run(&data, &InputValues::new()).unwrap();
    assert_eq!(out.plots[0].values[0], 0.25);
    // The first open is 05:00 UTC.
    assert_eq!(out.plots[1].values[0], 14.);
    assert_eq!(out.plots[2].values[0], 14.);
    assert!(script.warnings().is_empty());
    assert!(script.has_alerts());
    assert!(out.alerts.is_empty());
}

#[test]
fn candles_normalize_prices_and_preserve_missing_colors() {
    let s = script(
        6,
        "plotcandle(open, low-2, high+2, close, color=#ABCDEF, wickcolor=na, bordercolor=#123456, show_last=1)\nplotbar(open,high,low,bar_index == 0 ? na : close)",
    );
    let out = run(&s, &[10., 12.]);
    assert_eq!(out.candles.len(), 2);
    let c = out.candles[0].bars[1].unwrap();
    assert_eq!((c.low, c.high), (10., 14.));
    assert_eq!(c.body, Some(Color::rgb(171, 205, 239)));
    assert_eq!(c.wick, None);
    assert_eq!(c.border, Some(Color::rgb(18, 52, 86)));
    assert!(out.candles[0].bars[0].is_none());
    assert!(out.candles[1].ohlc && out.candles[1].bars[0].is_none());
}

#[test]
fn a_table_keeps_its_cells_until_cleared_and_checks_the_bounds() {
    let source = script(
        6,
        "var table t = table.new(position.top_right, 2, 1, border_width=1)
if barstate.isfirst
    table.cell(t, 0, 0, \"Open\")
    table.cell(t, 1, 0, \"First\", text_color=#123456, text_halign=text.align_right)
if barstate.islast
    table.clear(t,0,0)
    table.cell_set_text(t,1,0,\"Last\")",
    );
    let output = run(&source, &[1., 2.]);
    let t = &output.tables[0];
    assert_eq!(t.position, "top_right");
    assert!(t.cells[0].is_none());
    let c = t.cells[1].as_ref().unwrap();
    assert_eq!(c.text, "Last");
    assert_eq!(c.text_color, Some(Color::rgb(18, 52, 86)));
    let errors = common::errors(&source.replace("t,1,0,", "t,2,0,"));
    assert!(errors[0].message.contains("outside"));
}

#[test]
fn fills_keep_the_color_of_each_segment() {
    let s = script(
        6,
        "a = plot(close)\nb = plot(close - 1)\nfill(a,b,bar_index == 1 ? #123456 : #FFFFFF)",
    );
    let out = run(&s, &[10., 11., 12.]);
    assert_eq!(out.clouds[0].bar_colors[1], Some(Color::rgb(18, 52, 86)));
    assert_eq!(out.clouds[0].bar_colors[2], Some(Color::rgb(255, 255, 255)));
}

#[test]
fn refreshing_a_requested_series_does_not_duplicate_or_lose_a_tick() {
    let mut live = compile(
        "count() =>
    varip int n = 0
    n += 1
    n
varip int updates = 0
if barstate.isnew
    updates := 0
updates += 1
plot(request.security(syminfo.tickerid, timeframe.period, close))
plot(updates)
plot(barstate.isrealtime ? count() : 0)",
    )
    .start_live()
    .unwrap();
    for seq in [1, 2, 2, 3] {
        let out = live
            .update(
                &tick(&[10., 11.], seq, seq == 1, false),
                &InputValues::new(),
            )
            .unwrap();
        assert_eq!(out.plots[0].values[1], 11.);
        assert_eq!(out.plots[1].values[1], seq as f64);
        assert_eq!(out.plots[2].values[1], seq as f64);
    }
}

#[test]
fn intrabar_changes_survive_a_close_without_a_reassignment() {
    let mut live = compile(
        "varip float opening = 0
if barstate.isnew
    opening := close
plot(opening[1])",
    )
    .start_live()
    .unwrap();
    let inputs = InputValues::new();
    live.update(&tick(&[1., 2.], 1, true, false), &inputs)
        .unwrap();
    live.update(&tick(&[1., 3.], 2, false, true), &inputs)
        .unwrap();
    let out = live
        .update(&tick(&[1., 3., 4.], 3, true, false), &inputs)
        .unwrap();
    assert_eq!(out.plots[0].values[2], 2.);
}

#[test]
fn intrabar_drawing_handles_get_a_positioned_diagnostic() {
    let source = script(
        6,
        "varip table t = table.new(position.top_left, 1, 1)\nplot(close)",
    );
    let errors = common::errors(&source);
    assert_eq!(errors[0].code, study_core::DiagnosticCode::Unsupported);
    assert_eq!(errors[0].line, 3);
    assert!(errors[0].message.contains("drawing handles in varip"));
}

#[test]
fn live_alerts_obey_conditions_and_only_emit_on_the_primary_bar() {
    use study_core::AlertFrequency::*;
    let script = compile(
        r#"plot(request.security(syminfo.tickerid, timeframe.period, close))
if close > 11
    alert("up " + str.tostring(close), alert.freq_all)
alert("close", alert.freq_once_per_bar_close)
alertcondition(close > 12, "high", "{{ticker}} - {{close}}")
alert("default")"#,
    );
    let mut live = script.start_live().unwrap();
    let inputs = InputValues::new();
    let data = tick(&[30., 12.], 1, true, false);
    assert!(
        script
            .run(&data.clone().with_live_bar(None), &inputs)
            .unwrap()
            .alerts
            .is_empty()
    );
    let a = live.update(&data, &inputs).unwrap().alerts;
    assert_eq!(a.len(), 2);
    assert_eq!(a[0].message, "up 12");
    assert_eq!(a[0].frequency, EveryCall);
    assert_eq!(a[1].frequency, FirstPerBar);
    let b = live
        .update(&tick(&[30., 13.], 2, false, true), &inputs)
        .unwrap()
        .alerts;
    assert_eq!(b.len(), 4);
    assert_eq!(b[1].frequency, OnClose);
    assert_eq!(b[2].title, "high");
    assert_eq!(b[2].message, "TEST - 13");
}

#[test]
fn alert_all_preserves_multiple_calls_from_a_loop() {
    let script = compile("for i = 1 to 3\n    alert(str.tostring(i), alert.freq_all)\nplot(close)");
    let output = script
        .run(&tick(&[10., 12.], 1, true, false), &InputValues::new())
        .unwrap();
    let messages: Vec<_> = output.alerts.iter().map(|a| a.message.as_str()).collect();
    assert_eq!(messages, ["1", "2", "3"]);
}
