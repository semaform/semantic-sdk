//! Properties that hold for any text.

mod common;

use std::fmt::Write;
use std::sync::Arc;
use std::time::Instant;

use common::{assert_near_linear, children, live_through, on_a_small_stack, show, sql};
use proptest::prelude::*;
use proptest::sample::select;
use semaform_expr::{Code, Expr, parse_text, resolve};
use semaform_model::{Format, load_str};

/// Words and symbols, most of them with a meaning somewhere.
const WORDS: &[&str] = &[
    "a",
    "b",
    "x",
    "1",
    "2.5",
    "'s'",
    "\"q\"",
    "(",
    ")",
    "(",
    ")",
    ",",
    ".",
    "=",
    "<>",
    "<",
    "+",
    "-",
    "*",
    "/",
    "||",
    "AND",
    "OR",
    "NOT",
    "IN",
    "IS",
    "NULL",
    "LIKE",
    "BETWEEN",
    "DISTINCT",
    "FROM",
    "CASE",
    "WHEN",
    "THEN",
    "ELSE",
    "END",
    "CAST",
    "AS",
    "EXTRACT",
    "POSITION",
    "f",
    "OVER",
    "FILTER",
    "WHERE",
    "WITHIN",
    "GROUP",
    "ORDER",
    "BY",
    "PARTITION",
    "ROWS",
    "RANGE",
    "UNBOUNDED",
    "PRECEDING",
    "FOLLOWING",
    "CURRENT",
    "ROW",
    "NULLS",
    "FIRST",
    "LAST",
    "ASC",
    "DESC",
    "DATE",
    "CURRENT_DATE",
    "TRUE",
    "SELECT",
    "INTERVAL",
    ":",
    "?",
    "[",
    "\u{e9}",
    "#",
    "/* c */",
    "GROUPS",
    "EXCLUDE",
    "ESCAPE",
];

/// Checks what holds for every text.
fn check(text: &str) -> Result<(), TestCaseError> {
    match parse_text(text) {
        Ok(expr) => check_ranges(text, &expr),
        Err(error) => {
            prop_assert!(text.get(error.range.clone()).is_some(), "{:?}", error.range);
            prop_assert!(error.to_string().starts_with(error.code.as_str()));
            prop_assert!(error.span.is_none());
            Ok(())
        }
    }
}

/// The text of each expression gives the same tree on its own, and children are inside
/// their parent, in order, without overlap.
fn check_ranges(text: &str, expr: &Expr) -> Result<(), TestCaseError> {
    let range = expr.range();
    let part = text.get(range.clone());
    let alone = part.and_then(|part| parse_text(part).ok());
    prop_assert_eq!(alone.as_ref().map(show), Some(show(expr)), "{:?}", part);
    let mut end = range.start;
    for child in children(expr) {
        prop_assert!(child.range().start >= end, "{:?} in {:?}", child, expr);
        end = child.range().end;
        check_ranges(text, child)?;
    }
    prop_assert!(end <= range.end);
    Ok(())
}

/// An expression and the tree it must give. Both are built side by side, so the expected
/// tree does not come from the parser. Every operand is in parentheses.
type Pair = (String, String);

fn join(items: &[Pair], separator: &str) -> String {
    let all: Vec<_> = items.iter().map(|(text, _)| format!("({text})")).collect();
    all.join(separator)
}

fn trees(items: &[Pair]) -> String {
    items
        .iter()
        .fold(String::new(), |all, (_, tree)| all + " " + tree)
}

fn leaf() -> impl Strategy<Value = Pair> {
    select(vec![
        ("a", "a"),
        ("t.\"B\"", "t.\"B\""),
        ("rows", "rows"),
        ("unbounded", "unbounded"),
        ("position", "position"),
        ("1.50", "1.50"),
        ("'it''s'", "'it''s'"),
        ("true", "TRUE"),
        ("null", "NULL"),
        ("date '2024-01-01'", "(date '2024-01-01')"),
        ("current_date()", "(current_date)"),
        ("count(*)", "(call count *)"),
    ])
    .prop_map(|(text, tree)| (text.to_owned(), tree.to_owned()))
}

fn chain(items: &[Pair], ops: &[&str]) -> Pair {
    let (mut text, mut tree) = (
        format!("({})", items[0].0),
        format!("(chain {}", items[0].1),
    );
    for ((operand, shown), op) in items[1..].iter().zip(ops.iter().cycle()) {
        write!(text, " {op} ({operand})").unwrap();
        write!(tree, " ({op} {shown})").unwrap();
    }
    (text, tree + ")")
}

fn pair() -> impl Strategy<Value = Pair> {
    leaf().prop_recursive(6, 60, 4, |inner| {
        let some = prop::collection::vec(inner, 2..5);
        let op = select(vec!["=", "<>", "<", "<=", ">", ">="]);
        (some, 0..24_usize, any::<bool>(), op).prop_map(|(all, form, flag, op)| {
            let (a, b, last) = (&all[0], &all[1], &all[all.len() - 1]);
            let (not, not_) = if flag { ("NOT ", "not_") } else { ("", "") };
            match form {
                0 => chain(&all, &["-", "||", "+"]),
                1 => chain(&all, &["/", "*", "%"]),
                2 => (join(&all, " AND "), format!("(and{})", trees(&all))),
                3 => (join(&all, " OR "), format!("(or{})", trees(&all))),
                4 => (format!("NOT ({})", a.0), format!("(not {})", a.1)),
                5 => (format!("-({})", a.0), format!("(minus {})", a.1)),
                6 => (
                    format!("({}) {op} ({})", a.0, b.0),
                    format!("({op} {} {})", a.1, b.1),
                ),
                7 => (
                    format!("({}) {not}BETWEEN ({}) AND ({})", a.0, b.0, last.0),
                    format!("({not_}between {} {} {})", a.1, b.1, last.1),
                ),
                8 => (
                    format!("({}) {not}IN ({})", a.0, join(&all[1..], ", ")),
                    format!("({not_}in{})", trees(&all)),
                ),
                9 => (
                    format!("({}) {not}LIKE ({})", a.0, b.0),
                    format!("({not_}like {} {})", a.1, b.1),
                ),
                10 => (
                    format!("({}) IS {not}NULL", a.0),
                    format!("({not_}null {})", a.1),
                ),
                11 => (
                    format!("({}) IS {not}DISTINCT FROM ({})", a.0, b.0),
                    format!("({not_}distinct {} {})", a.1, b.1),
                ),
                12 => (
                    format!("CASE WHEN {} THEN {} ELSE {} END", a.0, b.0, last.0),
                    format!("(case (when {} {}) (else {}))", a.1, b.1, last.1),
                ),
                13 => (
                    format!("CASE {} WHEN {} THEN {} END", a.0, b.0, last.0),
                    format!("(case (of {}) (when {} {}))", a.1, b.1, last.1),
                ),
                14 => (
                    format!("CAST({} AS DECIMAL(10, 2))", a.0),
                    format!("(cast {} (type DECIMAL 10 2))", a.1),
                ),
                15 => (
                    format!("EXTRACT(year FROM {})", a.0),
                    format!("(extract year {})", a.1),
                ),
                16 | 17 => (
                    format!("POSITION(({}) IN ({}))", a.0, b.0),
                    format!("(position {} {})", a.1, b.1),
                ),
                18 | 19 => (
                    format!("position({})", join(&all, ", ")),
                    format!("(call position{})", trees(&all)),
                ),
                20 => (
                    format!("f({}, {}) FILTER (WHERE {})", a.0, b.0, last.0),
                    format!("(call f {} {} (filter {}))", a.1, b.1, last.1),
                ),
                21 => (
                    format!("f(DISTINCT {}) WITHIN GROUP (ORDER BY {} DESC)", a.0, b.0),
                    format!(
                        "(call f DISTINCT {} (within_group (sort {} desc)))",
                        a.1, b.1
                    ),
                ),
                22 => (
                    format!(
                        "f() OVER (PARTITION BY {} ORDER BY {} NULLS LAST)",
                        a.0, b.0
                    ),
                    format!(
                        "(call f (over (partition_by {}) (order_by (sort {} nulls_last))))",
                        a.1, b.1
                    ),
                ),
                _ => (
                    format!(
                        "f() OVER (ROWS BETWEEN ({}) PRECEDING AND ({}) FOLLOWING)",
                        a.0, b.0
                    ),
                    format!(
                        "(call f (over (rows (preceding {}) (following {}))))",
                        a.1, b.1
                    ),
                ),
            }
        })
    })
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::with_cases(2_000) })]

    #[test]
    fn any_text_returns(text in ".{0,80}") {
        check(&text)?;
    }

    #[test]
    fn any_words_return(words in prop::collection::vec(select(WORDS), 0..14), tight in any::<bool>()) {
        check(&words.join(if tight { "" } else { " " }))?;
    }

    #[test]
    fn expressions_give_the_expected_tree((text, tree) in pair()) {
        let expr = parse_text(&text).map_err(|error| TestCaseError::fail(format!("{error}: {text}")))?;
        prop_assert_eq!(show(&expr), &*tree, "{}", text);
        check_ranges(&text, &expr)?;
        let printed = sql(&expr);
        let again = parse_text(&printed).map_err(|error| TestCaseError::fail(format!("{error}: {printed}")))?;
        prop_assert_eq!(show(&again), tree, "{} as {}", text, printed);
    }
}

/// Every construct that adds a level.
const LEVELS: &[(&str, &str)] = &[
    ("(", " * 2 = 3 AND b)"),
    ("- ", ""),
    ("f(x) OVER (ORDER BY c OR x IN (1, 2 * ", ") DESC)"),
    ("CASE WHEN ", " THEN 1 END"),
    ("CASE a WHEN 1 THEN 2 ELSE b OR 1 = ", " END"),
    ("CAST(", " AS int)"),
    ("POSITION(x IN c OR 1 = ", ")"),
    ("POSITION(b AND 1 = ", " IN x)"),
    (
        "f(x) OVER (ROWS BETWEEN 1 PRECEDING AND b AND x BETWEEN 1 AND 2 * ",
        " FOLLOWING)",
    ),
    (
        "POSITION(a) OVER (ORDER BY c OR x IN (1, 2 + 3 * ",
        ") DESC)",
    ),
    (
        "POSITION(a) OVER (ROWS BETWEEN CURRENT ROW AND b OR c IN (1, 2 + 3 * ",
        ") FOLLOWING)",
    ),
    (
        "POSITION(a) OVER (PARTITION BY b OR c BETWEEN 1 AND 2 + 3 * ",
        ")",
    ),
    ("POSITION(a, b OR c IN (1, 2 + 3 * ", "))"),
    (
        "POSITION(a) WITHIN GROUP (ORDER BY a OR x IN (1, 2 + 3 * ",
        "))",
    ),
    ("POSITION(a) FILTER (WHERE a OR x IN (1, 2 + 3 * ", "))"),
    ("EXTRACT(year FROM ", ")"),
    ("(NOT ", ")"),
    ("f(DISTINCT 1, ", ") FILTER (WHERE a)"),
    ("f(1) FILTER (WHERE a IS NOT DISTINCT FROM ", ")"),
    ("f(1) WITHIN GROUP (ORDER BY a, ", " NULLS LAST)"),
];

/// Nests these constructs, starting over at the end, until there are `levels` levels.
fn nest(order: &[usize], levels: usize) -> String {
    let (mut open, mut close, mut left) = (String::new(), Vec::new(), levels);
    for (start, end) in order.iter().map(|at| LEVELS[*at]).cycle() {
        let needs = if start == "(NOT " { 2 } else { 1 };
        if left < needs {
            break;
        }
        left -= needs;
        open += start;
        close.push(end);
    }
    close.reverse();
    format!(
        "{}{open}a{}{}",
        "(".repeat(left),
        close.concat(),
        ")".repeat(left)
    )
}

fn check_deepest(order: Vec<usize>) {
    on_a_small_stack(move || {
        live_through(&nest(&order, 128));
        assert_eq!(
            parse_text(&nest(&order, 129)).unwrap_err().code,
            Code::OverLimit
        );
    });
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::with_cases(100) })]

    #[test]
    fn random_deep_trees_fit_a_small_stack(order in prop::collection::vec(0..LEVELS.len(), 1..40)) {
        check_deepest(order);
    }
}

#[test]
fn nesting_is_limited_and_fits_a_small_stack() {
    check_deepest((0..LEVELS.len()).collect());
    for at in 0..LEVELS.len() {
        check_deepest(vec![at]);
    }
    // A list adds no level, but the parentheses in it do.
    let lists = |levels: usize| {
        format!(
            "{}a IN (b){}",
            "a IN ((".repeat(levels),
            "))".repeat(levels)
        )
    };
    on_a_small_stack(move || {
        live_through(&lists(128));
        assert_eq!(parse_text(&lists(129)).unwrap_err().code, Code::OverLimit);
    });
}

#[test]
fn parsing_time_grows_linearly() {
    let time = |text: &str| {
        let start = Instant::now();
        parse_text(text).unwrap_or_else(|error| panic!("{error}"));
        start.elapsed()
    };
    let list = |item: &str, separator: &str, count: usize| vec![item; count].join(separator);
    for op in [" + ", " / ", " AND ", " OR "] {
        assert_near_linear(40_000, |n| time(&list("a", op, n)));
    }
    assert_near_linear(40_000, |n| time(&format!("x IN ({})", list("a", ", ", n))));
    assert_near_linear(12_000, |n| time(&list("f(a, b)", " + ", n)));
    assert_near_linear(8_000, |n| {
        time(&format!("f({})", list("POSITION(a IN b)", ", ", n)))
    });
    assert_near_linear(16_000, |n| {
        time(&format!("CASE {} END", list("WHEN a THEN b", " ", n)))
    });
}

#[test]
fn deep_trees_resolve_on_a_small_stack() {
    let model = |sql: &str, declared: &[&str]| {
        let fields = declared
            .iter()
            .map(|name| format!("      - {{name: {name}, expression: {{sql: v}}}}\n"));
        let text = format!(
            "version: \"0.3.0.dev0\"\nname: m\ndatasets:\n  - name: d\n    source: s.d\n    \
             fields:\n{}    metrics:\n      - {{name: total, expression: {{sql: \"{sql}\"}}}}\n",
            fields.collect::<String>()
        );
        let loaded = load_str("m", &text, Format::Yaml);
        Arc::new(loaded.unwrap_or_else(|error| panic!("{error}")).model)
    };
    for at in 0..LEVELS.len() {
        let sql = nest(&[at], 128);
        let valid = model(&sql, &["a", "b", "c", "x"]);
        let invalid = model(&sql, &["b", "c", "x"]);
        on_a_small_stack(move || {
            drop(resolve(valid).unwrap_or_else(|error| panic!("{error}")));
            let report = resolve(invalid).expect_err("no field `a`").report;
            assert_eq!(report.diagnostics[0].code, Code::UnknownField);
        });
    }
}
