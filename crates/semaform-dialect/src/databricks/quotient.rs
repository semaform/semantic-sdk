//! Rounding of a quotient, which starts from its numerator and denominator.
//!
//! The quotient is rounded already. Rounding it again could go the wrong way at a halfway
//! point, so this calculates in whole numbers instead.

use semaform_expr::ArithmeticOp;

use super::Databricks;
use super::arithmetic::{Calculated, calculate, signed, with_plan};
use super::number::{self, MAX_SCALE};
use super::rounding::Rounding;
use super::types::Type;
use super::value::{Value, cast};
use crate::shared::dialect::Kind;
use crate::shared::error::Error;
use crate::shared::exact::{Digits, MAX_DIGITS, Number, ROOM};
use crate::shared::problems::{Problem, Side};
use crate::shared::value;

pub(crate) type Quotient = value::Quotient<Databricks>;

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

pub(super) fn round_quotient(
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
    let (numerator, denominator) = (own(numerator, n), own(denominator, d));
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
    let (needed_n, needed_d) = (needed(&numerator, n), needed(&denominator, d));
    // The divisor is positive, and the numerator has its sign.
    let (numerator, denominator, divisor) = positive(numerator, denominator);
    let (numerator, denominator) = (&numerator, &denominator);
    let more = u8::from(how != Rounding::Truncate);
    let of_quotient = needed_n.saturating_add(d.after).min(given.before);
    let of_whole = of_quotient
        .saturating_add(up)
        .saturating_sub(down)
        .saturating_add(more);
    // What the last multiplication leaves, whose other operand is a literal.
    let for_whole = match down {
        0 => MAX_DIGITS.saturating_sub(1).saturating_sub(up),
        _ => MAX_DIGITS.saturating_sub(2).saturating_sub(down),
    };
    let up = scale.saturating_add(up);
    let down = scale.saturating_add(down);
    let of_a = needed_n
        .saturating_add(up)
        .saturating_add(u8::from(is_half));
    let of_b = needed_d.saturating_add(down);
    // `a` is divided with six digits after the point. Half of `b` is only added to round to the
    // nearest, and both of that have room for 37.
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

    let zero = |it: &Value| {
        let digits = it.value_type.digits().unwrap_or_default();
        Value::number(Number::whole(0), false)
            .with_digits(digits)
            .sql
    };
    let (a, b) = if is_half {
        // Half a unit more, away from zero, for `a / (2 * b)`.
        let b = b.into_decimal();
        let sql = format!(
            "CASE WHEN {} < {} THEN {} ELSE {} END",
            a.operand(),
            zero(&a),
            signed(b.clone(), true).sql,
            b.sql
        );
        let half = Value {
            is_type_certain: false,
            ..Value::of(sql, b.value_type, &[&a, &b])
        };
        let two = Value::number(Number::whole(2), false);
        (calculate(Add, a, half)?, calculate(Multiply, b, two)?)
    } else {
        (a, b)
    };
    let (Some(l), Some(r)) = (a.room(), b.room()) else {
        return Err(Problem::Unknown);
    };
    let rest = with_plan(Remainder, a.clone(), b.clone(), number::remainder(l, r)?)?;
    let mut whole = divide_evenly(calculate(Subtract, a, rest.clone())?, b)?;

    // The whole part goes towards zero. It is one off if something is left on the other side.
    let step = match how {
        Rounding::Floor => Some(('<', Subtract)),
        Rounding::Ceiling => Some(('>', Add)),
        Rounding::HalfAway | Rounding::Truncate => None,
    };
    if let Some((sign, op)) = step {
        let one = Number::whole(1);
        let sql = format!(
            "CASE WHEN {} {sign} {} THEN {} ELSE {} END",
            rest.operand(),
            zero(&rest),
            Value::number(one, false).sql,
            Value::number(Number::whole(0), false).sql
        );
        let step = Value {
            is_type_certain: false,
            ..Value::of(sql, Type::decimal(one.digits()), &[&rest])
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

    // The quotient fails for a zero divisor, and has to do that here too.
    let Some(divisor) = divisor else {
        return Ok(rounded);
    };
    let zero = zero(&divisor);
    let otherwise = Value {
        error: Error::None,
        quotient: None,
        ..value.clone().with_enough_digits(result)
    };
    let sql = format!(
        "CASE WHEN {} <> {} THEN {} ELSE {} END",
        divisor.operand(),
        zero,
        rounded.sql,
        otherwise.sql
    );
    Ok(Value {
        is_type_certain: false,
        is_never_null: value.is_never_null,
        ..Value::of(sql, Type::decimal(result), &[&rounded, &otherwise])
    })
}

/// The same quotient with a divisor that is not below zero, and the divisor as it was if it can
/// be zero.
fn positive(numerator: Value, denominator: Value) -> (Value, Value, Option<Value>) {
    if let Some((number, is_negative)) = denominator.number_literal() {
        let digits = denominator.value_type.digits().unwrap_or_default();
        let positive = Value::number(number, false).with_digits(digits);
        let numerator = if is_negative {
            signed(numerator, true)
        } else {
            numerator
        };
        return (numerator, positive, number.is_zero().then_some(denominator));
    }
    let divisor = denominator.into_decimal();
    let numerator = numerator.into_decimal();
    let digits = divisor.value_type.digits().unwrap_or_default();
    let sql = format!(
        "CASE WHEN {} < {} THEN {} ELSE {} END",
        divisor.operand(),
        Value::number(Number::whole(0), false)
            .with_digits(digits)
            .sql,
        signed(numerator.clone(), true).sql,
        numerator.sql
    );
    let moved = Value {
        is_type_certain: false,
        ..Value::of(sql, numerator.value_type, &[&numerator, &divisor])
    };
    let positive = Value::of(
        format!("ABS({})", divisor.sql),
        divisor.value_type,
        &[&divisor],
    );
    (moved, positive, Some(divisor))
}

/// `a / b` where `b` divides `a`, and is not below zero.
pub(super) fn divide_evenly(a: Value, b: Value) -> Calculated {
    let digits = a.value_type.digits().ok_or(Problem::Unknown)?;
    // Databricks keeps at least six digits after the point.
    let digits = Digits {
        before: digits.before.min(MAX_DIGITS.saturating_sub(6)),
        after: 0,
    };
    let (a, b) = (a.with_digits(digits), b.into_decimal());
    let sql = cast(&format!("{} / {}", a.operand(), b.operand()), digits);
    Ok(Value::of(sql, Type::decimal(digits), &[&a, &b]))
}
