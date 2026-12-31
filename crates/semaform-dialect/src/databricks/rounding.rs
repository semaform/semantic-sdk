//! Rounding of exact numbers and of floating point.
//!
//! No page says what type `ROUND` gives a `DECIMAL`, or what it does at a half. So this uses
//! `FLOOR`, whose page does, and multiplies where Databricks keeps every digit.

use semaform_expr::ArithmeticOp;

use super::arithmetic::{Calculated, calculate, signed};
use super::number::{self, MAX_SCALE};
use super::quotient::round_quotient;
use super::types::Type;
use super::value::{Literal, Value, guarded};
use crate::shared::dialect::Kind;
use crate::shared::error::Error;
use crate::shared::exact::{Digits, MAX_DIGITS, Number, ROOM};
use crate::shared::problems::{Problem, Side};

/// How to round.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Rounding {
    HalfAway,
    Truncate,
    Floor,
    Ceiling,
}

/// Rounds to `digits` after the point, or before it if they are negative.
pub(super) fn round(value: Value, digits: i8, how: Rounding) -> Calculated {
    let Some(given) = value.value_type.digits() else {
        return match value.value_type {
            Type::Null => Ok(value),
            it if it.is_floating() && how == Rounding::HalfAway => {
                let value = value.into_double();
                let sql = format!("ROUND({}, {digits})", value.sql);
                Ok(guarded(sql, Type::Double, &[&value]))
            }
            it if it.is_floating() => Err(Problem::Unknown),
            _ => Err(Problem::WrongType(Side::Left)),
        };
    };
    if let Error::AtMost(_) = value.error {
        return match value.quotient.clone() {
            Some(quotient) => round_quotient(&value, given, &quotient, digits, how),
            None => Err(Problem::Inexact(Side::Left)),
        };
    }
    if digits >= i8::try_from(given.after).unwrap_or(i8::MAX) {
        return Ok(value);
    }
    let name = match how {
        Rounding::Floor => "FLOOR",
        Rounding::Ceiling => "CEIL",
        Rounding::HalfAway | Rounding::Truncate => return in_steps(value, given, digits, how),
    };
    if digits != 0 {
        return Err(Problem::Unknown);
    }
    let result = whole(given).ok_or(Problem::TooWide)?;
    let value = value.into_decimal();
    Ok(Value {
        literal: value.known_null(),
        ..guarded(
            format!("{name}({})", value.sql),
            Type::decimal(result),
            &[&value],
        )
    })
}

/// What `FLOOR` and `CEIL` give.
fn whole(given: Digits) -> Option<Digits> {
    number::digits_of(given.before.saturating_add(1), 0)
}

fn power(exponent: i8) -> Result<Value, Problem> {
    let number = Number::power_of_ten(exponent, MAX_SCALE).ok_or(Problem::TooWide)?;
    Ok(Value::number(number, false))
}

fn half() -> Result<Value, Problem> {
    let half = Number::parse("0.5", MAX_SCALE).ok_or(Problem::Unknown)?;
    Ok(Value::number(half, false))
}

/// Rounds a number and the same without its sign, since `FLOOR` goes down and not to zero.
fn in_steps(value: Value, given: Digits, digits: i8, how: Rounding) -> Calculated {
    let is_half = how == Rounding::HalfAway;
    // The least number of digits before the point that has to work, and all of a literal. Zero
    // has none.
    let least = match value.number_literal() {
        Some((number, _)) if number.is_zero() => 0,
        Some((number, _)) => number.digits().before,
        None => given.before.min(ROOM),
    };
    let room = (least..=given.before)
        .rev()
        .find(|before| {
            let given = Digits {
                before: *before,
                ..given
            };
            // A number without any digits has no type.
            number::digits_of(given.before, given.after).is_some()
                && keeps_every_digit(given, digits, is_half).is_some()
        })
        .ok_or(Problem::TooWide)?;
    let given = Digits {
        before: room,
        ..given
    };
    // A literal is written with these digits, which it fits, and is then a number like others.
    let value = value.with_digits(given);
    let value = Value {
        literal: value.known_null(),
        ..value
    };
    let steps = |value: Value| -> Calculated {
        let mut made = value;
        if digits != 0 {
            made = calculate(ArithmeticOp::Multiply, made, power(digits)?)?;
        }
        if is_half {
            made = calculate(ArithmeticOp::Add, made, half()?)?;
        }
        let result = made.value_type.digits().and_then(whole);
        let result = result.ok_or(Problem::TooWide)?;
        let sql = format!("FLOOR({})", made.sql);
        made = Value::of(sql, Type::decimal(result), &[&made]);
        if digits != 0 {
            made = calculate(
                ArithmeticOp::Multiply,
                made,
                power(digits.saturating_neg())?,
            )?;
        }
        Ok(made)
    };
    let zero = Value::number(Number::whole(0), false).with_digits(given);
    let below = steps(signed(value.clone(), true))?;
    let above = steps(value.clone())?;
    let sql = format!(
        "CASE WHEN {value} < {zero} THEN -{} WHEN {value} >= {zero} THEN {} END",
        below.operand(),
        above.sql,
        value = value.operand(),
        zero = zero.sql,
    );
    let least = if digits < 0 { digits.unsigned_abs() } else { 0 };
    let before = if is_half {
        // 99.9 can become 100.
        given.before.max(least).saturating_add(1)
    } else {
        given.before.max(1)
    };
    let after = u8::try_from(digits).unwrap_or(0);
    let result = number::digits_of(before, after).ok_or(Problem::TooWide)?;
    let null = value.is_null().then_some(Literal::Null);
    Ok(Value {
        is_type_certain: false,
        literal: null,
        ..Value::of(sql, Type::decimal(result), &[&value])
    })
}

/// `Some` if no step on a number with these digits is rounded or needs a cast.
fn keeps_every_digit(given: Digits, digits: i8, is_half: bool) -> Option<()> {
    let times = |left: Digits, exponent| {
        let right = Number::power_of_ten(exponent, MAX_SCALE)?.digits();
        let plan = number::product(left, right, (false, true)).ok()?;
        (plan.left == left && !plan.is_rounded).then_some(plan.result)
    };
    let mut made = given;
    if digits != 0 {
        made = times(made, digits)?;
    }
    if is_half {
        let half = Number::parse("0.5", MAX_SCALE)?.digits();
        let plan = number::sum(made, half).ok()?;
        made = (plan.left == made).then_some(plan.result)?;
    }
    made = whole(made)?;
    if digits != 0 {
        made = times(made, digits.saturating_neg())?;
    }
    (made.precision() <= MAX_DIGITS).then_some(())
}
