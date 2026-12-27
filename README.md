# pinescript

A Pine Script lexer, parser, and evaluator in Rust. It runs indicators of version 5 and version 6 on bars that you supply.

This is an independent project. It has no connection with TradingView.

## Use

Add the crate to your `Cargo.toml`:

```toml
[dependencies]
pinescript = { git = "https://github.com/plotwick/pinescript" }
```

Compile a script, and run it on your bars:

```rust
use std::sync::Arc;

use pinescript::study_core::{
    Bar, BarSeries, CompileOptions, InputValues, LoadedData, ScriptEngine, TimeFrame,
};
use pinescript::PineEngine;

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

The crate `pinescript::study_core` has the shared types. An unsupported feature gives an `Unsupported` diagnostic with a line and a column.

The time of a daily, weekly, or monthly bar can be midnight in New York or midnight in UTC.

## Development

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

See [AGENTS.md](AGENTS.md) for the rules.
