//! Functions of text, dates and mathematics for Databricks.

mod common;

use common::cases::Setting;
use common::databricks::calendar::{date, days};
use common::databricks::{Cell, Columns, Digits38, Evaluation, Mode, evaluate};
use common::evaluate::read;
use proptest::prelude::*;
use proptest::test_runner::{TestCaseError, TestRunner};
use semaform_dialect::Code;
use semaform_dialect::databricks::Type;

const SPARK: Mode = Mode {
    digits: Digits38::Spark,
    is_ansi: true,
};
const COLUMNS: [(&str, Type); 10] = [
    ("note", Type::Text),
    ("units", Type::Int),
    ("views", Type::BigInt),
    ("small", Type::SmallInt),
    ("x", Type::Double),
    ("y", Type::Double),
    ("d", Type::Date),
    ("t", Type::Timestamp),
    ("other_d", Type::Date),
    ("other_t", Type::Timestamp),
];

fn made(expression: &str) -> Result<String, Code> {
    let expression = expression.replace('\\', r"\\").replace('"', "\\\"");
    let rendered = Setting::small(&expression, &[]).render_databricks_of(&COLUMNS);
    rendered.map(|it| it.sql).map_err(|it| it.refusals[0].code)
}

fn run(expression: &str, columns: &Columns) -> Evaluation {
    let sql = made(expression).unwrap_or_else(|it| panic!("{expression}: {it:?}"));
    evaluate(&sql, columns, &[], SPARK)
}

fn columns(given: &[(&str, Cell)]) -> Columns {
    let given = given.iter().cloned();
    given.map(|(name, it)| (name.to_uppercase(), it)).collect()
}

#[test]
fn arguments_are_what_databricks_takes() {
    for (expression, expected) in [
        ("NULLIF(note, '')", "NULLIF(`NOTE`, '')"),
        (
            "LEFT(note, units)",
            "CASE WHEN `NOTE` IS NOT NULL AND `UNITS` IS NOT NULL THEN LEFT(`NOTE`, `UNITS`) END",
        ),
        (
            "LEFT(note, views)",
            "CASE WHEN `NOTE` IS NOT NULL AND CAST(`VIEWS` AS INT) IS NOT NULL THEN \
             LEFT(`NOTE`, CAST(`VIEWS` AS INT)) END",
        ),
        (
            "DATEADD(quarter, units, d)",
            "CASE WHEN `D` IS NOT NULL AND CAST(CAST(`UNITS` AS DECIMAL(10, 0)) * CAST('3' AS \
             DECIMAL(1, 0)) AS INT) IS NOT NULL THEN ADD_MONTHS(`D`, CAST(CAST(`UNITS` AS \
             DECIMAL(10, 0)) * CAST('3' AS DECIMAL(1, 0)) AS INT)) END",
        ),
        (
            "DATEADD(week, -2, d)",
            "CASE WHEN `D` IS NOT NULL THEN DATE_ADD(`D`, -14) END",
        ),
        (
            "DATEADD(week, -2, t)",
            "CASE WHEN `T` IS NOT NULL THEN DATEADD(WEEK, -2, `T`) END",
        ),
        (
            "DATEADD(quarter, units, t)",
            "CASE WHEN `T` IS NOT NULL AND `UNITS` IS NOT NULL THEN \
             DATEADD(QUARTER, `UNITS`, `T`) END",
        ),
        // Databricks gives a `TIMESTAMP` for a `DATE`.
        (
            "DATEADD(hour, 1, d)",
            "CASE WHEN CAST(`D` AS TIMESTAMP_NTZ) IS NOT NULL THEN \
             DATEADD(HOUR, 1, CAST(`D` AS TIMESTAMP_NTZ)) END",
        ),
    ] {
        assert_eq!(made(expression).as_deref(), Ok(expected), "{expression}");
    }
    for expression in [
        "LEFT(note, 2147483648)",
        "DATEADD(week, 1000000000, d)",
        "DATEADD(hour, 2147483648, t)",
        "LEFT(note, x)",
    ] {
        let found = made(expression);
        assert!(
            matches!(found, Err(Code::WrongType | Code::TooInexact)),
            "{expression}: {found:?}"
        );
    }
    assert!(made("LEFT(note, 2147483647)").is_ok());
    assert!(made("DATEADD(day, -2147483648, d)").is_ok());
    // A day has few seconds, whatever type counts them.
    for unit in ["hour", "minute", "second"] {
        let expression = format!("TRY_CAST(DATE_TRUNC('{unit}', t) AS DATE)");
        assert!(made(&expression).is_ok(), "{expression}");
    }
    // A small count always fits, and so the cast is none that can fail.
    assert!(made("TRY_CAST(DATEADD(week, small, d) AS TIMESTAMP)").is_ok());
    let large = made("TRY_CAST(DATEADD(week, units, d) AS TIMESTAMP)");
    assert_eq!(large, Err(Code::WrongType));
}

#[test]
fn null_gives_null_whatever_a_page_leaves_out() {
    let nulls = columns(&[
        ("note", Cell::Text(None)),
        ("units", Cell::Int(None)),
        ("views", Cell::Bigint(None)),
        ("small", Cell::Null),
        ("x", Cell::Double(None)),
        ("y", Cell::Double(None)),
        ("d", Cell::Date(None)),
        ("t", Cell::Timestamp(None)),
    ]);
    for expression in [
        "LENGTH(note)",
        "LOWER(note)",
        "UPPER(note)",
        "TRIM(note)",
        "LTRIM(note)",
        "RTRIM(note)",
        "LEFT(note, 1)",
        "LEFT('a', units)",
        "RIGHT(note, 1)",
        "SUBSTRING(note, 1, 1)",
        "SUBSTRING('abc', 1, views)",
        "REPLACE(note, 'a', 'b')",
        "REPLACE('abc', 'a', note)",
        "SPLIT_PART(note, '-', 1)",
        "POSITION('a' IN note)",
        "CONTAINS(note, 'a')",
        "STARTSWITH(note, 'a')",
        "note || 'a'",
        "note LIKE '%'",
        "'a' LIKE note",
        "ABS(units)",
        "ABS(x)",
        "SIGN(units)",
        "ROUND(x, 1)",
        "GREATEST(units, 7)",
        "LEAST(1, views)",
        "MOD(units, 7)",
        "MOD(7, units)",
        "SQRT(x)",
        "LN(x)",
        "LOG(2, x)",
        "LOG(x, 2)",
        "LOG(x, y)",
        "LOG10(x)",
        "EXP(x)",
        "POWER(x, 2)",
        "POWER(2, x)",
        "POWER(x, y)",
        "SIN(x)",
        "ASIN(x)",
        "ACOS(x)",
        "ATAN2(x, 1)",
        "ATAN2(1, x)",
        "RADIANS(x)",
        "YEAR(d)",
        "HOUR(d)",
        "SECOND(t)",
        "EXTRACT(DAYOFWEEK FROM t)",
        "DATE_TRUNC('month', d)",
        "DATE_TRUNC('week', t)",
        "DATE_TRUNC('day', t)",
        "DATE_TRUNC('hour', t)",
        "DATE_TRUNC('second', t)",
        "DATEADD(day, 1, d)",
        "DATEADD(day, 1, t)",
        "DATEADD(hour, 1, d)",
        "DATEADD(minute, units, TIMESTAMP '2024-01-01 00:00:00')",
        "DATEADD(month, units, DATE '2024-01-01')",
        "DATEDIFF(day, d, t)",
        "DATEDIFF(week, DATE '2024-01-01', d)",
        "DATEDIFF(month, d, DATE '2024-01-01')",
        "DATEDIFF(second, t, DATE '2024-01-01')",
    ] {
        match run(expression, &nulls) {
            Evaluation::Value(it) => assert!(it.is_null(), "{expression}: {it}"),
            other => panic!("{expression}: {other:?}\n{:?}", made(expression)),
        }
    }
}

#[test]
fn no_text_is_read_by_databricks_rules() {
    for text in [
        "",
        "it's",
        r"\",
        r"\'",
        "a\tb",
        "\u{b}\u{c}",
        "${x} {{y}}",
        "🙂",
        r"\u0041",
        "--",
        "/*",
    ] {
        let given = columns(&[("note", Cell::Text(Some(text.to_owned())))]);
        let quoted = text.replace('\'', "''");
        for expression in [
            format!("CONCAT('{quoted}', '')"),
            format!("note = '{quoted}'"),
            format!("note LIKE '{quoted}'"),
            "'x' || note LIKE 'x' || note".to_owned(),
        ] {
            // YAML keeps a tab and the like only as an escape.
            if text.chars().any(char::is_control) {
                continue;
            }
            let expected = if expression.starts_with("CONCAT") {
                Cell::Text(Some(text.to_owned()))
            } else {
                Cell::Boolean(Some(true))
            };
            let found = run(&expression, &given);
            assert_eq!(found, Evaluation::Value(expected), "{expression}");
        }
        if text.trim_matches(char::is_whitespace).is_empty() {
            let left = run("LENGTH(TRIM(note))", &given);
            assert_eq!(left, Evaluation::Value(Cell::Int(Some(0))), "{text:?}");
        }
    }
}

#[test]
fn a_number_outside_of_the_range_is_an_error() {
    for (expression, x, y, is_right) in [
        ("LN(x)", 0.0, 0.0, false),
        ("LN(x)", -1.0, 0.0, false),
        ("LN(x)", 0.5, 0.0, true),
        ("LOG10(x)", 0.0, 0.0, false),
        ("LOG10(x)", 100.0, 0.0, true),
        ("LOG(x, y)", 1.0, 2.0, false),
        ("LOG(x, y)", 0.0, 2.0, false),
        ("LOG(x, y)", 2.0, 0.0, false),
        ("LOG(x, y)", 2.0, 8.0, true),
        ("LOG(2, x)", 0.0, 0.0, false),
        ("SQRT(x)", -0.5, 0.0, false),
        ("SQRT(x)", 0.0, 0.0, true),
        ("ASIN(x)", 1.5, 0.0, false),
        ("ACOS(x)", -1.5, 0.0, false),
        ("ACOS(x)", -1.0, 0.0, true),
        ("POWER(x, y)", -8.0, 0.5, false),
        ("POWER(x, y)", -8.0, 3.0, true),
        ("POWER(x, y)", -8.0, -3.0, true),
        ("POWER(x, y)", 0.0, -1.0, false),
        ("POWER(x, y)", 0.0, 0.0, true),
        ("POWER(x, y)", 0.0, 0.5, true),
        ("POWER(x, 0.5)", -8.0, 0.0, false),
        ("POWER(x, -1)", 0.0, 0.0, false),
        ("POWER(x, -1)", -2.0, 0.0, true),
        ("POWER(0, x)", -1.0, 0.0, false),
        ("POWER(2, x)", -0.5, 0.0, true),
    ] {
        let given = columns(&[("x", Cell::Double(Some(x))), ("y", Cell::Double(Some(y)))]);
        let found = run(expression, &given);
        let is_number =
            matches!(&found, Evaluation::Value(Cell::Double(Some(it))) if it.is_finite());
        assert_eq!(is_number, is_right, "{expression} {x} {y}: {found:?}");
        assert!(
            is_right || matches!(found, Evaluation::Fails(_)),
            "{found:?}"
        );
    }
}

#[test]
fn literals_in_the_range_need_no_guard() {
    for expression in [
        "LN(2)",
        "LOG(10, 2)",
        "SQRT(0)",
        "ASIN(-1)",
        "ACOS(0.5)",
        "POWER(2, 0.5)",
        "POWER(x, 2)",
        "POWER(0, 2)",
    ] {
        let sql = made(expression).expect("written");
        assert!(!sql.contains("RAISE_ERROR"), "{sql}");
    }
    for expression in ["LN(0)", "SQRT(-1)", "ASIN(1.01)", "LOG(1, 2)"] {
        assert!(matches!(
            run(expression, &columns(&[])),
            Evaluation::Fails(_)
        ));
    }
}

const UNITS: [&str; 8] = [
    "year", "quarter", "month", "week", "day", "hour", "minute", "second",
];
const SECONDS: i64 = 86_400;

/// How many starts of the unit there are up to these seconds since 1970-01-01.
fn starts(unit: &str, seconds: i64) -> i64 {
    let day = seconds.div_euclid(SECONDS);
    let (year, month, _) = date(day);
    let month = i64::from(month) - 1;
    match unit {
        "year" => year,
        "quarter" => year * 4 + month / 3,
        "month" => year * 12 + month,
        // 1970-01-01 was a Thursday, three days after a Monday.
        "week" => (day + 3).div_euclid(7),
        "day" => day,
        "hour" => seconds.div_euclid(3600),
        "minute" => seconds.div_euclid(60),
        _ => seconds,
    }
}

#[test]
fn dates_are_counted_by_their_boundaries() {
    // From the year 1900 to 2100.
    let moment = || {
        prop_oneof![
            (-25_567..47_482_i64, 0..SECONDS).prop_map(|(day, second)| day * SECONDS + second),
            // Next to the start of a year or of a day.
            (1900..2100_i64, -2..2_i64).prop_map(|(year, more)| days(year, 1, 1) * SECONDS + more),
        ]
    };
    let mut runner = TestRunner::new(ProptestConfig {
        cases: 3_000,
        failure_persistence: None,
        ..ProptestConfig::default()
    });
    let units: Vec<_> = UNITS
        .into_iter()
        .map(|unit| {
            let of = |a: &str, b: &str| {
                let expression = format!("DATEDIFF({unit}, {a}, {b})");
                (
                    made(&expression).expect("written"),
                    a == "t",
                    b == "other_t",
                )
            };
            (
                unit,
                [
                    of("t", "other_t"),
                    of("d", "other_t"),
                    of("t", "other_d"),
                    of("d", "other_d"),
                ],
            )
        })
        .collect();
    let result = runner.run(&(moment(), moment()), |(from, to)| {
        for (unit, ways) in &units {
            for (sql, from_time, to_time) in ways {
                let given = columns(&[
                    ("d", Cell::Date(Some(from.div_euclid(SECONDS)))),
                    ("t", Cell::Timestamp(Some(from * 1_000_000))),
                    ("other_d", Cell::Date(Some(to.div_euclid(SECONDS)))),
                    ("other_t", Cell::Timestamp(Some(to * 1_000_000))),
                ]);
                let midnight = |it: i64| it.div_euclid(SECONDS) * SECONDS;
                let from = if *from_time { from } else { midnight(from) };
                let to = if *to_time { to } else { midnight(to) };
                let expected = starts(unit, to) - starts(unit, from);
                let found = number(evaluate(sql, &given, &[], SPARK), sql)?;
                prop_assert_eq!(found, read(&expected.to_string()), "{} {}", unit, sql);
            }
        }
        Ok(())
    });
    result.unwrap_or_else(|it| panic!("{it}"));
}

fn number(found: Evaluation, sql: &str) -> Result<num_rational::BigRational, TestCaseError> {
    match found {
        Evaluation::Value(it) if !it.is_null() => Ok(it.number().expect("a number")),
        other => Err(TestCaseError::fail(format!("{other:?}\n{sql}"))),
    }
}

#[test]
fn dates_are_cut_to_their_start() {
    let cuts: Vec<_> = UNITS[..5]
        .iter()
        .map(|unit| {
            let of = |column: &str| made(&format!("DATE_TRUNC('{unit}', {column})"));
            (unit, of("d").expect("written"), of("t").expect("written"))
        })
        .collect();
    for day in (days(1999, 1, 1)..days(2025, 12, 31)).step_by(3) {
        let given = columns(&[
            ("d", Cell::Date(Some(day))),
            (
                "t",
                Cell::Timestamp(Some((day * SECONDS + 47_113) * 1_000_000)),
            ),
        ]);
        for (unit, of_date, of_time) in &cuts {
            let Evaluation::Value(Cell::Date(Some(start))) = evaluate(of_date, &given, &[], SPARK)
            else {
                panic!("{unit} {of_date}");
            };
            assert_eq!(
                evaluate(of_time, &given, &[], SPARK),
                Evaluation::Value(Cell::Timestamp(Some(start * SECONDS * 1_000_000)))
            );
            let of = |day: i64| starts(unit, day * SECONDS);
            assert!(start <= day && of(start) == of(day) && of(start - 1) < of(day));
        }
    }
}

#[test]
fn times_are_cut_to_their_start() {
    let cuts = ["hour", "minute", "second"].map(|unit| {
        let sql = made(&format!("DATE_TRUNC('{unit}', t)"));
        (unit, sql.expect("written"))
    });
    let mut runner = TestRunner::new(ProptestConfig {
        cases: 2_000,
        failure_persistence: None,
        ..ProptestConfig::default()
    });
    // From the year 1900 to 2100, with the last microsecond of a second among them.
    let micros = prop_oneof![Just(0), Just(999_999), 0..1_000_000_i64];
    let moment = (-25_567 * SECONDS..47_482 * SECONDS, micros);
    let result = runner.run(&moment, |(second, micros)| {
        let given = columns(&[("t", Cell::Timestamp(Some(second * 1_000_000 + micros)))]);
        for (unit, sql) in &cuts {
            let length = match *unit {
                "hour" => 3600,
                "minute" => 60,
                _ => 1,
            };
            let expected = second.div_euclid(length) * length * 1_000_000;
            let found = evaluate(sql, &given, &[], SPARK);
            let expected = Evaluation::Value(Cell::Timestamp(Some(expected)));
            prop_assert_eq!(found, expected, "{} {}", unit, sql);
        }
        Ok(())
    });
    result.unwrap_or_else(|it| panic!("{it}"));
}

#[test]
fn a_timestamp_keeps_its_time_when_days_are_added() {
    let at = |year, month, day| (days(year, month, day) * SECONDS + 47_113) * 1_000_000 + 7;
    let given = columns(&[("t", Cell::Timestamp(Some(at(2024, 1, 31))))]);
    for (unit, count, expected) in [
        ("day", 1, at(2024, 2, 1)),
        ("week", -1, at(2024, 1, 24)),
        // The month has no such day.
        ("month", 1, at(2024, 2, 29)),
        ("quarter", 1, at(2024, 4, 30)),
        ("year", -1, at(2023, 1, 31)),
        ("hour", 24, at(2024, 2, 1)),
        ("minute", -1440, at(2024, 1, 30)),
        ("second", 86_400, at(2024, 2, 1)),
    ] {
        let found = run(&format!("DATEADD({unit}, {count}, t)"), &given);
        let expected = Evaluation::Value(Cell::Timestamp(Some(expected)));
        assert_eq!(found, expected, "{unit}");
    }
}

#[test]
fn the_most_units_that_can_be_added() {
    let start = days(2024, 1, 31) * SECONDS * 1_000_000;
    let given = columns(&[("t", Cell::Timestamp(Some(start)))]);
    for count in [i64::from(i32::MIN), i64::from(i32::MAX)] {
        let found = run(&format!("DATEADD(second, {count}, t)"), &given);
        let expected = Cell::Timestamp(Some(start + count * 1_000_000));
        assert_eq!(found, Evaluation::Value(expected), "{count}");
        for unit in ["day", "week", "month", "quarter", "year"] {
            let found = run(&format!("DATEADD({unit}, {count}, t)"), &given);
            assert!(matches!(found, Evaluation::Fails(_)), "{unit}: {found:?}");
        }
        // Nothing is calculated, so there is no factor that could be too much.
        let found = run(&format!("DATEADD(second, {count}, NULL)"), &given);
        assert!(
            matches!(&found, Evaluation::Value(it) if it.is_null()),
            "{found:?}"
        );
    }
}

#[test]
fn only_the_result_has_to_be_in_the_range() {
    // The days alone are more microseconds than there is room for.
    let given = columns(&[("t", Cell::Timestamp(Some(SECONDS * 1_000_000)))]);
    let found = run("DATEADD(day, -106751992, t)", &given);
    let expected = -106_751_991 * SECONDS * 1_000_000;
    assert_eq!(found, Evaluation::Value(Cell::Timestamp(Some(expected))));
    let found = run("DATEADD(day, -106751993, t)", &given);
    assert!(matches!(found, Evaluation::Fails(_)), "{found:?}");
}
