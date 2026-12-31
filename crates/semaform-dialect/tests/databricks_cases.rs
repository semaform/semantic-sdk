//! Writes each case for Databricks and compares it with the file. Nothing here runs SQL.

mod common;

use std::collections::HashMap;

use common::cases::*;
use semaform_dialect::Code;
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
fn everything_has_the_guard() {
    let [before, after] = guard();
    for (kind, expression) in [
        ("field", "amount"),
        ("field", "NULL"),
        ("dataset_metric", "SUM(amount)"),
        ("model_metric", "AGG(orders.revenue)"),
    ] {
        let setting = Setting::new(kind, expression).unwrap_or_else(|it| panic!("{it}"));
        let made = setting.render_databricks_whole().expect("SQL");
        let inner = setting.render_databricks().expect("SQL").sql;
        assert_eq!(made.sql, format!("{before}{inner}{after}"));
        assert_eq!(made.sql.matches("TYPEOF").count(), 1, "{expression}");
    }
}

#[test]
fn the_guard_counts_towards_the_longest_sql() {
    // Each backslash is written as two.
    let around = guard().concat().len() + "''".len();
    let most = ((1 << 20) - around) / 2;
    let of = |count: usize| {
        let text = format!("'{}'", "\\".repeat(count));
        // What is left out in the end needs no room for the guard.
        let dropped = Setting::new("field", &format!("CONTAINS({text}, NULL)"));
        let dropped = dropped.unwrap_or_else(|it| panic!("{it}"));
        assert!(dropped.render_databricks_whole().is_ok());
        let expression = text;
        let setting = Setting::new("field", &expression).unwrap_or_else(|it| panic!("{it}"));
        setting.render_databricks_whole()
    };
    let longest = of(most).expect("it has room").sql.len();
    assert!(longest <= 1 << 20 && longest + 2 > 1 << 20, "{longest}");
    let refused = of(most + 1).expect_err("it is too long");
    assert_eq!(refused.refusals[0].code, Code::TooLong);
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

#[test]
fn each_case_is_written_as_expected() {
    let expected: HashMap<_, _> = expected_of(Warehouse::Databricks).into_iter().collect();
    let mut wrong = Vec::new();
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
        if !is_right {
            wrong.push(format!(
                "{}: {}\n  expected {}  {}  {}\n  found    {found}\n  {message}",
                case.id, case.expression, expected.sql, expected.result, expected.error
            ));
        }
    }
    assert!(wrong.is_empty(), "{}\n{}", wrong.len(), wrong.join("\n"));
}
