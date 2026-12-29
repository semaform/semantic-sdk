//! Rounding of quotients, compared with exact fractions.

mod common;

use common::cases::Setting;
use common::evaluate::*;
use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::{Signed, Zero};
use proptest::prelude::*;
use proptest::test_runner::{TestCaseError, TestRunner};
use semaform_dialect::Code;
use semaform_dialect::snowflake::{Error, Refused, Rendered, Type};

const NAMES: [&str; 3] = ["a", "b", "c"];

/// Columns with a precision, a scale, and a value or null.
type Given<'a> = [(u8, u8, Option<&'a str>)];

fn render(expression: &str, given: &Given) -> Result<Rendered, Refused> {
    let types = NAMES.into_iter().zip(given);
    let types: Vec<_> = types
        .map(|(name, &(precision, scale, _))| (name, Type::Number { precision, scale }))
        .collect();
    Setting::small(expression, &types).render()
}

fn cell(precision: u8, scale: u8, value: Option<BigRational>) -> Cell {
    let digits = Digits {
        before: (precision - scale).into(),
        after: scale.into(),
    };
    Cell::Number { value, digits }
}

fn calculated(expression: &str, given: &Given) -> Evaluation {
    let rendered = render(expression, given).unwrap_or_else(|it| panic!("{expression}: {it}"));
    assert_eq!(rendered.error, Error::None, "{expression}");
    let cells = NAMES.into_iter().zip(given);
    let cells: Columns = cells
        .map(|(name, &(precision, scale, value))| {
            (name.to_uppercase(), cell(precision, scale, value.map(read)))
        })
        .collect();
    let made = evaluate(&rendered.sql, &cells, Products::Rounded);
    assert_eq!(made, evaluate(&rendered.sql, &cells, Products::Cut));
    made
}

fn check(expression: &str, given: &Given, expected: &str) {
    match calculated(expression, given) {
        Evaluation::Value(Cell::Number {
            value: Some(it), ..
        }) => {
            assert_eq!(it, read(expected), "{expression} of {given:?}");
        }
        other => panic!("{expression} of {given:?}: {other:?}"),
    }
}

#[test]
fn a_quotient_is_rounded_once() {
    check("ROUND(1250000000000 / 10000000000001, 2)", &[], "0.12");
    for (a, b, expected) in [
        ("0.05", "10", "0.01"),
        ("-0.05", "10", "-0.01"),
        ("0.05", "-10", "-0.01"),
        ("-0.05", "-10", "0.01"),
        ("0", "10", "0"),
    ] {
        let given = [(12, 2, Some(a)), (9, 0, Some(b))];
        check("ROUND(a / b, 2)", &given, expected);
    }
}

#[test]
fn each_way_to_round_has_its_direction() {
    for (a, b, truncated, floor, ceiling) in [
        ("-7", "2", "-3", "-4", "-3"),
        ("7", "-2", "-3", "-4", "-3"),
        ("7", "2", "3", "3", "4"),
        ("-7", "-2", "3", "3", "4"),
        ("6", "3", "2", "2", "2"),
        ("-6", "3", "-2", "-2", "-2"),
    ] {
        let given = [(12, 2, Some(a)), (9, 0, Some(b))];
        check("TRUNC(a / b, 0)", &given, truncated);
        check("FLOOR(a / b)", &given, floor);
        check("CEIL(a / b)", &given, ceiling);
    }
}

#[test]
fn a_quotient_stays_one_in_arithmetic() {
    let given = [(12, 2, Some("1")), (9, 0, Some("3"))];
    check("ROUND(a / b * 100, 1)", &given, "33.3");
    check("ROUND(100 * (a / b), 1)", &given, "33.3");
    check("ROUND(1 - a / b, 4)", &given, "0.6667");
    check("ROUND(a / b - 1, 4)", &given, "-0.6667");
    check("ROUND(-(a / b), 4)", &given, "-0.3333");
    check("ROUND(a / b / 7, 4)", &given, "0.0476");
    check("ROUND(a / b * 100, -1)", &given, "30");
}

#[test]
fn zero_and_null_stay_what_they_are() {
    let given = |a, b| [(12, 2, a), (9, 0, b)];
    let is_null = |made| matches!(made, Evaluation::Value(Cell::Number { value: None, .. }));
    let zero = given(Some("1"), Some("0"));
    for expression in [
        "ROUND(a / b, 2)",
        "FLOOR(a / b)",
        "TRUNC(a / b, 1)",
        "CEIL(a / 0)",
    ] {
        let made = calculated(expression, &zero);
        assert_eq!(
            made,
            Evaluation::Fails(Failure::ZeroDivisor),
            "{expression}"
        );
    }
    for expression in ["ROUND(a / b, 2)", "FLOOR(a / b)", "CEIL(a / b)"] {
        assert!(is_null(calculated(expression, &given(Some("1"), None))));
        assert!(is_null(calculated(expression, &given(None, Some("3")))));
    }
}

#[test]
fn a_quotient_whose_parts_have_to_round_is_refused() {
    let nine = |value| (9, 9, Some(value));
    let given = [nine("0.500000001"), (1, 0, Some("1")), nine("0.999999998")];
    assert!(render("a / b * c", &given).is_ok());
    let refused = render("ROUND(a / b * c, 0)", &given).expect_err("too inexact");
    assert_eq!(refused.refusals[0].code, Code::TooInexact);

    let six = [
        (6, 6, Some("0.500001")),
        (1, 0, Some("1")),
        (6, 6, Some("0.999998")),
    ];
    // The exact product is 0.499999999998 plus a little: 0.500001 * 0.999998 = 0.499999999998.
    check("ROUND(a / b * c, 0)", &six, "0");

    let given = [(9, 2, Some("1")), nine("0.5"), nine("0.5")];
    let refused = render("ROUND(a / b / c, 0)", &given).expect_err("too inexact");
    assert_eq!(refused.refusals[0].code, Code::TooInexact);
}

#[test]
fn a_rounded_quotient_is_exact_afterwards() {
    let given = [(12, 2, Some("1")), (9, 0, Some("4"))];
    let rendered = render("ROUND(a / b, 2) > 0.2", &given).expect("written");
    assert_eq!(rendered.error, Error::None);
    let made = calculated("ROUND(a / b, 2) > 0.2", &given);
    assert_eq!(made, Evaluation::Value(Cell::Boolean(Some(true))));
}

const SHAPES: [&str; 5] = ["a / b", "a / b * c", "a / b / c", "a / b + c", "c - a / b"];

/// `None` for a zero divisor.
fn exact(shape: usize, [a, b, c]: &[BigRational; 3]) -> Option<BigRational> {
    if b.is_zero() || (shape == 2 && c.is_zero()) {
        return None;
    }
    let quotient = a / b;
    Some(match shape {
        0 => quotient,
        1 => quotient * c,
        2 => quotient / c,
        3 => quotient + c,
        _ => c - quotient,
    })
}

#[derive(Clone, Debug)]
struct Sample {
    is_small: bool,
    shape: usize,
    way: usize,
    digits: i32,
    columns: [(u8, u8, BigInt); 3],
}

impl Sample {
    fn values(&self) -> [BigRational; 3] {
        let value = |it: &(u8, u8, BigInt)| BigRational::new(it.2.clone(), ten_to(it.1.into()));
        self.columns.each_ref().map(value)
    }

    /// Changes `a`, so that the exact result is at or next to a halfway point.
    fn near_half(mut self, multiple: i32, step: i32) -> Self {
        let [_, b, c] = self.values();
        let unit = power(-self.digits);
        let half = (BigRational::from(BigInt::from(multiple)) + read("0.5")) * unit;
        let wanted = match self.shape {
            0 => half * b,
            1 if c.is_zero() => return self,
            1 => half * b / c,
            2 => half * b * c,
            3 => (half - c) * b,
            _ => (c - half) * b,
        };
        let (precision, scale, value) = &mut self.columns[0];
        let units = (wanted * power(i32::from(*scale))).round().to_integer() + step;
        if units.abs() < ten_to(u32::from(*precision)) {
            *value = units;
        }
        self
    }
}

/// A precision and a scale. The small ones are those of common columns.
fn digits(is_small: bool) -> BoxedStrategy<(u8, u8)> {
    if is_small {
        (0..=12_u8, 0..=6_u8)
            .prop_filter("a digit", |(before, after)| before + after > 0)
            .prop_map(|(before, after)| (before + after, after))
            .boxed()
    } else {
        (1..=38_u8)
            .prop_flat_map(|precision| (Just(precision), 0..=precision.min(37)))
            .boxed()
    }
}

/// Two scales that are 11 to 14 together, about as many digits as a product keeps.
fn around_twelve() -> impl Strategy<Value = [(u8, u8); 3]> {
    (11..=14_u8, 0..=10_u8, 1..=6_u8, 0..=3_u8).prop_map(|(sum, first, before, b)| {
        [
            (before + first, first),
            (before + b, b),
            (before + sum - first, sum - first),
        ]
    })
}

fn sample() -> impl Strategy<Value = Sample> {
    let types = prop_oneof![
        2 => (Just(true), prop::array::uniform3(digits(true))),
        1 => (Just(false), prop::array::uniform3(digits(false))),
        1 => (Just(false), around_twelve()),
    ];
    let numbers = prop::array::uniform3((any::<u128>(), 1..=38_u32, any::<bool>()));
    types.prop_flat_map(move |(is_small, types)| {
        let places = if is_small { -2..=4 } else { -2..=12 };
        let near = prop::option::of((-3..=3_i32, -1..=1_i32));
        (numbers.clone(), 0..5_usize, 0..4_usize, places, near).prop_map(
            move |(numbers, shape, way, digits, near)| {
                // The portable `FLOOR` and `CEIL` have no digits.
                let digits = if way < 2 { digits } else { 0 };
                let mut columns =
                    types.map(|(precision, scale)| (precision, scale, BigInt::zero()));
                for (column, (number, length, is_minus)) in columns.iter_mut().zip(numbers) {
                    let most = ten_to(u32::from(column.0).min(length));
                    let value = BigInt::from(number) % most;
                    column.2 = if is_minus { -value } else { value };
                }
                let sample = Sample {
                    is_small,
                    shape,
                    way,
                    digits,
                    columns,
                };
                match near {
                    Some((multiple, step)) => sample.near_half(multiple, step),
                    None => sample,
                }
            },
        )
    })
}

#[test]
fn every_rounding_is_exact_or_refused() {
    let mut runner = TestRunner::new(ProptestConfig {
        cases: 20_000,
        max_shrink_iters: 2_000,
        failure_persistence: None,
        ..ProptestConfig::default()
    });
    let small = std::cell::Cell::new((0_u32, 0_u32));
    let result = runner.run(&sample(), |sample| {
        let written = is_exact(&sample)?;
        if sample.is_small {
            let (all, done) = small.get();
            small.set((all + 1, done + u32::from(written)));
        }
        Ok(())
    });
    result.unwrap_or_else(|it| panic!("{it}"));
    // The test must not pass because everything is refused.
    let (all, written) = small.get();
    assert!(written * 2 >= all, "only {written} of {all} were written");
}

/// Whether it was written at all.
fn is_exact(sample: &Sample) -> Result<bool, TestCaseError> {
    type Way = fn(&BigRational, i32) -> BigRational;
    let ways: [(&str, Way); 4] = [
        ("ROUND", round),
        ("TRUNC", truncate),
        ("FLOOR", floor),
        ("CEIL", ceiling),
    ];
    let (name, way) = ways[sample.way];
    let shape = SHAPES[sample.shape];
    let expression = match name {
        "ROUND" | "TRUNC" => format!("{name}({shape}, {})", sample.digits),
        _ => format!("{name}({shape})"),
    };
    let given = sample.columns.each_ref().map(|it| (it.0, it.1, None));
    let rendered = match render(&expression, &given) {
        Ok(rendered) => rendered,
        Err(refused) => {
            let codes = [Code::TooInexact, Code::WrongType];
            prop_assert!(refused.refusals.iter().all(|it| codes.contains(&it.code)));
            return Ok(false);
        }
    };
    prop_assert_eq!(rendered.error, Error::None);
    let values = sample.values();
    let cells: Columns = NAMES
        .into_iter()
        .zip(&sample.columns)
        .zip(&values)
        .map(|((name, it), value)| (name.to_uppercase(), cell(it.0, it.1, Some(value.clone()))))
        .collect();
    let expected = exact(sample.shape, &values).map(|it| way(&it, sample.digits));
    // The numerator and the denominator are operands too.
    let [a, b, c] = sample.columns.each_ref().map(|it| it.0 - it.1);
    let parts = match sample.shape {
        0 => [a, b],
        1 => [a + c, b],
        2 => [a, b + c],
        _ => [a.max(b + c) + 1, b],
    };
    let has_room = parts.iter().all(|it| *it <= 15);
    for products in [Products::Rounded, Products::Cut] {
        match evaluate(&rendered.sql, &cells, products) {
            Evaluation::Value(Cell::Number {
                value: Some(it), ..
            }) => {
                prop_assert_eq!(
                    Some(it),
                    expected.clone(),
                    "{}\n{}",
                    expression,
                    rendered.sql
                );
            }
            Evaluation::Fails(Failure::ZeroDivisor) => {
                prop_assert_eq!(None, expected.clone(), "{}", expression);
            }
            Evaluation::Fails(Failure::OutOfRange) => {
                prop_assert!(
                    !(sample.is_small && has_room),
                    "{}\n{}",
                    expression,
                    rendered.sql
                );
            }
            other => panic!("{other:?}\n{}", rendered.sql),
        }
    }
    Ok(true)
}

#[test]
fn the_hint_for_coalesce_gives_the_same_result() {
    let given = [(12, 2, Some("1")), (9, 0, None)];
    let shown = |expression: &str| {
        let refused = render(expression, &given).expect_err("too inexact");
        let hint = refused.refusals[0].hint.clone().expect("a hint");
        hint.split('`').nth(1).expect("an expression").to_owned()
    };
    let hint = shown("ROUND(COALESCE(a / b, 1.235), 2)");
    assert_eq!(hint, "COALESCE(ROUND(a / b, 2), ROUND(1.235, 2))");
    check(&hint, &given, "1.24");
    let hint = shown("ROUND(COALESCE(a / b, 17), -1)");
    assert_eq!(hint, "COALESCE(ROUND(a / b, -1), ROUND(17, -1))");
    check(&hint, &given, "20");
}

#[test]
fn a_literal_that_never_has_room_is_refused() {
    let refused = render("ROUND(100000000000000000000 / 3, 12)", &[]);
    let refused = refused.expect_err("it would fail for every row");
    assert_eq!(refused.refusals[0].code, Code::WrongType);
    check(
        "ROUND(100000000000000000000 / 3, 2)",
        &[],
        "33333333333333333333.33",
    );
}

#[test]
fn every_whole_literal_is_read_as_digits() {
    let given = [(12, 3, Some("2.345"))];
    for digits in ["2", "2.0", "2e0", "- -2", "+2", "20e-1"] {
        check(&format!("ROUND(a, {digits})"), &given, "2.35");
    }
    check("ROUND(a, -(-(-1)))", &[(12, 3, Some("15"))], "20");
    for digits in ["39", "-39"] {
        assert!(
            render(&format!("ROUND(a, {digits})"), &given).is_err(),
            "{digits}"
        );
    }
}

#[test]
fn a_literal_with_a_wide_type_has_only_its_digits() {
    check(
        "CAST((1 + 2) / CAST(3 AS DECIMAL(38, 32)) AS DECIMAL(5, 0))",
        &[],
        "1",
    );
}

/// Every number with at most 15 digits before the point has to work, if the SQL is written.
#[test]
fn large_quotients_have_room_or_are_refused() {
    type Way = fn(&BigRational, i32) -> BigRational;
    let ways: [(&str, Way); 4] = [
        ("ROUND", round),
        ("TRUNC", truncate),
        ("FLOOR", floor),
        ("CEIL", ceiling),
    ];
    let large = "999999999999999";
    let (mut written, mut wrong) = (Vec::new(), Vec::new());
    for a in [(18, 2), (38, 2), (15, 0), (38, 0)] {
        for (divisor, b) in [
            ("b", (18, 2)),
            ("b", (38, 2)),
            ("b", (38, 0)),
            ("7", (1, 0)),
            ("0.07", (3, 2)),
        ] {
            for (name, way) in ways {
                let is_whole = matches!(name, "FLOOR" | "CEIL");
                for digits in if is_whole { 0..=0 } else { -3..=16 } {
                    let expression = match is_whole {
                        true => format!("{name}(a / {divisor})"),
                        false => format!("{name}(a / {divisor}, {digits})"),
                    };
                    let Ok(made) = render(&expression, &[(a.0, a.1, None), (b.0, b.1, None)])
                    else {
                        continue;
                    };
                    written.push((a, divisor, b, name, digits));
                    let mut divisors = vec![divisor];
                    if divisor == "b" {
                        divisors = vec!["7", "1", large];
                        divisors.extend((b.1 > 0).then_some("0.01"));
                    }
                    for (divisor, minus) in divisors.iter().flat_map(|it| [(it, false), (it, true)])
                    {
                        let fraction = if a.1 > 0 { ".99" } else { "" };
                        let mut x = read(&format!("{large}{fraction}"));
                        if minus {
                            x = -x;
                        }
                        let y = read(divisor);
                        let cells = Columns::from([
                            ("A".to_owned(), cell(a.0, a.1, Some(x.clone()))),
                            ("B".to_owned(), cell(b.0, b.1, Some(y.clone()))),
                        ]);
                        let expected = way(&(x / y), digits);
                        match evaluate(&made.sql, &cells, Products::Rounded) {
                            Evaluation::Value(Cell::Number {
                                value: Some(it), ..
                            }) if it == expected => {}
                            other => wrong
                                .push(format!("{expression} {a:?} {b:?} by {divisor}: {other:?}")),
                        }
                    }
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{}: {:#?}",
        wrong.len(),
        &wrong[..wrong.len().min(8)]
    );
    // What is useful is still written.
    for a in [(18, 2), (38, 2)] {
        for digits in 0..=8 {
            assert!(
                written.contains(&(a, "b", (38, 2), "ROUND", digits)),
                "{a:?} {digits}"
            );
        }
    }
}

#[test]
fn literals_have_room_for_what_they_are() {
    check("ROUND(1 / 3 + 1, 2)", &[], "1.33");
    check("TRUNC(1 / 1e37, 0)", &[], "0");
    // Half of this divisor and one more would need 38 digits in a sum.
    let refused = render(&format!("ROUND(1 / {}, 0)", "9".repeat(37)), &[]);
    assert_eq!(
        refused.expect_err("no room").refusals[0].code,
        Code::WrongType
    );
}
