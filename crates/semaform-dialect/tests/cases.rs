//! Writes each case and compares it with the files. Nothing here runs SQL.

mod common;

use std::collections::{HashMap, HashSet};

use common::cases::*;
use common::evaluate::{Cell, Evaluation, Products, evaluate, evaluate_rows, read};
use num_traits::{Signed, ToPrimitive, Zero};
use semaform_dialect::Code;

#[test]
fn every_case_loads_resolves_and_checks() {
    let wrong: Vec<_> = cases()
        .iter()
        .filter_map(|it| {
            let error = Setting::new(it.kind, it.expression).err()?;
            Some(format!("{}: {}\n{error}", it.id, it.expression))
        })
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The row of `snowflake.tsv` that says what is written.
fn written(case: &Case) -> (String, String) {
    let setting = Setting::new(case.kind, case.expression).unwrap_or_else(|it| panic!("{it}"));
    match setting.render() {
        Ok(it) => (
            format!("{}\t{:?}\t{}", it.sql, it.result, show_error(it.error)),
            String::new(),
        ),
        Err(it) => (setting.refusals(&it).join(" and "), it.to_string()),
    }
}

#[test]
fn each_case_is_written_as_expected() {
    let expected: HashMap<_, _> = expected_of(Warehouse::Snowflake).into_iter().collect();
    let mut wrong = Vec::new();
    for case in cases() {
        let Some(expected) = expected.get(case.id) else {
            continue;
        };
        let (found, message) = written(&case);
        let is_right = if expected.is_written() {
            let result = Word::read(expected.result).snowflake();
            found == format!("{}\t{result:?}\t{}", expected.sql, expected.error)
        } else {
            let hint = message.split_once("\n  hint: ").map(|it| it.1);
            found == expected.sql
                && match expected.error {
                    "-" => true,
                    shown => hint.is_some_and(|it| it.contains(&format!("`{shown}`"))),
                }
        };
        if !is_right {
            wrong.push(format!(
                "{}: {}\n  expected {}  {}  {}\n  found    {found}\n  {message}",
                case.id, case.expression, expected.sql, expected.result, expected.error
            ));
        }
    }
    assert!(wrong.is_empty(), "{}\n{}", wrong.len(), wrong.join("\n"));
}

#[test]
fn ids_match_in_all_files() {
    let ids: Vec<_> = cases().iter().map(|it| it.id).collect();
    let unique: HashSet<_> = ids.iter().copied().collect();
    assert_eq!(ids.len(), unique.len(), "an id is there twice");
    let snowflake: Vec<_> = expected_of(Warehouse::Snowflake)
        .iter()
        .map(|it| it.0)
        .collect();
    assert_eq!(ids, snowflake, "both files have the same order");
    let sets = rows();
    let mut seen = HashSet::new();
    for it in results() {
        assert!(unique.contains(it.id), "a result for {}", it.id);
        assert!(seen.insert((it.id, it.set, it.row)), "{} twice", it.id);
        let rows = sets.get(it.set).expect(it.set);
        let case = cases().into_iter().find(|case| case.id == it.id);
        assert_eq!(it.row.is_some(), case.expect(it.id).kind == "field");
        if let Some(row) = it.row {
            assert!(rows.iter().any(|(number, _)| *number == row), "{}", it.id);
        }
    }
}

/// Whether a cell is what the file says.
fn agrees(cell: &Cell, outcome: &Outcome, error: &str) -> bool {
    let Some(text) = &outcome.value else {
        return cell.is_null();
    };
    match cell {
        Cell::Number {
            value: Some(value), ..
        } => {
            let far = (value - read(text)).abs();
            match outcome.comparison {
                "exact" => far.is_zero(),
                "within" => far <= read(error),
                _ => false,
            }
        }
        Cell::Double(Some(value)) => {
            let expected = read(text).to_f64().expect("a number");
            outcome.comparison == "floating" && (value - expected).abs() <= 1e-9 * expected.abs()
        }
        Cell::Boolean(Some(it)) => it.to_string() == *text,
        Cell::Text(Some(it)) => it == text,
        _ => false,
    }
}

#[test]
fn results_agree_with_the_written_sql() {
    let sets = rows();
    let expected: HashMap<_, _> = expected_of(Warehouse::Snowflake).into_iter().collect();
    let shape = cells(&sets["nulls"][0].1);
    let (mut wrong, mut skipped) = (Vec::new(), Vec::new());
    for outcome in results() {
        let case = &expected[outcome.id];
        if !case.is_written() || outcome.value.as_deref() == Some("open") {
            continue;
        }
        let rows: Vec<_> = sets[outcome.set]
            .iter()
            .filter(|it| outcome.row.is_none_or(|number| number == it.0))
            .map(|it| cells(&it.1))
            .collect();
        let made = |products| match outcome.row {
            Some(_) => evaluate(case.sql, &rows[0], products),
            None => evaluate_rows(case.sql, &shape, &rows, products),
        };
        for products in [Products::Rounded, Products::Cut] {
            let is_right = match made(products) {
                Evaluation::Value(cell) => agrees(&cell, &outcome, case.error),
                Evaluation::Fails(_) => outcome.value.as_deref() == Some("error"),
                Evaluation::Unsupported(_) => {
                    if !skipped.contains(&outcome.id) {
                        skipped.push(outcome.id);
                    }
                    true
                }
            };
            if !is_right {
                let found = made(products);
                wrong.push(format!(
                    "{} {} {:?}: {:?}, found {found:?}",
                    outcome.id, outcome.set, outcome.row, outcome.value
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert_eq!(skipped, NOT_EVALUATED);
}

/// Written cases with something that the evaluator does not know, such as dates.
const NOT_EVALUATED: &[&str] = &[
    "name-other",
    "is-null-other",
    "not-between-dates",
    "like",
    "not-ilike",
    "date-text",
    "date-distinct",
    "timestamp-date-text",
    "timestamp-date",
    "time-text",
    "offset-timestamps",
    "literal-date",
    "literal-time",
    "literal-timestamp",
    "metric-name",
    "metric-name-used",
    "cast-date-text",
    "cast-literal-date",
    "cast-timestamp-date",
    "cast-date-timestamp",
    "cast-timestamp-time",
    "concat-date",
    "year",
    "quarter",
    "month",
    "day",
    "dayofyear",
    "hour",
    "hour-time",
    "minute",
    "second",
    "date-part",
    "extract",
    "extract-dayofweek",
    "trunc-month",
    "trunc-hour",
    "trunc-hour-date",
    "trunc-week",
    "dateadd",
    "dateadd-column",
    "dateadd-hour",
    "datediff",
    "datediff-hour",
    "datediff-week",
    "datediff-week-used",
    "trim",
    "ltrim",
    "rtrim",
    "to-date",
    "to-timestamp",
    "cast-literal-time",
    "literal-fraction",
    "cast-null",
    "nullif-date",
    "nullif-text",
    "count-other",
    "max-date",
    "approx-count",
    "approx-count-times",
    "approx-count-rounded",
    "approx-percentile",
    "like-backslash",
    "like-column",
    "like-underscore",
    "datediff-year-second",
    "datediff-month-back",
    "datediff-quarter",
    "datediff-minute",
    "datediff-seconds-wide",
    "trim-letters",
    "trim-rare",
    "nanosecond",
    "ratio-metrics",
];

/// The state of each rule in the evidence. It is open if one of its rows is.
fn rules() -> HashMap<&'static str, &'static str> {
    let mut rules = HashMap::new();
    let (table, _) = EVIDENCE.split_once("## What is open").expect("a section");
    for row in table.lines().filter_map(|it| it.strip_prefix("| `")) {
        let cells: Vec<_> = row.split(" | ").collect();
        let [name, state, url, quote, date] = cells[..] else {
            panic!("a rule: {row}");
        };
        let name = name.trim_end_matches('`');
        assert!(["documented", "run", "open"].contains(&state), "{row}");
        assert!(quote.len() > 5, "{row}");
        if state != "open" {
            let date = date.trim_end_matches(" |");
            let is_digit = |it: &str| it.bytes().all(|it| it.is_ascii_digit());
            assert!(date.len() == 10 && date.split('-').all(is_digit), "{row}");
        }
        if state == "documented" {
            assert!(url.starts_with("<https://docs.snowflake.com/"), "{row}");
        }
        let known = rules.entry(name).or_insert(state);
        if state == "open" {
            *known = state;
        }
    }
    rules
}

#[test]
fn rules_are_known_and_open_ones_write_nothing() {
    let rules = rules();
    let mut used = HashSet::new();
    for (id, expected) in expected_of(Warehouse::Snowflake) {
        for rule in &expected.rules {
            let state = rules
                .get(rule)
                .unwrap_or_else(|| panic!("{id}: no rule {rule}"));
            assert!(!expected.is_written() || *state != "open", "{id}: {rule}");
            used.insert(*rule);
        }
    }
    let unused: Vec<_> = rules.keys().filter(|it| !used.contains(*it)).collect();
    assert!(unused.is_empty(), "rules without a case: {unused:?}");
}

#[test]
fn what_is_open_is_listed() {
    let (_, section) = EVIDENCE.split_once("## What is open").expect("a section");
    let (section, _) = section.split_once("## Sessions").expect("a section");
    let rows = section.lines().filter_map(|it| it.strip_prefix("| `"));
    let listed = rows.flat_map(|it| it.split(" | ").next().expect("a cell").split(", "));
    let mut listed: Vec<_> = listed.map(|it| it.trim_matches('`')).collect();
    let open = rules().into_iter().filter(|it| it.1 == "open");
    let mut open: Vec<_> = open.map(|it| it.0).collect();
    listed.sort_unstable();
    open.sort_unstable();
    assert_eq!(listed, open);
}

#[test]
fn each_code_has_a_case_at_an_exact_place() {
    let cases: Vec<_> = expected_of(Warehouse::Snowflake);
    let has = |code: &Code| cases.iter().any(|it| it.1.sql.starts_with(code.as_str()));
    let missing: Vec<_> = Code::ALL.iter().filter(|it| !has(it)).collect();
    // `tests/refusals.rs` and `tests/sources.rs` have the others, which need another model or
    // another source.
    assert_eq!(
        missing,
        [
            &Code::UnknownName,
            &Code::DialectOnly,
            &Code::BlockedMetric,
            &Code::TooLong,
            &Code::UnknownOwner,
        ]
    );
}
