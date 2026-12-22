//! The code, the line, the column, and the message of each kind of error.
//!
//! A column counts characters, as in the thinkScript diagnostics.

mod common;

use barscope_core::DiagnosticCode::{Runtime, Semantic, Syntax, Unsupported};
use barscope_core::{InputValue, Severity};
use common::{daily, errors, one_error, run, run_on, script};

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
    let source = script(
        6,
        "a = 1\nb = 2\nc = 3\nd = 4\nt = table.new(position.top_right, 1, 1)",
    );
    one_error(&source, Unsupported, 7, 5, "table is not supported");
    unsupported("x = array.new<float>(0)", 5, "array");
    unsupported("float[] x = na", 1, "array");
    unsupported("x = line.new(0, 1, 2, 3)", 5, "line");
    unsupported("var label x = na", 5, "label");
    unsupported(
        "x = request.security(\"A\", \"D\", close)",
        5,
        "request.security",
    );
    unsupported("x = ta.alma(close, 9, 0.85, 6)", 5, "ta.alma");
    unsupported("x = math.random()", 5, "math.random");
    unsupported("x = str.split(\"a\", \",\")", 5, "str.split");
    unsupported("x = syminfo.currency", 5, "syminfo.currency");
    unsupported("x = time(\"D\")", 5, "time()");
    unsupported("plotcandle(open, high, low, close)", 1, "plotcandle");
    unsupported("plot(close, force_overlay = true)", 29, "force_overlay");
    unsupported("import a/b/1 as c", 1, "import");
    let source = script(6, "f(x) => x\nf(x, y) => x");
    let message = "function overloading is not supported";
    one_error(&source, Unsupported, 4, 1, message);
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
    let message = "the step of a loop must be more than 0 (bar 0)";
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
