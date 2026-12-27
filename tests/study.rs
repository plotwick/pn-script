//! The study that a script gives: the name, the inputs, the colors, and the clouds.

mod common;

use std::sync::Arc;

use common::{NAN, assert_plot, assert_values, daily, errors, run, run_on, script};
use pinescript::PineEngine;
use study_core::{
    BarSeries, Color, CompileOptions, CompiledScript, CurveStyle, DrawObject, FontSize, InputDecl,
    InputKind, InputValue, InputValues, Language, LoadedData, ScriptEngine, SeriesRequest,
    TimeFrame,
};

const CLOSES: [f64; 4] = [14.0, 15.0, 16.0, 17.0];

const BLUE: Color = Color::rgb(0x29, 0x62, 0xFF);

fn compile(source: &str) -> Box<dyn CompiledScript> {
    let options = CompileOptions {
        name: "Test",
        library: None,
    };
    let script = PineEngine.compile(source, &options);
    script.unwrap_or_else(|e| panic!("{e:?}"))
}

fn inputs(body: &str) -> Vec<InputDecl> {
    compile(&script(6, body)).inputs().to_vec()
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
    assert_plot(6, body, &[NAN, NAN, 11.0, 12.0, 13.0]);
}

#[test]
fn two_variables_can_have_the_same_array() {
    let body = "a = array.from(1, 2)\nb = a\nc = a.copy()\nb.push(3)\narray.push(b, 4)\n\
                plot(a.size() * 10 + c.size())";
    assert_plot(6, body, &[42.0; 5]);
    let body = "a = array.new<float>()\nb = a\nplot(a == b ? 1 : 0)\nplot(a != a.copy() ? 1 : 0)";
    let output = run(&script(6, body), &CLOSES);
    assert_values(&output.plots[0].values, &[1.0; 4], "the same array");
    assert_values(&output.plots[1].values, &[1.0; 4], "a copy");
}

#[test]
fn a_function_changes_the_array_of_its_caller() {
    let body = "add(float[] list, x) =>\n    list.push(x)\n    list.size()\n\
                var a = array.new_float()\nplot(add(a, close))";
    assert_plot(5, body, &[1.0, 2.0, 3.0, 4.0, 5.0]);
}

#[test]
fn a_loop_over_an_array_changes_a_variable_before_it() {
    // The value 0 of the declaration is not a constant, because the loop changes it.
    let body = "sum = 0.0\nfor x in array.from(1, 2, 3)\n    sum += x\nplot(sum)";
    assert_plot(6, body, &[6.0; 5]);
    let body = "sum = 0\nfor [i, x] in array.from(5, 6, 7)\n    sum := sum * 10 + i\nplot(sum)";
    assert_plot(5, body, &[12.0; 5]);
}

#[test]
fn break_and_continue_leave_a_loop_over_an_array() {
    let body = "sum = 0\nfor x in array.from(1, 2, 3, 4)\n    if x == 2\n        continue\n    \
                if x == 4\n        break\n    sum += x\nplot(sum)";
    assert_plot(6, body, &[4.0; 5]);
}

#[test]
fn a_loop_uses_the_new_size_of_its_array() {
    // The first iteration adds an item, and the loop also reads it.
    let body = "a = array.from(1, 2)\nn = 0\nfor [i, x] in a\n    if i == 0\n        \
                a.push(9)\n    n += x\nplot(n)";
    assert_plot(6, body, &[12.0; 5]);
}

#[test]
fn a_loop_over_an_array_has_a_value() {
    let body = "last = for x in array.from(1, 2, 3)\n    x * 2\nplot(last)";
    assert_plot(6, body, &[6.0; 5]);
    let body = "last = for x in array.new_int()\n    x\nplot(last)";
    assert_plot(6, body, &[NAN; 5]);
}

#[test]
fn an_array_variable_has_a_history() {
    // Each bar has a new array, so the old one keeps its item.
    let body = "a = array.new<float>(1, close)\nb = a[1]\nplot(na(b) ? 0 : b.get(0))";
    assert_plot(6, body, &[0.0, 10.0, 11.0, 12.0, 13.0]);
}

#[test]
fn a_namespace_wins_over_a_variable_with_the_same_name() {
    let body = "var label = label.new(bar_index, close, style = label.style_none)\n\
                label.set_xy(label, bar_index, close)\nvar array = array.new_int()\n\
                array.push(array, 1)\nplot(array.size(array))";
    let output = run(&script(6, body), &[1.0, 2.0]);
    assert_values(&output.plots[0].values, &[1.0, 2.0], "the sizes");
    assert_eq!(output.objects.len(), 1);
}

#[test]
fn a_method_finds_the_type_of_a_value_during_the_run() {
    // The variable `x` has no type at the first method call.
    let body = "var x = na\nx.delete()\nx := line.new(bar_index, close, bar_index, close)\n\
                y = if close > 0\n    1\nelse\n    line.all\nplot(line.all.size())";
    assert_plot(6, body, &[1.0; 5]);
    let body = "f(x) =>\n    x.delete()\n    x.unknown_method(1, 2)\nplot(1)";
    let errors = errors(&script(6, body));
    assert_eq!(errors.len(), 1, "{errors:?}");
    let message = "the method 'unknown_method' is not supported";
    assert_eq!(errors[0].message, message);
}

#[test]
fn an_object_function_does_nothing_with_na() {
    let body = "line a = na\nvar b = na\na.set_x1(1)\nline.delete(a)\nb.delete()\n\
                label.set_text(label(na), \"x\")\nplot(a.get_y1())\nplot(b.get_x())";
    let output = run(&script(6, body), &[1.0]);
    assert!(output.plots.iter().all(|plot| plot.values[0].is_nan()));
    assert_eq!(output.objects, []);
}

#[test]
fn a_deleted_object_ignores_a_change() {
    let body = "x = label.new(0, 1.0, \"a\")\nx.delete()\nlabel.set_text(x, \"b\")\nx.delete()\n\
                plot(na(x.get_y()) and na(x.copy()) ? 1 : 0)";
    let output = run(&script(5, body), &[1.0, 2.0]);
    assert_values(&output.plots[0].values, &[1.0, 1.0], "the getters");
    assert_eq!(output.objects, []);
}

#[test]
fn many_array_calls_on_one_bar_are_not_slow() {
    let body = "a = array.new<int>()\nfor i = 1 to 10000\n    a.push(i)\nplot(a.sum())";
    assert_plot(6, body, &[50_005_000.0; 5]);
}

#[test]
fn the_script_can_select_the_count_of_objects() {
    let source = |setting: &str| {
        format!(
            "//@version=6\nindicator(\"T\"{setting})\nfor i = 0 to 600\n    \
             line.new(i, 0, i, 1)\nplot(line.all.size())"
        )
    };
    for (setting, expected) in [
        ("", 50),
        (", max_lines_count = 7", 7),
        (", max_labels_count = 7", 50),
        (", max_lines_count = 500", 500),
        // The possible values are 1 to 500.
        (", max_lines_count = 501", 500),
    ] {
        let output = run(&source(setting), &[1.0]);
        assert_eq!(output.objects.len(), expected, "{setting}");
        assert_eq!(output.plots[0].values, [expected as f64]);
    }
}

#[test]
fn the_output_has_boxes_then_lines_then_labels() {
    let body = "label.new(0, 1, \"A\")\nline.new(0, 1, 1, 2)\nbox.new(0, 2, 1, 1)\n\
                label.new(0, 2, \"B\")\nbox.new(0, 3, 1, 1)";
    let output = run(&script(6, body), &[1.0]);
    let names = output.objects.iter().map(|object| match object {
        DrawObject::Box { top, .. } => format!("box {top}"),
        DrawObject::Line { y1, .. } => format!("line {y1}"),
        DrawObject::Label { text, .. } => format!("label {text}"),
    });
    let names: Vec<String> = names.collect();
    assert_eq!(names, ["box 2", "box 3", "line 1", "label A", "label B"]);
}

#[test]
fn an_object_with_no_position_does_not_show() {
    let body = "line.new(na, 1, 1, 2)\nline.new(0, na, 1, 2)\nbox.new(0, 1, 1, na)\n\
                label.new(0, na, \"price\")\nlabel.new(0, na, \"above\", yloc = yloc.abovebar)";
    let objects = run(&script(6, body), &[1.0]).objects;
    assert_eq!(objects.len(), 1);
    assert!(matches!(&objects[0], DrawObject::Label { text, .. } if text == "above"));
}

#[test]
fn the_default_text_color_of_a_label_depends_on_the_version() {
    for (version, expected) in [
        (5, Color::rgb(0x36, 0x3A, 0x45)),
        (6, Color::rgb(255, 255, 255)),
    ] {
        let objects = run(&script(version, "label.new(0, 1)"), &[1.0]).objects;
        let DrawObject::Label {
            text_color, color, ..
        } = &objects[0]
        else {
            panic!("{objects:?}");
        };
        assert_eq!(*text_color, expected);
        assert_eq!(*color, BLUE);
    }
}

#[test]
fn a_color_that_is_na_is_transparent() {
    let body = "box.new(0, 2, 1, 1, border_color = na, bgcolor = color(na), border_width = 0)";
    let objects = run(&script(6, body), &[1.0]).objects;
    let DrawObject::Box {
        border_color,
        bg_color,
        border_width,
        ..
    } = &objects[0]
    else {
        panic!("{objects:?}");
    };
    assert_eq!((border_color.a, bg_color.a, *border_width), (0, 0, 0));
}

#[test]
fn a_text_size_can_be_a_number_in_version_6() {
    let body = "label.new(0, 1, size = 8)\nlabel.new(0, 1, size = size.normal)\n\
                x = label.new(0, 1)\nx.set_size(24)";
    let objects = run(&script(6, body), &[1.0]).objects;
    let sizes = objects.iter().map(|object| match object {
        DrawObject::Label { size, .. } => *size,
        other => panic!("{other:?}"),
    });
    let sizes: Vec<FontSize> = sizes.collect();
    assert_eq!(sizes, [FontSize::Small, FontSize::Medium, FontSize::Large]);
    assert!(run_on(&script(5, "label.new(0, 1, size = 8)"), &daily(&[1.0]), &[]).is_err());
}

#[test]
fn an_array_keeps_the_ids_of_deleted_objects() {
    let body = "a = array.new<line>()\na.push(line.new(0, 1, 2, 3))\na.push(line.new(0, 1, 2, 3))\n\
                a.first().delete()\nplot(a.size() * 10 + line.all.size())\nplot(a.first().get_x2())\n\
                line.delete(a.last())";
    let output = run(&script(6, body), &[1.0, 2.0]);
    assert_values(&output.plots[0].values, &[21.0, 21.0], "the counts");
    assert!(output.plots[1].values[0].is_nan());
    assert_eq!(output.objects, []);
}

#[test]
fn a_split_gives_the_parts_of_a_string() {
    let count = |call: &str| {
        let output = run(&script(6, &format!("plot({call})")), &[1.0]);
        output.plots[0].values[0]
    };
    assert_eq!(count("str.split(\"a,b,\", \",\").size()"), 3.0);
    assert_eq!(count("str.split(\"abc\", \",\").size()"), 1.0);
    assert_eq!(count("str.split(\"abc\", \"\").size()"), 3.0);
    assert_eq!(
        count("str.length(str.split(\"a, bc\", \", \").get(1))"),
        2.0
    );
}

fn request(symbol: Option<&str>, timeframe: Option<TimeFrame>) -> SeriesRequest {
    SeriesRequest {
        symbol: symbol.map(str::to_string),
        timeframe,
    }
}

#[test]
fn the_requests_of_a_script_depend_on_its_inputs() {
    let body = "tf = input.timeframe(\"D\", \"TF\")\n\
                f() => request.security(\"NYSE:A\", \"60\", close)\n\
                unused() => request.security(\"B\", \"D\", close)\n\
                plot(request.security(syminfo.tickerid, tf, close))\n\
                plot(request.security(\"\", tf, open) + f() + f())\n\
                plot(request.security(\"\", timeframe.period, close))";
    let script = compile(&script(6, body));
    let hour = request(Some("A"), Some(TimeFrame::Hour(1)));
    let requests = |inputs: &[(&str, &str)]| {
        let inputs = inputs.iter().map(|(name, value)| {
            let value = InputValue::Text(value.to_string());
            (name.to_string(), value)
        });
        script.data_requests(&inputs.collect::<InputValues>())
    };
    let day = request(None, Some(TimeFrame::Day));
    assert_eq!(requests(&[]), [day, hour.clone()]);
    let week = request(None, Some(TimeFrame::Week));
    assert_eq!(requests(&[("tf", "W")]), [week, hour.clone()]);
    // The run reports this error.
    assert_eq!(requests(&[("TF", "2D")]), [hour]);
}

#[test]
fn the_chart_answers_a_request_for_its_own_series() {
    // The host does not load these series, because each one is equal to the daily chart `TEST`.
    let body = "plot(request.security(\"test\", \"1D\", close[1]))\n\
                plot(request.security(\"X:TEST\", \"1440\", ta.sma(close, 2)))";
    let output = run(&script(6, body), &CLOSES);
    assert_values(
        &output.plots[0].values,
        &[NAN, 14.0, 15.0, 16.0],
        "close[1]",
    );
    assert_values(&output.plots[1].values, &[NAN, 14.5, 15.5, 16.5], "sma");
}

/// Runs a script on the daily chart `TEST` with a second symbol `B` that has the closes 1 to 4.
fn with_other(source: &str) -> Vec<Vec<f64>> {
    let other = BarSeries {
        symbol: "B".to_string(),
        ..daily(&[1.0, 2.0, 3.0, 4.0]).0
    };
    let others = vec![(request(Some("B"), None), other)];
    let data = LoadedData::new(Arc::new(daily(&CLOSES).0), others);
    let output = run_on(source, &data, &[]).unwrap_or_else(|errors| panic!("{errors:?}"));
    output.plots.into_iter().map(|plot| plot.values).collect()
}

#[test]
fn only_dynamic_requests_run_a_different_request() {
    let body = "own = request.security(\"\", \"\", close)\n\
                plot(request.security(\"B\", \"\", own))";
    let closes = [1.0, 2.0, 3.0, 4.0];
    assert_values(&with_other(&script(6, body))[0], &closes, "version 6");
    assert_values(&with_other(&script(5, body))[0], &[NAN; 4], "version 5");
    let source = script(6, body).replace("(\"T\")", "(\"T\", dynamic_requests = false)");
    assert_values(&with_other(&source)[0], &[NAN; 4], "not dynamic");
}

#[test]
fn a_request_does_not_depend_on_the_conditions_around_it() {
    // Each condition is true for `TEST` and false for `B`, or the other way.
    let body = "isChart = syminfo.ticker == \"TEST\"\n\
                get(x) => request.security(\"B\", \"\", x)\n\
                a = 0.0\n\
                if not isChart\n    a := -1\n\
                else if close > 0\n    [x, y] = [close, 10]\n    a := get(x * y)\n\
                b = switch\n    isChart => request.security(\"B\", \"\", close)\n    => -1\n\
                c = isChart and request.security(\"B\", \"\", close > 2)\n\
                plot(a)\nplot(b)\nplot(c ? 1 : 0)";
    let plots = with_other(&script(6, body));
    assert_values(&plots[0], &[10.0, 20.0, 30.0, 40.0], "if");
    assert_values(&plots[1], &[1.0, 2.0, 3.0, 4.0], "switch");
    assert_values(&plots[2], &[0.0, 0.0, 1.0, 1.0], "and");
}

#[test]
fn a_compound_assignment_can_have_the_only_request() {
    let closes = [1.0, 2.0, 3.0, 4.0];
    let body = "x = 0.0\nx += request.security(\"B\", \"\", close)\nplot(x)";
    // The condition is false for `B`.
    let guarded = "x = 0.0\nif syminfo.ticker == \"TEST\"\n    twice = close * 2\n    \
                   x += request.security(\"B\", \"\", twice) / 2\nplot(x)";
    for version in [5, 6] {
        assert_values(&with_other(&script(version, body))[0], &closes, "global");
        assert_values(&with_other(&script(version, guarded))[0], &closes, "if");
    }
}

#[test]
fn an_error_that_a_condition_prevents_is_not_an_error_of_the_request() {
    let body = "a = array.new<float>()\n\
                if syminfo.ticker == \"TEST\"\n    a.push(1)\n\
                else\n    runtime.error(\"wrong symbol\")\n\
                x = a.size() > 0 ? request.security(\"B\", \"\", a.get(0)) : 5\n\
                plot(nz(x, 7))";
    assert_values(&with_other(&script(6, body))[0], &[7.0; 4], "guard");
}

#[test]
fn a_result_of_a_request_has_a_history() {
    let body = "plot(request.security(\"B\", \"\", close)[1])\n\
                x = request.security(\"B\", \"\", 1)\nplot(x[1])";
    let plots = with_other(&script(6, body));
    assert_values(&plots[0], &[NAN, 1.0, 2.0, 3.0], "history");
    // The result is not a constant, although the expression is one.
    assert_values(&plots[1], &[NAN, 1.0, 1.0, 1.0], "constant");
}

#[test]
fn a_call_that_fails_on_many_bars_keeps_its_frame() {
    // The condition is false for `B`, so each of its bars has an error in the call. A new frame for
    // each of them would be more than the limit of 10,000, and the late call of `g` would fail.
    let body = "a = array.new<float>()\n\
                if syminfo.ticker == \"TEST\"\n    a.push(1)\n\
                f(x) => request.security(\"B\", \"\", close + nz(x))\n\
                x = a.size() > 0 ? f(a.get(0)) : 5\n\
                g(x) => x[1]\n\
                late = bar_index > 10100 ? g(close) : 0\n\
                plot(request.security(\"B\", \"\", late))";
    let chart = daily(&[1.0; 10_200]).0;
    let other = BarSeries {
        symbol: "B".to_string(),
        ..chart.clone()
    };
    let others = vec![(request(Some("B"), None), other)];
    let data = LoadedData::new(Arc::new(chart), others);
    let source = script(6, body);
    let output = run_on(&source, &data, &[]).unwrap_or_else(|errors| panic!("{errors:?}"));
    assert_eq!(output.plots[0].values[10_150], 1.0);
}

#[test]
fn a_daily_bar_at_midnight_in_utc_has_the_utc_date() {
    // The first bar of `daily` is Monday, 2025-01-06, at midnight in New York, 5 hours after
    // midnight in UTC. Monday is day 2.
    let mut chart = daily(&[1.0, 2.0]).0;
    let source = script(
        6,
        "plot(dayofmonth)\nplot(dayofweek)\nplot(dayofweek(time))",
    );
    for shift in [0, 5 * 60 * 60 * 1000] {
        chart.bars.iter_mut().for_each(|bar| bar.time -= shift);
        let data = LoadedData::new(Arc::new(chart.clone()), vec![]);
        let plots = run_on(&source, &data, &[]).unwrap().plots;
        assert_values(&plots[0].values, &[6.0, 7.0], "dayofmonth");
        assert_values(&plots[1].values, &[2.0, 3.0], "dayofweek");
        assert_values(&plots[2].values, &[2.0, 3.0], "dayofweek(time)");
    }
    // An hourly bar at that time is in the evening of the day before.
    chart.timeframe = TimeFrame::Hour(1);
    let data = LoadedData::new(Arc::new(chart), vec![]);
    let plots = run_on(&source, &data, &[]).unwrap().plots;
    assert_eq!((plots[0].values[0], plots[1].values[0]), (5.0, 1.0));
}

#[test]
fn a_time_out_of_range_has_no_date() {
    // Each time is in range in UTC, but not in the time zone.
    let body = "plot(year(-8334601228800000))\n\
                plot(hour(8210266876799999, \"UTC+14\"))\n\
                plot(year(time - 9000000000000000))";
    for plot in run(&script(6, body), &[1.0]).plots {
        assert_values(&plot.values, &[NAN], &plot.name);
    }
}

#[test]
fn the_sign_of_a_loop_step_has_no_effect() {
    // 3 + 2 + 1 + 0 = 6, and 3 + 1 = 4
    for version in [5, 6] {
        for (step, sum) in [("-1", 6.0), ("1", 6.0), ("-2", 4.0), ("-2.0", 4.0)] {
            let body = format!("s = 0.0\nfor i = 3 to 0 by {step}\n    s += i\nplot(s)");
            let source = script(version, &body);
            assert_values(&run(&source, &[1.0]).plots[0].values, &[sum], &source);
        }
    }
}

#[test]
fn a_float_constant_of_version_5_has_a_fraction() {
    // The type of the left operand is float, although its value has no fraction.
    for (value, expected) in [
        ("(true ? 1 : 2.5) / 2", 0.5),
        ("math.max(3, 2.5) / 2", 1.5),
        ("nz(5, 2.5) / 2", 2.5),
        ("(true ? 1 : 2) / 2", 0.0),
    ] {
        assert_plot(5, &format!("plot({value})"), &[expected; 5]);
    }
}

#[test]
fn a_long_chain_of_operators_runs() {
    // The closes go from 10 to 14.
    let sum = vec!["close"; 900].join(" + ");
    let expected = [9_000.0, 9_900.0, 10_800.0, 11_700.0, 12_600.0];
    assert_plot(6, &format!("plot({sum})"), &expected);
    // The first number that is more than the close is the close plus 1.
    let chain: String = (0..450).map(|i| format!("close < {i} ? {i} : ")).collect();
    let expected = [11.0, 12.0, 13.0, 14.0, 15.0];
    assert_plot(6, &format!("plot({chain}0)"), &expected);
    // Each `and` has a new condition.
    let all: Vec<String> = (0..400).map(|i| format!("close != {i}.5")).collect();
    assert_plot(
        6,
        &format!("plot({} ? 1 : 0)", all.join(" and ")),
        &[1.0; 5],
    );
}

#[test]
fn a_chain_with_a_request_in_its_last_part_runs() {
    let chain: String = (0..300)
        .map(|i| format!("close == -{i} ? {i} : "))
        .collect();
    let sum = "0 + ".repeat(300);
    let request = "request.security(\"B\", \"\", close)";
    for body in [format!("{chain}{request}"), format!("{sum}{request}")] {
        let plots = with_other(&script(6, &format!("plot({body})")));
        assert_values(&plots[0], &[1.0, 2.0, 3.0, 4.0], "chain");
    }
}

#[test]
fn many_plots_with_one_title_have_different_names() {
    // A search from the first number for each name needs minutes for this script.
    let source = script(6, &"plot(close)\n".repeat(8_000));
    let plots = run(&source, &[1.0]).plots;
    assert_eq!((&*plots[0].name, &*plots[1].name), ("Plot", "Plot #2"));
    assert_eq!(plots[7_999].name, "Plot #8000");
    // A title that is also the next number does not come two times.
    let body = "plot(1, \"A\")\nplot(1, \"A #2\")\nplot(1, \"A\")\nplot(1, \"A #2\")";
    let plots = run(&script(6, body), &[1.0]).plots;
    let names: Vec<_> = plots.iter().map(|plot| plot.name.as_str()).collect();
    assert_eq!(names, ["A", "A #2", "A #3", "A #2 #2"]);
}

#[test]
fn an_expression_with_a_history_has_a_value_on_each_bar() {
    // The closes go from 10 to 14, and the condition is true at bars 0, 2, and 4. TradingView gives
    // the value of the bar before for `?:` and for `and`, and the last value of the branch for `if`.
    let source = script(
        6,
        "r = bar_index % 2 == 0\nplot(r ? (close + 1)[1] : na)\n\
         plot(r and (close + 1)[1] > 0 ? 1 : 0)\n\
         f(x) => r ? (x + 1)[1] : na\nplot(f(close))\n\
         float o = na\nif r\n    o := (close + 1)[1]\nplot(o)\n\
         plot(r ? ta.sma(close, 2)[1] : na)\nplot(r ? ta.sma(close, 2) : na)",
    );
    let plots = run(&source, &[10.0, 11.0, 12.0, 13.0, 14.0]).plots;
    let each_bar = [NAN, NAN, 12.0, NAN, 14.0];
    assert_values(&plots[0].values, &each_bar, "?:");
    assert_values(&plots[1].values, &[0.0, 0.0, 1.0, 0.0, 1.0], "and");
    assert_values(&plots[2].values, &each_bar, "a function");
    // Bar 1 has no value of its own, so the value is from bar 0.
    assert_values(&plots[3].values, &[NAN, NAN, 11.0, NAN, 13.0], "if");
    // The averages of bars 1 and 3 are 10.5 and 12.5.
    assert_values(
        &plots[4].values,
        &[NAN, NAN, 10.5, NAN, 12.5],
        "ta.sma with []",
    );
    // With no `[]`, the average uses only the bars 0, 2, and 4.
    assert_values(&plots[5].values, &[NAN, NAN, 11.0, NAN, 13.0], "ta.sma");
}

#[test]
fn a_function_accepts_the_result_of_a_division_by_zero() {
    // These values come from TradingView.
    let body = "z = bar_index * 0\nplot(1 / math.max(7 / z, 1))\nplot(1 / math.log(z))\n\
                plot(nz(7 / z, 3))\nplot(na(7 / z) ? 1 : 0)\nplot(7 / z)\nplot(ta.sma(7 / z, 1))";
    let plots = run(&script(6, body), &[1.0]).plots;
    let values: Vec<f64> = plots.iter().map(|plot| plot.values[0]).collect();
    assert_values(&values, &[0.0, 0.0, 3.0, 1.0, NAN, NAN], body);
}
