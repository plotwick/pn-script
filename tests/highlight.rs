//! Color class tests: each rule, the invariants of the spans, and texts with errors.

use std::fmt::Write as _;
use std::time::{Duration, Instant};

use barscope_core::HighlightClass::{self, *};
use barscope_pine::highlight;

/// The text and the class of each span.
fn classes(source: &str) -> Vec<(&str, HighlightClass)> {
    let spans = highlight(source);
    let class = spans.iter().map(|s| (s.span.text(source), s.class));
    class.collect()
}

/// Self-written scripts, with errors in some of them.
const SAMPLES: &[&str] = &[
    "",
    "//@version=6\nindicator(\"My script\", overlay = true)",
    "len = input.int(14, \"Length\")",
    "var float total = na",
    "plot(ta.sma(close, len), color = color.red)",
    "x := cond ? 1 : 2",
    "f(a) => a * 2",
    "c = #ff0000",
    "s = 'no end quote",
    "\t\t\t",
    "for i = 0 to 10 by 2\n    sum += i\n",
    "if barstate.islast\n    label.new(bar_index, high, \"é😀\")\nelse\n    na\n",
    "a = array.new<float>(0) // é😀\narray.push(a, 1.5)",
    "for [i, v] in items\n    log.info(\"{0}\", v)",
    "type point\n    float x\n    int y = 0\np = point.new(1.0, 2)\nplot(p.x)",
    "s = \"\"\"two\nlines 😀\"\"\"",
    "\"\"\"no end\nq = 1",
    "x = #12 + 99999999999999999999 + 1",
    "ta // note\n.sma(",
    "f(ta // note\n  .sma(close, 5))",
    "[a, b] = f(close)\nswitch\n    a > b => 1\n    => 2",
    "\u{feff}x = 1",
    "é = 😀 $ @ 1",
    "a<a<a<b",
    "map<string, array<float>> m = map.new<string, array<float>>()",
    "'\\",
    "x.",
    "x..y",
];

#[test]
fn a_comment_and_a_declaration_have_their_classes() {
    let expected = [
        ("//@version=6", Comment),
        ("indicator", Function),
        ("\"My script\"", String),
        ("overlay", Identifier),
        ("=", Operator),
        ("true", Constant),
    ];
    let source = "//@version=6\nindicator(\"My script\", overlay = true)";
    assert_eq!(classes(source), expected);
}

#[test]
fn strings_have_escapes_and_stop_at_the_line_end() {
    let expected = [("'a\\'b'", String), ("+", Operator), ("\"c'd\"", String)];
    assert_eq!(classes("'a\\'b' + \"c'd\""), expected);
    let expected = [
        ("s", Identifier),
        ("=", Operator),
        ("'no end quote", String),
        ("t", Identifier),
    ];
    assert_eq!(classes("s = 'no end quote\nt"), expected);
    // Three quotes start a string with more than one line.
    let long = "\"\"\"a\n\"b\"\n\"\"\"";
    assert_eq!(classes(long), [(long, String)]);
}

#[test]
fn numbers_and_colors_have_their_classes() {
    for number in ["10", "1.5", ".5", "1e5", "1.", "2.5E-3"] {
        assert_eq!(classes(number), [(number, Number)]);
    }
    for color in ["#ff0000", "#FF000080"] {
        assert_eq!(classes(color), [(color, Constant)]);
    }
}

#[test]
fn true_false_and_na_are_constants() {
    let expected = [
        ("true", Constant),
        ("false", Constant),
        ("na", Constant),
        ("na", Constant),
        ("x", Identifier),
    ];
    // The check for `na` is before the check for a call.
    assert_eq!(classes("true, false, na, na(x)"), expected);
    // Names have a case.
    assert_eq!(classes("True"), [("True", Identifier)]);
}

#[test]
fn words_of_the_language_are_keywords() {
    let words = [
        "if", "else", "for", "to", "by", "in", "while", "switch", "var", "varip", "and", "or",
        "not", "break", "continue", "import", "export", "method", "type", "enum",
    ];
    for word in words {
        assert_eq!(classes(word), [(word, Keyword)]);
    }
    // Version 5 permits this name. The check for a keyword is before the check for a name.
    let expected = [
        ("type", Keyword),
        ("=", Operator),
        ("input.string", Function),
        ("\"EMA\"", String),
    ];
    assert_eq!(classes("type = input.string(\"EMA\")"), expected);
}

#[test]
fn a_type_is_a_keyword_only_in_a_declaration() {
    let expected = [
        ("var", Keyword),
        ("float", Keyword),
        ("total", Identifier),
        ("=", Operator),
        ("na", Constant),
    ];
    assert_eq!(classes("var float total = na"), expected);
    let expected = [
        ("f", Function),
        ("series", Keyword),
        ("color", Keyword),
        ("c", Identifier),
        ("int", Keyword),
        ("n", Identifier),
        ("=>", Operator),
        ("c", Identifier),
    ];
    assert_eq!(classes("f(series color c, int[] n) => c"), expected);
    let expected = [
        ("array", Keyword),
        ("<", Operator),
        ("line", Keyword),
        (">", Operator),
        ("lines", Identifier),
    ];
    assert_eq!(classes("array<line> lines"), expected);

    // The same names as an argument, a function, and a variable.
    assert_eq!(classes("f(color = 1)")[1], ("color", Identifier));
    assert_eq!(classes("float(1)")[0], ("float", Function));
    assert_eq!(classes("line[1]")[0], ("line", Identifier));
    assert_eq!(classes("line < 1")[0], ("line", Identifier));
    let expected = [
        ("for", Keyword),
        ("line", Identifier),
        ("in", Keyword),
        ("lines", Identifier),
    ];
    assert_eq!(classes("for line in lines"), expected);
}

#[test]
fn a_call_is_a_function_with_its_full_path() {
    let expected = [
        ("plot", Function),
        ("ta.sma", Function),
        ("close", Constant),
        ("len", Identifier),
        ("color", Identifier),
        ("=", Operator),
        ("color.red", Constant),
    ];
    assert_eq!(
        classes("plot(ta.sma(close, len), color = color.red)"),
        expected
    );
    let expected = [
        ("f", Function),
        ("a", Identifier),
        ("=>", Operator),
        ("a", Identifier),
        ("*", Operator),
        ("2", Number),
    ];
    assert_eq!(classes("f(a) => a * 2"), expected);
    let expected = [
        ("array.new", Function),
        ("<", Operator),
        ("float", Keyword),
        (">", Operator),
        ("0", Number),
    ];
    assert_eq!(classes("array.new<float>(0)"), expected);
    // A part of the path is a keyword.
    assert_eq!(classes("input.enum(a)")[0], ("input.enum", Function));
    // The next line is a different statement.
    assert_eq!(classes("a\n(b)")[0], ("a", Identifier));
}

#[test]
fn a_comment_in_a_path_keeps_its_class() {
    let expected = [
        ("f", Function),
        ("ta", Function),
        ("// note", Comment),
        (".sma", Function),
    ];
    assert_eq!(classes("f(ta // note\n.sma())"), expected);
}

#[test]
fn a_member_of_a_built_in_namespace_is_a_constant() {
    let paths = [
        "color.red",
        "shape.triangleup",
        "barstate.islast",
        "syminfo.tickerid",
        "timeframe.period",
        "dayofweek.monday",
        "display.none",
        "format.mintick",
        "location.abovebar",
        "size.small",
        "plot.style_line",
        "hline.style_dotted",
        "math.pi",
        "ta.tr",
        // Barscope cannot run these two.
        "strategy.long",
        "position.top_right",
    ];
    for path in paths {
        assert_eq!(classes(path), [(path, Constant)]);
    }
    let expected = [("point", Identifier), ("x", Identifier)];
    assert_eq!(classes("point.x"), expected);
    // A member of the result of a call is not a built-in name.
    let expected = [
        ("f", Function),
        ("close", Identifier),
        ("get", Function),
        ("0", Number),
    ];
    assert_eq!(
        classes("f().close, f().get(0)"),
        [&expected[..2], &expected[..1], &expected[2..]].concat()
    );
}

#[test]
fn a_built_in_variable_is_a_constant() {
    let names = [
        "open",
        "high",
        "low",
        "close",
        "volume",
        "hl2",
        "hlcc4",
        "time",
        "bar_index",
        "last_bar_index",
        "dayofweek",
    ];
    for name in names {
        assert_eq!(classes(name), [(name, Constant)]);
    }
    assert_eq!(classes("Close"), [("Close", Identifier)]);
}

#[test]
fn operators_have_a_class_and_punctuation_has_none() {
    let operators = [
        "+", "-", "*", "/", "%", "==", "!=", "<", "<=", ">", ">=", "=", ":=", "+=", "-=", "*=",
        "/=", "%=", "?", ":", "=>",
    ];
    for operator in operators {
        assert_eq!(classes(operator), [(operator, Operator)]);
    }
    assert_eq!(classes("( ) [ ] , ."), []);
    let expected = [
        ("x", Identifier),
        (":=", Operator),
        ("cond", Identifier),
        ("?", Operator),
        ("1", Number),
        (":", Operator),
        ("2", Number),
    ];
    assert_eq!(classes("x := cond ? 1 : 2"), expected);
}

#[test]
fn an_unknown_character_does_not_stop_the_classes() {
    let expected = [("a", Identifier), ("+", Operator), ("b", Identifier)];
    assert_eq!(classes("a $ #12 + 99999999999999999999 é b"), expected);
    assert_eq!(classes("\t\t\t"), []);
    assert_eq!(classes("\u{feff}a"), [("a", Identifier)]);
}

#[test]
fn text_with_long_characters_has_correct_spans() {
    let expected = [
        ("\"é😀\"", String),
        ("+", Operator),
        ("1", Number),
        ("// é😀", Comment),
        ("x", Identifier),
    ];
    assert_eq!(classes("\"é😀\" + 1 // é😀\nx"), expected);
}

/// Checks the rules that are true for each text.
fn check(source: &str) {
    let mut end = 0;
    for span in highlight(source) {
        let (start, next) = (span.span.start as usize, span.span.end as usize);
        assert!(end <= start && start < next, "{source:?}: {span:?}");
        assert!(source.get(start..next).is_some(), "{source:?}: {span:?}");
        end = next;
    }
}

#[test]
fn spans_are_in_order_and_inside_the_text() {
    assert!(SAMPLES.len() >= 20);
    for source in SAMPLES {
        check(source);
    }
}

#[test]
fn each_part_of_a_script_has_correct_spans() {
    for source in SAMPLES {
        for (cut, _) in source.char_indices() {
            check(&source[..cut]);
            check(&source[cut..]);
        }
    }
}

/// These limits are for a debug build on a busy computer.
#[test]
fn a_long_script_is_fast() {
    let mut source = std::string::String::new();
    for index in 0..2000 {
        writeln!(
            source,
            "v{index} = ta.sma(close, {index}) + color.red // note"
        )
        .unwrap();
    }
    for source in [source, "a<".repeat(20_000)] {
        let start = Instant::now();
        highlight(&source);
        let time = start.elapsed();
        println!("{time:?}");
        assert!(time < Duration::from_millis(500), "{time:?}");
    }
}
