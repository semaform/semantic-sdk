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
    assert_eq!(
        field("0 = 0"),
        "CAST('0' AS DECIMAL(1, 0)) = CAST('0' AS DECIMAL(1, 0))"
    );
}

/// Cases that are not right yet. The list only shrinks.
const PENDING: &[&str] = &[
    "number-negative",
    "minus",
    "plus",
    "metric-name",
    "metric-name-used",
    "divide-column",
    "divide-literal",
    "divide-scales",
    "divide-twice",
    "divide-by-quotient",
    "divide-by-zero",
    "divide-no-room",
    "divide-large",
    "add-wide",
    "add-chain",
    "add-null",
    "null-plus-null",
    "subtract-nested",
    "subtract-quotient",
    "times-wide",
    "times-wide-both",
    "times-scales",
    "times-rounded",
    "quotient-times-literal",
    "quotient-times-column",
    "quotient-times-quotient",
    "quotient-compared",
    "quotient-distinct",
    "remainder",
    "remainder-of-quotient",
    "remainder-of-float",
    "minus-minus",
    "minus-sum",
    "float-divided",
    "float-divided-wide",
    "float-times-literal",
    "float-minus-float",
    "other-plus",
    "text-times",
    "date-plus",
    "discount",
    "round-scale",
    "round-more-digits",
    "round-negative",
    "round-used",
    "round-column-digits",
    "round-float",
    "round-literal-divisor",
    "round-quotient",
    "round-refused-part",
    "round-two-quotients",
    "round-case",
    "round-coalesce",
    "coalesce-round",
    "trunc",
    "truncate-more",
    "floor",
    "floor-whole",
    "ceil",
    "ceiling",
    "floor-literal-divisor",
    "trunc-literal-divisor",
    "cast-decimal",
    "cast-decimal-wider",
    "cast-decimal-literal",
    "cast-float-decimal",
    "cast-quotient",
    "cast-inexact",
    "cast-integer",
    "cast-integer-rounded",
    "cast-double",
    "cast-double-wide",
    "cast-boolean",
    "cast-text-boolean",
    "cast-text-number",
    "cast-text",
    "cast-number-text",
    "cast-date-text",
    "cast-price-text",
    "cast-flag-text",
    "cast-note-date",
    "try-note-date",
    "to-date-note",
    "cast-literal-date",
    "try-literal-date",
    "to-date",
    "to-timestamp",
    "cast-timestamp-date",
    "cast-date-timestamp",
    "cast-offset-date",
    "cast-null",
    "cast-null-decimal",
    "try-narrow",
    "try-same",
    "try-rounding-up",
    "try-rounding",
    "try-rounded",
    "try-added-cast",
    "concat",
    "concat-date",
    "concat-chain",
    "concat-price",
    "concat-timestamp",
    "concat-function",
    "concat-null",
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
    "extract-offset",
    "trunc-month",
    "trunc-hour-date",
    "trunc-week",
    "dateadd",
    "dateadd-fraction",
    "datediff",
    "datediff-hour",
    "datediff-week",
    "datediff-week-used",
    "length",
    "lower",
    "upper",
    "trim",
    "ltrim",
    "rtrim",
    "trim-number",
    "left",
    "right",
    "left-inexact",
    "substring",
    "substring-zero",
    "substring-column",
    "replace",
    "replace-column",
    "replace-empty",
    "split-part",
    "split-part-empty",
    "split-part-zero",
    "position",
    "position-in",
    "charindex",
    "contains",
    "startswith",
    "endswith",
    "contains-empty",
    "abs",
    "abs-quotient",
    "sign",
    "sign-quotient",
    "mod-function",
    "sqrt",
    "exp",
    "ln",
    "sin",
    "cos",
    "tan",
    "asin",
    "acos",
    "atan",
    "radians",
    "degrees",
    "power",
    "log",
    "log10",
    "atan2",
    "sqrt-wide",
    "pi",
    "greatest",
    "least",
    "if",
    "iff",
    "nullif",
    "nullif-inexact",
    "divide-nullif",
    "ifnull",
    "nvl",
    "nvl2",
    "zeroifnull",
    "nullifzero",
    "null-argument",
    "null-text-argument",
    "contains-column",
    "sign-float",
    "sign-float-coalesce",
    "nullif-date",
    "nullif-text",
    "null-times-wide",
    "left-negative",
    "regexp-other",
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
    "nullif-float",
    "contains-null",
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
    "estimate-rounded-divisor",
    "null-cast-times-wide",
    "null-times-sum",
    "average-large-filter",
    "median-large-filter",
    "median-literal",
    "nullif-scales",
    "null-cast-plus-count",
    "null-cast-twice",
    "null-cast-scale",
    "greatest-null",
    "round-half-negative",
    "round-hundreds",
    "round-eight-wide",
    "remainder-negative",
    "remainder-negative-divisor",
    "datediff-year-second",
    "datediff-month-back",
    "datediff-quarter",
    "datediff-minute",
    "datediff-seconds-wide",
    "integer-divide",
    "integer-product",
    "integer-remainder",
    "integer-left",
    "integer-lowest-abs",
    "integer-lowest-sign",
    "integer-sum",
    "bigint-sum",
    "float4-times",
    "try-fails-greatest",
    "median-15",
    "median-16",
    "percentile-seven",
    "sum-scale-17",
    "log-base-one",
    "trim-letters",
    "trim-rare",
    "truncate-five",
    "truncate-quotient",
    "stddev-one",
    "sum-case",
    "emoji",
    "nullif-empty",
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
        // Even a case that is not right yet is never written where it has to be refused.
        assert!(
            expected.is_written() || !message.is_empty(),
            "{}: {found}",
            case.id
        );
        match (is_right, PENDING.contains(&case.id)) {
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
