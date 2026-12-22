//! The study that a script gives: the name, the inputs, the colors, and the clouds.

mod common;

use barscope_core::{
    Color, CompileOptions, CurveStyle, InputDecl, InputKind, InputValue, Language, ScriptEngine,
};
use barscope_pine::PineEngine;
use common::{NAN, assert_plot, assert_values, daily, run, run_on, script};

const CLOSES: [f64; 4] = [14.0, 15.0, 16.0, 17.0];

const BLUE: Color = Color::rgb(0x29, 0x62, 0xFF);

fn inputs(body: &str) -> Vec<InputDecl> {
    let options = CompileOptions {
        name: "Test",
        library: None,
    };
    let script = PineEngine.compile(&script(6, body), &options);
    script.unwrap_or_else(|e| panic!("{e:?}")).inputs().to_vec()
}

#[test]
fn the_name_comes_from_the_script_or_from_the_file() {
    assert_eq!(PineEngine.language(), Language::Pine);
    for (call, expected) in [
        ("indicator(\"Long name\", \"Short\")", "Short"),
        ("indicator(\"Long name\")", "Long name"),
        ("indicator(\"\")", "Test"),
    ] {
        let source = format!("//@version=6\n{call}\nplot(close)");
        assert_eq!(run(&source, &CLOSES).name, expected);
    }
}

#[test]
fn an_empty_series_gives_empty_columns() {
    let body = "a = plot(ta.vwap(close), \"A\")\nb = plot(ta.sma(close, 3), \"B\", color = color.red)\n\
                fill(a, b)\nbgcolor(color.red)\nhline(1)";
    let output = run(&script(6, body), &[]);
    assert_eq!(output.plots.len(), 3);
    assert!(output.plots.iter().all(|plot| plot.values.is_empty()));
    assert!(output.background_colors.is_empty());
}

#[test]
fn each_input_has_a_name_a_kind_and_a_default() {
    let body = "len = input.int(14, \"Length\")\n\
                mult = input.float(2)\n\
                on = input.bool(true, \"On\")\n\
                kind = input.string(\"A\", \"Kind\", options = [\"A\", \"B\"])\n\
                note = input.string(\"x\", \"Note\")\n\
                src = input.source(hl2, \"Source\")\n\
                paint = input.color(color.new(#FF9800, 50), \"Paint\")\n\
                frame = input.timeframe(\"60\", \"Frame\")\n\
                plot(input(3))";
    let text = |text: &str| InputValue::Text(text.to_string());
    let constant = |family: &str| InputKind::Constant(family.to_string());
    let options = InputKind::Enum(vec!["A".to_string(), "B".to_string()]);
    let expected = [
        ("Length", InputKind::Integer, InputValue::Number(14.0)),
        ("mult", InputKind::Number, InputValue::Number(2.0)),
        ("On", InputKind::Bool, InputValue::Bool(true)),
        ("Kind", options, text("A")),
        ("Note", InputKind::Text, text("x")),
        ("Source", InputKind::Price, text("hl2")),
        ("Paint", constant("color"), text("#FF980080")),
        ("Frame", constant("timeframe"), text("60")),
        ("Input 9", InputKind::Integer, InputValue::Number(3.0)),
    ];
    let expected = expected.map(|(name, kind, default)| InputDecl {
        name: name.to_string(),
        kind,
        default,
    });
    assert_eq!(inputs(body), expected);
}

#[test]
fn a_plot_has_one_color_or_a_color_for_each_bar() {
    let (green, red) = (Color::rgb(0x4C, 0xAF, 0x50), Color::rgb(0xF2, 0x36, 0x45));
    let body = "plot(close)\n\
                plot(close, color = close > 0 ? color.green : color.red)\n\
                plot(close, color = close > 15 ? color.green : color.red)";
    let plots = run(&script(6, body), &CLOSES).plots;
    assert_eq!((plots[0].color, plots[0].bar_colors.len()), (BLUE, 0));
    assert_eq!((plots[1].color, plots[1].bar_colors.len()), (green, 0));
    let expected = [Some(red), Some(red), Some(green), Some(green)];
    assert_eq!(plots[2].bar_colors, expected);
}

#[test]
fn red_is_different_in_each_version() {
    let color = |version: u32| {
        let source = script(version, "plot(close, color = color.red)");
        run(&source, &CLOSES).plots[0].color
    };
    assert_eq!(color(5), Color::rgb(0xFF, 0x52, 0x52));
    assert_eq!(color(6), Color::rgb(0xF2, 0x36, 0x45));
}

#[test]
fn bar_colors_go_to_the_background_and_to_the_prices() {
    let body = "bgcolor(close > 15 ? color.new(color.blue, 80) : na)\n\
                barcolor(close > 16 ? color.blue : na, offset = -1)";
    let output = run(&script(6, body), &CLOSES);
    // The alpha is 255 * (1 - 0.8) = 51.
    let light = Some(Color { a: 51, ..BLUE });
    assert_eq!(output.background_colors, [None, None, light, light]);
    assert_eq!(output.price_colors, [None, None, Some(BLUE), None]);
}

#[test]
fn a_fill_is_between_two_plots_or_two_levels() {
    let body = "a = plot(close, display = display.none)\nb = plot(close - 1)\n\
                top = hline(70)\nbottom = hline(30, linestyle = hline.style_dashed)\n\
                fill(a, b, color.blue)\nfill(top, bottom, color = color.new(color.blue, 90))";
    let output = run(&script(6, body), &CLOSES);
    assert!(output.plots[0].hidden && !output.plots[1].hidden);
    assert_eq!(output.plots[3].curve, CurveStyle::MediumDash);
    assert_eq!(output.clouds.len(), 2);
    assert_eq!(output.clouds[0].upper, CLOSES);
    assert_eq!(output.clouds[0].lower, [13.0, 14.0, 15.0, 16.0]);
    assert_eq!(output.clouds[1].upper, [70.0; 4]);
    assert_eq!(output.clouds[1].lower, [30.0; 4]);
}

#[test]
fn two_runs_do_not_share_state() {
    let source = script(6, "var n = 0\nn += 1\nplot(n)");
    let options = CompileOptions {
        name: "Test",
        library: None,
    };
    let compiled = PineEngine.compile(&source, &options).unwrap();
    for _ in 0..2 {
        let output = compiled.run(&daily(&CLOSES), &Default::default()).unwrap();
        assert_values(&output.plots[0].values, &[1.0, 2.0, 3.0, 4.0], &source);
    }
}

#[test]
fn a_new_color_can_have_a_name() {
    let source = script(6, "plot(close, color = input.color(color.blue, \"C\"))");
    let red = Color::rgb(0xF2, 0x36, 0x45);
    for text in ["red", "color.red", "#F23645"] {
        let value = InputValue::Text(text.to_string());
        let output = run_on(&source, &daily(&CLOSES), &[("C", value)]).unwrap();
        assert_eq!(output.plots[0].color, red, "{text}");
    }
}

#[test]
fn a_variable_keeps_its_value_in_a_local_scope() {
    // The loop variable `x` is new in each iteration, and `sum` is global: 0 + 1 + 2 = 3.
    let body = "sum = 0\nfor i = 0 to 2\n    x = i\n    sum += x\nplot(sum)";
    assert_plot(6, body, &[3.0; 5]);
    // `var` in a block starts when the block runs for the first time, at the close 12.
    let body =
        "float first = na\nif close >= 12\n    var start = close\n    first := start\nplot(first)";
    assert_plot(6, body, &[NAN, NAN, 12.0, 12.0, 12.0]);
}

#[test]
fn a_function_reads_the_global_variables_before_it() {
    let body = "base = close * 2\nf(x) => x + base\nplot(f(1))";
    assert_plot(5, body, &[21.0, 23.0, 25.0, 27.0, 29.0]);
}

#[test]
fn a_switch_on_a_text_selects_an_average() {
    let body = "kind = input.string(\"EMA\", \"Kind\", options = [\"SMA\", \"EMA\"])\n\
                average = switch kind\n    \"SMA\" => ta.sma(close, 3)\n    \"EMA\" => ta.ema(close, 3)\n\
                plot(average)";
    assert_plot(6, body, &[10.0, 10.5, 11.25, 12.125, 13.0625]);
}

#[test]
fn an_array_is_an_error() {
    for body in [
        "x = array.new_float(0)",
        "f() =>\n    var float[] a = na\n    a",
    ] {
        assert!(run_on(&script(5, body), &daily(&CLOSES), &[]).is_err());
    }
}
