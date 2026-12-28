//! What rejected expressions report.

mod common;

use common::show;
use semaform_expr::{Code, ParseError, parse_text};

#[track_caller]
fn error(text: &str) -> ParseError {
    match parse_text(text) {
        Ok(expr) => panic!("{text} gives {}", show(&expr)),
        Err(error) => error,
    }
}

/// Checks the code, the text at fault, and a part of the hint. No part means no hint.
#[track_caller]
fn check(code: Code, cases: &[(&str, &str, &str)]) {
    for (text, at, hint) in cases {
        let error = error(text);
        assert_eq!(error.code, code, "{text}: {error}");
        assert_eq!(&text[error.range.clone()], *at, "{text}: {error}");
        let found = error.hint.as_deref().unwrap_or_default();
        assert!(found.contains(hint), "{text}: {error}");
        assert_eq!(found.is_empty(), hint.is_empty(), "{text}: {error}");
        assert!(error.span.is_none() && !error.span_is_exact);
    }
}

#[test]
fn unexpected_text() {
    check(
        Code::Unexpected,
        &[
            ("SUM(", "", ""),
            ("a b", "b", ""),
            ("x IN ()", ")", ""),
            ("COALESCE(x,,9)", ",", ""),
            ("\"\"", "\"\"", ""),
            ("(a", "", ""),
            ("a)", ")", ""),
            ("a * * b", "*", ""),
            ("a IS = b", "=", ""),
            ("x NOT NULL", "NULL", ""),
            ("CAST(x AS int = 3)", "=", ""),
            ("a 'x'", "'x'", ""),
            ("CASE WHEN a THEN b", "", ""),
            ("SUM(x) FILTER (x > 0)", "x", ""),
            ("f(x) OVER (ORDER BY x ROWS 1)", ")", ""),
            ("a.b.", "", ""),
            ("select + b c", "c", ""),
            ("POSITION(a IN b + )", ")", ""),
            ("= a", "=", ""),
            ("IN (a)", "IN", ""),
            ("(= a)", "=", ""),
            ("a groups", "groups", ""),
            ("a = b NOT NULL", "NOT", ""),
            ("a = b NOT c", "NOT", ""),
            ("x BETWEEN 1 OR 2", "OR", ""),
            ("COUNT(* NOT a)", "NOT", ""),
            ("1 > NOT", "NOT", ""),
            ("f(1 > NOT)", "NOT", ""),
            ("x IN (NOT, 1)", "NOT", ""),
            ("1 > NOT AND a", "NOT", ""),
            ("x IN (CASE WHEN y BETWEEN 1 OR 2 THEN 3 END)", "OR", ""),
            (
                "x IN (CASE WHEN y BETWEEN CASE WHEN a AND b THEN 1 END OR 2 THEN 3 END)",
                "OR",
                "",
            ),
            ("CASE WHEN x IS NULL THEN 1 exclude", "exclude", ""),
        ],
    );
    let error = error("SUM(");
    assert_eq!(error.range, 4..4);
    assert_eq!(error.to_string(), "EXP001: the expression ends too early");
}

#[test]
fn unclosed_text() {
    // The opening mark, because the rest of the text is all part of it.
    check(
        Code::Unterminated,
        &[
            ("'open", "'", ""),
            ("a + \"open b", "\"", ""),
            ("a /* open", "/*", ""),
            ("/* open", "/*", ""),
            ("select /* open", "/*", ""),
        ],
    );
}

#[test]
fn unknown_characters() {
    check(
        Code::UnknownCharacter,
        &[
            ("a # b", "#", ""),
            ("$a", "$", ""),
            ("a & b", "&", ""),
            ("a !b", "!", ""),
            ("POSITION(# IN a + )", "#", ""),
            ("a\u{a0}+ b", "\u{a0}", "space"),
            ("name = \u{2018}x\u{2019}", "\u{2018}", "'"),
            ("a ]", "]", ""),
            ("a : b", ":", ""),
        ],
    );
    let message = |text| error(text).message;
    assert!(message("a\u{a0}").contains("no-break space (U+00A0)"));
    assert!(message("a\u{200b}").contains("zero-width space (U+200B)"));
    assert!(message("a \u{20ac}").contains("`\u{20ac}` (U+20AC)"));
    assert!(message("a \u{7}").contains("U+0007"));
    assert!(!message("a \u{7}").contains('\u{7}'));
    // An earlier error comes first.
    assert_eq!(error("a b #").code, Code::Unexpected);
}

#[test]
fn unsupported_sql() {
    check(
        Code::Unsupported,
        &[
            ("SELECT a FROM t", "SELECT", "query"),
            ("SELECT * FROM t", "SELECT", "query"),
            ("SELECT DISTINCT a FROM t", "SELECT", "query"),
            ("(SELECT 1)", "SELECT", "query"),
            ("x IN (SELECT id FROM t)", "SELECT", "query"),
            ("EXISTS (SELECT 1)", "SELECT", "query"),
            ("x::int", "::", "CAST(x AS int)"),
            ("a + t.x::int", "::", "CAST(t.x AS int)"),
            ("(a + b) :: int", "::", "CAST(\u{2026} AS int)"),
            ("x::", "::", "CAST(x AS \u{2026})"),
            ("INTERVAL '7 days'", "INTERVAL '7 days'", "DATEADD"),
            ("d + INTERVAL 7 DAY", "INTERVAL 7", "DATEADD"),
            ("select::int", "::", "CAST(select AS int)"),
            ("x::DECIMAL(10, 2)", "::", "CAST(x AS DECIMAL(10, 2))"),
            ("x::varchar(5) + 1", "::", "CAST(x AS varchar(5))"),
            ("f(x::)", "::", "CAST(x AS \u{2026})"),
            ("f(x::, b)", "::", "CAST(x AS \u{2026})"),
            ("x::1", "::", "CAST(x AS \u{2026})"),
            ("x::order", "::", "CAST(x AS \u{2026})"),
            ("x::date", "::", "CAST(x AS date)"),
            ("x::numeric(p)", "::", "CAST(x AS \u{2026})"),
            ("CASE WHEN a THEN b END::int", "::", "CAST(\u{2026} AS int)"),
            ("ARRAY[1, 2]", "[", ""),
            ("x[1]", "[", ""),
            ("[1]", "[", ""),
            ("{'a': 1}", "{", ""),
            ("?", "?", ""),
            ("a = ?", "?", ""),
            (":start_date", ":", ""),
            ("a > @start_date", "@", ""),
            ("x LIKE 'a' ESCAPE '!'", "ESCAPE", ""),
            ("SUM(x) OVER w", "w", "OVER (\u{2026})"),
            ("f(x) OVER (w)", "w", "OVER (\u{2026})"),
            ("f(x) OVER date", "date", "OVER (\u{2026})"),
            ("f(x) OVER (date)", "date", "OVER (\u{2026})"),
            ("f(x) OVER (w ORDER BY x)", "w", "OVER (\u{2026})"),
            (
                "f(x) OVER (ROWS 2 PRECEDING EXCLUDE CURRENT ROW)",
                "EXCLUDE",
                "",
            ),
            ("f(x) OVER (ROWS CURRENT ROW EXCLUDE TIES)", "EXCLUDE", ""),
            (
                "f(x) OVER (ORDER BY x GROUPS 2 PRECEDING)",
                "GROUPS",
                "ROWS",
            ),
            ("f(x) OVER (GROUPS 2 PRECEDING)", "GROUPS", "ROWS"),
            ("*", "*", "COUNT(*)"),
            ("t.*", "*", "COUNT(*)"),
            ("SUM(t.*)", "*", "COUNT(*)"),
            ("COUNT(DISTINCT *)", "*", "COUNT(*)"),
            ("s.SUM(x)", "s.SUM", "SUM(\u{2026})"),
            ("1 + a.\"b\".f(x)", "a.\"b\".f", "f(\u{2026})"),
            ("x COLLATE y", "COLLATE", ""),
            ("POSITION(x IN (a) COLLATE y)", "COLLATE", ""),
            ("x AT TIME ZONE 'UTC'", "AT TIME ZONE", ""),
        ]
        .map(|(text, at, hint)| (text, at, if hint.is_empty() { ANY } else { hint })),
    );
}

/// Every unsupported form has a hint. This is in all of them.
const ANY: &str = " ";

#[test]
fn missing_parentheses() {
    check(
        Code::NeedsParentheses,
        &[
            ("a = b = c", "=", "write `(a = b) = \u{2026}`"),
            ("a = b <> c", "<>", "write `(a = b) <> \u{2026}`"),
            ("a IS NULL IS NULL", "IS", "write `(a IS NULL) IS \u{2026}`"),
            (
                "x AND (a) = b LIKE c",
                "LIKE",
                "write `((a) = b) LIKE \u{2026}`",
            ),
            (
                "x IN (1) NOT IN (2)",
                "NOT",
                "write `(x IN (1)) NOT \u{2026}`",
            ),
            ("x = NOT a", "NOT", "write `(NOT \u{2026})`"),
            ("1 + NOT a", "NOT", "write `(NOT \u{2026})`"),
            ("- NOT a", "NOT", "write `(NOT \u{2026})`"),
            (
                "1 > NOT CASE WHEN a THEN b END",
                "NOT",
                "write `(NOT \u{2026})`",
            ),
            ("x IN (NOT a)", "NOT", "write `(NOT \u{2026})`"),
            ("x IN (1, NOT a)", "NOT", "write `(NOT \u{2026})`"),
            ("x BETWEEN NOT a AND b", "NOT", "write `(NOT \u{2026})`"),
            ("x BETWEEN a AND NOT b", "NOT", "write `(NOT \u{2026})`"),
            ("x IS DISTINCT FROM NOT a", "NOT", "write `(NOT \u{2026})`"),
            ("x LIKE NOT a", "NOT", "write `(NOT \u{2026})`"),
            ("x IN (a = b)", "=", "x IN ((a = b))"),
            ("x IN (c, a IS NULL)", "IS", "x IN ((a = b))"),
            ("x IN (a OR b)", "OR", "x IN ((a = b))"),
            ("x IN (a AND b)", "AND", "x IN ((a = b))"),
            ("x IN (a, b = c)", "=", "x IN ((a = b))"),
            ("POSITION(x IN (a, b = c))", "=", "x IN ((a = b))"),
            (
                "POSITION(x IN (a, b) = c)",
                "=",
                "write `(x IN (a, b)) = \u{2026}`",
            ),
            ("f(POSITION(x IN (a, b = c)))", "=", "x IN ((a = b))"),
        ],
    );
}

#[test]
fn no_expression() {
    check(
        Code::Empty,
        &[
            ("", "", ""),
            ("  \n", "  \n", ""),
            ("-- todo", "-- todo", ""),
            ("/* a */ ", "/* a */ ", ""),
        ],
    );
}

#[test]
fn limits() {
    let long = "a".repeat(1024 * 1024 + 1);
    assert_eq!(error(&long).code, Code::OverLimit);
    let deep = error(&"(".repeat(200));
    assert_eq!((deep.code, deep.range), (Code::OverLimit, 128..129));
}

#[test]
fn names_that_look_unsupported_still_parse() {
    for text in [
        "SELECT",
        "interval",
        "sum(interval)",
        "orders.interval",
        "exclude",
        "groups",
        "escape",
        "SELECT(a)",
        "with + at",
        "collate",
        "f(x) OVER (ORDER BY groups)",
        "array",
    ] {
        if let Err(error) = parse_text(text) {
            panic!("{text}: {error}");
        }
    }
}

#[test]
fn messages_quote_little_of_the_text() {
    let long = "z".repeat(10_000);
    for text in [
        format!("a {long}"),
        format!("a '{long}'"),
        format!("{long} = b = c"),
        format!("{long}::{long}"),
        format!("a.{long}(x)"),
        format!("f(x) OVER {long}"),
        format!("a \"{long}\""),
    ] {
        let error = error(&text);
        assert!(error.to_string().chars().count() < 200, "{error}");
    }
    // Strings are data, so they stay out of messages.
    assert!(!error("a 'secret'").to_string().contains("secret"));
    assert!(!error("a = 'secret' = b").to_string().contains("secret"));
    assert!(
        !error("a /* secret */ = b = c")
            .to_string()
            .contains("secret")
    );
    // A message is one line, whatever the text has.
    assert!(!error("a \"b\nc\"").message.contains('\n'));
}
