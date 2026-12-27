//! Values of the main `ta.*` functions. Each expected value comes from a calculation by hand, and
//! the comment above the case shows it.

mod common;

use common::{NAN, assert_values, run, script};

/// Each of these functions must have a case.
const REQUIRED: [&str; 8] = [
    "ta.sma",
    "ta.ema",
    "ta.rma",
    "ta.wma",
    "ta.rsi",
    "ta.stdev",
    "ta.highest",
    "ta.lowest",
];

struct Case {
    /// The expression that the script plots.
    call: &'static str,
    closes: &'static [f64],
    expected: &'static [f64],
}

const UP: &[f64] = &[10.0, 11.0, 12.0, 13.0, 14.0];
const DOWN: &[f64] = &[14.0, 13.0, 12.0, 11.0, 10.0];
const FLAT: &[f64] = &[5.0; 5];
const MIXED: &[f64] = &[10.0, 12.0, 11.0, 14.0, 13.0];

const CASES: &[Case] = &[
    // (10 + 11 + 12) / 3 = 11, (11 + 12 + 13) / 3 = 12, (12 + 13 + 14) / 3 = 13
    Case {
        call: "ta.sma(close, 3)",
        closes: UP,
        expected: &[NAN, NAN, 11.0, 12.0, 13.0],
    },
    // (14 + 13 + 12) / 3 = 13, and then 1 less on each bar
    Case {
        call: "ta.sma(close, 3)",
        closes: DOWN,
        expected: &[NAN, NAN, 13.0, 12.0, 11.0],
    },
    Case {
        call: "ta.sma(close, 3)",
        closes: FLAT,
        expected: &[NAN, NAN, 5.0, 5.0, 5.0],
    },
    // The mean of one value is the value.
    Case {
        call: "ta.sma(close, 1)",
        closes: UP,
        expected: UP,
    },
    // The third value is `na`, so the window keeps 10 and 11 there:
    // (10 + 11) / 2 = 10.5, 10.5 again, (11 + 13) / 2 = 12, (13 + 14) / 2 = 13.5
    Case {
        call: "ta.sma(bar_index == 2 ? na : close, 2)",
        closes: UP,
        expected: &[NAN, 10.5, 10.5, 12.0, 13.5],
    },
    // The first value is the simple average, (10 + 11 + 12) / 3 = 11. alpha = 2 / (3 + 1) = 0.5:
    // (13 + 11) / 2 = 12, (14 + 12) / 2 = 13. TradingView agrees with this start.
    Case {
        call: "ta.ema(close, 3)",
        closes: UP,
        expected: &[NAN, NAN, 11.0, 12.0, 13.0],
    },
    // (10 + 12 + 11) / 3 = 11, (14 + 11) / 2 = 12.5, (13 + 12.5) / 2 = 12.75
    Case {
        call: "ta.ema(close, 3)",
        closes: MIXED,
        expected: &[NAN, NAN, 11.0, 12.5, 12.75],
    },
    Case {
        call: "ta.ema(close, 3)",
        closes: FLAT,
        expected: &[NAN, NAN, 5.0, 5.0, 5.0],
    },
    // A `na` source gives `na` and does not change the average: (10 + 11 + 13) / 3 = 34 / 3,
    // (14 + 34 / 3) / 2 = 38 / 3
    Case {
        call: "ta.ema(bar_index == 2 ? na : close, 3)",
        closes: UP,
        expected: &[NAN, NAN, NAN, 34.0 / 3.0, 38.0 / 3.0],
    },
    // For `ta.wma`, the gap has the value before it, 11. The window at the next bar is 11, 11, 13:
    // (11 + 22 + 39) / 6 = 12, and then (11 + 26 + 42) / 6 = 79 / 6
    Case {
        call: "ta.wma(bar_index == 2 ? na : close, 3)",
        closes: UP,
        expected: &[NAN, NAN, NAN, 12.0, 79.0 / 6.0],
    },
    // `ta.highest` gives the best of the values that it has, after 3 bars.
    Case {
        call: "ta.highest(bar_index == 1 ? na : close, 3)",
        closes: UP,
        expected: &[NAN, NAN, 12.0, 13.0, 14.0],
    },
    // Each value must be more than the one before it, so a new high is not sufficient.
    Case {
        call: "ta.rising(close, 2) ? 1 : 0",
        closes: MIXED,
        expected: &[0.0, 0.0, 0.0, 0.0, 0.0],
    },
    // alpha = 2 / (1 + 1) = 1
    Case {
        call: "ta.ema(close, 1)",
        closes: UP,
        expected: UP,
    },
    // The first value is the simple average, 11. alpha = 1 / 3:
    // 13 / 3 + 11 * 2 / 3 = 35 / 3, 14 / 3 + 35 / 3 * 2 / 3 = 42 / 9 + 70 / 9 = 112 / 9
    Case {
        call: "ta.rma(close, 3)",
        closes: UP,
        expected: &[NAN, NAN, 11.0, 35.0 / 3.0, 112.0 / 9.0],
    },
    // 13, 11 / 3 + 26 / 3 = 37 / 3, 10 / 3 + 74 / 9 = 104 / 9
    Case {
        call: "ta.rma(close, 3)",
        closes: DOWN,
        expected: &[NAN, NAN, 13.0, 37.0 / 3.0, 104.0 / 9.0],
    },
    Case {
        call: "ta.rma(close, 1)",
        closes: UP,
        expected: UP,
    },
    // The weights are 1, 2, 3 and their sum is 6:
    // (10 + 22 + 36) / 6 = 34 / 3, (11 + 24 + 39) / 6 = 37 / 3, (12 + 26 + 42) / 6 = 40 / 3
    Case {
        call: "ta.wma(close, 3)",
        closes: UP,
        expected: &[NAN, NAN, 34.0 / 3.0, 37.0 / 3.0, 40.0 / 3.0],
    },
    // (14 + 26 + 36) / 6 = 38 / 3, (13 + 24 + 33) / 6 = 35 / 3, (12 + 22 + 30) / 6 = 32 / 3
    Case {
        call: "ta.wma(close, 3)",
        closes: DOWN,
        expected: &[NAN, NAN, 38.0 / 3.0, 35.0 / 3.0, 32.0 / 3.0],
    },
    // The changes start on the second bar, so 3 of them exist on the fourth bar.
    // There is no fall, so the result is 100.
    Case {
        call: "ta.rsi(close, 3)",
        closes: UP,
        expected: &[NAN, NAN, NAN, 100.0, 100.0],
    },
    // There is no rise: 100 - 100 / (1 + 0 / 1) = 0
    Case {
        call: "ta.rsi(close, 3)",
        closes: DOWN,
        expected: &[NAN, NAN, NAN, 0.0, 0.0],
    },
    // There is no fall, so the result is 100 also with no rise.
    Case {
        call: "ta.rsi(close, 3)",
        closes: FLAT,
        expected: &[NAN, NAN, NAN, 100.0, 100.0],
    },
    // The rises are 2, 0, 3, 0 and the falls are 0, 1, 0, 1. alpha = 1 / 2:
    // rise: (2 + 0) / 2 = 1, (3 + 1) / 2 = 2, (0 + 2) / 2 = 1
    // fall: (0 + 1) / 2 = 0.5, (0 + 0.5) / 2 = 0.25, (1 + 0.25) / 2 = 0.625
    // 100 - 100 / (1 + 2) = 200 / 3, 100 - 100 / (1 + 8) = 800 / 9,
    // 100 - 100 / (1 + 1.6) = 160 / 2.6
    Case {
        call: "ta.rsi(close, 2)",
        closes: MIXED,
        expected: &[NAN, NAN, 200.0 / 3.0, 800.0 / 9.0, 160.0 / 2.6],
    },
    // With one value, a rise gives 100 and a fall gives 0.
    Case {
        call: "ta.rsi(close, 1)",
        closes: MIXED,
        expected: &[NAN, 100.0, 0.0, 100.0, 0.0],
    },
    // The distances from the mean are -1, 0, 1: sqrt((1 + 0 + 1) / 3) = 0.816496580927726
    Case {
        call: "ta.stdev(close, 3)",
        closes: UP,
        expected: &[
            NAN,
            NAN,
            0.816_496_580_927_726,
            0.816_496_580_927_726,
            0.816_496_580_927_726,
        ],
    },
    // The divisor is 3 - 1: sqrt((1 + 0 + 1) / 2) = 1
    Case {
        call: "ta.stdev(close, 3, false)",
        closes: DOWN,
        expected: &[NAN, NAN, 1.0, 1.0, 1.0],
    },
    Case {
        call: "ta.stdev(close, 3)",
        closes: FLAT,
        expected: &[NAN, NAN, 0.0, 0.0, 0.0],
    },
    Case {
        call: "ta.stdev(close, 1)",
        closes: UP,
        expected: &[0.0; 5],
    },
    // The newest value is the highest one.
    Case {
        call: "ta.highest(close, 3)",
        closes: UP,
        expected: &[NAN, NAN, 12.0, 13.0, 14.0],
    },
    // The oldest value is the highest one. The four prices of a bar are equal, so `high` is the
    // same as `close`.
    Case {
        call: "ta.highest(3)",
        closes: DOWN,
        expected: &[NAN, NAN, 14.0, 13.0, 12.0],
    },
    // max(10, 12) = 12, max(12, 11) = 12, max(11, 14) = 14, max(14, 13) = 14
    Case {
        call: "ta.highest(close, 2)",
        closes: MIXED,
        expected: &[NAN, 12.0, 12.0, 14.0, 14.0],
    },
    Case {
        call: "ta.lowest(close, 3)",
        closes: UP,
        expected: &[NAN, NAN, 10.0, 11.0, 12.0],
    },
    Case {
        call: "ta.lowest(3)",
        closes: DOWN,
        expected: &[NAN, NAN, 12.0, 11.0, 10.0],
    },
    // min(10, 12) = 10, min(12, 11) = 11, min(11, 14) = 11, min(14, 13) = 13
    Case {
        call: "ta.lowest(close, 2)",
        closes: MIXED,
        expected: &[NAN, 10.0, 11.0, 11.0, 13.0],
    },
    Case {
        call: "ta.lowest(close, 1)",
        closes: DOWN,
        expected: DOWN,
    },
];

#[test]
fn each_required_function_has_a_case() {
    for name in REQUIRED {
        let start = format!("{name}(");
        let count = CASES.iter().filter(|c| c.call.starts_with(&start)).count();
        assert!(count > 0, "{name} has no case");
    }
}

#[test]
fn the_values_agree_with_the_calculation_by_hand() {
    for case in CASES {
        for version in [5, 6] {
            let source = script(version, &format!("plot({})", case.call));
            let output = run(&source, case.closes);
            assert_values(&output.plots[0].values, case.expected, &source);
        }
    }
}
