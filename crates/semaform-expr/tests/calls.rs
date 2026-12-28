//! Calls, windows and the forms with their own syntax.

mod common;

use std::time::Instant;

use common::{assert_near_linear, live_through, on_a_small_stack, show, sql};
use semaform_expr::{Arguments, Code, ExprKind, parse_text};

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
fn calls() {
    check(&[
        ("COUNT(*)", "(call COUNT *)"),
        ("COUNT()", "(call COUNT)"),
        ("COUNT(x)", "(call COUNT x)"),
        ("COUNT(DISTINCT x)", "(call COUNT DISTINCT x)"),
        ("f(DISTINCT a, b)", "(call f DISTINCT a b)"),
        ("\"SUM\"(x)", "(call \"SUM\" x)"),
        (
            "coalesce(a = b, c OR d, 1)",
            "(call coalesce (= a b) (or c d) 1)",
        ),
        ("date(x)", "(call date x)"),
        ("position()", "(call position)"),
        (
            "SUM(x) / f(g(y))",
            "(chain (call SUM x) (/ (call f (call g y))))",
        ),
        (
            "P(1) WITHIN GROUP (ORDER BY x) FILTER (WHERE a) OVER ()",
            "(call P 1 (within_group (sort x)) (filter a) (over))",
        ),
    ]);
    reject(&[
        "SUM(",
        "f(,)",
        "f(a,)",
        "f(*, a)",
        "f(DISTINCT)",
        "f(DISTINCT *)",
        "s.SUM(x)",
        "f(x) FILTER (WHERE a) WITHIN GROUP (ORDER BY x)",
        "f(x) OVER () FILTER (WHERE a)",
        "f(x) OVER () OVER ()",
        "f(x) FILTER (a)",
        "f(x) WITHIN GROUP (x)",
        "f(x) OVER w",
        "case(x)",
    ]);
}

#[test]
fn windows() {
    check(&[
        (
            "f(x) OVER (PARTITION BY a, b ORDER BY c DESC NULLS LAST, d ASC)",
            "(call f x (over (partition_by a b) (order_by (sort c desc nulls_last) (sort d asc))))",
        ),
        (
            "f() OVER (ORDER BY desc DESC)",
            "(call f (over (order_by (sort desc desc))))",
        ),
        (
            "f() OVER (ORDER BY desc)",
            "(call f (over (order_by (sort desc))))",
        ),
        (
            "f() OVER (ORDER BY nulls NULLS FIRST)",
            "(call f (over (order_by (sort nulls nulls_first))))",
        ),
        (
            "f() OVER (ORDER BY rows BETWEEN 1 AND 2)",
            "(call f (over (order_by (sort (between rows 1 2)))))",
        ),
        (
            "f() OVER (ORDER BY rows ROWS BETWEEN 1 PRECEDING AND CURRENT ROW)",
            "(call f (over (order_by (sort rows)) (rows (preceding 1) (current_row))))",
        ),
        (
            "f() OVER (PARTITION BY range RANGE UNBOUNDED PRECEDING)",
            "(call f (over (partition_by range) (range (unbounded_preceding))))",
        ),
        (
            "f() OVER (ROWS CURRENT ROW)",
            "(call f (over (rows (current_row))))",
        ),
        (
            "f() OVER (ROWS unbounded PRECEDING)",
            "(call f (over (rows (unbounded_preceding))))",
        ),
        (
            "f() OVER (ROWS (unbounded) PRECEDING)",
            "(call f (over (rows (preceding unbounded))))",
        ),
        (
            "f() OVER (ROWS unbounded + 1 PRECEDING)",
            "(call f (over (rows (preceding (chain unbounded (+ 1))))))",
        ),
        (
            "f() OVER (ROWS current FOLLOWING)",
            "(call f (over (rows (following current))))",
        ),
        (
            "f() OVER (ROWS BETWEEN a AND b PRECEDING AND CURRENT ROW)",
            "(call f (over (rows (preceding (and a b)) (current_row))))",
        ),
        (
            "f() OVER (ROWS BETWEEN 1 FOLLOWING AND UNBOUNDED FOLLOWING)",
            "(call f (over (rows (following 1) (unbounded_following))))",
        ),
    ]);
    reject(&[
        "f() OVER (ORDER BY a PARTITION BY b)",
        "f() OVER (ORDER BY)",
        "f() OVER (PARTITION a)",
        "f() OVER (ROWS 1)",
        "f() OVER (ROWS CURRENT ROW ORDER BY a)",
        "f() OVER (ROWS BETWEEN 1 PRECEDING)",
        "f() OVER (GROUPS 1 PRECEDING)",
        "f() OVER (ORDER BY a NULLS)",
        "f() OVER (ORDER BY a ASC DESC)",
    ]);
}

#[test]
fn forms() {
    check(&[
        ("CASE WHEN a THEN 1 END", "(case (when a 1))"),
        (
            "CASE x WHEN 1 THEN 'a' WHEN 2 THEN 'b' ELSE c OR d END",
            "(case (of x) (when 1 'a') (when 2 'b') (else (or c d)))",
        ),
        (
            "CASE CASE WHEN a THEN b END WHEN 1 THEN 2 END",
            "(case (of (case (when a b))) (when 1 2))",
        ),
        ("CAST(x AS \"My Type\"(3))", "(cast x (type \"My Type\" 3))"),
        (
            "CAST(a = b AS DECIMAL(10, 2))",
            "(cast (= a b) (type DECIMAL 10 2))",
        ),
        ("TRY_CAST(x AS date)", "(try_cast x (type date))"),
        ("EXTRACT(date FROM x)", "(extract date x)"),
        (
            "extract(\"Year\" from a + b)",
            "(extract \"Year\" (chain a (+ b)))",
        ),
    ]);
    reject(&[
        "CASE END",
        "CASE x END",
        "CASE WHEN a END",
        "CASE WHEN a THEN b",
        "CASE WHEN a THEN b ELSE END",
        "CAST(x)",
        "CAST(x AS)",
        "CAST(x AS DOUBLE PRECISION)",
        "CAST(x AS DECIMAL())",
        "CAST(x AS DECIMAL(1, 2, 3))",
        "CAST(x AS DECIMAL(a))",
        "EXTRACT(a.b FROM x)",
        "EXTRACT(year, x)",
        "CAST(x AS int) OVER ()",
    ]);
}

#[test]
fn position_finds_the_right_in() {
    check(&[
        ("POSITION('a' IN str)", "(position 'a' str)"),
        ("POSITION(a, b)", "(call POSITION a b)"),
        ("POSITION(x IN (a))", "(position x a)"),
        ("POSITION((x IN (a)))", "(call POSITION (in x a))"),
        ("POSITION(x IN (a), b)", "(call POSITION (in x a) b)"),
        ("POSITION(x IN (a) IN (b))", "(position (in x a) b)"),
        (
            "POSITION(x IN (a) IN (b) IN (c))",
            "(position (in x a) (in b c))",
        ),
        ("POSITION(x IN (a) IN (b, c))", "(position x (in a b c))"),
        (
            "POSITION(x IN (a) OR y IN (b))",
            "(position (or (in x a) y) b)",
        ),
        ("POSITION(x IN (a) AND y)", "(position x (and a y))"),
        ("POSITION(x IN (a) + b)", "(position x (chain a (+ b)))"),
        ("POSITION(x IN (a = b))", "(position x (= a b))"),
        (
            "POSITION(x IN (a, b) AND y)",
            "(call POSITION (and (in x a b) y))",
        ),
        (
            "POSITION(x IN (a)) OVER ()",
            "(call POSITION (in x a) (over))",
        ),
        ("POSITION(x NOT IN (a))", "(call POSITION (not_in x a))"),
        ("POSITION(NOT x IN y)", "(position (not x) y)"),
        (
            "POSITION(x BETWEEN 1 AND 2 IN y)",
            "(position (between x 1 2) y)",
        ),
        (
            "POSITION(x IN POSITION(y IN (z)))",
            "(position x (position y z))",
        ),
        (
            "position(position(a in b) in c)",
            "(position (position a b) c)",
        ),
        (
            "POSITION(x IN y IN (a) OR z IN (b) OR z IN (b))",
            "(position x (or (in y a) (in z b) (in z b)))",
        ),
    ]);
    reject(&[
        "POSITION(x IN)",
        "POSITION(IN x)",
        "POSITION(x IN y IN z)",
        "POSITION(x IN y, z)",
        "POSITION(x IN (a, b) + c)",
        "POSITION(x IN y) OVER ()",
        "POSITION(DISTINCT x IN y)",
        "POSITION(# IN a)",
    ]);
}

fn repeat(clause: &str) -> impl Fn(usize) -> String + '_ {
    move |count| format!("POSITION(x IN {} OR y)", vec![clause; count].join(" OR "))
}

fn nested_positions(levels: usize) -> String {
    let (open, close) = ("POSITION(x IN (", ") AND y)");
    format!("{}a{}", open.repeat(levels), close.repeat(levels))
}

#[test]
fn position_time_grows_linearly() {
    let time = |text: &str| {
        let start = Instant::now();
        let parsed = parse_text(text);
        assert!(!matches!(parsed, Err(error) if error.code == Code::OverLimit));
        start.elapsed()
    };
    assert_near_linear(64, |levels| time(&nested_positions(levels)));
    // The same through the clauses of ordinary calls inside.
    assert_near_linear(32, |levels| {
        let (open, close) = ("POSITION(x IN (POSITION(a) OVER (ORDER BY ", ")))");
        time(&format!("{}a{}", open.repeat(levels), close.repeat(levels)))
    });
    // The innermost error is found again from every level.
    assert_near_linear(64, |levels| {
        time(&nested_positions(levels).replace('a', "a +"))
    });
    // Its only split is the first `IN`.
    assert_near_linear(12_000, |n| {
        time(&repeat("z IN (b)")(n).replacen("z", "y IN (a) OR z", 1))
    });
    assert_near_linear(12_000, |n| time(&repeat("(a) OR x IN (a)")(n / 2)));
    assert_near_linear(12_000, |n| time(&repeat("(a, b) OR x IN (a, b)")(n / 2)));
    // All of them look usable until the end.
    assert_near_linear(12_000, |n| {
        time(&repeat("(a) OR x IN (a)")(n / 2).replace("y)", "+)"))
    });
}

#[test]
fn position_has_one_nesting_limit() {
    assert!(parse_text(&nested_positions(64)).is_ok());
    let code = |text: &str| parse_text(text).unwrap_err().code;
    assert_eq!(code(&nested_positions(65)), Code::OverLimit);
    let inside =
        |calls: usize, text: &str| format!("{}{text}{}", "f(".repeat(calls), ")".repeat(calls));
    // An ordinary call would need one level less, but is another tree.
    assert!(parse_text(&inside(126, "POSITION(x IN (a))")).is_ok());
    assert_eq!(code(&inside(127, "POSITION(x IN (a))")), Code::OverLimit);
    let text = inside(125, "POSITION(x IN (POSITION(f(y))))");
    let error = parse_text(&text).unwrap_err();
    assert_eq!(
        (error.code, &text[error.range.start..]),
        (Code::OverLimit, &*format!("f(y)))){}", ")".repeat(125)))
    );
    assert!(parse_text(&inside(127, "POSITION((x), a)")).is_err());
    assert!(parse_text(&inside(127, "POSITION(x, a)")).is_ok());
}

#[test]
fn calls_and_forms_fit_a_small_stack() {
    on_a_small_stack(|| {
        for (open, close) in [
            ("f(", ")"),
            ("f(c OR b AND x IN (1, 1 + 2 * ", "))"),
            ("f(DISTINCT c OR b AND 1 = 1 + 2 * ", ")"),
            ("CASE WHEN c OR b AND 1 = 1 + 2 * ", " THEN 1 END"),
            ("CASE WHEN 1 THEN 1 ELSE c OR b AND 1 = 1 + 2 * ", " END"),
            ("CAST(c OR b AND 1 = 1 + 2 * ", " AS int)"),
            ("EXTRACT(year FROM c OR b AND 1 = 1 + 2 * ", ")"),
            ("POSITION(c OR b AND 1 = 1 + 2 * ", " IN x)"),
            ("POSITION(x IN c OR b AND 1 = 1 + 2 * ", ")"),
            ("f(x) FILTER (WHERE c OR b AND 1 = 1 + 2 * ", ")"),
            ("f(x) WITHIN GROUP (ORDER BY c OR b AND 1 = 1 + 2 * ", ")"),
            ("f(x) OVER (PARTITION BY c OR b AND 1 = 1 + 2 * ", ")"),
            (
                "f(x) OVER (ORDER BY c OR b AND x IN (1, 1 + 2 * ",
                ") DESC)",
            ),
            (
                "f(x) OVER (ROWS BETWEEN 1 PRECEDING AND c OR b AND x IN (1, 1 + 2 * ",
                ") FOLLOWING)",
            ),
        ] {
            let nest = |n: usize| format!("{}a{}", open.repeat(n), close.repeat(n));
            live_through(&nest(128));
            assert_eq!(
                parse_text(&nest(129)).unwrap_err().code,
                Code::OverLimit,
                "{open}"
            );
        }
    });
}

#[test]
fn printed_expressions_parse_back() {
    for text in [
        "POSITION((x IN (a)))",
        "POSITION((x IN (a)), b)",
        "POSITION((x IN (a)) AND y)",
        "\"POSITION\"(x IN (a))",
        "POSITION(x IN (a))",
        "POSITION(x IN (a) IN (b))",
        "POSITION(x IN (a) IN (b, c))",
        "POSITION(x IN (y IN (a, b)))",
        "x IN ((a OR b), (c = d))",
        "x IN ((y IN (a)))",
        "(a = b) = (c = d)",
        "(a IS NULL) IS NULL",
        "a - (b - c) - (d + e) || (f * (g / h))",
        "(a - b) - c",
        "(a OR b) OR (c OR d) AND (e AND f)",
        "NOT (a AND b) AND NOT (NOT c)",
        "- (- a) * - (b * c)",
        "(a BETWEEN 1 AND 2) BETWEEN (b = c) AND d",
        "f() OVER (ROWS BETWEEN (unbounded) PRECEDING AND a OR b FOLLOWING)",
        "f() OVER (ROWS (current) PRECEDING)",
        "CASE (a = b) WHEN c OR d THEN 1 ELSE 'it''s' END",
        "CAST(x AS \"a\"\"b\"(1, 2))",
        "PERCENTILE_CONT(0.5) WITHIN GROUP (ORDER BY x DESC NULLS LAST) FILTER (WHERE y)",
    ] {
        let expr = parse_text(text).unwrap_or_else(|error| panic!("{text}: {error}"));
        let printed = sql(&expr);
        match parse_text(&printed) {
            Ok(again) => assert_eq!(show(&again), show(&expr), "{text} as {printed}"),
            Err(error) => panic!("{text} as {printed}: {error}"),
        }
    }
}

#[test]
fn ranges_cover_clauses() {
    let text = "f(DISTINCT a) WITHIN GROUP (ORDER BY b DESC, c) FILTER (WHERE (d)) \
        OVER (PARTITION BY e, (f) ORDER BY g NULLS LAST ROWS BETWEEN 1 PRECEDING AND CURRENT ROW)";
    let expr = parse_text(text).unwrap();
    let at = |range: std::ops::Range<usize>| &text[range];
    assert_eq!(at(expr.range()), text);
    let ExprKind::Call(call) = expr.kind() else {
        panic!("{expr:?}");
    };
    let Arguments::Distinct { keyword, .. } = &call.arguments else {
        panic!("{expr:?}");
    };
    assert_eq!(at(keyword.clone()), "DISTINCT");
    assert_eq!(at(call.name.range.clone()), "f");
    let within = call.within_group.as_ref().unwrap();
    assert_eq!(
        at(within.range.clone()),
        "WITHIN GROUP (ORDER BY b DESC, c)"
    );
    assert_eq!(at(within.items[0].range.clone()), "b DESC");
    let filter = call.filter.as_ref().unwrap();
    assert_eq!(at(filter.range.clone()), "FILTER (WHERE (d))");
    assert_eq!(at(filter.predicate.range()), "d");
    let over = call.over.as_ref().unwrap();
    assert!(at(over.range.clone()).starts_with("OVER (") && over.range.end == text.len());
    let partition = over.partition_by.as_ref().unwrap();
    assert_eq!(at(partition.range.clone()), "PARTITION BY e, (f)");
    let order = over.order_by.as_ref().unwrap();
    assert_eq!(at(order.range.clone()), "ORDER BY g NULLS LAST");
    let frame = over.frame.as_ref().unwrap();
    assert_eq!(
        at(frame.range.clone()),
        "ROWS BETWEEN 1 PRECEDING AND CURRENT ROW"
    );
    assert_eq!(at(frame.start.range.clone()), "1 PRECEDING");
    assert_eq!(at(frame.end.as_ref().unwrap().range.clone()), "CURRENT ROW");

    let text = "CASE WHEN a THEN (b) END + CAST(c AS DECIMAL(10, 2)) + POSITION((d) IN (e) + f)";
    let expr = parse_text(text).unwrap();
    let at = |range: std::ops::Range<usize>| &text[range];
    let ExprKind::Chain(chain) = expr.kind() else {
        panic!("{expr:?}");
    };
    let ExprKind::Case(case) = chain.first.kind() else {
        panic!("{expr:?}");
    };
    assert_eq!(at(chain.first.range()), "CASE WHEN a THEN (b) END");
    assert_eq!(at(case.branches[0].range.clone()), "WHEN a THEN (b)");
    let ExprKind::Cast(cast) = chain.rest[0].operand.kind() else {
        panic!("{expr:?}");
    };
    assert_eq!(at(cast.target.range.clone()), "DECIMAL(10, 2)");
    assert_eq!(at(cast.target.arguments[1].range.clone()), "2");
    let ExprKind::Position(position) = chain.rest[1].operand.kind() else {
        panic!("{expr:?}");
    };
    assert_eq!(at(position.needle.range()), "d");
    assert_eq!(at(position.haystack.range()), "(e) + f");
    assert_eq!(
        at(chain.rest[1].operand.range()),
        "POSITION((d) IN (e) + f)"
    );
}
