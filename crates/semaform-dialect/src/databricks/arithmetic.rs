//! Arithmetic on parts that are written already.
//!
//! Nothing here reports a problem to the author. So other rules can build SQL with it, and
//! try whether another way to write an expression would work.

use semaform_expr::ArithmeticOp;

use super::cast::null;
use super::number::{self, Plan};
use super::quotient::Quotient;
use super::types::Type;
use super::value::{Literal, Value, cast, guarded};
use crate::shared::dialect::Kind;
use crate::shared::error::{Bound, Error};
use crate::shared::exact::{Digits, Number, Size, TooWide};
use crate::shared::problems::{DOUBLE_DIGITS, Problem, Side};

pub(super) type Calculated = Result<Value, Problem>;

/// Writes `left op right`.
pub(super) fn calculate(op: ArithmeticOp, left: Value, right: Value) -> Calculated {
    let is_null = |it: &Value| it.value_type == Type::Null;
    for (value, side) in [(&left, Side::Left), (&right, Side::Right)] {
        if !is_null(value) && !value.value_type.is_number() {
            return Err(Problem::WrongType(side));
        }
        if op == ArithmeticOp::Remainder {
            if value.value_type.is_floating() {
                return Err(Problem::WrongType(side));
            }
            if value.error != Error::None {
                return Err(Problem::Inexact(side));
            }
        }
    }
    let has_null = left.is_null() || right.is_null();
    let (left, right) = match (is_null(&left), is_null(&right)) {
        (true, true) => return Ok(left.instead_of(&[right])),
        (true, false) => (null_like(&left, &right), right),
        (false, true) => {
            let null = null_like(&right, &left);
            (left, null)
        }
        (false, false) => (left, right),
    };
    if left.value_type.is_floating() || right.value_type.is_floating() {
        return in_floating_point(op, left, right);
    }
    if !has_null {
        return exactly(op, left, right);
    }
    // An operand could be cast to less, which can fail although the result is null.
    let safe = |it: &Value| Value {
        can_overflow: false,
        ..it.clone()
    };
    let tried = exactly(op, safe(&left), safe(&right))?;
    if tried.can_overflow {
        return Ok(null(tried.value_type).instead_of(&[left, right]));
    }
    Ok(Value {
        literal: Some(Literal::Null),
        ..exactly(op, left, right)?
    })
}

/// Writes a sign before a number or null.
pub(super) fn signed(value: Value, is_minus: bool) -> Value {
    if let Some((number, is_negative)) = value.number_literal() {
        let is_negative = (is_negative != is_minus) && !number.is_zero();
        let signed = Value {
            has_point: value.has_point,
            ..Value::number(number, is_negative)
        };
        return match value.value_type.digits() {
            Some(digits) => signed.with_digits(digits),
            None => signed,
        };
    }
    if value.is_null() {
        return value;
    }
    // The lowest `INT` has no positive one, but a `DECIMAL` has.
    let value = value.into_decimal();
    let sign = if is_minus { '-' } else { '+' };
    let sql = format!("{sign}{}", value.operand());
    Value {
        is_operator: true,
        quotient: value.quotient.as_deref().map(|it| {
            Box::new(Quotient {
                numerator: signed(it.numerator.clone(), is_minus),
                denominator: it.denominator.clone(),
            })
        }),
        ..Value::of(sql, value.value_type, &[&value])
    }
}

/// Null with the type of another number.
fn null_like(null: &Value, other: &Value) -> Value {
    match other.value_type.digits() {
        Some(digits) => null.typed_null(cast(&null.sql, digits), Type::decimal(digits)),
        None => null.typed_null(format!("CAST({} AS DOUBLE)", null.sql), Type::Double),
    }
}

/// As a `DOUBLE`, if that keeps all digits. A number that was rounded has the wrong ones: a
/// small quotient can even be 0.
pub(super) fn double(value: Value, side: Side) -> Calculated {
    if value.can_be_lost() {
        return Err(Problem::Inexact(side));
    }
    match value.value_type.digits() {
        Some(digits) if digits.precision() > DOUBLE_DIGITS => Err(Problem::TooPrecise(side)),
        _ => Ok(value.into_double()),
    }
}

fn in_floating_point(op: ArithmeticOp, left: Value, right: Value) -> Calculated {
    let left = double(left, Side::Left)?;
    let right = double(right, Side::Right)?;
    let sql = written(op, &left, &right)?;
    Ok(Value {
        is_operator: true,
        ..Value::of(sql, Type::Double, &[&left, &right])
    })
}

fn written(op: ArithmeticOp, left: &Value, right: &Value) -> Result<String, Problem> {
    let op = match op {
        ArithmeticOp::Add => '+',
        ArithmeticOp::Subtract => '-',
        ArithmeticOp::Multiply => '*',
        ArithmeticOp::Divide => '/',
        ArithmeticOp::Remainder => '%',
        _ => return Err(Problem::Unknown),
    };
    Ok(format!("{} {op} {}", left.operand(), right.operand()))
}

/// The same number without its sign, whose type is certain only if it is never null.
pub(super) fn absolute(value: Value) -> Value {
    if let (Some((number, _)), Some(digits)) = (value.number_literal(), value.value_type.digits()) {
        return Value {
            has_point: value.has_point,
            ..Value::number(number, false).with_digits(digits)
        };
    }
    if value.is_null() {
        return value;
    }
    let value = value.into_decimal();
    let sql = format!("ABS({})", value.sql);
    Value {
        is_type_certain: value.is_never_null,
        ..guarded(sql, value.value_type, &[&value])
    }
}

/// Zero has a place in a type without a digit before the point.
fn is_zero(value: &Value) -> bool {
    value.number_literal().is_some_and(|it| it.0.is_zero())
}

fn of_both(op: ArithmeticOp, left: Digits, right: Digits) -> Result<Plan, TooWide> {
    match op {
        ArithmeticOp::Remainder => number::remainder(left, right),
        _ => number::sum(left, right),
    }
}

fn exactly(op: ArithmeticOp, left: Value, right: Value) -> Calculated {
    let right = match op {
        // The pages show only the sign of the result for a negative dividend.
        ArithmeticOp::Remainder => absolute(right),
        _ => right,
    };
    let (Some(l), Some(r)) = (left.room(), right.room()) else {
        return Err(Problem::Unknown);
    };
    let plan = match op {
        ArithmeticOp::Add | ArithmeticOp::Subtract | ArithmeticOp::Remainder
            if is_zero(&left) && r.before == 0 =>
        {
            of_both(op, r, r)?
        }
        ArithmeticOp::Add | ArithmeticOp::Subtract if is_zero(&right) && l.before == 0 => {
            of_both(op, l, l)?
        }
        ArithmeticOp::Add | ArithmeticOp::Subtract | ArithmeticOp::Remainder => of_both(op, l, r)?,
        ArithmeticOp::Multiply => number::product(
            l,
            r,
            (
                left.number_literal().is_some(),
                right.number_literal().is_some(),
            ),
        )?,
        ArithmeticOp::Divide => number::quotient(l, r)?,
        _ => return Err(Problem::Unknown),
    };
    let even = match (op, right.number_literal()) {
        (ArithmeticOp::Divide, Some((divisor, _))) => divisor.scale_after_dividing(l.after),
        _ => None,
    };
    let rounds = plan.is_rounded && even.is_none();
    let error = error(op, &left, &right, plan, rounds)?;
    let quotient = match error {
        Error::AtMost(_) => Quotient::after(op, &left, &right),
        _ => None,
    };
    // An even quotient needs only its own digits.
    let short = even
        .filter(|_| left.error == Error::None)
        .and_then(|after| number::digits_of(plan.result.before, after));
    let plan = Plan {
        result: short.unwrap_or(plan.result),
        ..plan
    };
    let value = with_plan(op, left, right, plan)?;
    Ok(Value {
        error,
        is_rounded: value.is_rounded || rounds,
        quotient,
        ..value
    })
}

/// Writes an operation with the casts of its plan.
pub(super) fn with_plan(op: ArithmeticOp, left: Value, right: Value, plan: Plan) -> Calculated {
    let (left, right) = (left.within(plan.left)?, right.within(plan.right)?);
    let sql = written(op, &left, &right)?;
    let sql = if plan.is_rounded {
        cast(&sql, plan.result)
    } else {
        sql
    };
    Ok(Value {
        is_operator: !plan.is_rounded,
        ..Value::of(sql, Type::decimal(plan.result), &[&left, &right])
    })
}

fn error(
    op: ArithmeticOp,
    left: &Value,
    right: &Value,
    plan: Plan,
    rounds: bool,
) -> Result<Error, Problem> {
    if op == ArithmeticOp::Divide && right.can_be_lost() {
        return Err(Problem::Inexact(Side::Right));
    }
    let worst = left.error.max(right.error);
    if worst > Error::Floating {
        return Ok(worst);
    }
    let bound = |it: &Value| match it.error {
        Error::None => Ok(None),
        Error::AtMost(bound) => Ok(Some(bound)),
        // An exact type never holds one that was calculated in floating point.
        Error::Floating | Error::Estimate => Err(Problem::Unknown),
    };
    let (l, r) = (bound(left)?, bound(right)?);
    // The size of null does not matter.
    let size = |it: &Value| it.size().unwrap_or(Size::Exactly(Number::whole(1)));
    let grown: [Option<Option<Bound>>; 2] = match (op, l, r) {
        (ArithmeticOp::Multiply, Some(_), Some(_)) => return Err(Problem::Inexact(Side::Right)),
        (ArithmeticOp::Multiply, l, r) => [
            l.map(|it| it.times(size(right))),
            r.map(|it| it.times(size(left))),
        ],
        (ArithmeticOp::Divide, l, _) => [l.map(|it| it.over(size(right))), None],
        _ => [l.map(Some), r.map(Some)],
    };
    let own = rounds.then(|| number::bound_of_rounding(plan.result.after));
    let mut total: Option<Bound> = None;
    for part in grown.into_iter().chain([own]).flatten() {
        let part = part.ok_or(Problem::TooInexact)?;
        total = Some(match total {
            Some(total) => total.plus(part).ok_or(Problem::TooInexact)?,
            None => part,
        });
    }
    Ok(total.map_or(Error::None, Error::at_most))
}
