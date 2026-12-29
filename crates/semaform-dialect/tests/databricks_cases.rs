//! Writes each case for Databricks and compares it with the file. Nothing here runs SQL.

mod common;

use std::collections::HashMap;

use common::cases::*;
use semaform_dialect::databricks::Type;

/// What is written, or the refusals and their whole text.
fn written(case: &Case) -> (String, String) {
    let setting = Setting::new(case.kind, case.expression).unwrap_or_else(|it| panic!("{it}"));
    match setting.render_databricks() {
        Ok(it) => (
            format!("{}\t{:?}\t{}", it.sql, it.result, show_error(it.error)),
            String::new(),
        ),
        Err(it) => (setting.refusals(&it).join(" and "), it.to_string()),
    }
}

/// The SQL for a field of the orders, or the refusals.
fn field(expression: &str) -> String {
    let setting = Setting::new("field", expression).unwrap_or_else(|it| panic!("{it}"));
    match setting.render_databricks() {
        Ok(it) => it.sql,
        Err(it) => setting.refusals(&it).join(" and "),
    }
}

#[test]
fn text_is_read_as_a_date_only_to_compare() {
    for expression in [
        "CASE WHEN flag THEN ordered ELSE '2024-01-01' END",
        "CASE WHEN flag THEN '2024-01-01' ELSE shipped END",
    ] {
        assert_eq!(field(expression), "DIA002 at '2024-01-01'");
    }
    let compared = "CASE ordered WHEN '2024-01-01' THEN 1 END = 1";
    assert!(field(compared).contains("WHEN DATE'2024-01-01'"));
}

#[test]
fn zero_fits_a_fraction() {
    let column_type = Type::Decimal {
        precision: 38,
        scale: 38,
    };
    let of = |expression| {
        let setting = Setting::new("field", expression).expect("a field");
        let written = setting.render_databricks_with("AMOUNT", column_type);
        written.map_or_else(|it| setting.refusals(&it).join(" and "), |it| it.sql)
    };
    assert_eq!(of("amount > 0"), "`AMOUNT` > CAST('0' AS DECIMAL(38, 38))");
    assert_eq!(of("amount > 1"), "DIA002 at 1");
    assert_eq!(of("amount IN (1, 0)"), "DIA002 at 1");
    assert_eq!(
        of("0 % (amount + 0)"),
        "DIA002 at amount + 0",
        "a sum has a digit more"
    );
    assert_eq!(
        field("0 = 0"),
        "CAST('0' AS DECIMAL(1, 0)) = CAST('0' AS DECIMAL(1, 0))"
    );
}

/// Cases that are not right yet. The list only shrinks.
const PENDING: &[&str] = &[
    "metric-name",
    "metric-name-used",
    "null-drops-aggregate",
    "null-sum-drops-aggregate",
    "sum",
    "sum-distinct",
    "sum-filter",
    "sum-filter-condition",
    "sum-float",
    "sum-other",
    "sum-null",
    "sum-inexact",
    "sum-discount",
    "count-rows",
    "count-rows-filter",
    "count",
    "count-other",
    "count-inexact",
    "count-distinct",
    "count-distinct-filter",
    "count-distinct-other",
    "count-distinct-inexact",
    "min",
    "max",
    "max-date",
    "max-inexact",
    "min-offset",
    "min-other",
    "ratio",
    "ratio-rows",
    "ratio-float",
    "average",
    "average-filter",
    "average-float",
    "average-rounded",
    "median",
    "median-rounded",
    "median-float",
    "stddev",
    "stddev-samp",
    "stddev-pop",
    "variance",
    "var-samp",
    "var-pop",
    "variance-divisor",
    "stddev-compared",
    "stddev-wide",
    "percentile-disc",
    "percentile-disc-nulls",
    "percentile-disc-filter",
    "percentile-disc-descending",
    "percentile-cont",
    "approx-count",
    "approx-count-times",
    "approx-count-rounded",
    "approx-count-compared",
    "approx-percentile",
    "approx-percentile-one",
    "approx-percentile-filter",
    "null-chain-drops-aggregate",
    "count-distinct-inside",
    "estimate-divided",
    "sum-distinct-function",
    "estimate-like",
    "estimate-contains",
    "median-large-literal",
    "average-large-literal",
    "count-null",
    "count-distinct-null",
    "min-id",
    "approx-count-filter",
    "null-cast-drops-aggregate",
    "estimate-rounded-divisor",
    "average-large-filter",
    "median-large-filter",
    "median-literal",
    "null-cast-plus-count",
    "integer-sum",
    "bigint-sum",
    "median-15",
    "median-16",
    "percentile-seven",
    "sum-scale-17",
    "stddev-one",
    "sum-case",
    "ratio-metrics",
];

#[test]
fn each_case_is_written_as_expected() {
    let expected: HashMap<_, _> = expected_of(Warehouse::Databricks).into_iter().collect();
    let (mut wrong, mut ids, mut done) = (Vec::new(), Vec::new(), Vec::new());
    for case in cases() {
        let expected = &expected[case.id];
        let (found, message) = written(&case);
        let is_right = if expected.is_written() {
            let result = Word::read(expected.result).databricks();
            found == format!("{}\t{result:?}\t{}", expected.sql, expected.error)
        } else {
            let hint = message.split_once("\n  hint: ").map(|it| it.1);
            found == expected.sql
                && match expected.error {
                    "-" => true,
                    shown => hint.is_some_and(|it| it.contains(&format!("`{shown}`"))),
                }
        };
        // A case that is not right yet is refused, and never written wrongly.
        let is_pending = PENDING.contains(&case.id);
        assert!(
            is_right || !is_pending || !message.is_empty(),
            "{}: {found}",
            case.id
        );
        match (is_right, is_pending) {
            (true, true) => done.push(case.id),
            (false, false) => {
                ids.push(case.id);
                wrong.push(format!(
                    "{}: {}\n  expected {}  {}  {}\n  found    {found}\n  {message}",
                    case.id, case.expression, expected.sql, expected.result, expected.error
                ));
            }
            _ => {}
        }
    }
    assert!(
        wrong.is_empty(),
        "{}\n{}\n{ids:?}",
        wrong.len(),
        wrong.join("\n")
    );
    assert!(done.is_empty(), "no longer pending: {done:?}");
}
