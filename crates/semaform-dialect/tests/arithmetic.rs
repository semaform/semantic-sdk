//! Arithmetic, compared with exact fractions.

mod common;

use common::cases::Setting;
use common::evaluate::*;
use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::{Signed, Zero};
use proptest::prelude::*;
use proptest::test_runner::{TestCaseError, TestRunner};
use semaform_dialect::snowflake::{Error, Type};

fn value(sql: &str) -> BigRational {
    match evaluate(sql, &Columns::new(), Products::Rounded) {
        Evaluation::Value(Cell::Number {
            value: Some(it), ..
        }) => it,
        other => panic!("{sql}: {other:?}"),
    }
}

/// `text`, as a number with just its digits.
fn literal(text: &str) -> String {
    let digits = text.trim_start_matches('-').replace('.', "");
    let scale = text.split_once('.').map_or(0, |it| it.1.len());
    let precision = digits.len().max(scale);
    format!("CAST('{text}' AS NUMBER({precision}, {scale}))")
}

#[test]
fn the_evaluator_agrees_with_the_examples_of_the_documentation() {
    for (left, op, right, expected) in [
        ("10.01", "*", "1.1", "11.011"),
        ("10.001", "*", ".001", "0.010001"),
        ("2", "/", "7", "0.285714"),
        ("10.1", "/", "2.1", "4.8095238"),
        ("10.001", "/", ".001", "10001"),
    ] {
        let sql = format!("{} {op} {}", literal(left), literal(right));
        assert_eq!(value(&sql), read(expected), "{sql}");
    }
    let sql = format!("MOD({}, {})", literal("-3"), literal("2"));
    assert_eq!(value(&sql), read("-1"));
    let sql = format!("MOD({}, {})", literal("4.5"), literal("1.2"));
    assert_eq!(value(&sql), read("0.9"));
}

#[test]
fn large_numbers_keep_their_last_digit() {
    let setting = Setting::small("9007199254740993 / 3 - 3002399751580331", &[]);
    let rendered = setting.render().expect("written");
    assert!(value(&rendered.sql).is_zero());
}

#[test]
fn a_hint_shows_what_can_be_written() {
    let number = |precision, scale| Type::Number { precision, scale };
    // What the hint for an expression shows, which has to be written itself.
    let hint = |expression: &str, scale| {
        let wide = number(38, scale);
        let columns = [("a", wide), ("b", wide), ("c", wide)];
        let refused = Setting::small(expression, &columns).render();
        let refused = refused.expect_err("it is refused");
        let hint = refused.refusals[0].hint.clone()?;
        let shown = hint.split('`').nth(1).expect("an expression").to_owned();
        Some((shown, columns))
    };
    let (shown, columns) = hint("a / b * c", 2).expect("a hint");
    assert_eq!(shown, "a * c / b");
    assert!(Setting::small(&shown, &columns).render().is_ok());
    assert!(hint("a / b * c", 9).is_none_or(|it| it.0 != "a * c / b"));
    let shown = hint("a * b", 9).expect("a hint").0;
    assert_eq!(
        shown,
        "CAST(a AS DECIMAL(18, 6)) * CAST(b AS DECIMAL(18, 6))"
    );
}

/// An expression with what it means.
#[derive(Clone, Debug)]
enum Tree {
    Column(usize),
    Literal(&'static str),
    Minus(Box<Tree>),
    Two(char, Box<Tree>, Box<Tree>),
}

const NAMES: [&str; 3] = ["a", "b", "c"];

impl Tree {
    fn text(&self) -> String {
        match self {
            Self::Column(it) => NAMES[*it].to_owned(),
            Self::Literal(it) => (*it).to_owned(),
            Self::Minus(it) => format!("(-({}))", it.text()),
            Self::Two(op, left, right) => format!("({} {op} {})", left.text(), right.text()),
        }
    }

    /// `None` if it divides by zero.
    fn exact(&self, columns: &[BigRational]) -> Option<BigRational> {
        Some(match self {
            Self::Column(it) => columns[*it].clone(),
            Self::Literal(it) => read(it),
            Self::Minus(it) => -it.exact(columns)?,
            Self::Two(op, left, right) => {
                let (left, right) = (left.exact(columns)?, right.exact(columns)?);
                match op {
                    '+' => left + right,
                    '-' => left - right,
                    '*' => left * right,
                    _ if right.is_zero() => return None,
                    '/' => left / right,
                    _ => &left - &right * (&left / &right).trunc(),
                }
            }
        })
    }
}

fn tree() -> impl Strategy<Value = Tree> {
    let leaf = prop_oneof![
        3 => (0..3_usize).prop_map(Tree::Column),
        1 => prop::sample::select(vec!["1", "100", "0.5", "3", "0", "1.25", "0.001", "7e3"])
            .prop_filter("no exponent for the reader", |it| !it.contains('e'))
            .prop_map(Tree::Literal),
    ];
    leaf.prop_recursive(3, 12, 2, |inner| {
        let op = prop::sample::select(vec!['+', '-', '*', '*', '/', '/', '%']);
        prop_oneof![
            6 => (op, inner.clone(), inner.clone())
                .prop_map(|(op, left, right)| Tree::Two(op, left.into(), right.into())),
            1 => inner.prop_map(|it| Tree::Minus(it.into())),
        ]
    })
}

/// A type and a value that fits it, often at an edge.
fn column() -> impl Strategy<Value = (u8, u8, BigInt)> {
    let digits = prop_oneof![
        2 => (1..=15_u8).prop_flat_map(|it| (Just(it), 0..=it.min(6))),
        1 => (1..=38_u8).prop_flat_map(|it| (Just(it), 0..=it.min(37))),
    ];
    (digits, any::<u128>(), 0..6_u8, any::<bool>()).prop_map(
        |((precision, scale), n, edge, minus)| {
            let limit = ten_to(precision.into());
            let value = match edge {
                0 => &limit - 1,
                1 => BigInt::from(1),
                2 => BigInt::zero(),
                _ => BigInt::from(n) % &limit,
            };
            (precision, scale, if minus { -value } else { value })
        },
    )
}

#[test]
fn results_are_within_their_bound() {
    let mut runner = TestRunner::new(ProptestConfig::with_cases(5_000));
    let written = std::cell::Cell::new(0);
    let strategy = (tree(), prop::array::uniform3(column()));
    let result = runner.run(&strategy, |(tree, columns)| {
        written.set(written.get() + u32::from(is_within_its_bound(&tree, &columns)?));
        Ok(())
    });
    result.unwrap_or_else(|it| panic!("{it}"));
    // The test must not pass because everything is refused.
    assert!(written.get() > 2_000, "only {} were written", written.get());
}

/// Whether it was written at all.
fn is_within_its_bound(tree: &Tree, columns: &[(u8, u8, BigInt)]) -> Result<bool, TestCaseError> {
    let types: Vec<_> = NAMES
        .into_iter()
        .zip(columns)
        .map(|(name, (precision, scale, _))| {
            (
                name,
                Type::Number {
                    precision: *precision,
                    scale: *scale,
                },
            )
        })
        .collect();
    let Ok(rendered) = Setting::small(&tree.text(), &types).render() else {
        return Ok(false);
    };
    let values: Vec<_> = columns
        .iter()
        .map(|(_, scale, it)| BigRational::new(it.clone(), ten_to((*scale).into())))
        .collect();
    let cells: Columns = NAMES
        .into_iter()
        .zip(columns)
        .zip(&values)
        .map(|((name, (precision, scale, _)), value)| {
            let digits = Digits {
                before: (precision - scale).into(),
                after: (*scale).into(),
            };
            (
                name.to_uppercase(),
                Cell::Number {
                    value: Some(value.clone()),
                    digits,
                },
            )
        })
        .collect();
    let bound = match rendered.error {
        Error::None => BigRational::zero(),
        Error::AtMost(it) => read(&it.to_string()),
        other => panic!("{other:?}"),
    };
    for products in [Products::Rounded, Products::Cut] {
        match evaluate(&rendered.sql, &cells, products) {
            Evaluation::Value(Cell::Number {
                value: Some(value),
                digits,
            }) => {
                let exact = tree.exact(&values).expect("a zero divisor is noticed");
                prop_assert!((&value - &exact).abs() <= bound, "{} {}", value, exact);
                let Type::Number { precision, scale } = rendered.result else {
                    panic!("{:?}", rendered.result);
                };
                let expected = Digits {
                    before: (precision - scale).into(),
                    after: scale.into(),
                };
                prop_assert_eq!(digits, expected, "{}", rendered.sql);
            }
            Evaluation::Fails(Failure::ZeroDivisor) => {
                prop_assert_eq!(tree.exact(&values), None);
            }
            Evaluation::Fails(Failure::OutOfRange) => {}
            other => panic!("{other:?}"),
        }
    }
    Ok(true)
}
