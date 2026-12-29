//! Rounding, which for a quotient starts from its numerator and denominator.
//!
//! Snowflake's quotient is rounded already. Rounding it again could go the wrong way at a
//! halfway point, so this calculates in whole numbers instead.

use semaform_expr::ArithmeticOp;

use super::arithmetic::{Calculated, Problem, Side, calculate, divide_evenly};
use super::number::{self, MAX_SCALE};
use super::types::Type;
use super::value::Value;
use crate::shared::error::Error;
use crate::shared::exact::{Digits, MAX_DIGITS, Number, ROOM};

/// What an inexact value is the exact quotient of. Both are exact.
#[derive(Clone, Debug)]
pub(crate) struct Quotient {
    pub(crate) numerator: Value,
    pub(crate) denominator: Value,
}

/// How to round.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Rounding {
    HalfAway,
    Truncate,
    Floor,
    Ceiling,
}

impl Rounding {
    fn name(self) -> &'static str {
        match self {
            Self::HalfAway => "ROUND",
            Self::Truncate => "TRUNC",
            Self::Floor => "FLOOR",
            Self::Ceiling => "CEIL",
        }
    }
}

impl Quotient {
    /// What `left op right` is the quotient of, if that is known and both parts stay exact.
    pub(super) fn after(op: ArithmeticOp, left: &Value, right: &Value) -> Option<Box<Self>> {
        use ArithmeticOp::{Add, Divide, Multiply, Subtract};
        let exact = |op, left: &Value, right: &Value| {
            let made = calculate(op, left.clone(), right.clone()).ok()?;
            (made.error == Error::None).then_some(made)
        };
        let is_exact = |it: &Value| it.error == Error::None;
        let (numerator, denominator) = match (&left.quotient, &right.quotient) {
            (None, None) if op == Divide && is_exact(left) && is_exact(right) => {
                (left.clone(), right.clone())
            }
            (Some(it), None) if is_exact(right) => {
                let (n, d) = (&it.numerator, &it.denominator);
                match op {
                    Multiply => (exact(op, n, right)?, d.clone()),
                    Divide => (n.clone(), exact(Multiply, d, right)?),
                    Add | Subtract => (exact(op, n, &exact(Multiply, right, d)?)?, d.clone()),
                    _ => return None,
                }
            }
            (None, Some(it)) if is_exact(left) => {
                let (n, d) = (&it.numerator, &it.denominator);
                match op {
                    Multiply => (exact(op, left, n)?, d.clone()),
                    Add | Subtract => (exact(op, &exact(Multiply, left, d)?, n)?, d.clone()),
                    _ => return None,
                }
            }
            _ => return None,
        };
        Some(Box::new(Self {
            numerator,
            denominator,
        }))
    }
}

/// Rounds to `digits` after the point, or before it if they are negative.
pub(super) fn round(value: Value, digits: i8, how: Rounding) -> Calculated {
    let function = |value: &Value| format!("{}({}, {digits})", how.name(), value.sql);
    let Some(given) = value.value_type.digits() else {
        return match value.value_type {
            Type::Null => Ok(value),
            Type::Float => Ok(Value::of(function(&value), Type::Float, &[&value])),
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
    let (operand, result) = match how {
        Rounding::Truncate => (given, number::truncated(given, digits)),
        _ => number::rounded(given, digits)?,
    };
    // An operand that has the room already needs no cast, whatever its exact type is.
    let value = if operand == given {
        value
    } else {
        value.within(operand)?
    };
    Ok(Value {
        is_type_certain: false,
        literal: value.known_null(),
        ..Value::of(function(&value), Type::number(result), &[&value])
    })
}

/// The digits of a quotient that is rounded, and whether they have room for all of them.
fn digits_of_rounded(given: Digits, digits: i8, how: Rounding) -> Result<(Digits, bool), Problem> {
    let after = u8::try_from(digits).unwrap_or(0);
    let least = if digits < 0 { digits.unsigned_abs() } else { 0 };
    // 99.9 can become 100.
    let more = u8::from(how != Rounding::Truncate);
    let before = given.before.max(least).saturating_add(more).max(1);
    let room = MAX_DIGITS.saturating_sub(after);
    if before > room && room < ROOM {
        return Err(Problem::TooWide);
    }
    let result = number::digits_of(before.min(room), after).ok_or(Problem::TooWide)?;
    Ok((result, before <= room))
}

/// `value * 10^exponent * factor`, which is known to be a whole number.
fn scaled(value: &Value, exponent: u8, factor: u8) -> Calculated {
    let power = i8::try_from(exponent)
        .ok()
        .and_then(|it| Number::parse(&format!("{factor}e{it}"), MAX_SCALE))
        .ok_or(Problem::TooWide)?;
    if exponent == 0 && factor == 1 {
        return Ok(value.clone());
    }
    let product = calculate(
        ArithmeticOp::Multiply,
        value.clone(),
        Value::number(power, false),
    )?;
    let before = product.value_type.digits().map_or(0, |it| it.before);
    let whole = number::digits_of(before.max(1), 0).ok_or(Problem::TooWide)?;
    Ok(product.with_enough_digits(whole))
}

/// `SIGN`, `-1`, `0` or `1`.
fn sign(value: &Value) -> Calculated {
    let one = Number::whole(1).digits();
    let made = Value::of(format!("SIGN({})", value.sql), Type::number(one), &[value]);
    // The documentation gives no type.
    Ok(Value {
        is_type_certain: false,
        ..made
    }
    .with_digits(one))
}

fn round_quotient(
    value: &Value,
    given: Digits,
    quotient: &Quotient,
    digits: i8,
    how: Rounding,
) -> Calculated {
    use ArithmeticOp::{Add, Multiply, Remainder, Subtract};
    let Quotient {
        numerator,
        denominator,
    } = quotient;
    let (Some(n), Some(d)) = (numerator.room(), denominator.room()) else {
        // Null, divided by something.
        return Err(Problem::Unknown);
    };
    // A literal needs only its own digits, whatever type the author gave it.
    let own = |it: &Value, digits| match it.number_literal() {
        Some(_) => it.clone().with_digits(digits),
        None => it.clone(),
    };
    let (numerator, denominator) = (&own(numerator, n), &own(denominator, d));
    let (result, has_room) = digits_of_rounded(given, digits, how)?;

    // Whole numbers with the quotient `a / b`, whose whole part is the result in units of
    // the last digit that stays.
    let scale = n.after.max(d.after);
    let (up, down) = match u8::try_from(digits) {
        Ok(up) => (up, 0),
        Err(_) => (0, digits.unsigned_abs()),
    };
    let is_half = how == Rounding::HalfAway;
    // The digits before the point that have to work: at least 15, if there are so many. A
    // literal always has all of its digits.
    let needed = |it: &Value, digits: Digits| match it.number_literal() {
        Some(_) => digits.before,
        None => digits.before.min(ROOM),
    };
    let more = u8::from(how != Rounding::Truncate);
    let of_quotient = needed(numerator, n)
        .saturating_add(d.after)
        .min(given.before);
    let of_whole = of_quotient
        .saturating_add(up)
        .saturating_sub(down)
        .saturating_add(more);
    // What the last multiplication leaves, whose other operand is a literal.
    let for_whole = match down {
        0 => MAX_DIGITS.saturating_sub(up),
        _ => MAX_DIGITS.saturating_sub(down).saturating_sub(1),
    };
    let up = scale.saturating_add(up);
    let down = scale.saturating_add(down);
    let of_a = needed(numerator, n)
        .saturating_add(up)
        .saturating_add(u8::from(is_half));
    let of_b = needed(denominator, d).saturating_add(down);
    // `a` is divided with six digits after the point. Half of `b` is only added to round to the
    // nearest, and that sum has one digit more and room for 37.
    let for_b = if is_half {
        MAX_DIGITS.saturating_sub(2)
    } else {
        MAX_DIGITS
    };
    if of_a > MAX_DIGITS.saturating_sub(6)
        || of_b > for_b
        || of_whole > for_whole
        || of_quotient.saturating_add(more) > result.before
    {
        return Err(Problem::TooWide);
    }
    let a = scaled(numerator, up, if is_half { 2 } else { 1 })?;
    let b = scaled(denominator, down, 1)?;

    let (a, b) = if is_half {
        // Half a unit more, away from zero, for `a / (2 * b)`.
        let size = Value {
            is_type_certain: false,
            ..Value::of(format!("ABS({})", b.sql), b.value_type, &[&b])
        };
        let half = calculate(Multiply, sign(&a)?, size)?;
        let two = Value::number(Number::whole(2), false);
        (calculate(Add, a, half)?, calculate(Multiply, b, two)?)
    } else {
        (a, b)
    };
    let rest = calculate(Remainder, a.clone(), b.clone())?;
    let mut whole = divide_evenly(calculate(Subtract, a, rest.clone())?, b.clone())?;

    // The whole part goes towards zero. It is one off if something is left on the other side.
    let (op, minus) = match how {
        Rounding::Floor => (Some(Subtract), true),
        Rounding::Ceiling => (Some(Add), false),
        Rounding::HalfAway | Rounding::Truncate => (None, false),
    };
    if let Some(op) = op {
        let (left, right) = (sign(&rest)?, sign(&b)?);
        let right = if minus {
            format!("(-{})", right.operand())
        } else {
            right.operand()
        };
        let (one, zero) = (Number::whole(1), Number::whole(0));
        let sql = format!(
            "CASE WHEN {} = {right} THEN {} ELSE {} END",
            left.operand(),
            Value::number(one, false).sql,
            Value::number(zero, false).sql
        );
        let step = Value {
            is_type_certain: false,
            ..Value::of(sql, Type::number(one.digits()), &[&left, &b])
        };
        whole = calculate(op, whole, step)?;
    }
    if digits != 0 {
        let unit =
            Number::power_of_ten(digits.saturating_neg(), MAX_SCALE).ok_or(Problem::TooWide)?;
        whole = calculate(Multiply, whole, Value::number(unit, false))?;
    }
    if whole.error != Error::None {
        return Err(Problem::Inexact(Side::Left));
    }
    let can_overflow = whole.can_overflow || !has_room;
    let rounded = Value {
        can_overflow,
        ..whole.with_digits(result)
    };

    if let Some((divisor, _)) = denominator.number_literal()
        && !divisor.is_zero()
    {
        return Ok(rounded);
    }
    // Snowflake does not say what `MOD` gives for a zero divisor. The quotient fails.
    let zero = Value::number(Number::whole(0), false).with_digits(d);
    let divisor = denominator.clone().with_digits(d);
    let otherwise = Value {
        error: Error::None,
        quotient: None,
        ..value.clone().with_digits(result)
    };
    let sql = format!(
        "CASE WHEN {} <> {} THEN {} ELSE {} END",
        divisor.operand(),
        zero.sql,
        rounded.sql,
        otherwise.sql
    );
    Ok(Value {
        is_type_certain: false,
        is_never_null: value.is_never_null,
        ..Value::of(sql, Type::number(result), &[&rounded, &otherwise])
    })
}
