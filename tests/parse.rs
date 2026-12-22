//! Tests for the lexer and the parser on short snippets.

use barscope_pine::ast::{Arg, BinOp, Block, DeclMode, Expr, Ident, Lit, Stmt, TypeRef, UnOp};
use barscope_pine::token::TokenKind::{self, *};
use barscope_pine::token::{self, Keyword};
use barscope_pine::{lex, parse, version};

/// The token kinds of a source with no error.
#[track_caller]
fn lex_kinds(source: &str) -> Vec<TokenKind> {
    let (tokens, diagnostics) = lex(source);
    assert_eq!(diagnostics, [], "{source}");
    tokens.into_iter().map(|token| token.kind).collect()
}

fn ident(name: &str) -> TokenKind {
    Ident(name.to_string())
}

/// Parses a version 6 script with no error. The text of `source` starts on line 2.
#[track_caller]
fn stmts(source: &str) -> Vec<Stmt> {
    let (script, diagnostics) = parse(&format!("//@version=6\n{source}"));
    assert_eq!(diagnostics, [], "{source}");
    script.stmts
}

#[track_caller]
fn stmt(source: &str) -> Stmt {
    let mut stmts = stmts(source);
    assert_eq!(stmts.len(), 1, "{source}: {stmts:#?}");
    stmts.remove(0)
}

/// The value of `x = <source>`.
#[track_caller]
fn expr(source: &str) -> Expr {
    match stmt(&format!("x = {source}")) {
        Stmt::VarDecl { value, .. } => value,
        other => panic!("{other:#?}"),
    }
}

/// A short text form of an expression, with all brackets.
fn text(expr: &Expr) -> String {
    let join = |names: &[Ident]| {
        let names: Vec<_> = names.iter().map(|n| n.name.as_str()).collect();
        names.join(".")
    };
    let list = |args: &[Arg]| {
        let args = args.iter().map(|Arg { name, value }| match name {
            Some(name) => format!("{}={}", name.name, text(value)),
            None => text(value),
        });
        args.collect::<Vec<_>>().join(", ")
    };
    match expr {
        Expr::Literal(literal, _) => match literal {
            Lit::Int(value) => value.to_string(),
            Lit::Float(value) => format!("{value:?}"),
            Lit::Str(text) => format!("{text:?}"),
            Lit::Color(color) => format!(
                "{:02X}{:02X}{:02X}{:02X}",
                color.r, color.g, color.b, color.a
            ),
            Lit::Bool(value) => value.to_string(),
            Lit::Na => "na".to_string(),
        },
        Expr::Name(name) => name.name.clone(),
        Expr::Path(path, _) => join(path),
        Expr::Unary { op, rhs, .. } => {
            let op = match op {
                UnOp::Neg => "-",
                UnOp::Plus => "+",
                UnOp::Not => "not ",
            };
            format!("({op}{})", text(rhs))
        }
        Expr::Binary { op, lhs, rhs, .. } => {
            let op = match op {
                BinOp::Or => "or",
                BinOp::And => "and",
                BinOp::Eq => "==",
                BinOp::Ne => "!=",
                BinOp::Lt => "<",
                BinOp::Le => "<=",
                BinOp::Gt => ">",
                BinOp::Ge => ">=",
                BinOp::Add => "+",
                BinOp::Sub => "-",
                BinOp::Mul => "*",
                BinOp::Div => "/",
                BinOp::Rem => "%",
            };
            format!("({} {op} {})", text(lhs), text(rhs))
        }
        Expr::Ternary {
            cond, then, other, ..
        } => format!("({} ? {} : {})", text(cond), text(then), text(other)),
        Expr::History { base, offset, .. } => format!("{}[{}]", text(base), text(offset)),
        Expr::Call {
            callee,
            type_args,
            args,
            ..
        } => {
            let types: String = type_args
                .iter()
                .map(|ty| format!("<{}>", ty_text(ty)))
                .collect();
            format!("{}{types}({})", join(callee), list(args))
        }
        Expr::MethodCall {
            recv, name, args, ..
        } => format!("{{{}}}.{}({})", text(recv), name.name, list(args)),
        Expr::Tuple(items, _) => {
            format!(
                "[{}]",
                items.iter().map(text).collect::<Vec<_>>().join(", ")
            )
        }
        Expr::If { .. } => "if".to_string(),
        Expr::For { .. } => "for".to_string(),
        Expr::ForIn {
            index, item, iter, ..
        } => {
            let index = index.as_ref();
            let index = index.map_or(String::new(), |index| format!("{}, ", index.name));
            format!("for {index}{} in {}", item.name, text(iter))
        }
        Expr::While { .. } => "while".to_string(),
        Expr::Switch { .. } => "switch".to_string(),
        Expr::Unsupported { feature, .. } => format!("<{feature}>"),
    }
}

/// A short text form of a type, for example `array(float)` for `array<float>`.
fn ty_text(ty: &TypeRef) -> String {
    let path: Vec<_> = ty.path.iter().map(|name| name.name.as_str()).collect();
    let path = path.join(".");
    let args: Vec<_> = ty.args.iter().map(ty_text).collect();
    match (ty.is_collection, args.is_empty()) {
        (false, _) => path,
        (true, true) => format!("{path}[]"),
        (true, false) => format!("{path}({})", args.join(", ")),
    }
}

#[track_caller]
fn assert_expr(source: &str, expected: &str) {
    assert_eq!(text(&expr(source)), expected, "{source}");
}

/// The value of the last statement of a block.
fn last(block: &Block) -> String {
    match block.stmts.last() {
        Some(Stmt::Expr(expr)) => text(expr),
        other => panic!("{other:#?}"),
    }
}

#[test]
fn lex_numbers_and_colors() {
    let color = |r, g, b, a| ColorLit(barscope_core::Color { r, g, b, a });
    let cases = [
        ("1", Int(1)),
        ("1.5", Float(1.5)),
        (".5", Float(0.5)),
        ("5.", Float(5.0)),
        ("1e5", Float(100_000.0)),
        ("2E-2", Float(0.02)),
        ("#FF8000", color(255, 128, 0, 255)),
        ("#ff800080", color(255, 128, 0, 128)),
    ];
    for (source, expected) in cases {
        assert_eq!(lex_kinds(source), [expected, Newline, Eof], "{source}");
    }
}

#[test]
fn lex_strings_replaces_escapes() {
    let cases = [
        (r#""a""#, "a"),
        ("'a \"b\"'", "a \"b\""),
        (r#""a\"b\\\n""#, "a\"b\\\n"),
        (r"'it\'s'", "it's"),
        ("\"\"\"two\nlines\"\"\"", "two\nlines"),
        ("\"\"", ""),
    ];
    for (source, expected) in cases {
        let expected = [Str(expected.to_string()), Newline, Eof];
        assert_eq!(lex_kinds(source), expected, "{source}");
    }
}

#[test]
fn lex_operators() {
    use token::Op::*;
    let kinds = lex_kinds("a := b += c => d != e <= f % g");
    let expected = [
        ident("a"),
        Reassign,
        ident("b"),
        CompoundAssign(Plus),
        ident("c"),
        Arrow,
        ident("d"),
        Op(Ne),
        ident("e"),
        Op(Le),
        ident("f"),
        Op(Percent),
        ident("g"),
        Newline,
        Eof,
    ];
    assert_eq!(kinds, expected);
}

#[test]
fn lex_blocks_with_spaces_or_with_tabs() {
    let spaces = "if a\n    if b\n        c\nd";
    let expected = [
        TokenKind::Keyword(Keyword::If),
        ident("a"),
        Newline,
        Indent,
        TokenKind::Keyword(Keyword::If),
        ident("b"),
        Newline,
        Indent,
        ident("c"),
        Newline,
        Dedent,
        Dedent,
        ident("d"),
        Newline,
        Eof,
    ];
    assert_eq!(lex_kinds(spaces), expected);
    assert_eq!(lex_kinds(&spaces.replace("    ", "\t")), expected);
    // One level can be a tab, and the next one can be spaces.
    assert_eq!(lex_kinds("if a\n\tif b\n    \tc\nd"), expected);
    assert_eq!(lex_kinds(&spaces.replace('\n', "\r\n")), expected);
}

#[test]
fn lex_empty_lines_and_comments_do_not_end_a_block() {
    let source = "if a\n    b\n\n// text\n  // text\n    c\n";
    let mut kinds = lex_kinds(source);
    kinds.retain(|kind| *kind != Comment);
    let expected = [
        TokenKind::Keyword(Keyword::If),
        ident("a"),
        Newline,
        Indent,
        ident("b"),
        Newline,
        ident("c"),
        Newline,
        Dedent,
        Eof,
    ];
    assert_eq!(kinds, expected);
}

#[test]
fn lex_a_line_wraps_if_its_indentation_is_not_a_level() {
    let expected = [ident("a"), Op(token::Op::Plus), ident("b"), Newline, Eof];
    for source in ["a +\n  b", "a\n + b", "a +\n     b", "a + // text\n  b"] {
        let mut kinds = lex_kinds(source);
        kinds.retain(|kind| *kind != Comment);
        assert_eq!(kinds, expected, "{source}");
    }
}

#[test]
fn lex_a_line_in_brackets_has_any_indentation() {
    let expected = lex_kinds("f(a, b)\nc");
    for source in [
        "f(a,\n    b)\nc",
        "f(\na,\n        b\n)\nc",
        "f(a,\n  b)\nc",
    ] {
        assert_eq!(lex_kinds(source), expected, "{source}");
    }
}

#[test]
fn lex_comments_keep_their_position() {
    let (tokens, _) = lex("a // caf\u{e9}\nb");
    assert_eq!(tokens[1].kind, Comment);
    assert_eq!((tokens[1].span.start, tokens[1].span.end), (2, 10));
}

#[test]
fn lex_continues_after_an_error() {
    let source = "a = \"\u{e9}\" ` 1\nb = \"open\nc = #12\n";
    let (tokens, diagnostics) = lex(source);
    let errors: Vec<_> = diagnostics
        .iter()
        .map(|d| (d.line, d.column, d.message.as_str()))
        .collect();
    let expected = [
        (1, 9, "unexpected character '`'"),
        (2, 5, "the string has no end quote"),
        (3, 5, "a color has the form #RRGGBB or #RRGGBBAA"),
    ];
    assert_eq!(errors, expected);
    assert!(tokens.iter().any(|token| token.kind == ident("c")));
}

#[test]
fn the_version_comes_from_the_annotation() {
    assert_eq!(version("//@version=5\n"), Some(5));
    assert_eq!(version("// text\n// @version = 6"), Some(6));
    assert_eq!(version("\u{feff}//@version=6"), Some(6));
    assert_eq!(version("x = 1"), None);
    assert_eq!(version("x = \"//@version=5\""), None);
}

#[test]
fn a_ternary_chain_belongs_to_the_last_part() {
    assert_expr("b ? c : d ? e : f", "(b ? c : (d ? e : f))");
    assert_expr("b ? c ? 1 : 2 : 3", "(b ? (c ? 1 : 2) : 3)");
}

#[test]
fn operators_have_the_precedence_of_the_manual() {
    assert_expr("a or b and c", "(a or (b and c))");
    assert_expr("a and b == c", "(a and (b == c))");
    assert_expr("a == b > c", "(a == (b > c))");
    assert_expr("a > b + c", "(a > (b + c))");
    assert_expr("a + b * c", "(a + (b * c))");
    assert_expr("a - b - c", "((a - b) - c)");
    assert_expr("a * b / c % d", "(((a * b) / c) % d)");
    assert_expr("-a * b", "((-a) * b)");
    assert_expr("not a == b", "((not a) == b)");
    assert_expr("not (a == b)", "(not (a == b))");
    assert_expr("-a[1]", "(-a[1])");
    assert_expr("(a + b)[1]", "(a + b)[1]");
    assert_expr("a or b ? c : d", "((a or b) ? c : d)");
}

#[test]
fn a_call_has_positional_and_named_arguments() {
    let source = "plot(close, title = \"C\", color = color.new(color.red, 50))";
    let expected = "plot(close, title=\"C\", color=color.new(color.red, 50))";
    assert_expr(source, expected);
    assert_expr("ta.sma(close, 14)[1]", "ta.sma(close, 14)[1]");
    assert_expr("na(x) ? na : 1", "(na(x) ? na : 1)");
    assert_expr("f()", "f()");
}

#[test]
fn each_call_has_its_own_number() {
    let source = "//@version=6\nf(x) => g(h(x))\nk()";
    let (script, _) = parse(source);
    assert_eq!(script.sites, 3);
    let Stmt::FuncDef { sites, .. } = &script.stmts[0] else {
        panic!("{script:#?}");
    };
    assert_eq!(*sites, 0..2);
}

#[test]
fn declarations_have_a_mode_and_a_type() {
    let decl = |source: &str| match stmt(source) {
        Stmt::VarDecl { mode, ty, name, .. } => {
            let ty = ty.map(|ty| ty_text(&ty));
            (mode, ty, name.name)
        }
        other => panic!("{other:#?}"),
    };
    let plain = |name: &str| Some(name.to_string());
    let x = || "x".to_string();
    assert_eq!(decl("x = 1"), (DeclMode::Plain, None, x()));
    assert_eq!(decl("var x = 1"), (DeclMode::Var, None, x()));
    assert_eq!(
        decl("varip int x = 1"),
        (DeclMode::Varip, plain("int"), x())
    );
    let series = decl("series float x = na");
    assert_eq!(series, (DeclMode::Plain, plain("float"), x()));
    assert_eq!(decl("float[] x = na").1, plain("float[]"));
    let array = decl("var array<float> x = na");
    assert_eq!(array, (DeclMode::Var, plain("array(float)"), x()));
    let map = decl("map<string, line[]> x = na").1;
    assert_eq!(map, plain("map(string, line[])"));
    let (_, ty, name) = decl("type = 1");
    assert_eq!((ty, name.as_str()), (None, "type"));
}

#[test]
fn a_reassignment_can_have_an_operator() {
    let cases = [
        ("x := 1", None),
        ("x += 1", Some(BinOp::Add)),
        ("x -= 1", Some(BinOp::Sub)),
        ("x *= 1", Some(BinOp::Mul)),
        ("x /= 1", Some(BinOp::Div)),
        ("x %= 1", Some(BinOp::Rem)),
    ];
    for (source, expected) in cases {
        match stmt(source) {
            Stmt::Reassign { op, .. } => assert_eq!(op, expected, "{source}"),
            other => panic!("{other:#?}"),
        }
    }
}

#[test]
fn a_tuple_declaration_has_names() {
    match stmt("[a, b] = f()") {
        Stmt::TupleDecl { names, value, .. } => {
            let names: Vec<_> = names.into_iter().map(|name| name.name).collect();
            assert_eq!(names, ["a", "b"]);
            assert_eq!(text(&value), "f()");
        }
        other => panic!("{other:#?}"),
    }
}

#[test]
fn a_comma_separates_statements_on_one_line() {
    assert_eq!(stmts("a = 1, b = 2\nc = 3").len(), 3);
}

#[test]
fn a_function_has_one_line_or_a_block() {
    let function = |source: &str| match stmt(source) {
        Stmt::FuncDef { params, body, .. } => {
            let names: Vec<_> = params.iter().map(|p| p.name.name.clone()).collect();
            let defaults = params.iter().filter(|p| p.default.is_some()).count();
            (names.join(" "), defaults, body.stmts.len(), last(&body))
        }
        other => panic!("{other:#?}"),
    };
    let one_line = function("f(x, int n = 2) => x * n");
    assert_eq!(one_line, ("x n".to_string(), 1, 1, "(x * n)".to_string()));
    let block = function("f(x) =>\n    a = x + 1\n    b = x - 1\n    [a, b]");
    assert_eq!(block, ("x".to_string(), 0, 3, "[a, b]".to_string()));
}

#[test]
fn an_if_is_an_expression() {
    let Expr::If {
        branches, other, ..
    } = expr("if c\n    1\nelse if d\n    2\nelse\n    3")
    else {
        panic!("not an if");
    };
    let branches: Vec<_> = branches
        .iter()
        .map(|(cond, block)| (text(cond), last(block)))
        .collect();
    let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
    assert_eq!(branches, [pair("c", "1"), pair("d", "2")]);
    assert_eq!(other.as_ref().map(last), Some("3".to_string()));
}

#[test]
fn a_switch_has_two_forms() {
    for (source, has_subject) in [
        ("switch t\n    \"a\" => 1\n    => 2", true),
        ("switch\n    a > b => 1\n    =>\n        2", false),
    ] {
        let Expr::Switch { subject, arms, .. } = expr(source) else {
            panic!("not a switch");
        };
        assert_eq!(subject.is_some(), has_subject);
        assert_eq!(arms.len(), 2);
        assert!(arms[0].cond.is_some() && arms[1].cond.is_none());
        assert_eq!(last(&arms[1].body), "2");
    }
}

#[test]
fn loops_have_a_body() {
    let Stmt::Expr(Expr::For { var, by, body, .. }) =
        stmt("for i = 0 to 10 by 2\n    if a\n        break\n    continue")
    else {
        panic!("not a for loop");
    };
    assert_eq!((var.name.as_str(), by.is_some()), ("i", true));
    assert!(matches!(body.stmts[1], Stmt::Continue(_)));
    let source = "while a\n    b := 1";
    assert!(matches!(stmt(source), Stmt::Expr(Expr::While { .. })));
}

#[test]
fn a_feature_that_cannot_run_has_no_syntax_error() {
    let cases = [
        ("import user/lib/1 as lib", "import"),
        ("type point\n    float x\n    int y = 0", "type"),
        ("enum side\n    long = \"L\"\n    short", "enum"),
        ("method f(float this) =>\n    this + 1", "method"),
        ("export f(float x) => x", "export"),
    ];
    for (source, expected) in cases {
        match stmt(source) {
            Stmt::Unsupported { feature, .. } => assert_eq!(feature, expected),
            other => panic!("{other:#?}"),
        }
    }
    assert_expr("f(x).y", "<a field of an object>");
}

#[test]
fn an_array_constructor_has_a_type() {
    assert_expr("array.new<float>(0)", "array.new<float>(0)");
    assert_expr("array.new<line>()", "array.new<line>()");
    // This is a comparison, because no bracket comes after the `>`.
    assert_expr("a.b<c>d", "((a.b < c) > d)");
}

#[test]
fn a_method_call_can_come_after_each_expression() {
    // The check pass finds out if the first name of a path is a variable.
    assert_expr("a.push(1)", "a.push(1)");
    assert_expr("f(x).get(0)", "{f(x)}.get(0)");
    assert_expr("a.get(0).set_x2(x = 1)", "{a.get(0)}.set_x2(x=1)");
    assert_expr("a[1].size()", "{a[1]}.size()");
    let Expr::MethodCall { recv, site, .. } = expr("f(x).get(0)") else {
        panic!("a method call");
    };
    let Expr::Call { site: first, .. } = *recv else {
        panic!("a call");
    };
    assert_ne!(first, site);
}

#[test]
fn a_loop_can_read_an_array() {
    let cases = [
        ("for x in list\n    x", "for x in list"),
        ("for [i, x] in f(y)\n    x", "for i, x in f(y)"),
    ];
    for (source, expected) in cases {
        match stmt(source) {
            Stmt::Expr(expr @ Expr::ForIn { .. }) => assert_eq!(text(&expr), expected),
            other => panic!("{other:#?}"),
        }
    }
    for (source, column, message) in [
        ("for [i] in a\n    i", 7, "expected ',' but found ']'"),
        (
            "for x of a\n    x",
            7,
            "expected '=' or 'in' but found 'of'",
        ),
    ] {
        let (_, diagnostics) = parse(&format!("//@version=6\n{source}"));
        let first = &diagnostics[0];
        assert_eq!((first.line, first.column), (2, column), "{source}");
        assert_eq!(first.message, message);
    }
}

#[test]
fn a_bad_line_does_not_stop_the_parser() {
    let source = "//@version=6\na = 1\nplot(close\nb = 2";
    let (script, diagnostics) = parse(source);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert_eq!((diagnostics[0].line, diagnostics[0].column), (3, 11));
    assert_eq!(script.stmts.len(), 2);
}

#[test]
fn a_deep_script_is_an_error_and_not_a_crash() {
    for source in [
        format!("x = {}1{}", "(".repeat(5_000), ")".repeat(5_000)),
        format!("x = {}1", "-".repeat(5_000)),
        format!("x = 1{}", " + 1".repeat(5_000)),
        format!("x = {}1", "a ? 1 : ".repeat(5_000)),
        format!("x = a{}", "[1]".repeat(5_000)),
        format!("{}float> x = na", "array<".repeat(5_000)),
    ] {
        let (_, diagnostics) = parse(&format!("//@version=6\n{source}"));
        assert_eq!(diagnostics.len(), 1, "{}", &source[..20]);
    }
}
