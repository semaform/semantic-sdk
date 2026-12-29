//! That the SQL for Databricks gives what the portable language says, as far as its
//! documentation can show that. See `common/databricks.rs`.

mod common;

use std::collections::HashMap;

use common::cases::{Outcome, Row, Warehouse, Word, columns_of, expected_of, results, rows};
use common::databricks::calendar::{date, days};
use common::databricks::{
    Cell, Columns, Digits38, ESTIMATE, Evaluation, Mode, evaluate, read_cell,
};
use common::evaluate::{power, read};
use num_traits::{Signed, ToPrimitive};

const SPARK: Mode = Mode {
    digits: Digits38::Spark,
    is_ansi: true,
};
const KEPT: Mode = Mode {
    digits: Digits38::Kept,
    is_ansi: true,
};

fn shown_in(sql: &str, mode: Mode) -> String {
    evaluate(sql, &Columns::new(), &[], mode).to_string()
}

fn shown(sql: &str) -> String {
    shown_in(sql, SPARK)
}

#[test]
fn it_has_the_rules_of_databricks() {
    for (sql, expected) in [
        ("GREATEST(1, CAST(NULL AS INT), 3)", "3"),
        ("3 / 2", "1.5 double"),
        ("50000 * 50000", "fails"),
        (
            "CAST('50' AS DECIMAL(38, 12)) / CAST('101' AS DECIMAL(3, 0))",
            "0.495049504950",
        ),
        (
            "CAST('-10' AS DECIMAL(2, 0)) % CAST('3' AS DECIMAL(2, 0))",
            "-1",
        ),
        ("DATEDIFF(DATE'2009-07-31', DATE'2009-07-30')", "1"),
        ("TRUNC(DATE'2019-08-04', 'WEEK')", "2019-07-29"),
        ("EXTRACT(DAYOFWEEK_ISO FROM DATE'2024-01-15')", "1"),
        ("ADD_MONTHS(DATE'2016-08-31', 1)", "2016-09-30"),
        (r"'a\\b' LIKE 'a\\\\b'", "true"),
        (r"'\f'", "f"),
        ("'a' 'b'", "unsupported"),
        ("SQRT(CAST('-1' AS DOUBLE))", "NaN"),
        ("LN(CAST('0' AS DOUBLE))", "null"),
        ("CASE WHEN TRUE THEN 1 ELSE RAISE_ERROR('x') END", "1"),
        // Nothing says what these give, so they fail.
        ("LENGTH(CAST(NULL AS STRING))", "fails"),
        ("LOG(CAST('1' AS DOUBLE), CAST('2' AS DOUBLE))", "fails"),
        // The digits of a branch are not relied on.
        (
            "CASE WHEN TRUE THEN CAST('1' AS DECIMAL(1, 0)) END + CAST('1' AS DECIMAL(1, 0))",
            "unsupported",
        ),
        ("CAST('1' AS DECIMAL(1, 0)) + 1", "unsupported"),
        (r"'a' LIKE '\\a'", "fails"),
        ("CAST('2.5' AS DECIMAL(1, 0))", "3"),
        ("CAST('10' AS DECIMAL(1, 0))", "fails"),
        ("TRY_CAST('10' AS DECIMAL(1, 0))", "null"),
        ("TRY_CAST('abc' AS DECIMAL(3, 2))", "null"),
        ("CAST('1/2' AS DECIMAL(3, 2))", "fails"),
        ("CAST('x' AS DOUBLE)", "fails"),
        (
            "CASE WHEN SIGN(CAST(NULL AS DOUBLE)) > 0 THEN 1 END",
            "fails",
        ),
        (
            "CASE WHEN TRUE THEN 1 ELSE APPROX_PERCENTILE(PI(), 0.5) END",
            "1",
        ),
        ("COUNT(PI(), 1)", "unsupported"),
        ("APPROX_COUNT_DISTINC(PI())", "unsupported"),
        (
            "CASE WHEN TRUE THEN 1 ELSE APPROX_COUNT_DISTINC(PI()) END",
            "unsupported",
        ),
        ("APPROX_PERCENTILE(PI(), 2)", "unsupported"),
        (
            "PERCENTILE_DISC(1.5) WITHIN GROUP (ORDER BY PI())",
            "unsupported",
        ),
        ("TIMESTAMP_NTZ'2024-01-15 10:bad:30:00'", "fails"),
        ("TIMESTAMP_NTZ'2024-01-15 -1:30:00'", "fails"),
    ] {
        assert_eq!(shown(sql), expected, "{sql}");
    }
}

#[test]
fn it_knows_both_ways_to_run_out_of_digits() {
    let quotient = "CAST('50' AS DECIMAL(38, 12)) / CAST('101' AS DECIMAL(3, 0))";
    assert_eq!(shown_in(quotient, KEPT), "0.4950495049505");
}

#[test]
fn without_ansi_mode_errors_are_null() {
    let mode = Mode {
        is_ansi: false,
        ..SPARK
    };
    let one = "CAST('1' AS DECIMAL(1, 0))";
    let zero = "CAST('0' AS DECIMAL(1, 0))";
    assert_eq!(shown_in(&format!("{one} / {zero}"), mode), "null");
    assert_eq!(shown_in(&format!("{one} / {zero}"), SPARK), "fails");
    assert_eq!(shown_in("CAST('10' AS DECIMAL(1, 0))", mode), "null");
}

#[test]
fn the_calendar_has_every_day() {
    let (first, last) = (days(1600, 1, 1), days(2400, 12, 31));
    assert_eq!(last - first + 1, 801 * 365 + 195);
    let mut before = date(first - 1);
    for day in first..=last {
        let (year, month, of_month) = date(day);
        assert_eq!(days(year, month, of_month), day);
        let is_next = (year, month, of_month) == (before.0, before.1, before.2 + 1)
            || (of_month == 1 && (year, month) == (before.0, before.1 + 1))
            || ((month, of_month) == (1, 1) && before == (year - 1, 12, 31));
        assert!(is_next, "{before:?} before {:?}", date(day));
        before = date(day);
    }
    assert_eq!((days(1970, 1, 1), days(2024, 1, 15)), (0, 19737));
    // 1970-01-01 was a Thursday, so this is a Monday.
    assert_eq!((days(2024, 1, 15) + 3).rem_euclid(7), 0);
}

/// Each column with its own name, and with that of its field.
fn cells(row: &Row) -> Columns {
    let mut cells = Columns::new();
    for (name, word) in columns_of("orders") {
        let Some(cell) = read_cell(word, row[&name].as_deref()) else {
            continue;
        };
        cells.insert(format!("f_{}", name.to_lowercase()), cell.clone());
        cells.insert(name, cell);
    }
    cells
}

struct Data(HashMap<&'static str, Vec<(&'static str, Columns)>>);

impl Data {
    /// A set that Databricks cannot load is left out.
    fn new() -> Self {
        let sets = rows().into_iter().filter(|it| it.0 != "nanoseconds");
        let sets = sets.map(|(set, rows)| {
            let rows = rows.iter().map(|(number, row)| (*number, cells(row)));
            (set, rows.collect())
        });
        Self(sets.collect())
    }

    fn evaluate(&self, sql: &str, set: &str, row: Option<&str>, mode: Mode) -> Evaluation {
        let rows = &self.0[set];
        if let Some(row) = row {
            let found = rows.iter().find(|it| it.0 == row).expect("a row");
            return evaluate(sql, &found.1, &[], mode);
        }
        let rows: Vec<_> = rows.iter().map(|it| it.1.clone()).collect();
        evaluate(sql, &Columns::new(), &rows, mode)
    }
}

/// Whether this is what the file says, as exactly as the line promises.
fn agrees(found: &Evaluation, value: Option<&str>, error: &str) -> bool {
    let cell = match (found, value) {
        (Evaluation::Fails(_), value) => return value == Some("error"),
        (Evaluation::Unsupported(_), _) => return false,
        (Evaluation::Value(cell), None) => return cell.is_null(),
        (Evaluation::Value(cell), Some(_)) => cell,
    };
    let text = value.expect("a value");
    if cell.is_null() || text == "error" {
        return false;
    }
    match (cell.number(), cell) {
        (Some(number), _) => {
            let far = (number - read(text)).abs();
            match error {
                "none" => far == read("0"),
                "floating" | "estimate" => false,
                bound => far <= read(bound),
            }
        }
        (None, Cell::Double(Some(number))) => {
            let expected = read(text).to_f64().expect("a number");
            error == "floating" && (number - expected).abs() <= 1e-9 * expected.abs()
        }
        _ => error == "none" && cell.to_string() == text,
    }
}

/// Whether a value has the type that the line names. An integer can stand for a `DECIMAL` with
/// room for it.
fn fits(found: &Evaluation, sql: &str, result: &str) -> bool {
    let Evaluation::Value(cell) = found else {
        return true;
    };
    if matches!(cell, Cell::Null) {
        // Nothing in a plain `NULL` gives it a type. In other SQL something does.
        return sql != "NULL" || result == "null";
    }
    match Word::read(result) {
        Word::Decimal(precision, scale) => {
            let is_number = matches!(cell, Cell::Int(_) | Cell::Bigint(_) | Cell::Decimal { .. });
            is_number
                && cell.number().is_none_or(|it| {
                    let size = it.abs() * power(scale.into());
                    size.is_integer() && size < power(precision.into())
                })
        }
        Word::Float => matches!(cell, Cell::Double(_)),
        Word::Text => matches!(cell, Cell::Text(_)),
        Word::Boolean => matches!(cell, Cell::Boolean(_)),
        Word::Date => matches!(cell, Cell::Date(_)),
        Word::Timestamp => matches!(cell, Cell::Timestamp(_)),
        Word::Other => matches!(cell, Cell::Other(_)),
        _ => false,
    }
}

#[test]
fn every_written_line_gives_the_results() {
    let data = Data::new();
    let expected: HashMap<_, _> = expected_of(Warehouse::Databricks).into_iter().collect();
    let (mut wrong, mut skipped) = (Vec::new(), Vec::new());
    for Outcome {
        id,
        set,
        row,
        value,
        ..
    } in results()
    {
        let case = &expected[id];
        if !case.is_written() || !data.0.contains_key(set) {
            continue;
        }
        for mode in [SPARK, KEPT] {
            let found = data.evaluate(case.sql, set, row, mode);
            if let Evaluation::Unsupported(what) = &found
                && what == ESTIMATE
            {
                assert!(case.error == "estimate" && !data.0[set].is_empty(), "{id}");
                skipped.push(id);
                continue;
            }
            let is_right = match value.as_deref() {
                _ if !fits(&found, case.sql, case.result) => false,
                Some("open") => !matches!(found, Evaluation::Unsupported(_)),
                value => agrees(&found, value, case.error),
            };
            if !is_right {
                wrong.push(format!(
                    "{id} {set} {row:?} {mode:?}: {value:?}, found {found:?}\n    {}",
                    case.sql
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{}\n{}", wrong.len(), wrong.join("\n"));
    skipped.sort_unstable();
    skipped.dedup();
    assert_eq!(skipped, NOT_EVALUATED);
}

/// Estimates over rows that exist.
const NOT_EVALUATED: &[&str] = &[
    "approx-count",
    "approx-count-filter",
    "approx-count-rounded",
    "approx-count-times",
    "approx-percentile",
    "approx-percentile-filter",
    "approx-percentile-one",
];

/// What is inside of `CASE WHEN … THEN … END`.
fn unguarded(sql: &str) -> String {
    let (_, inner) = sql.split_once(" THEN ").expect("a guard");
    let inner = inner.strip_suffix(" END").expect("a guard");
    inner.strip_suffix(" ELSE 0").unwrap_or(inner).to_owned()
}

#[test]
fn broken_sql_gives_something_else() {
    type Break = fn(&str) -> String;
    let breaks: [(&str, &str, Option<&str>, Break); 13] = [
        ("count-rows-filter", "duplicates", None, |it| {
            it.replace("THEN 1 END", "THEN 1 ELSE 0 END")
        }),
        ("median-15", "duplicates", None, |it| {
            it.replace(" DESC", "")
        }),
        ("integer-product", "one", Some("1"), |it| {
            it.replace("CAST(`UNITS` AS DECIMAL(10, 0))", "`UNITS`")
        }),
        ("greatest-null", "one", Some("1"), unguarded),
        ("trunc-week", "calendar", Some("1"), |it| {
            it.replace(
                "TRUNC(`ORDERED`, 'WEEK')",
                "DATE_ADD(TRUNC(`ORDERED`, 'WEEK'), -1)",
            )
        }),
        ("trunc-month", "calendar", Some("3"), |it| {
            it.replace("'MONTH'", "'WEEK'")
        }),
        ("like-backslash", "text", Some("5"), |it| {
            it.replace(r"\\\\", r"\\")
        }),
        ("stddev-one", "one", None, unguarded),
        ("approx-count", "none", None, unguarded),
        ("round-half-negative", "halves", Some("2"), |it| {
            it.rsplit_once(" THEN ").unwrap().1.replace(" END", "")
        }),
        ("datediff-seconds-wide", "one", Some("1"), |it| {
            let it = it.replace("CAST('86400' AS DECIMAL(5, 0))", "86400");
            let it = it.replace("CAST(CAST(DATEDIFF", "DATEDIFF");
            it.replace(" AS DECIMAL(15, 0))", "")
        }),
        ("trim-rare", "text", Some("9"), |it| {
            it.replace(" || CHAR(11)", "")
        }),
        ("percentile-cont", "none", None, unguarded),
    ];
    let data = Data::new();
    let expected: HashMap<_, _> = expected_of(Warehouse::Databricks).into_iter().collect();
    for (id, set, row, change) in breaks {
        let sql = expected[id].sql;
        let broken = change(sql);
        assert_ne!(broken, sql, "{id}: nothing was replaced");
        let right = data.evaluate(sql, set, row, SPARK).to_string();
        let found = data.evaluate(&broken, set, row, SPARK);
        assert!(
            !matches!(found, Evaluation::Unsupported(_)),
            "{id}: {found:?}\n{broken}"
        );
        assert_ne!(found.to_string(), right, "{id}: {broken}");
        let outcomes = results();
        let outcome = outcomes
            .iter()
            .find(|it| (it.id, it.set, it.row) == (id, set, row))
            .unwrap_or_else(|| panic!("no result for {id}"));
        // What an estimate of no rows is stays open in the file.
        if outcome.value.as_deref() != Some("open") {
            assert!(
                !agrees(&found, outcome.value.as_deref(), expected[id].error),
                "{id}"
            );
        }
    }
}

#[test]
fn different_digits_are_not_compared_to_count() {
    let data = Data::new();
    let counted = "CASE WHEN `f_flag` THEN `f_amount` ELSE CAST('1' AS DECIMAL(1, 0)) END";
    let found = data.evaluate(
        &format!("COUNT(DISTINCT {counted})"),
        "duplicates",
        None,
        SPARK,
    );
    assert!(matches!(found, Evaluation::Unsupported(_)), "{found:?}");
    let found = data.evaluate(&format!("COUNT({counted})"), "duplicates", None, SPARK);
    assert_eq!(found.to_string(), "5");
}

#[test]
fn a_date_is_no_text() {
    let data = Data::new();
    let found = data.evaluate("`ORDERED`", "one", Some("1"), SPARK);
    assert!(fits(&found, "", "date") && !fits(&found, "", "text"));
}
