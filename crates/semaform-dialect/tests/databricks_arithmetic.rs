//! Arithmetic and casts for Databricks, compared with exact fractions.

mod common;

use common::cases::Setting;
use common::databricks::{Cell, Columns, Digits38, Evaluation, Mode, evaluate};
use common::evaluate::{read, ten_to};
use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::{Signed, Zero};
use proptest::prelude::*;
use proptest::test_runner::{TestCaseError, TestRunner};
use semaform_dialect::Code;
use semaform_dialect::databricks::{Error, Refused, Rendered, Type};

const MODES: [Mode; 2] = [
    Mode {
        digits: Digits38::Spark,
        is_ansi: true,
    },
    Mode {
        digits: Digits38::Kept,
        is_ansi: true,
    },
];

fn decimal(precision: u8, scale: u8) -> Type {
    Type::Decimal { precision, scale }
}

fn render(expression: &str, columns: &[(&str, Type)]) -> Result<Rendered, Refused> {
    Setting::small(expression, &[]).render_databricks_of(columns)
}

/// The SQL, or the code of the first refusal.
fn made(expression: &str, columns: &[(&str, Type)]) -> Result<String, Code> {
    render(expression, columns)
        .map(|it| it.sql)
        .map_err(|it| it.refusals[0].code)
}

/// What the hint for an expression shows.
fn hint(expression: &str, columns: &[(&str, Type)]) -> Option<String> {
    let refused = render(expression, columns).expect_err("it is refused");
    let hint = refused.refusals[0].hint.clone()?;
    Some(hint.split('`').nth(1).expect("an expression").to_owned())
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
    let literals = vec!["1", "100", "0.5", "3", "0", "1.25", "0.001", "101"];
    let leaf = prop_oneof![
        3 => (0..3_usize).prop_map(Tree::Column),
        1 => prop::sample::select(literals).prop_map(Tree::Literal),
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

/// A type, and a value that fits it, often at an edge.
type Column = (Type, BigRational);

fn column() -> impl Strategy<Value = Column> {
    let types = prop_oneof![
        4 => (1..=15_u8).prop_flat_map(|it| (Just(it), 0..=it.min(6))).prop_map(|it| decimal(it.0, it.1)),
        3 => (1..=38_u8).prop_flat_map(|it| (Just(it), 0..=it)).prop_map(|it| decimal(it.0, it.1)),
        1 => Just(Type::Int),
        1 => Just(Type::BigInt),
    ];
    (types, any::<u128>(), 0..6_u8, any::<bool>()).prop_map(|(column_type, n, edge, minus)| {
        let (limit, scale) = match column_type {
            Type::Int => (BigInt::from(i32::MAX) + 1, 0),
            Type::BigInt => (BigInt::from(i64::MAX) + 1, 0),
            Type::Decimal { precision, scale } => (ten_to(precision.into()), scale),
            _ => unreachable!(),
        };
        let value = match edge {
            0 => &limit - 1,
            1 => BigInt::from(1),
            2 => BigInt::zero(),
            // Only integers have one more below zero.
            3 if minus && !matches!(column_type, Type::Decimal { .. }) => limit,
            _ => BigInt::from(n) % &limit,
        };
        let value = if minus { -value } else { value };
        (column_type, BigRational::new(value, ten_to(scale.into())))
    })
}

fn cell((column_type, value): &Column) -> Cell {
    let whole = || value.to_integer().to_string();
    match column_type {
        Type::Int => Cell::Int(Some(whole().parse().expect("it fits"))),
        Type::BigInt => Cell::Bigint(Some(whole().parse().expect("it fits"))),
        Type::Decimal { precision, scale } => Cell::Decimal {
            value: Some(value.clone()),
            precision: (*precision).into(),
            scale: (*scale).into(),
            is_certain: true,
        },
        other => panic!("{other:?}"),
    }
}

fn cells(columns: &[Column]) -> Columns {
    let columns = NAMES.into_iter().zip(columns);
    columns
        .map(|(name, it)| (name.to_uppercase(), cell(it)))
        .collect()
}

fn types(columns: &[Column]) -> Vec<(&'static str, Type)> {
    NAMES
        .into_iter()
        .zip(columns)
        .map(|(name, it)| (name, it.0))
        .collect()
}

fn runner(cases: u32) -> TestRunner {
    TestRunner::new(ProptestConfig {
        cases,
        max_shrink_iters: 2_000,
        failure_persistence: None,
        ..ProptestConfig::default()
    })
}

#[test]
fn results_are_within_their_bound() {
    let written = std::cell::Cell::new(0);
    let strategy = (tree(), prop::array::uniform3(column()));
    let result = runner(5_000).run(&strategy, |(tree, columns)| {
        written.set(written.get() + u32::from(is_within_its_bound(&tree, &columns)?));
        Ok(())
    });
    result.unwrap_or_else(|it| panic!("{it}"));
    // The test must not pass because everything is refused.
    assert!(written.get() > 1_500, "only {} were written", written.get());
}

/// Whether it was written at all.
fn is_within_its_bound(tree: &Tree, columns: &[Column]) -> Result<bool, TestCaseError> {
    let Ok(rendered) = render(&tree.text(), &types(columns)) else {
        return Ok(false);
    };
    let values: Vec<_> = columns.iter().map(|it| it.1.clone()).collect();
    let bound = match rendered.error {
        Error::None => BigRational::zero(),
        Error::AtMost(it) => read(&it.to_string()),
        other => panic!("{other:?}"),
    };
    let Type::Decimal { precision, scale } = rendered.result else {
        panic!("{:?}", rendered.result);
    };
    for mode in MODES {
        let found = evaluate(&rendered.sql, &cells(columns), &[], mode);
        match (found, tree.exact(&values)) {
            (Evaluation::Value(it), Some(exact)) => {
                let value = it.number().expect("no operand is null");
                prop_assert!(
                    (&value - &exact).abs() <= bound,
                    "{} {}\n{}",
                    value,
                    exact,
                    rendered.sql
                );
                if let Cell::Decimal {
                    precision: p,
                    scale: s,
                    ..
                } = it
                {
                    let expected = (u32::from(precision), u32::from(scale));
                    prop_assert_eq!((p, s), expected, "{}", rendered.sql);
                }
            }
            // An added cast has too little room, or it divides by zero.
            (Evaluation::Fails(_), _) => {}
            (other, exact) => prop_assert!(false, "{:?} {:?}\n{}", other, exact, rendered.sql),
        }
    }
    Ok(true)
}

#[test]
fn small_numbers_never_run_out_of_digits() {
    // Where the types have few digits, only a zero divisor can fail.
    let column = || {
        let digits = (1..=9_u8).prop_flat_map(|it| (Just(it), 0..=it.min(3)));
        (digits, any::<u64>(), any::<bool>()).prop_map(|((precision, scale), n, minus)| {
            let value = BigInt::from(n) % ten_to(precision.into());
            let value = BigRational::new(value, ten_to(scale.into()));
            (
                decimal(precision, scale),
                if minus { -value } else { value },
            )
        })
    };
    let op = prop::sample::select(vec!['+', '-', '*', '/', '%']);
    let result = runner(5_000).run(&(op, column(), column()), |(op, a, b)| {
        let tree = Tree::Two(op, Tree::Column(0).into(), Tree::Column(1).into());
        let columns = [a, b];
        let rendered = render(&tree.text(), &types(&columns)).expect("written");
        let is_zero = "/%".contains(op) && columns[1].1.is_zero();
        for mode in MODES {
            let found = evaluate(&rendered.sql, &cells(&columns), &[], mode);
            prop_assert_eq!(
                matches!(found, Evaluation::Fails(_)),
                is_zero,
                "{}",
                rendered.sql
            );
        }
        Ok(())
    });
    result.unwrap_or_else(|it| panic!("{it}"));
}

#[test]
fn a_quotient_can_be_rounded_twice() {
    // 0.4950495049504950… has 13 digits after the point first, …9505, and then …951.
    let column = (decimal(25, 0), read("50"));
    let rendered = render("a / 101", &[("a", column.0)]).expect("written");
    let Evaluation::Value(found) = evaluate(&rendered.sql, &cells(&[column]), &[], MODES[0]) else {
        panic!("{}", rendered.sql);
    };
    let found = found.number().expect("a number");
    assert_eq!(found, read("0.495049504951"));
    let off = (found - read("50") / read("101")).abs();
    assert!(off > read("0.0000000000005"));
    let Error::AtMost(bound) = rendered.error else {
        panic!("{:?}", rendered.error);
    };
    assert!(off <= read(&bound.to_string()));
}

#[test]
fn the_divisor_of_a_remainder_is_positive() {
    let a = [("a", decimal(5, 0)), ("b", decimal(5, 0))];
    let of = |expression| made(expression, &a).expect("written");
    assert_eq!(of("a % 3"), "`A` % CAST('3' AS DECIMAL(5, 0))");
    assert_eq!(of("a % -3"), "`A` % CAST('3' AS DECIMAL(5, 0))");
    let divisor = "CAST(CASE WHEN `B` IS NOT NULL THEN ABS(`B`) END AS DECIMAL(5, 0))";
    assert_eq!(of("a % b"), format!("`A` % {divisor}"));
}

#[test]
fn a_literal_keeps_all_of_its_digits() {
    let of =
        |expression: &str, precision, scale| made(expression, &[("a", decimal(precision, scale))]);
    assert_eq!(
        of("a * 10000000000000000000", 22, 2).as_deref(),
        Ok("CAST(`A` AS DECIMAL(17, 2)) * CAST('10000000000000000000' AS DECIMAL(20, 0))")
    );
    for (expression, precision, scale) in [
        ("a * 20000000000000000", 22, 12),
        ("a + 100000000000000000000", 30, 20),
        ("100000000000000000000 / a", 9, 9),
        ("a % 100000000000000000000", 30, 20),
        ("a > 100000000000000000000", 30, 20),
    ] {
        assert_eq!(
            of(expression, precision, scale),
            Err(Code::WrongType),
            "{expression}"
        );
    }
}

#[test]
fn zero_needs_no_digit_before_the_point() {
    let of = |expression, scale| made(expression, &[("a", decimal(scale, scale))]);
    assert_eq!(
        of("a + 0", 37).as_deref(),
        Ok("`A` + CAST('0' AS DECIMAL(37, 37))")
    );
    let divisor = "CAST(CASE WHEN `A` IS NOT NULL THEN ABS(`A`) END AS DECIMAL(38, 38))";
    assert_eq!(
        of("0 % a", 38),
        Ok(format!("CAST('0' AS DECIMAL(38, 38)) % {divisor}"))
    );
    assert_eq!(of("a + 1", 37), Err(Code::WrongType));
}

#[test]
fn the_hint_for_a_whole_number_keeps_the_cast() {
    for (expression, precision, expected) in [
        (
            "CAST(a AS INTEGER)",
            12,
            Some("CAST(ROUND(a, 0) AS INTEGER)"),
        ),
        (
            "TRY_CAST(a AS INTEGER)",
            12,
            Some("TRY_CAST(ROUND(a, 0) AS INTEGER)"),
        ),
        (
            "CAST(a AS INTEGER)",
            38,
            Some("CAST(ROUND(a, 0) AS INTEGER)"),
        ),
        ("TRY_CAST(a AS INTEGER)", 38, None),
    ] {
        let columns = [("a", decimal(precision, 2))];
        let shown = hint(expression, &columns);
        assert_eq!(shown.as_deref(), expected, "{expression} {precision}");
        if let Some(shown) = shown {
            assert!(made(&shown, &columns).is_ok(), "{shown}");
        }
    }
}

#[test]
fn zeros_have_a_type_together() {
    let zero = "CAST(0 AS DECIMAL(38, 38))";
    let typed = "CAST('0' AS DECIMAL(38, 38))";
    for (expression, expected) in [
        (format!("{zero} = 0"), format!("{typed} = {typed}")),
        (
            format!("ZEROIFNULL({zero})"),
            format!("COALESCE({typed}, {typed})"),
        ),
        (
            format!("NULLIFZERO({zero})"),
            format!("NULLIF({typed}, {typed})"),
        ),
    ] {
        assert_eq!(made(&expression, &[]), Ok(expected));
    }
}

#[test]
fn a_sign_keeps_the_type_of_a_literal() {
    let rendered = render("-CAST(1 AS DECIMAL(5, 2))", &[]).expect("written");
    assert_eq!(rendered.sql, "CAST('-1' AS DECIMAL(5, 2))");
    assert_eq!(rendered.result, decimal(5, 2));
    let rendered = render("ABS(CAST(-1 AS DECIMAL(5, 2)))", &[]).expect("written");
    assert_eq!(rendered.sql, "CAST('1' AS DECIMAL(5, 2))");
    let text = made("'x' || -CAST(1 AS DECIMAL(5, 2))", &[]);
    assert_eq!(text, Err(Code::WrongType));
}

#[test]
fn hints_can_be_written() {
    let wide = decimal(38, 4);
    let columns = [
        ("a", wide),
        ("b", wide),
        ("c", decimal(38, 2)),
        ("s", Type::Double),
        ("p", decimal(9, 2)),
        ("x", decimal(38, 9)),
    ];
    for (expression, expected) in [
        ("c / c * c", "c * c / c"),
        ("a * b", "a * CAST(b AS DECIMAL(18, 4))"),
        (
            "x * x",
            "CAST(x AS DECIMAL(18, 6)) * CAST(x AS DECIMAL(18, 6))",
        ),
        ("a * s", "CAST(a AS DOUBLE)"),
        ("a > s", "CAST(a AS DOUBLE)"),
    ] {
        let shown = hint(expression, &columns).expect("a hint");
        assert_eq!(shown, expected);
        assert!(made(&shown, &columns).is_ok(), "{shown}");
    }
    for expression in ["p / 1e-30", "1e37 * 10"] {
        let shown = hint(expression, &columns);
        assert!(
            shown.is_none_or(|it| !it.contains("CAST(1e")),
            "{expression}"
        );
    }
}

#[test]
fn hints_for_many_decimals_can_be_written() {
    let mut shown = 0;
    for (precision, scale) in [(18, 9), (38, 10), (38, 12), (38, 16), (38, 18), (38, 30)] {
        let columns = [
            ("a", decimal(precision, scale)),
            ("b", decimal(precision, scale)),
            ("u", Type::Int),
        ];
        for expression in [
            "a * b",
            "a * b * a",
            "a / b",
            "a * u",
            "a + b * b",
            "a / b * a",
        ] {
            let Err(refused) = render(expression, &columns) else {
                continue;
            };
            let Some(hint) = &refused.refusals[0].hint else {
                continue;
            };
            let text = hint.split('`').nth(1).expect("an expression");
            let again = made(text, &columns);
            assert!(again.is_ok(), "{expression} {precision},{scale}: {text}");
            shown += 1;
        }
    }
    assert!(shown > 8, "{shown}");
    let columns = [("a", decimal(38, 18)), ("b", decimal(38, 18))];
    assert!(hint("a * b", &columns).is_some_and(|it| it.contains("CAST(")));
}

const WHOLE: Type = Type::Decimal {
    precision: 9,
    scale: 0,
};
const FRACTION: Type = Type::Decimal {
    precision: 9,
    scale: 2,
};
const INTEGERS: [Type; 4] = [Type::TinyInt, Type::SmallInt, Type::Int, Type::BigInt];
const OTHERS: [Type; 11] = [
    WHOLE,
    FRACTION,
    Type::Float,
    Type::Double,
    Type::Text,
    Type::Boolean,
    Type::Date,
    Type::Time,
    Type::Timestamp,
    Type::LocalTimestamp,
    Type::Other,
];

/// Whether there is a cast, where an integer is like any other whole number.
fn has_cast(target: &str, from: Type) -> bool {
    let is_whole = from == WHOLE || INTEGERS.contains(&from);
    let is_number = is_whole || from == FRACTION;
    match target {
        "VARCHAR" | "STRING" => is_whole || matches!(from, Type::Text | Type::Date),
        "INTEGER" | "INT" | "BIGINT" => is_whole,
        "DECIMAL(20, 3)" | "NUMERIC(20, 3)" => is_number,
        "FLOAT" | "DOUBLE" => is_number || matches!(from, Type::Float | Type::Double),
        "BOOLEAN" => from == Type::Boolean,
        "DATE" | "TIMESTAMP" | "TIMESTAMP_NTZ" => matches!(from, Type::Date | Type::Timestamp),
        _ => false,
    }
}

#[test]
fn only_known_pairs_have_a_cast() {
    for target in [
        "VARCHAR",
        "STRING",
        "INTEGER",
        "INT",
        "BIGINT",
        "DECIMAL(20, 3)",
        "NUMERIC(20, 3)",
        "FLOAT",
        "DOUBLE",
        "BOOLEAN",
        "DATE",
        "TIMESTAMP",
        "TIMESTAMP_NTZ",
        "TIME",
    ] {
        for from in INTEGERS.into_iter().chain(OTHERS) {
            for cast in ["CAST", "TRY_CAST"] {
                let expression = format!("{cast}(a AS {target})");
                match render(&expression, &[("a", from)]) {
                    Ok(it) => {
                        assert!(has_cast(target, from), "{expression} of {from:?}");
                        // `BIGINT` has 19 digits, and `DECIMAL(20, 3)` room for 17.
                        let can_fail = from == Type::BigInt && target.ends_with("(20, 3)");
                        let is_tried = can_fail && cast == "TRY_CAST";
                        assert_eq!(it.sql.contains("TRY_"), is_tried, "{}", it.sql);
                    }
                    Err(it) => {
                        assert!(!has_cast(target, from), "{expression} of {from:?}: {it}");
                        assert_eq!(it.refusals.len(), 1);
                        let is_time = target == "TIME";
                        let code = if is_time {
                            Code::NoEquivalent
                        } else {
                            Code::WrongType
                        };
                        assert_eq!(it.refusals[0].code, code);
                    }
                }
            }
        }
    }
}

#[test]
fn a_tried_cast_can_make_a_null() {
    let columns = [("a", decimal(9, 0))];
    let of = |expression| made(expression, &columns);
    let tried = "TRY_CAST(`A` AS DECIMAL(3, 0))";
    assert_eq!(of("TRY_CAST(a AS DECIMAL(3, 0))").as_deref(), Ok(tried));
    // It is no literal any more, and can be null.
    let tried = "TRY_CAST(CAST('1000' AS DECIMAL(4, 0)) AS DECIMAL(3, 0))";
    assert_eq!(
        of("a % TRY_CAST(1000 AS DECIMAL(3, 0))"),
        Ok(format!(
            "`A` % CAST(CASE WHEN {tried} IS NOT NULL THEN ABS({tried}) END AS DECIMAL(9, 0))"
        ))
    );
    // An added cast to less room would give an error, and not null.
    let wide = [("a", decimal(38, 0))];
    assert_eq!(
        made("TRY_CAST(a + a AS DOUBLE)", &wide),
        Err(Code::WrongType)
    );
    assert!(made("TRY_CAST(a AS DOUBLE)", &wide).is_ok());
    // Rounding can need such a cast too.
    let of = |expression, precision, scale| made(expression, &[("a", decimal(precision, scale))]);
    assert_eq!(
        of("TRY_CAST(a AS DECIMAL(5, 0))", 38, 1),
        Err(Code::WrongType)
    );
    assert!(of("TRY_CAST(a AS DECIMAL(5, 0))", 20, 1).is_ok());
    assert!(of("TRY_CAST(ROUND(a / 3, 2) AS DECIMAL(12, 2))", 12, 2).is_ok());
    let null = "TRY_CAST(CASE WHEN a + a > 0 THEN NULL END AS DOUBLE)";
    assert_eq!(made(null, &wide), Err(Code::WrongType));
}

#[test]
fn a_number_that_was_rounded_is_not_cast_to_floating_point() {
    let columns = [("a", decimal(12, 2)), ("s", Type::Double)];
    for expression in ["CAST(1 / 3000000000000 AS DOUBLE) > 0", "0.5 / 3 * s"] {
        assert_eq!(
            made(expression, &columns),
            Err(Code::TooInexact),
            "{expression}"
        );
    }
    assert!(made("CAST(a AS DOUBLE) / 3", &columns).is_ok());
    assert!(made("CAST(a / 4 AS DOUBLE)", &columns).is_ok());
}

#[test]
fn a_null_expression_keeps_its_sql_in_a_cast() {
    let null = "CASE WHEN a IS NULL THEN NULL END";
    let sql = "CASE WHEN `A` IS NULL THEN NULL END";
    for (expression, expected) in [
        (
            format!("CAST({null} AS DECIMAL(5, 2))"),
            format!("CAST({sql} AS DECIMAL(5, 2))"),
        ),
        (
            format!("CAST({null} AS DATE)"),
            format!("CAST({sql} AS DATE)"),
        ),
        (
            format!("'x' || {null}"),
            format!("'x' || CAST({sql} AS STRING)"),
        ),
        (
            format!("a + {null}"),
            format!("`A` + CAST({sql} AS DECIMAL(12, 2))"),
        ),
    ] {
        assert_eq!(made(&expression, &[("a", decimal(12, 2))]), Ok(expected));
    }
}

#[test]
fn a_rounded_zero_fits_everywhere() {
    for zero in ["0", "0.0", "-0"] {
        let rounded = format!("ROUND(CAST({zero} AS DECIMAL(38, 23)), 0)");
        let found = made(&format!("TRY_CAST({rounded} AS DECIMAL(16, 0))"), &[]);
        let sql = found.unwrap_or_else(|it| panic!("{zero}: {it:?}"));
        for mode in MODES {
            let Evaluation::Value(found) = evaluate(&sql, &Columns::new(), &[], mode) else {
                panic!("{sql}");
            };
            assert_eq!(found.number(), Some(read("0")), "{sql}");
        }
    }
    // There is no room for the steps, also for a number without digits.
    for expression in ["ROUND(0, -33)", "TRUNC(0, -34)"] {
        assert_eq!(made(expression, &[]), Err(Code::WrongType), "{expression}");
    }
    // A column with these digits can still run out of them.
    let of = "TRY_CAST(ROUND(a, 0) AS DECIMAL(16, 0))";
    assert_eq!(made(of, &[("a", decimal(38, 23))]), Err(Code::WrongType));
}

#[test]
fn a_hint_for_fewer_digits_can_be_followed() {
    let columns = [("a", decimal(38, 18)), ("note", Type::Text)];
    let of = |length: usize| {
        let text = "x".repeat(length);
        hint(
            &format!("CASE WHEN note = '{text}' THEN a END * a"),
            &columns,
        )
    };
    assert!(of(1).is_some_and(|it| made(&it, &columns).is_ok()));
    // The cast rounds, for which it repeats what it is of. That would be too long.
    assert_eq!(of(300_000), None);
    // Null folds the product, but the cast would still be written.
    let text = "x".repeat(300_000);
    let null = format!("CASE WHEN note = '{text}' THEN a END * CAST(NULL AS DECIMAL(20, 6))");
    assert_eq!(hint(&null, &columns), None);
}

#[test]
fn a_hint_leaves_room_for_the_guard() {
    let columns = [("a", decimal(38, 4)), ("note", Type::Text)];
    let mut shown = 0;
    // From where the hint is just short enough to where it is too long.
    for length in (1_047_900..1_048_500).step_by(20) {
        let text = "x".repeat(length);
        let expression = format!("CASE WHEN note = '{text}' THEN a END * a");
        if let Some(it) = hint(&expression, &columns) {
            assert!(made(&it, &columns).is_ok(), "{length}");
            shown += 1;
        }
    }
    assert!((1..30).contains(&shown), "{shown}");
}

#[test]
fn a_hint_is_not_nested_too_deeply() {
    let columns = [("a", decimal(38, 4))];
    for depth in 120..128 {
        let (open, close) = ("(".repeat(depth), ")".repeat(depth));
        let shown = hint(&format!("a * ABS({open}a{close})"), &columns);
        let shown = shown.unwrap_or_else(|| panic!("{depth}"));
        assert!(
            semaform_expr::parse_text(&shown).is_ok(),
            "{depth}: {shown}"
        );
    }
}

#[test]
fn a_text_with_a_backtick_is_no_name() {
    let constant = "CASE WHEN '`' = '`' THEN 123456789012345.1234 END";
    let shown = hint(&format!("a * {constant}"), &[("a", decimal(38, 4))]);
    let shown = shown.unwrap_or_default();
    assert!(!shown.contains("CAST(CASE"), "{shown}");
}

#[test]
fn no_hint_loses_an_aggregate() {
    let of = |expression: &str| {
        let setting = Setting::new("model_metric", expression).expect("valid");
        let refused = setting.render_databricks_with("PRICE", decimal(38, 18));
        refused.expect_err(expression).refusals[0].hint.clone()
    };
    let hint = of("MAX(orders.price) * MAX(orders.price)").expect("a hint");
    assert!(hint.starts_with("use fewer digits"), "{hint}");
    assert_eq!(of("MAX(orders.price) * CAST(NULL AS DECIMAL(20, 6))"), None);
}
