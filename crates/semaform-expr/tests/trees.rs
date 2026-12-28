//! The shape of the trees.

mod common;

use common::{live_through, on_a_small_stack, show};
use semaform_expr::{Code, ExprKind, parse_text};

#[track_caller]
fn check(cases: &[(&str, &str)]) {
    for (text, expected) in cases {
        match parse_text(text) {
            Ok(expr) => assert_eq!(show(&expr), *expected, "{text}"),
            Err(error) => panic!("{text}: {error}"),
        }
    }
}

#[track_caller]
fn reject(cases: &[&str]) {
    for text in cases {
        if let Ok(expr) = parse_text(text) {
            panic!("{text} gives {}", show(&expr));
        }
    }
}

#[test]
fn chains_keep_the_order_of_evaluation() {
    check(&[
        ("a - b - c", "(chain a (- b) (- c))"),
        ("a - (b - c)", "(chain a (- (chain b (- c))))"),
        ("(a - b) - c", "(chain (chain a (- b)) (- c))"),
        ("a + (b + c)", "(chain a (+ (chain b (+ c))))"),
        ("a || b + c", "(chain a (|| b) (+ c))"),
        ("a + b || c", "(chain a (+ b) (|| c))"),
        ("a || (b + c)", "(chain a (|| (chain b (+ c))))"),
        ("a / (b / c)", "(chain a (/ (chain b (/ c))))"),
        ("a * (b / c) % d", "(chain a (* (chain b (/ c))) (% d))"),
        ("a + b * c - d", "(chain a (+ (chain b (* c))) (- d))"),
        ("a AND (b AND c)", "(and a (and b c))"),
        ("a AND b AND c", "(and a b c)"),
        ("(a OR b) OR c", "(or (or a b) c)"),
        ("((a))", "a"),
        (
            "c_first_name || ' ' || c_last_name",
            "(chain c_first_name (|| ' ') (|| c_last_name))",
        ),
    ]);
}

#[test]
fn operators_have_the_published_precedence() {
    check(&[
        ("NOT a = b AND c", "(and (not (= a b)) c)"),
        ("NOT NOT a", "(not (not a))"),
        ("a BETWEEN b AND c AND d", "(and (between a b c) d)"),
        (
            "a NOT BETWEEN b + 1 AND c",
            "(not_between a (chain b (+ 1)) c)",
        ),
        ("-a * b", "(chain (minus a) (* b))"),
        ("- - a", "(minus (minus a))"),
        (
            "-x + +y * (z - 1) / 2",
            "(chain (minus x) (+ (chain (plus y) (* (chain z (- 1))) (/ 2))))",
        ),
        ("a AND b OR c AND d", "(or (and a b) (and c d))"),
        ("a OR b AND NOT c", "(or a (and b (not c)))"),
        ("(a = b) = c", "(= (= a b) c)"),
        ("a + 1 >= b * 2", "(>= (chain a (+ 1)) (chain b (* 2)))"),
        ("a != b", "(<> a b)"),
        ("x = (NOT a)", "(= x (not a))"),
    ]);
}

#[test]
fn predicates() {
    check(&[
        ("x IN (1, 2, 3)", "(in x 1 2 3)"),
        ("x NOT IN ('a')", "(not_in x 'a')"),
        ("x IN ((a = b), c)", "(in x (= a b) c)"),
        ("a IN ((b IN (c)))", "(in a (in b c))"),
        ("s LIKE 'a%'", "(like s 'a%')"),
        (
            "s NOT ILIKE 'a' || 'b'",
            "(not_ilike s (chain 'a' (|| 'b')))",
        ),
        ("x IS NULL", "(null x)"),
        ("x IS NOT NULL", "(not_null x)"),
        ("a IS DISTINCT FROM b", "(distinct a b)"),
        (
            "a is not distinct from b + 1",
            "(not_distinct a (chain b (+ 1)))",
        ),
    ]);
    reject(&[
        "a = b = c",
        "x = NOT a",
        "1 + NOT a",
        "- NOT a",
        "x IN ()",
        "x IN (a = b)",
        "a IN (b IN (c))",
        "x IN (1,)",
        "x IN 1",
        "a IS NULL IS NULL",
        "a IS",
        "a IS 1",
        "x BETWEEN 1",
        "x BETWEEN 1 5",
        "x NOT 5",
        "a LIKE b LIKE c",
    ]);
}

#[test]
fn names_and_literals() {
    check(&[
        ("date", "date"),
        ("date.year", "date.year"),
        ("a.date", "a.date"),
        ("schema.dataset.\"Field\"", "schema.dataset.\"Field\""),
        ("a /* c */ . b", "a.b"),
        ("\"\"\"\"", "\"\"\"\""),
        ("SELECT", "SELECT"),
        ("interval", "interval"),
        ("orders.interval", "orders.interval"),
        ("rows + position", "(chain rows (+ position))"),
        ("filter", "filter"),
        ("over", "over"),
        ("range", "range"),
        ("DATE '2024-01-15'", "(date '2024-01-15')"),
        ("date'x' || time 'y'", "(chain (date 'x') (|| (time 'y')))"),
        ("Timestamp_NTZ 'x'", "(timestamp_ntz 'x')"),
        ("timestamp 'x'", "(timestamp 'x')"),
        ("true", "TRUE"),
        ("False", "FALSE"),
        ("NULL", "NULL"),
        ("'it''s'", "'it''s'"),
        ("1.50e-3", "1.50e-3"),
        ("CURRENT_DATE", "(current_date)"),
        ("current_date ( )", "(current_date)"),
        ("CURRENT_TIME", "(current_time)"),
        ("CURRENT_TIMESTAMP()", "(current_timestamp)"),
    ]);
    reject(&[
        "x.order",
        "a.CURRENT_DATE",
        "CURRENT_DATE(1)",
        "a b",
        "a.",
        ".a",
        "a..b",
        "'a' 'b'",
        "1.a",
        "order",
        "\"\"",
    ]);
    let value = |text| match parse_text(text).unwrap().kind() {
        ExprKind::Name(name) => (name.parts[0].value.clone(), name.parts[0].quoted),
        other => panic!("{other:?}"),
    };
    assert_eq!(value("\"say \"\"hi\"\"\""), ("say \"hi\"".to_owned(), true));
    assert_eq!(value("Id"), ("Id".to_owned(), false));
}

#[test]
fn ranges_cover_operators_and_operands() {
    let text = "a - (bc.\"d\" + 1)";
    let expr = parse_text(text).unwrap();
    assert_eq!(&text[expr.range()], text);
    let ExprKind::Chain(outer) = expr.kind() else {
        panic!("{expr:?}");
    };
    assert_eq!(&text[outer.first.range()], "a");
    let step = &outer.rest[0];
    assert_eq!(&text[step.op_range.clone()], "-");
    assert_eq!(&text[step.operand.range()], "bc.\"d\" + 1");
    let ExprKind::Chain(inner) = step.operand.kind() else {
        panic!("{expr:?}");
    };
    let ExprKind::Name(name) = inner.first.kind() else {
        panic!("{expr:?}");
    };
    let parts: Vec<_> = name
        .parts
        .iter()
        .map(|part| &text[part.range.clone()])
        .collect();
    assert_eq!(parts, ["bc", "\"d\""]);
    assert_eq!(&text[inner.rest[0].op_range.clone()], "+");

    // A left operand's parentheses are part of the whole, but not of the operand.
    let text = " (a) NOT  IN (b) ";
    let expr = parse_text(text).unwrap();
    assert_eq!(&text[expr.range()], "(a) NOT  IN (b)");
    let ExprKind::InList(list) = expr.kind() else {
        panic!("{expr:?}");
    };
    assert_eq!(&text[list.operand.range()], "a");
    assert_eq!(&text[list.op_range.clone()], "NOT  IN");
}

#[test]
fn deep_operators_fit_a_small_stack() {
    on_a_small_stack(|| {
        for (open, close) in [("(", ")"), ("- ", ""), ("NOT ", ""), ("NOT (", " = 1) ")] {
            let levels = if open == "NOT (" { 64 } else { 128 };
            let nest = |levels| format!("{}a{}", open.repeat(levels), close.repeat(levels));
            live_through(&nest(levels));
            let error = parse_text(&nest(levels + 1)).unwrap_err();
            assert_eq!(error.code, Code::OverLimit, "{open}");
        }
        // Every kind of operator at every level, on either side of what is nested.
        for (open, close) in [
            ("(", " * 2 + 1 = 3 AND b OR c)"),
            ("(c OR b AND 3 = 1 + 2 * ", ")"),
            ("(c OR b AND x IN (1, 1 + 2 * ", "))"),
            ("(c OR b AND x BETWEEN 1 AND 1 + 2 * ", ")"),
            ("(c OR b AND x NOT LIKE 1 + 2 * ", ")"),
            ("(c OR b AND x IS DISTINCT FROM 1 + 2 * ", ")"),
        ] {
            live_through(&format!("{}a{}", open.repeat(128), close.repeat(128)));
        }
        for op in ["+", "*", "AND", "OR"] {
            live_through(&vec!["a"; 40_000].join(&format!(" {op} ")));
        }
    });
}
