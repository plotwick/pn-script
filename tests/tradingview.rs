//! Runs the scripts that TradingView agrees with.
//!
//! The manual does not give all rules, and in some cases TradingView is different from it. So these
//! expected values are not from the manual: they are values of this crate that a run on TradingView
//! confirmed. To add a script, paste it into the Pine Editor on a chart with more than 1,000 bars,
//! and look at the value of the plot "Differences". It must be 0 there too.

mod common;

use std::path::Path;

use common::{Data, MONDAY, run_on};
use study_core::{Bar, BarSeries, TimeFrame};

/// Bars of 5 minutes that rise and fall. The prices have two decimals.
fn bars(count: i64) -> Data {
    let bars = (0..count).map(|index| {
        let part = |factor: i64, count: i64| (index * factor % count) as f64;
        let open = 100.0 + part(7919, 997) / 100.0;
        let close = 100.0 + part(6101, 991) / 100.0;
        Bar {
            time: MONDAY + index * 5 * 60_000,
            open,
            high: ((open.max(close) + part(31, 17) / 100.0) * 100.0).round() / 100.0,
            low: ((open.min(close) - part(37, 19) / 100.0) * 100.0).round() / 100.0,
            close,
            volume: 1000.0 + part(7727, 10007),
            vwap: None,
        }
    });
    Data(BarSeries {
        symbol: "TEST".to_string(),
        timeframe: TimeFrame::Min(5),
        bars: bars.collect(),
    })
}

#[test]
fn each_script_has_the_values_of_tradingview() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/tradingview");
    let data = bars(1_100);
    let mut count = 0;
    for file in std::fs::read_dir(folder).unwrap() {
        let path = file.unwrap().path();
        let source = std::fs::read_to_string(&path).unwrap();
        let output = run_on(&source, &data, &[]).unwrap_or_else(|e| panic!("{path:?}: {e:?}"));
        let plot = output.plots.iter().find(|plot| plot.name == "Differences");
        let differences = plot.and_then(|plot| plot.values.last().copied());
        assert_eq!(differences, Some(0.0), "{path:?}");
        count += 1;
    }
    assert_eq!(count, 8);
}
