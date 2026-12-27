//! The code, the line, the column, and the message of each kind of error.
//!
//! A column counts characters, as in the thinkScript diagnostics.

mod common;

use common::{daily, errors, one_error, run, run_on, script};
use study_core::DiagnosticCode::{Runtime, Semantic, Syntax, Unsupported};
use study_core::{InputValue, Severity};

/// Checks a one-line body, which is on line 3.
#[track_caller]
fn semantic(version: u32, body: &str, column: u32, message: &str) {
    one_error(&script(version, body), Semantic, 3, column, message);
}

#[track_caller]
fn unsupported(body: &str, column: u32, feature: &str) {
    let message = format!("{feature} is not supported");
    one_error(&script(6, body), Unsupported, 3, column, &message);
}

#[track_caller]
fn runtime(body: &str, column: u32, message: &str) {
    one_error(&script(6, body), Runtime, 3, column, message);
}

#[test]
fn a_syntax_error_has_the_position_of_the_wrong_token() {
    let source = script(6, "x = \nplot(close)");
    let message = "expected an expression but found the end of the line";
    one_error(&source, Syntax, 3, 4, message);
    let source = script(6, "x = close +* 2");
    let message = "expected an expression but found '*'";
    one_error(&source, Syntax, 3, 12, message);
    let source = script(6, "if close > 1\nplot(close)");
    let message = "expected an indented block but found 'plot'";
    one_error(&source, Syntax, 4, 1, message);
    let source = script(6, "plot(close");
    let message = "expected ',' or ')' but found the end of the line";
    one_error(&source, Syntax, 3, 11, message);
}

#[test]
fn each_line_with_a_syntax_error_has_one_diagnostic() {
    let source = script(
        6,
        "a = )\nb = 1\nc = 1 1\nif b\n    d = ]\n    e = 1\nf = [",
    );
    let lines: Vec<u32> = errors(&source).iter().map(|error| error.line).collect();
    assert_eq!(lines, [3, 5, 7, 9]);
}

#[test]
fn a_column_counts_characters() {
    let source = script(6, "x = \"\u{e9}\u{4e2d}\" + foo");
    one_error(&source, Semantic, 3, 12, "unknown name 'foo'");
    let source = script(6, "x = \"\u{e9}\" + )");
    let message = "expected an expression but found ')'";
    one_error(&source, Syntax, 3, 11, message);
}

#[test]
fn windows_line_ends_do_not_change_the_position() {
    let source = script(6, "x = 1\ny = foo").replace('\n', "\r\n");
    one_error(&source, Semantic, 4, 5, "unknown name 'foo'");
}

#[test]
fn an_error_on_a_wrapped_line_has_its_own_line() {
    let source = script(6, "x = close +\n  open +\n  foo");
    one_error(&source, Semantic, 5, 3, "unknown name 'foo'");
    let source = script(6, "plot(\n    close,\n    color = foo)");
    one_error(&source, Semantic, 5, 13, "unknown name 'foo'");
}

#[test]
fn an_error_in_a_block_with_tabs_counts_a_tab_as_one_character() {
    let source = script(6, "x = 0\nif close > 1\n\tx := foo");
    one_error(&source, Semantic, 5, 7, "unknown name 'foo'");
}

#[test]
fn an_unknown_name_has_its_position() {
    let source = script(6, "// a\n\nlen = 3+foo");
    one_error(&source, Semantic, 5, 9, "unknown name 'foo'");
    semantic(6, "x = foo(1)", 5, "unknown function 'foo'");
    semantic(6, "x = color.pink", 5, "unknown name 'color.pink'");
    semantic(6, "float x = y + 1", 11, "unknown name 'y'");
    semantic(6, "number x = 1", 1, "unknown type 'number'");
    semantic(6, "x = x[1] + 1", 5, "unknown name 'x'");
}

#[test]
fn an_error_does_not_cause_a_second_one() {
    let source = script(6, "a = foo\nb = a + 1\nplot(ta.sma(b, 3))\nplot(b ? 1 : 2)");
    one_error(&source, Semantic, 3, 5, "unknown name 'foo'");
}

#[test]
fn a_name_has_one_declaration_in_a_scope() {
    let message = "the name 'x' already has a declaration";
    one_error(&script(6, "x = 1\nx = 2"), Semantic, 4, 1, message);
    // A local scope can use the name again.
    run(
        &script(6, "x = 1\nif close > 1\n    x = 2\nplot(x)"),
        &[1.0],
    );
}

#[test]
fn a_reassignment_needs_a_variable_that_can_change() {
    semantic(6, "x := 1", 1, "the variable 'x' has no declaration");
    semantic(
        6,
        "close := 1",
        1,
        "the built-in variable 'close' cannot change",
    );
    let source = script(6, "var n = 0\nf() =>\n    n := 1\nplot(f())");
    let message = "a function cannot change the global variable 'n'";
    one_error(&source, Semantic, 5, 5, message);
    let source = script(6, "f(x) =>\n    x := 1\nplot(f(1))");
    let message = "the parameter 'x' cannot change";
    one_error(&source, Semantic, 4, 5, message);
}

#[test]
fn a_function_cannot_call_itself() {
    let source = script(6, "f(x) => x > 0 ? f(x - 1) : 0\nplot(f(3))");
    one_error(&source, Semantic, 3, 17, "the function 'f' calls itself");
    // A function sees only the functions before it.
    let source = script(6, "f(x) => g(x)\ng(x) => x\nplot(f(3))");
    one_error(&source, Semantic, 3, 9, "unknown function 'g'");
}

#[test]
fn a_function_that_no_line_calls_is_also_checked() {
    let source = script(6, "f(x) =>\n    x + foo\nplot(close)");
    one_error(&source, Semantic, 4, 9, "unknown name 'foo'");
}

#[test]
fn a_plot_must_be_in_the_global_scope() {
    let source = script(6, "if close > 1\n    plot(close)");
    let message = "the call of 'plot' must be in the global scope";
    one_error(&source, Semantic, 4, 5, message);
    let source = script(6, "f() => hline(1)\nf()");
    let message = "the call of 'hline' must be in the global scope";
    one_error(&source, Semantic, 3, 8, message);
    let source = script(6, "x = close > 1 ? plot(1) : plot(2)");
    assert_eq!(errors(&source).len(), 2);
}

#[test]
fn a_call_must_have_the_correct_arguments() {
    semantic(
        6,
        "x = ta.sma(close)",
        5,
        "the call of 'ta.sma' has no argument 'length'",
    );
    semantic(
        6,
        "x = math.abs(1, 2)",
        5,
        "the function 'math.abs' accepts 1 argument, but it has 2",
    );
    semantic(
        6,
        "plot(close, colour = color.red)",
        13,
        "the function 'plot' has no parameter 'colour'",
    );
    semantic(
        6,
        "x = ta.sma(close, \"3\")",
        19,
        "the argument 'length' of 'ta.sma' must be a number, but it is a string",
    );
    semantic(
        6,
        "x = ta.sma(source = close, 3)",
        28,
        "an argument with no name must be before the named arguments",
    );
    semantic(
        6,
        "plot(close, style = shape.flag)",
        21,
        "the argument 'style' of 'plot' must be a constant of plot.style, but it is a constant",
    );
    let source = script(6, "f(a, b = 1) => a + b\nplot(f())");
    let message = "the call of 'f' has no argument 'a'";
    one_error(&source, Semantic, 4, 6, message);
}

#[test]
fn an_argument_can_be_there_two_times_only_in_version_5() {
    let body = "plot(close, title = \"A\", title = \"B\")";
    semantic(
        6,
        body,
        34,
        "the argument 'title' is in this call two times",
    );
    assert_eq!(run(&script(5, body), &[1.0]).plots[0].name, "A");
}

#[test]
fn an_operator_must_agree_with_its_operands() {
    semantic(
        6,
        "x = close + true",
        5,
        "the operator '+' does not accept a float and a bool",
    );
    semantic(
        6,
        "x = -\"a\"",
        5,
        "the operator '-' does not accept a string",
    );
    semantic(
        6,
        "x = close > 1 ? \"a\" : 1",
        5,
        "the two values of '?:' have different types: string and int",
    );
    let source = script(6, "x = 1\nx := \"a\"");
    let message = "the int variable 'x' cannot get a string";
    one_error(&source, Semantic, 4, 6, message);
    semantic(
        6,
        "string x = 1",
        12,
        "the string variable 'x' cannot get an int",
    );
}

#[test]
fn version_6_has_stricter_rules_for_bools() {
    let cases = [
        (
            "x = bar_index ? 1 : 2",
            5,
            "a condition must be a bool in version 6, but it is an int",
        ),
        ("bool x = na", 10, "a bool cannot be na in version 6"),
        (
            "x = na(close > 1)",
            5,
            "'na' does not accept a bool in version 6",
        ),
        ("x = true[1]", 5, "a constant has no history in version 6"),
    ];
    for (body, column, message) in cases {
        semantic(6, body, column, message);
        run(&script(5, body), &[1.0, 2.0]);
    }
}

#[test]
fn the_history_operator_is_used_one_time() {
    let message = "a value can have only one history operator, for example x[3]";
    semantic(6, "x = close[1][2]", 5, message);
}

#[test]
fn loops_and_their_words() {
    semantic(6, "break", 1, "'break' must be in a loop");
    semantic(6, "x = close, continue", 12, "'continue' must be in a loop");
}

#[test]
fn the_indicator_call_is_necessary_and_constant() {
    let message = "a script must have a call of indicator()";
    one_error("//@version=6\nplot(close)", Semantic, 1, 1, message);
    let message = "a script can have only one call of indicator()";
    semantic(6, "indicator(\"B\")", 1, message);
    let source = "//@version=6\nindicator(\"A\", overlay = close > 1)";
    let message = "the argument 'overlay' of 'indicator' must be a constant";
    one_error(source, Semantic, 2, 26, message);
    semantic(
        6,
        "x = input.int(bar_index)",
        15,
        "the argument 'defval' of 'input.int' must be a constant",
    );
    semantic(
        6,
        "x = input.source(close + 1)",
        18,
        "the default of input.source must be a price, for example close",
    );
}

#[test]
fn a_strategy_is_not_supported() {
    let source = "//@version=6\nstrategy(\"x\")\nplot(close)";
    one_error(source, Unsupported, 2, 1, "strategy is not supported");
}

#[test]
fn the_message_names_the_feature() {
    let source = script(6, "a = 1\nb = 2\nc = 3\nd = 4\nt = table.all");
    one_error(&source, Unsupported, 7, 5, "table.all is not supported");
    unsupported("x = array.new<table>(0)", 15, "array of tables");
    unsupported("matrix<float> x = na", 1, "matrix");
    unsupported("map<string, float> x = na", 1, "map");
    unsupported("linefill[] x = na", 1, "linefill");
    unsupported(
        "x = array.covariance(array.from(1), array.from(2))",
        5,
        "array.covariance",
    );
    unsupported("x = array.from(1), y = x.range()", 26, "array.range");
    unsupported(
        "x = request.security_lower_tf(\"A\", \"1\", close)",
        5,
        "request.security_lower_tf",
    );
    unsupported("x = request.dividends(\"A\")", 5, "request.dividends");
    unsupported("x = ticker.new(\"A\", \"B\")", 5, "ticker.new");
    unsupported("x = ta.alma(close, 9, 0.85, 6)", 5, "ta.alma");
    unsupported("x = math.random()", 5, "math.random");
    unsupported("x = str.match(\"a\", \"b\")", 5, "str.match");
    unsupported("x = syminfo.currency", 5, "syminfo.currency");
    unsupported("x = time(\"D\")", 5, "time()");
    unsupported(
        "plotcandle(open, high, low, close, force_overlay=true)",
        50,
        "force_overlay",
    );
    unsupported("plot(close, force_overlay = true)", 29, "force_overlay");
    unsupported("import a/b/1 as c", 1, "import");
    let source = script(6, "f(x) => x\nf(x, y) => x");
    let message = "function overloading is not supported";
    one_error(&source, Unsupported, 4, 1, message);
}

#[test]
fn a_request_needs_a_constant_symbol_and_time_frame() {
    let message = "request.security needs a constant symbol and time frame";
    let error = |body: &str, line, column| {
        one_error(&script(6, body), Unsupported, line, column, message);
    };
    let symbol = "s = close > open ? \"A\" : \"B\"\nplot(request.security(s, \"D\", close))";
    error(symbol, 4, 23);
    error(
        "plot(request.security(\"A\", str.tostring(close), close))",
        3,
        28,
    );
    // The symbol of the chart is not a time frame.
    error(
        "plot(request.security(\"A\", syminfo.ticker, close))",
        3,
        28,
    );
    let changed =
        "tf = \"D\"\nif close > 1\n    tf := \"W\"\nplot(request.security(\"A\", tf, close))";
    error(changed, 6, 28);
    let parameter = "f(s) => request.security(s, \"D\", close)\nplot(f(\"A\"))";
    error(parameter, 3, 26);
}

#[test]
fn a_request_reports_a_part_that_the_crate_does_not_have() {
    let call = |rest: &str| format!("x = request.security(\"A\", \"D\", {rest})");
    unsupported(
        "x = request.security(\"A\", \"2D\", close)",
        27,
        "the time frame '2D'",
    );
    unsupported(&call("close, currency = \"USD\""), 50, "currency");
    unsupported(&call("close, calc_bars_count = 9"), 57, "calc_bars_count");
    unsupported(
        &call("close, ignore_invalid_symbol = true"),
        63,
        "ignore_invalid_symbol",
    );
    let feature = "an array<float> in request.security";
    unsupported(&call("array.new<float>()"), 32, feature);
    unsupported(&call("[close, array.new<float>()]"), 32, feature);
    let gaps = "x = request.security(\"A\", \"D\", close, close > 1 ? barmerge.gaps_on : barmerge.gaps_off)";
    unsupported(gaps, 39, "a barmerge argument that is not a constant");
    let message = "the argument 'gaps' of 'request.security' must be a constant of barmerge.gaps, \
                   but it is a constant";
    semantic(6, &call("close, barmerge.lookahead_on"), 39, message);
    let message = "the argument 'expression' of 'request.security' must be a value or a tuple, \
                   but it is a plot";
    semantic(6, &call("plot(close)"), 32, message);
}

#[test]
fn a_request_cannot_be_in_a_loop() {
    let feature = "request.security in a loop is not supported";
    let source = script(
        6,
        "for i = 0 to 2\n    x = request.security(\"A\", \"D\", close)",
    );
    one_error(&source, Unsupported, 4, 9, feature);
    let source = script(
        6,
        "f() => request.security(\"A\", \"D\", close)\ng() => f()\nwhile g() > 1\n    x = 1",
    );
    one_error(&source, Unsupported, 5, 7, feature);
}

#[test]
fn a_request_with_no_bars_names_the_series() {
    let body = "plot(request.security(\"NYSE:A\", \"W\", close))";
    runtime(body, 6, "data for A 1w is not loaded");
    let body = "plot(request.security(syminfo.tickerid, \"M\", close))";
    runtime(body, 6, "data for TEST 1mo is not loaded");
}

#[test]
fn a_time_frame_from_an_input_reports_its_error_at_the_request() {
    let source = script(
        6,
        "tf = input.timeframe(\"D\", \"TF\")\nplot(request.security(\"\", tf, close))",
    );
    let error = |text: &str| {
        let inputs = [("TF", InputValue::Text(text.to_string()))];
        let errors = run_on(&source, &daily(&[1.0]), &inputs).unwrap_err();
        let error = &errors[0];
        (error.code, error.line, error.column, error.message.clone())
    };
    let message = "the time frame '30S' is not supported".to_string();
    assert_eq!(error("30S"), (Unsupported, 4, 27, message));
    let message = "request.security needs a time frame equal to or higher than the chart";
    assert_eq!(error("60"), (Unsupported, 4, 6, message.to_string()));
}

#[test]
fn an_error_in_the_run_of_a_request_keeps_its_position() {
    // The array has one item, so the index 1 is an error. The chart does not evaluate it.
    let body = "a = array.from(close)\nplot(request.security(\"\", \"\", array.get(a, 1)))";
    let errors = errors(&script(6, body));
    assert_eq!(
        (errors[0].code, errors[0].line, errors[0].column),
        (Runtime, 4, 31)
    );
    // The type of the value is known only during the run.
    let body = "f(x) => x\nvar a = na\nif bar_index >= 0\n    a := array.from(1)\n\
                plot(request.security(\"\", \"\", f(a)))";
    let result = run_on(&script(6, body), &daily(&[1.0]), &[]);
    assert_eq!(result.unwrap_err()[0].code, Unsupported);
}

#[test]
fn an_unsupported_type_gives_one_error() {
    let source = script(
        6,
        "type point\n    float x\np = point.new(1)\nq = p.x + 1\nplot(q)",
    );
    one_error(&source, Unsupported, 3, 1, "type is not supported");
}

#[test]
fn a_different_time_frame_for_the_script_is_not_supported() {
    let source = "//@version=6\nindicator(\"A\", timeframe = \"W\")";
    let message = "indicator(timeframe = ...) is not supported";
    one_error(source, Unsupported, 2, 1, message);
    run("//@version=6\nindicator(\"A\", timeframe = \"\")", &[1.0]);
}

#[test]
fn a_gradient_fill_is_not_supported() {
    let source = script(
        6,
        "a = plot(1)\nb = plot(2)\nfill(a, b, 2, 1, color.red, color.blue)",
    );
    let message = "fill with a gradient is not supported";
    one_error(&source, Unsupported, 5, 1, message);
}

#[test]
fn only_versions_5_and_6_run() {
    for (source, message) in [
        (
            "//@version=4\nstudy(\"A\")\nplot(close",
            "Pine Script version 4 is not supported",
        ),
        (
            "plot(close)",
            "a script with no //@version line is not supported",
        ),
    ] {
        one_error(source, Unsupported, 1, 1, message);
    }
}

#[test]
fn a_runtime_error_has_the_bar() {
    let source = script(
        6,
        "a = 1\nb = 2\nif bar_index == 2\n    runtime.error(\"stop\")",
    );
    one_error(&source, Runtime, 6, 5, "stop (bar 2)");
    runtime(
        "x = close[bar_index - 1]",
        5,
        "the history offset must be 0 or more, but it is -1 (bar 0)",
    );
    runtime(
        "x = ta.sma(close, bar_index)",
        5,
        "the length of ta.sma must be 1 or more, but it is 0 (bar 0)",
    );
}

#[test]
fn an_endless_loop_stops() {
    let source = script(6, "x = 0\nwhile true\n    x += 1\nplot(x)");
    let message = "the loops have more than 1000000 iterations (bar 0)";
    one_error(&source, Runtime, 4, 1, message);
    let source = script(6, "x = 0\nfor i = 1 to 3 by 0\n    x += 1\nplot(x)");
    let message = "the step of a loop must not be 0 (bar 0)";
    one_error(&source, Runtime, 4, 19, message);
}

#[test]
fn a_wrong_input_value_names_the_input() {
    let body = "a = input.int(3, \"Length\", minval = 1, maxval = 9)\n\
                b = input.string(\"x\", \"Kind\", options = [\"x\", \"y\"])\n\
                c = input.color(color.red, \"Color\")\nplot(a)";
    let number = InputValue::Number;
    let text = |text: &str| InputValue::Text(text.to_string());
    let cases = [
        (
            "Length",
            number(0.0),
            3,
            "the input 'Length' must be 1 or more, but it is 0 (bar 0)",
        ),
        (
            "Length",
            number(10.0),
            3,
            "the input 'Length' must be 9 or less, but it is 10 (bar 0)",
        ),
        (
            "Length",
            number(1.5),
            3,
            "the input 'Length' must be an integer (bar 0)",
        ),
        (
            "Kind",
            text("z"),
            4,
            "the input 'Kind' must be one of its options (bar 0)",
        ),
        (
            "Color",
            text("dark"),
            5,
            "the input 'Color' must be a color, for example #FF9800 (bar 0)",
        ),
    ];
    for (name, value, line, message) in cases {
        let source = script(6, body);
        let errors = run_on(&source, &daily(&[1.0]), &[(name, value)]).expect_err(message);
        assert_eq!(errors.len(), 1);
        let error = &errors[0];
        assert_eq!(error.severity, Severity::Error);
        let actual = (error.code, error.line, error.column, error.message.as_str());
        assert_eq!(actual, (Runtime, line, 5, message));
    }
}

#[test]
fn a_very_large_script_is_an_error_and_not_a_crash() {
    // Each function calls the one before it.
    let mut body = "f0(x) => x\n".to_string();
    for index in 1..2_000 {
        body += &format!("f{index}(x) => f{}(x) + 1\n", index - 1);
    }
    let source = script(6, &format!("{body}plot(f1999(1))"));
    assert!(!errors(&source).is_empty());
    let sum = format!("plot(close{})", " + close".repeat(900));
    if let Err(errors) = run_on(&script(6, &sum), &daily(&[1.0]), &[]) {
        assert_eq!(errors.len(), 1, "{errors:?}");
    }
}

#[test]
fn a_script_cannot_use_all_memory() {
    let source = script(
        6,
        "s = \"ab\"\nfor i = 1 to 100\n    s := s + s\nplot(str.length(s))",
    );
    let message = "a string has more than 40960 bytes (bar 0)";
    one_error(&source, Runtime, 5, 10, message);

    // Each function calls the one before it two times, so the last one makes 2^40 calls.
    let mut body = "f0(x) =>\n    var n = 0\n    n += 1\n    n + x\n".to_string();
    for index in 1..=40 {
        let before = index - 1;
        body += &format!("f{index}(x) => f{before}(x) + f{before}(x)\n");
    }
    let errors = errors(&script(6, &format!("{body}plot(f40(1))")));
    let message = "the functions of this script have too many calls (bar 0)";
    assert_eq!((errors.len(), errors[0].message.as_str()), (1, message));
}

#[test]
fn an_item_of_a_tuple_is_a_plain_value() {
    let message = "an item of a tuple cannot be a tuple";
    semantic(6, "[a, b] = [[1, 2], 3]", 11, message);
    semantic(
        6,
        "[a, b] = close",
        10,
        "2 names need a tuple of 2, but this is a float",
    );
}

#[test]
fn an_array_error_has_the_index_and_the_size() {
    let source = script(6, "a = array.from(1, 2, 3)\nplot(array.get(a, 5))");
    let message = "the index 5 of array.get is out of range, because the array has 3 items (bar 0)";
    one_error(&source, Runtime, 4, 6, message);
    // Only version 6 counts a negative index from the end.
    let body = "a = array.from(1, 2, 3)\nplot(a.get(-1))";
    run(&script(6, body), &[1.0]);
    let message =
        "the index -1 of array.get is out of range, because the array has 3 items (bar 0)";
    one_error(&script(5, body), Runtime, 4, 6, message);
    let source = script(
        6,
        "var a = array.new<float>(3)\nif bar_index == 1\n    a.remove(7)",
    );
    let message =
        "the index 7 of array.remove is out of range, because the array has 3 items (bar 1)";
    one_error(&source, Runtime, 5, 5, message);
}

#[test]
fn an_empty_array_has_no_item_to_read() {
    for name in ["pop", "shift", "first", "last"] {
        let source = script(6, &format!("a = array.new<float>(0)\nx = a.{name}()"));
        let message = format!("array.{name} cannot read an empty array (bar 0)");
        one_error(&source, Runtime, 4, 5, &message);
    }
}

#[test]
fn a_write_to_a_slice_is_not_supported() {
    let source = script(
        6,
        "a = array.from(1, 2, 3)\nb = a.slice(0, 2)\nplot(b.sum())\nb.push(4)",
    );
    let message = "write to an array slice is not supported (bar 0)";
    one_error(&source, Runtime, 6, 1, message);
    let source = script(6, "x = line.all\nx.clear()");
    let message = "the array line.all is read-only (bar 0)";
    one_error(&source, Runtime, 4, 1, message);
}

#[test]
fn an_array_has_a_maximum_size() {
    let message = "an array has more than 100000 items (bar 0)";
    runtime("a = array.new<int>(100001, 0)", 5, message);
}

#[test]
fn a_wrong_item_names_both_types() {
    let source = script(6, "a = array.new<int>()\na.push(\"x\")");
    let message = "the argument 'value' of 'array.push' must be an int, but it is a string";
    one_error(&source, Semantic, 4, 8, message);
    let source = script(6, "a = array.new_string()\narray.set(a, 0, 1.5)");
    let message = "the argument 'value' of 'array.set' must be a string, but it is a float";
    one_error(&source, Semantic, 4, 17, message);
    // The type of `x` is not known before the run.
    let source = script(
        6,
        "x = if close > 0\n    \"text\"\nelse\n    1\na = array.new<int>()\na.push(x)",
    );
    let message = "an array<int> cannot get a string (bar 0)";
    one_error(&source, Runtime, 8, 1, message);
    let message = "the array<float> variable 'x' cannot get an array<int>";
    semantic(6, "array<float> x = array.new<int>()", 18, message);
}

#[test]
fn an_array_type_must_be_correct() {
    let message = "array.new needs one type, for example array.new<float>()";
    semantic(6, "x = array.new(3)", 5, message);
    let message = "the function 'array.from' has no type";
    semantic(6, "x = array.from<int>(3)", 16, message);
    let message = "an item of an array cannot be an array<int>";
    semantic(6, "array<int[]> x = na", 7, message);
    semantic(6, "point[] x = na", 1, "unknown type 'point'");
}

#[test]
fn only_an_array_or_an_object_has_methods() {
    semantic(6, "close.push(1)", 1, "a float has no methods");
    let source = script(6, "x = 1 + bar_index\nx.push(1)");
    one_error(&source, Semantic, 4, 1, "an int has no methods");
    let source = script(6, "x = if close > 0\n    1\nelse\n    \"text\"\nx.push(1)");
    one_error(&source, Runtime, 7, 1, "an int has no methods (bar 0)");
    let source = script(6, "var x = na\nx.push(1)");
    let message = "array.push needs an array, but this value is na (bar 0)";
    one_error(&source, Runtime, 4, 1, message);
    let source = script(
        6,
        "x = if close > 0\n    line.new(0, 1, 2, 3)\nelse\n    1\nx.set_text(\"a\")",
    );
    one_error(
        &source,
        Runtime,
        7,
        1,
        "a line has no method 'set_text' (bar 0)",
    );
}

#[test]
fn a_loop_over_a_different_value_is_an_error() {
    let message = "a 'for ... in' loop needs an array, but this value is a float";
    semantic(6, "for x in close\n    x", 10, message);
    let source = script(6, "float[] a = na\nfor x in a\n    x");
    let message = "a 'for ... in' loop needs an array, but this value is na (bar 0)";
    one_error(&source, Runtime, 4, 10, message);
}

#[test]
fn an_object_function_needs_the_correct_object() {
    let source = script(6, "x = line.new(0, 1, 2, 3)\nlabel.delete(x)");
    let message = "the argument 'id' of 'label.delete' must be a label, but it is a line";
    one_error(&source, Semantic, 4, 14, message);
    let source = script(
        6,
        "x = line.new(0, 1, 2, 3, xloc.bar_time)\nplot(line.get_price(x, 1))",
    );
    let message = "line.get_price does not accept a line with xloc.bar_time (bar 0)";
    one_error(&source, Runtime, 4, 6, message);
}

#[test]
fn an_object_argument_that_does_not_show_is_not_supported() {
    unsupported(
        "line.new(0, 1, 2, 3, force_overlay = true)",
        38,
        "force_overlay",
    );
    unsupported("label.new(0, 1, tooltip = \"a\")", 27, "tooltip");
    unsupported(
        "label.new(0, 1, textalign = text.align_left)",
        29,
        "textalign",
    );
    let font = "label.new(0, 1, text_font_family = font.family_monospace)";
    unsupported(font, 36, "font.family_monospace");
    unsupported(
        "box.new(0, 1, 2, 3, text_halign = text.align_left)",
        35,
        "text_halign",
    );
    unsupported("label.new(chart.point.now(), \"a\")", 11, "chart.point");
    let source = script(6, "x = label.new(0, 1)\nx.set_tooltip(\"a\")");
    let message = "label.set_tooltip is not supported";
    one_error(&source, Unsupported, 4, 3, message);
    run(
        &script(6, "line.new(0, 1, 2, 3, force_overlay = false)"),
        &[1.0],
    );
}

/// A string of 40,960 bytes with the name `s`. The text of the next line starts on line 6.
const LONG_STRING: &str = "s = \"0123456789\"\nfor i = 0 to 11\n    s := s + s\n";

#[test]
fn many_export_words_are_an_error_and_not_a_crash() {
    let source = script(6, &format!("{}x = 1", "export ".repeat(20_000)));
    let message = "more than 64 levels of nesting";
    let column = 7 * 65 + 1;
    one_error(&source, Syntax, 3, column, message);
}

#[test]
fn a_string_that_is_too_long_is_an_error_before_it_exists() {
    let message = "a string has more than 40960 bytes (bar 0)";
    let body = format!("{LONG_STRING}r = str.replace_all(s, \"\", s)\nplot(str.length(r))");
    one_error(&script(6, &body), Runtime, 6, 5, message);
    let pattern = "{0}".repeat(1_000);
    let body = format!("{LONG_STRING}r = str.format(\"{pattern}\", s)\nplot(str.length(r))");
    one_error(&script(6, &body), Runtime, 6, 5, message);
}

#[test]
fn work_on_long_strings_counts_as_work() {
    for call in [
        "str.contains(str.replace_all(s, \"0\", \"1\"), \"x\") ? 1 : 0",
        "s + \"\" == s ? 1 : 0",
        "str.length(s)",
    ] {
        let body = format!("{LONG_STRING}n = 0\nfor i = 1 to 900000\n    n += {call}\nplot(n)");
        let errors = errors(&script(6, &body));
        assert!(errors[0].message.contains("too much time"), "{errors:?}");
    }
}

#[test]
fn old_strings_have_a_memory_limit() {
    // Each bar has a different string of 40,000 bytes, and `[1]` keeps all of them.
    let body = "s = str.tostring(bar_index + 1000)\nfor i = 1 to 4\n    s := s + s + s + s + s + \
                s + s + s + s + s\nplot(str.length(s[1]))";
    let source = script(6, body);
    let errors = run_on(&source, &daily(&[1.0; 4_000]), &[]).unwrap_err();
    let message = &errors[0].message;
    let expected = "the strings of this script use too much memory";
    assert!(message.starts_with(expected), "{message}");
    // Equal strings share one text, so they have no limit.
    let body = format!("{LONG_STRING}plot(str.length(s[1]))");
    let output = run_on(&script(6, &body), &daily(&[1.0; 20_000]), &[]).unwrap();
    assert_eq!(output.plots[0].values[19_999], 40_960.0);
}

#[test]
fn constant_strings_have_a_memory_limit() {
    let text = "x".repeat(40_000);
    // Each use of a name shares the text.
    let uses: String = (0..5_000).map(|i| format!("a{i} = s\n")).collect();
    let source = script(6, &format!("s = \"{text}\"\n{uses}plot(str.length(a1))"));
    let output = run_on(&source, &daily(&[1.0]), &[]).unwrap();
    assert_eq!(output.plots[0].values, [40_000.0]);
    // 500 different strings of 40 KB are 20 MB.
    let sums: String = (0..500).map(|i| format!("a{i} = s + \"{i}\"\n")).collect();
    let errors = errors(&script(6, &format!("s = \"{text}\"\n{sums}plot(1)")));
    let expected = "the constant strings of this script use too much memory";
    assert_eq!(errors[0].message, expected);
}
