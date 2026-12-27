# pn-script

A Pine Script lexer, parser, and evaluator in Rust. It runs indicators of version 5 and version 6 on bars that you supply.

This is an independent project. It has no connection with TradingView.

## Use

Add the crate to your `Cargo.toml`:

```toml
[dependencies]
pn-script = { git = "https://github.com/plotwick/pn-script" }
```

Compile a script, and run it on your bars:

```rust
use std::sync::Arc;

use pn_script::study_core::{
    Bar, BarSeries, CompileOptions, InputValues, LoadedData, ScriptEngine, TimeFrame,
};
use pn_script::PineEngine;

let bar = |day: i64, close: f64| Bar {
    time: day * 86_400_000,
    open: close,
    high: close,
    low: close,
    close,
    volume: 100.0,
    vwap: None,
};
let series = BarSeries {
    symbol: "TEST".to_string(),
    timeframe: "1d".parse::<TimeFrame>().unwrap(),
    bars: vec![bar(1, 1.0), bar(2, 2.0), bar(3, 3.0)],
};

let options = CompileOptions { name: "Average", library: None };
let script = PineEngine.compile("//@version=6\nindicator(\"Average\")\nplot(ta.sma(close, 2))", &options).unwrap();
let data = LoadedData::new(Arc::new(series), vec![]);
let output = script.run(&data, &InputValues::default()).unwrap();

assert_eq!(output.plots[0].values[1..], [1.5, 2.5]);
```

The crate `pn_script::study_core` has the shared types. An unsupported feature gives an `Unsupported` diagnostic with a line and a column.

The time of a daily, weekly, or monthly bar can be midnight in New York or midnight in UTC.

## Live charts

For a historical batch call `run`. For live updates keep one runner from `script.start_live()` per chart. Pass a `LoadedData` with the full current series and `with_live_bar(Some(LiveBar { sequence, first, confirmed }))` to `update`. Increase the sequence for every new update. Mark the first update of each candle and its closing update. The price at an open candle can change.

The runner restores ordinary variables and drawings from the previous close. It keeps `varip` values across ticks. A new input set, new history or a changed symbol can require a fresh evaluation. Scripts that request other series recompute the prefix because their remote bars can change. A historical reload cannot recreate earlier intrabar ticks.

Read `script.warnings()` after compilation. The engine reports alert calls there. It never delivers notifications. The output includes custom candles, OHLC bars, step lines, per-bar fill colors and basic fixed-position tables.

## Development

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

See [AGENTS.md](AGENTS.md) for the rules.
