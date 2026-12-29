//! Casts, for every type and target, and `TRY_CAST` that is written as `CAST`.

mod common;

use common::cases::Setting;
use common::evaluate::*;
use num_bigint::BigInt;
use num_rational::BigRational;
use proptest::prelude::*;
use proptest::test_runner::TestRunner;
use semaform_dialect::Code;
use semaform_dialect::snowflake::{Error, Type};

const WHOLE: Type = Type::Number {
    precision: 9,
    scale: 0,
};
const FRACTION: Type = Type::Number {
    precision: 9,
    scale: 2,
};

/// Each target, and the types that have a cast to it.
const CASTS: [(&str, &[Type]); 14] = [
    ("VARCHAR", &[Type::Text, WHOLE, Type::Date]),
    ("STRING", &[Type::Text, WHOLE, Type::Date]),
    ("INTEGER", &[WHOLE]),
    ("INT", &[WHOLE]),
    ("BIGINT", &[WHOLE]),
    ("DECIMAL(20, 3)", &[WHOLE, FRACTION]),
    ("NUMERIC(20, 3)", &[WHOLE, FRACTION]),
    ("FLOAT", &[WHOLE, FRACTION, Type::Float]),
    ("DOUBLE", &[WHOLE, FRACTION, Type::Float]),
    ("BOOLEAN", &[Type::Boolean]),
    ("DATE", &[Type::Date, Type::Timestamp]),
    ("TIMESTAMP", &[Type::Date, Type::Timestamp]),
    ("TIMESTAMP_NTZ", &[Type::Date, Type::Timestamp]),
    ("TIME", &[Type::Time, Type::Timestamp]),
];

const TYPES: [Type; 11] = [
    WHOLE,
    FRACTION,
    Type::Float,
    Type::Text,
    Type::Boolean,
    Type::Date,
    Type::Time,
    Type::Timestamp,
    Type::OffsetTimestamp,
    Type::LocalTimestamp,
    Type::Other,
];

#[test]
fn only_known_pairs_have_a_cast() {
    for (target, from) in CASTS {
        for column_type in TYPES {
            for cast in ["CAST", "TRY_CAST"] {
                let expression = format!("{cast}(a AS {target})");
                let made = Setting::small(&expression, &[("a", column_type)]).render();
                match made {
                    Ok(it) => {
                        assert!(
                            from.contains(&column_type),
                            "{expression} of {column_type:?}"
                        );
                        assert!(!it.sql.contains("TRY_"), "{}", it.sql);
                    }
                    Err(it) => {
                        assert!(!from.contains(&column_type), "{expression}: {it}");
                        assert_eq!(it.refusals.len(), 1);
                        assert_eq!(it.refusals[0].code, Code::WrongType);
                    }
                }
            }
        }
    }
}

#[test]
fn an_added_cast_is_noticed_through_a_name() {
    // `wide` can fail where the portable language gives a number.
    let document = "version: \"0.3.0.dev0\"\nname: m\ndatasets:\n  - name: t\n    source: s.t\n    \
         fields:\n      - {name: wide, expression: {sql: a + a}}\n    \
         metrics:\n      - {name: the_case, expression: \
         {sql: \"SUM(TRY_CAST(wide AS DECIMAL(38, 0)))\"}}\n";
    let number = |precision| Type::Number {
        precision,
        scale: 0,
    };
    let render = |precision| Setting::with(document, &[("a", number(precision))]).render();
    render(36).unwrap_or_else(|it| panic!("{it}"));
    let refused = render(38).expect_err("a cast can fail");
    assert_eq!(refused.refusals[0].code, Code::WrongType);
}

#[test]
fn a_literal_stays_one_in_a_cast() {
    let columns = [("a", FRACTION)];
    let rendered = Setting::small("a / CAST(100 AS INTEGER)", &columns).render();
    assert_eq!(rendered.expect("written").error, Error::None);
    let refused = Setting::small("TRY_CAST(1000 AS DECIMAL(2, 0))", &[]).render();
    let refused = refused.expect_err("it does not fit");
    assert_eq!(refused.refusals[0].code, Code::WrongType);
    assert!(
        Setting::small("CAST(1000 AS DECIMAL(2, 0))", &[])
            .render()
            .is_ok()
    );
}

#[test]
fn hints_for_casts_can_be_written() {
    let wide = Type::Number {
        precision: 38,
        scale: 9,
    };
    let columns = [
        ("a", wide),
        ("b", wide),
        ("s", Type::Float),
        ("p", FRACTION),
    ];
    for (expression, start) in [
        ("a * b", "CAST(a"),
        ("a * s", "CAST(a AS DOUBLE)"),
        ("CAST(p AS INTEGER)", "CAST(ROUND(p, 0) AS INTEGER)"),
    ] {
        let refused = Setting::small(expression, &columns).render();
        let refused = refused.expect_err(expression);
        let hint = refused.refusals[0].hint.clone().expect("a hint");
        let shown = hint.split('`').nth(1).expect("an expression");
        assert!(shown.starts_with(start), "{hint}");
        let shown = if shown == "CAST(a AS DOUBLE)" {
            format!("{shown} * s")
        } else {
            shown.to_owned()
        };
        let made = Setting::small(&shown, &columns).render();
        assert!(made.is_ok(), "{shown}: {made:?}");
    }
}

#[test]
fn hints_do_not_cut_a_literal() {
    for expression in ["amount / 1e-30", "amount / ABS(1e-30)", "1e37 * 10"] {
        let refused = Setting::new("field", expression).expect("valid").render();
        let refused = refused.expect_err(expression);
        for hint in refused.refusals.iter().filter_map(|it| it.hint.as_deref()) {
            assert!(
                !(hint.contains("CAST(1e") || hint.contains("CAST(ABS(")),
                "{expression}: {hint}"
            );
        }
    }
}

#[test]
fn a_cast_that_is_tried_cannot_fail() {
    let mut runner = TestRunner::new(ProptestConfig {
        cases: 10_000,
        max_shrink_iters: 2_000,
        failure_persistence: None,
        ..ProptestConfig::default()
    });
    let column = || {
        (1..=38_u8)
            .prop_flat_map(|precision| (Just(precision), 0..=precision.min(37)))
            .prop_flat_map(|it| (Just(it), any::<u128>(), any::<bool>(), 0..4_u8))
            .prop_map(|((precision, scale), n, minus, edge)| {
                let limit = ten_to(precision.into());
                let value = match edge {
                    0 | 1 => &limit - 1,
                    _ => BigInt::from(n) % &limit,
                };
                (precision, scale, if minus { -value } else { value })
            })
    };
    let operand = prop::sample::select(vec![
        "a",
        "-a",
        "ROUND(a, 1)",
        "TRUNC(a, 1)",
        "FLOOR(a)",
        "CEIL(a)",
        "a / b",
        "a / b + 1",
        "a / 3",
        "a + b",
        "a * b",
    ]);
    let target = prop_oneof![
        1 => Just("INTEGER".to_owned()),
        1 => Just("DOUBLE".to_owned()),
        6 => (1..=38_u8)
            .prop_flat_map(|precision| (Just(precision), 0..=precision.min(37)))
            .prop_map(|(precision, scale)| format!("DECIMAL({precision}, {scale})")),
    ];
    let written = std::cell::Cell::new(0);
    let result = runner.run(
        &(operand, target, column(), column()),
        |(operand, target, a, b)| {
            let types = [("a", &a), ("b", &b)].map(|(name, it)| {
                let (precision, scale) = (it.0, it.1);
                (name, Type::Number { precision, scale })
            });
            let expression = format!("TRY_CAST({operand} AS {target})");
            let Ok(rendered) = Setting::small(&expression, &types).render() else {
                return Ok(());
            };
            written.set(written.get() + 1);
            let cells = [("A", &a), ("B", &b)].map(|(name, it)| {
                let digits = Digits {
                    before: (it.0 - it.1).into(),
                    after: it.1.into(),
                };
                let value = Some(BigRational::new(it.2.clone(), ten_to(it.1.into())));
                (name.to_owned(), Cell::Number { value, digits })
            });
            let is_divided = operand.contains("/ b") && b.2 == BigInt::from(0);
            for products in [Products::Rounded, Products::Cut] {
                let made = evaluate(&rendered.sql, &Columns::from(cells.clone()), products);
                let is_right = match &made {
                    Evaluation::Value(it) => !it.is_null(),
                    Evaluation::Fails(Failure::ZeroDivisor) => is_divided,
                    _ => false,
                };
                prop_assert!(is_right, "{made:?}\n{expression}\n{}", rendered.sql);
            }
            Ok(())
        },
    );
    result.unwrap_or_else(|it| panic!("{it}"));
    assert!(written.get() > 1_000, "only {} were written", written.get());
}

/// The code of the first refusal, or the SQL.
fn made(expression: &str) -> Result<String, Code> {
    let columns = [
        (
            "a",
            Type::Number {
                precision: 12,
                scale: 2,
            },
        ),
        ("s", Type::Float),
    ];
    let made = Setting::small(expression, &columns).render();
    made.map(|it| it.sql).map_err(|it| it.refusals[0].code)
}

#[test]
fn a_number_that_was_rounded_is_not_cast() {
    // Rounded to twelve digits, a small quotient can be off by all of its digits.
    for expression in [
        "CAST(1 / 3000000000000 AS DOUBLE) > 0",
        "CAST(a / 3 AS DOUBLE)",
        "0.5 / 3 * s",
        "SQRT(0.5 / 3)",
        "COALESCE(1 / 3, s)",
        "CAST(COALESCE(1 / 3, 0) / 1.25 AS DECIMAL(14, 12))",
        "CAST(COALESCE(1 / 3, 0) AS DECIMAL(20, 15))",
    ] {
        assert_eq!(made(expression), Err(Code::TooInexact), "{expression}");
    }
    assert!(made("CAST(a AS DOUBLE) / 3").is_ok());
    assert!(made("CAST(a / 4 AS DOUBLE)").is_ok());
    assert!(made("CAST(1 / 3 AS DECIMAL(20, 15))").is_ok());
}

#[test]
fn a_null_expression_keeps_its_sql_in_a_cast() {
    let null = "CASE WHEN a IS NULL THEN NULL END";
    let sql = "CASE WHEN \"A\" IS NULL THEN NULL END";
    for (expression, expected) in [
        (
            format!("CAST({null} AS DECIMAL(5, 2))"),
            format!("CAST({sql} AS NUMBER(5, 2))"),
        ),
        (
            format!("CAST({null} AS DATE)"),
            format!("CAST({sql} AS DATE)"),
        ),
        (
            format!("'x' || {null}"),
            format!("'x' || CAST({sql} AS VARCHAR)"),
        ),
        (
            format!("a + {null}"),
            format!("\"A\" + CAST({sql} AS NUMBER(12, 2))"),
        ),
    ] {
        assert_eq!(made(&expression), Ok(expected));
    }
}

#[test]
fn an_even_division_can_be_tried() {
    assert!(made("TRY_CAST(a / 100 AS DECIMAL(20, 4))").is_ok());
    assert!(made("TRY_CAST(ROUND(a / 3, 2) AS DECIMAL(20, 4))").is_ok());
}

#[test]
fn only_an_integer_needs_an_explicit_rounding() {
    assert!(made("CAST(a AS DECIMAL(38, 0))").is_ok());
    assert!(made("CAST(a AS NUMERIC(37, 0))").is_ok());
    assert_eq!(made("CAST(a AS BIGINT)"), Err(Code::WrongType));
}
