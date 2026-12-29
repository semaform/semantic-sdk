//! Aggregates for Databricks, over rows that are aggregated here.

mod common;

use common::ADDED;
use common::cases::{MODEL, Setting};
use common::databricks::{Cell, Columns, Digits38, Evaluation, Mode, evaluate};
use common::evaluate::{read, round};
use num_bigint::BigInt;
use num_rational::BigRational;
use proptest::prelude::*;
use proptest::test_runner::TestRunner;
use semaform_dialect::Code;
use semaform_dialect::databricks::{Error, Refused, Rendered, Type};

fn decimal(precision: u8, scale: u8) -> Type {
    Type::Decimal { precision, scale }
}

/// A metric of a dataset with these columns.
fn render(expression: &str, columns: &[(&str, Type)]) -> Result<Rendered, Refused> {
    let document = format!(
        "version: \"0.3.0.dev0\"\nname: m\ndatasets:\n  - name: t\n    source: s.t\n    \
         metrics:\n      - {{name: {ADDED}, expression: {{sql: \"{expression}\"}}}}\n"
    );
    Setting::with(&document, &[]).render_databricks_of(columns)
}

fn rendered(expression: &str, column: Type) -> Rendered {
    render(expression, &[("x", column)]).unwrap_or_else(|it| panic!("{expression}: {it}"))
}

fn refused(expression: &str, column: Type) -> (Code, Option<String>) {
    let refused = render(expression, &[("x", column)]).expect_err(expression);
    (refused.refusals[0].code, refused.refusals[0].hint.clone())
}

/// The value over rows, or `None` for null.
fn over(
    made: &Rendered,
    (precision, scale): (u32, u32),
    rows: &[Option<BigRational>],
) -> Option<BigRational> {
    let row = |value: &Option<BigRational>| {
        let cell = Cell::Decimal {
            value: value.clone(),
            precision,
            scale,
            is_certain: true,
        };
        Columns::from([("X".to_owned(), cell)])
    };
    let rows: Vec<_> = rows.iter().map(row).collect();
    let found = [Digits38::Spark, Digits38::Kept].map(|digits| {
        let mode = Mode {
            digits,
            is_ansi: true,
        };
        match evaluate(&made.sql, &Columns::new(), &rows, mode) {
            Evaluation::Value(it) => it.number(),
            other => panic!("{other:?}\n{}", made.sql),
        }
    });
    assert_eq!(found[0], found[1], "{}", made.sql);
    found[0].clone()
}

fn numbers(texts: &[&str]) -> Vec<Option<BigRational>> {
    texts
        .iter()
        .map(|it| (*it != "null").then(|| read(it)))
        .collect()
}

#[test]
fn a_sum_has_the_digits_that_both_pages_promise() {
    for (column, sql, expected) in [
        (decimal(12, 2), "SUM(`X`)", decimal(22, 2)),
        (decimal(38, 2), "SUM(`X`)", decimal(31, 2)),
        (
            decimal(3, 0),
            "SUM(CAST(`X` AS DECIMAL(5, 0)))",
            decimal(15, 0),
        ),
        (
            Type::BigInt,
            "SUM(CAST(`X` AS DECIMAL(19, 0)))",
            decimal(29, 0),
        ),
        (
            decimal(16, 16),
            "SUM(CAST(`X` AS DECIMAL(21, 16)))",
            decimal(31, 16),
        ),
        (Type::Float, "SUM(CAST(`X` AS DOUBLE))", Type::Double),
    ] {
        let made = rendered("SUM(source.x)", column);
        assert_eq!((made.sql.as_str(), made.result), (sql, expected));
    }
    for column in [decimal(31, 17), decimal(38, 20), decimal(38, 38)] {
        let (code, hint) = refused("SUM(source.x)", column);
        assert_eq!(code, Code::WrongType);
        let hint = hint.expect("a hint");
        let shown = hint.split('`').nth(1).expect("an expression");
        rendered(&format!("SUM({shown})"), column);
    }
}

#[test]
fn a_sum_is_cast_before_use() {
    // No page is sure of its digits.
    for (function, sql) in [
        ("FLOOR", "FLOOR(CAST(SUM(`X`) AS DECIMAL(22, 2)))"),
        ("CEIL", "CEIL(CAST(SUM(`X`) AS DECIMAL(22, 2)))"),
        ("ABS", "ABS(CAST(SUM(`X`) AS DECIMAL(22, 2)))"),
        ("-", "-CAST(SUM(`X`) AS DECIMAL(22, 2))"),
    ] {
        let made = rendered(&format!("{function}(SUM(source.x))"), decimal(12, 2));
        assert!(made.sql.contains(sql), "{}", made.sql);
    }
}

#[test]
fn a_literal_has_room_in_what_is_made_of_it() {
    let columns = [("x", decimal(12, 2)), ("f", Type::Boolean)];
    for expression in [
        "SUM(1e31)",
        "SUM(DISTINCT 1e31)",
        "SUM(1e31) FILTER (WHERE source.f)",
        "ROUND(AVG(1e25), 10)",
    ] {
        let refused = render(expression, &columns).expect_err(expression);
        assert!(!refused.refusals.is_empty(), "{expression}");
    }
    assert!(render("SUM(1e30)", &columns).is_ok());
    let made = rendered("ROUND(AVG(3), 10)", decimal(12, 2));
    let rows = numbers(&["1", "2"]);
    assert_eq!(over(&made, (12, 2), &rows), Some(read("3")));
}

#[test]
fn the_hint_for_a_fraction_can_be_written() {
    let percentile = |name| format!("{name}(0.07) WITHIN GROUP (ORDER BY source.x)");
    for (column, has_hint) in [
        (decimal(12, 2), true),
        (Type::Double, true),
        (Type::BigInt, false),
    ] {
        let (code, hint) = refused(&percentile("PERCENTILE_DISC"), column);
        assert_eq!((code, hint.is_some()), (Code::NoEquivalent, has_hint));
        let instead = render(&percentile("PERCENTILE_CONT"), &[("x", column)]);
        assert_eq!(instead.is_ok(), has_hint);
    }
}

#[test]
fn medians_are_exact() {
    let column = (12, 2);
    let median = rendered("MEDIAN(source.x)", decimal(12, 2));
    let rounded = rendered("ROUND(MEDIAN(source.x), 2)", decimal(12, 2));
    assert_eq!((median.error, rounded.error), (Error::None, Error::None));
    for (rows, expected, expected_rounded) in [
        (&["1", "1.01"][..], "1.005", "1.01"),
        (&["-1", "-1.01"], "-1.005", "-1.01"),
        (&["0.03", "null", "-0.07", "0.05"], "0.03", "0.03"),
        (&["0.04", "0.04", "0.04", "0.09"], "0.04", "0.04"),
        (&["0.08"], "0.08", "0.08"),
        (
            &["9999999999.99", "9999999999.98"],
            "9999999999.985",
            "9999999999.99",
        ),
    ] {
        let rows = numbers(rows);
        assert_eq!(over(&median, column, &rows), Some(read(expected)));
        assert_eq!(over(&rounded, column, &rows), Some(read(expected_rounded)));
    }
    for rows in [&["null", "null"][..], &[]] {
        assert_eq!(over(&median, column, &numbers(rows)), None);
        assert_eq!(over(&rounded, column, &numbers(rows)), None);
    }
}

#[test]
fn medians_keep_one_digit_more() {
    for (scale, low, high, expected) in [
        (11, "0.00000000001", "0.00000000002", "0.000000000015"),
        (12, "0.000000000001", "0.000000000002", "0.0000000000015"),
        (13, "0.0000000000001", "0.0000000000002", "0.00000000000015"),
        (
            15,
            "0.000000000000001",
            "0.000000000000002",
            "0.0000000000000015",
        ),
    ] {
        let median = rendered("MEDIAN(source.x)", decimal(15, scale));
        assert_eq!(median.error, Error::None);
        let column = (15, scale.into());
        let found = over(&median, column, &numbers(&[low, high]));
        assert_eq!(found, Some(read(expected)));
        let minus = [low, high].map(|it| Some(-read(it)));
        assert_eq!(over(&median, column, &minus), Some(-read(expected)));
    }
    for expression in [
        "MEDIAN(source.x)",
        "PERCENTILE_DISC(0.5) WITHIN GROUP (ORDER BY source.x)",
    ] {
        let (code, hint) = refused(expression, decimal(16, 2));
        assert_eq!(code, Code::WrongType);
        assert!(hint.is_some_and(|it| it.contains("`CAST(source.x AS DOUBLE)`")));
    }
}

#[test]
fn averages_medians_and_percentiles_match_exact_fractions() {
    let of = |expression: &str| rendered(expression, decimal(14, 2));
    let average = of("AVG(source.x)");
    let rounded = of("ROUND(AVG(source.x), 2)");
    let median = of("MEDIAN(source.x)");
    let up = of("PERCENTILE_DISC(0.9) WITHIN GROUP (ORDER BY source.x)");
    let down = of("PERCENTILE_DISC(0.9) WITHIN GROUP (ORDER BY source.x DESC)");
    let Error::AtMost(bound) = average.error else {
        panic!("{:?}", average.error);
    };
    let bound = read(&bound.to_string());
    let cents = proptest::option::weighted(0.9, -99_999_999_999_999_i64..=99_999_999_999_999);
    let few = proptest::option::weighted(0.8, -5_i64..=5);
    let rows = prop_oneof![
        proptest::collection::vec(cents, 0..22),
        proptest::collection::vec(few, 0..22)
    ];
    let mut runner = TestRunner::deterministic();
    let ran = runner.run(&rows, |rows| {
        let number = |cents: i64| BigRational::new(cents.into(), 100.into());
        let mut values: Vec<i64> = rows.iter().flatten().copied().collect();
        let rows: Vec<_> = rows.iter().map(|it| it.map(number)).collect();
        let over = |made| over(made, (14, 2), &rows);
        if values.is_empty() {
            for it in [&average, &rounded, &median, &up, &down] {
                prop_assert_eq!(over(it), None);
            }
            return Ok(());
        }
        let sum: BigInt = values.iter().copied().map(BigInt::from).sum();
        let exact = BigRational::new(sum, BigInt::from(values.len() * 100));
        let far = over(&average).expect("a value") - &exact;
        prop_assert!(far <= bound && -far <= bound);
        prop_assert_eq!(over(&rounded), Some(round(&exact, 2)));

        values.sort_unstable();
        let count = values.len();
        let (low, high) = (values[(count - 1) / 2], values[count / 2]);
        let middle = BigRational::new(BigInt::from(low) + BigInt::from(high), 200.into());
        prop_assert_eq!(over(&median), Some(middle));
        let row = (count * 9).div_ceil(10) - 1;
        prop_assert_eq!(over(&up), Some(number(values[row])));
        prop_assert_eq!(over(&down), Some(number(values[count - 1 - row])));
        Ok(())
    });
    ran.unwrap_or_else(|it| panic!("{it}"));
}

#[test]
fn an_estimate_stays_one_through_a_name() {
    let text = MODEL
        .replace(
            "# case: dataset_metric",
            "- {name: buyers, expression: {sql: APPROX_COUNT_DISTINCT(customer_id)}}",
        )
        .replace(
            "# case: model_metric",
            &format!("- {{name: {ADDED}, expression: {{sql: \"EXPRESSION\"}}}}"),
        );
    let setting =
        |it| Setting::of(text.replace("EXPRESSION", it)).unwrap_or_else(|it| panic!("{it}"));
    for expression in ["AGG(orders.buyers)", "ROUND(AGG(orders.buyers) * 2, -1)"] {
        let made = setting(expression).render_databricks().expect(expression);
        assert_eq!(made.error, Error::Estimate, "{expression}");
    }
    let setting = setting("AGG(orders.buyers) > 5");
    let refused = setting.render_databricks().expect_err("an estimate");
    assert_eq!(setting.refusals(&refused), ["DIA009 at AGG(orders.buyers)"]);
}

#[test]
fn a_ratio_of_two_metrics_is_exact_enough() {
    let setting = Setting::new(
        "model_metric",
        "AGG(orders.revenue) / AGG(orders.order_count)",
    );
    let written = setting
        .expect("a metric")
        .render_databricks()
        .expect("it is written");
    assert_eq!(
        written.sql,
        "CAST(CAST(MEASURE(`m_revenue`) AS DECIMAL(32, 12)) / \
         CAST(MEASURE(`m_order_count`) AS DECIMAL(15, 0)) AS DECIMAL(32, 12))"
    );
}

#[test]
fn a_hint_to_round_each_row_can_be_written() {
    let with = |precision| [("a", decimal(precision, 2)), ("b", decimal(precision, 2))];
    let hint = |precision| {
        let refused = render("SUM(source.a / source.b)", &with(precision));
        refused.expect_err("inexact").refusals[0].hint.clone()
    };
    assert!(hint(12).is_some_and(|it| it.contains("`ROUND(source.a / source.b, 10)`")));
    let rounded = "SUM(ROUND(source.a / source.b, 10))";
    assert!(render(rounded, &with(12)).is_ok());
    // The quotient can be written, but rounding it would leave too little room.
    assert!(render("MAX(source.a / source.b)", &with(38)).is_ok());
    assert_eq!(hint(38), None);
}

#[test]
fn a_number_outside_of_the_range_does_not_leave_out_its_row() {
    let made = rendered("SUM(LN(source.x))", decimal(5, 2));
    let row = |value: &str| {
        let value = (value != "null").then(|| read(value));
        let cell = Cell::Decimal {
            value,
            precision: 5,
            scale: 2,
            is_certain: true,
        };
        Columns::from([("X".to_owned(), cell)])
    };
    let mode = Mode {
        digits: Digits38::Spark,
        is_ansi: true,
    };
    let of = |rows: &[Columns]| evaluate(&made.sql, &Columns::new(), rows, mode);
    let found = of(&[row("1"), row("null")]);
    assert_eq!(found, Evaluation::Value(Cell::Double(Some(0.0))));
    assert!(matches!(of(&[row("1"), row("0")]), Evaluation::Fails(_)));
}
