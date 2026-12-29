//! Aggregates, over rows that are aggregated here.

mod common;

use common::ADDED;
use common::cases::{MODEL, Setting};
use common::evaluate::*;
use num_bigint::BigInt;
use num_rational::BigRational;
use proptest::prelude::*;
use proptest::test_runner::TestRunner;
use semaform_dialect::snowflake::{Error, Rendered, Type};

const TYPE: Type = Type::Number {
    precision: 12,
    scale: 2,
};

/// A metric of a dataset with these columns.
fn metric(expression: &str, columns: &[(&str, Type)]) -> Setting {
    let document = format!(
        "version: \"0.3.0.dev0\"\nname: m\ndatasets:\n  - name: t\n    source: s.t\n    \
         metrics:\n      - {{name: {ADDED}, expression: {{sql: \"{expression}\"}}}}\n"
    );
    Setting::with(&document, columns)
}

fn rendered(expression: &str) -> Rendered {
    let made = metric(expression, &[("x", TYPE)]).render();
    made.unwrap_or_else(|it| panic!("{expression}: {it}"))
}

/// The value over rows with these cents, or `None` for null.
fn over(made: &Rendered, cents: &[Option<i64>]) -> Option<BigRational> {
    let row = |cents: Option<i64>| {
        let cell = Cell::Number {
            value: cents.map(|it| BigRational::new(it.into(), 100.into())),
            digits: Digits {
                before: 10,
                after: 2,
            },
        };
        Columns::from([("X".to_owned(), cell)])
    };
    let rows: Vec<_> = cents.iter().map(|it| row(*it)).collect();
    let found = [Products::Rounded, Products::Cut].map(|products| {
        match evaluate_rows(&made.sql, &row(None), &rows, products) {
            Evaluation::Value(Cell::Number { value, .. }) => value,
            Evaluation::Value(Cell::Null) => None,
            other => panic!("{} over {cents:?}: {other:?}", made.sql),
        }
    });
    assert_eq!(found[0], found[1]);
    found[0].clone()
}

#[test]
fn medians_are_exact() {
    let median = rendered("MEDIAN(source.x)");
    let rounded = rendered("ROUND(MEDIAN(source.x), 2)");
    assert_eq!((median.error, rounded.error), (Error::None, Error::None));
    for (cents, expected, expected_rounded) in [
        (&[Some(100), Some(101)][..], Some("1.005"), Some("1.01")),
        (&[Some(-100), Some(-101)], Some("-1.005"), Some("-1.01")),
        (
            &[Some(3), None, Some(-7), Some(5)],
            Some("0.03"),
            Some("0.03"),
        ),
        (
            &[Some(4), Some(4), Some(4), Some(9)],
            Some("0.04"),
            Some("0.04"),
        ),
        (&[Some(8)], Some("0.08"), Some("0.08")),
        (&[None, None], None, None),
        (&[], None, None),
    ] {
        assert_eq!(over(&median, cents), expected.map(read), "{cents:?}");
        assert_eq!(
            over(&rounded, cents),
            expected_rounded.map(read),
            "{cents:?}"
        );
    }
}

#[test]
fn averages_and_medians_match_exact_fractions() {
    let average = rendered("AVG(source.x)");
    let rounded = rendered("ROUND(AVG(source.x), 2)");
    let median = rendered("MEDIAN(source.x)");
    let Error::AtMost(bound) = average.error else {
        panic!("{:?}", average.error);
    };
    let bound = read(&bound.to_string());
    let cents = proptest::option::weighted(0.9, -999_999_999_999_i64..=999_999_999_999);
    let few = proptest::option::weighted(0.8, -5_i64..=5);
    let rows = prop_oneof![
        proptest::collection::vec(cents, 0..12),
        proptest::collection::vec(few, 0..12)
    ];
    let mut runner = TestRunner::deterministic();
    let ran = runner.run(&rows, |rows| {
        let mut values: Vec<i64> = rows.iter().flatten().copied().collect();
        if values.is_empty() {
            for it in [&average, &rounded, &median] {
                prop_assert_eq!(over(it, &rows), None);
            }
            return Ok(());
        }
        let sum: BigInt = values.iter().copied().map(BigInt::from).sum();
        let exact = BigRational::new(sum, BigInt::from(values.len() * 100));
        let far = over(&average, &rows).expect("a value") - &exact;
        prop_assert!(far <= bound && -far <= bound);
        prop_assert_eq!(over(&rounded, &rows), Some(round(&exact, 2)));

        values.sort_unstable();
        let (low, high) = (values[(values.len() - 1) / 2], values[values.len() / 2]);
        let middle = BigRational::new(BigInt::from(low) + BigInt::from(high), 200.into());
        prop_assert_eq!(over(&median, &rows), Some(middle));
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
        let made = setting(expression).render().expect(expression);
        assert_eq!(made.error, Error::Estimate, "{expression}");
    }
    let setting = setting("AGG(orders.buyers) > 5");
    let refused = setting.render().expect_err("an estimate");
    assert_eq!(setting.refusals(&refused), ["DIA009 at AGG(orders.buyers)"]);
}

#[test]
fn a_hint_to_round_each_row_can_be_written() {
    let with_scale = |scale| {
        let wide = Type::Number {
            precision: 38,
            scale,
        };
        [("a", wide), ("b", wide)]
    };
    let hint = |scale| {
        let refused = metric("SUM(source.a / source.b)", &with_scale(scale)).render();
        refused.expect_err("inexact").refusals[0].hint.clone()
    };
    assert!(hint(2).is_some_and(|it| it.contains("`ROUND(source.a / source.b, 10)`")));
    let columns = with_scale(2);
    assert!(
        metric("SUM(ROUND(source.a / source.b, 10))", &columns)
            .render()
            .is_ok()
    );
    // The quotient can be written, but rounding it would leave too little room.
    assert!(
        metric("MAX(source.a / source.b)", &with_scale(11))
            .render()
            .is_ok()
    );
    assert_eq!(hint(11), None);
}
