//! Arithmetic on parts that are written already.
//!
//! Nothing here reports a problem to the author. So other rules can build SQL with it, and
//! try whether another way to write an expression would work.

use semaform_expr::ArithmeticOp;

use super::number::{self, Bound, Digits, Error, Number, Plan, Size};
use super::types::Type;
use super::value::{Value, cast};

/// How many digits a floating-point number keeps.
pub(super) const DOUBLE_DIGITS: u8 = 15;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Side {
    Left,
    Right,
}

/// Why something cannot be calculated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Problem {
    /// This operand is no number, or has the wrong kind.
    WrongType(Side),
    /// This operand has more digits than floating point keeps.
    TooPrecise(Side),
    /// This operand has to be exact.
    Inexact(Side),
    /// The result would be too far from the exact one.
    TooInexact,
    /// There is no type with enough digits.
    TooWide,
    /// It is not known how to write this.
    Unknown,
}

impl From<number::TooWide> for Problem {
    fn from(_: number::TooWide) -> Self {
        Self::TooWide
    }
}

pub(super) type Calculated = Result<Value, Problem>;

/// Writes `left op right`.
pub(super) fn calculate(op: ArithmeticOp, left: Value, right: Value) -> Calculated {
    let is_null = |it: &Value| it.value_type == Type::Null;
    for (value, side) in [(&left, Side::Left), (&right, Side::Right)] {
        if !is_null(value) && !value.value_type.is_number() {
            return Err(Problem::WrongType(side));
        }
        if op == ArithmeticOp::Remainder {
            if value.value_type == Type::Float {
                return Err(Problem::WrongType(side));
            }
            if value.error != Error::None {
                return Err(Problem::Inexact(side));
            }
        }
    }
    let (left, right) = match (is_null(&left), is_null(&right)) {
        (true, true) => return Ok(left),
        (true, false) => (null_like(&right), right),
        (false, true) => {
            let null = null_like(&left);
            (left, null)
        }
        (false, false) => (left, right),
    };
    if left.value_type == Type::Float || right.value_type == Type::Float {
        in_floating_point(op, left, right)
    } else {
        exactly(op, left, right)
    }
}

/// Null with the type of another number.
fn null_like(other: &Value) -> Value {
    match other.value_type.digits() {
        Some(digits) => Value::new(cast("NULL", digits), other.value_type),
        None => Value::new("CAST(NULL AS DOUBLE)", Type::Float),
    }
}

/// As a floating-point number, if that keeps all digits.
pub(super) fn double(value: Value) -> Result<Value, Value> {
    match value.value_type.digits() {
        Some(digits) if digits.precision() > DOUBLE_DIGITS => Err(value),
        _ => Ok(value.into_double()),
    }
}

fn in_floating_point(op: ArithmeticOp, left: Value, right: Value) -> Calculated {
    let left = double(left).map_err(|_| Problem::TooPrecise(Side::Left))?;
    let right = double(right).map_err(|_| Problem::TooPrecise(Side::Right))?;
    let sql = written(op, &left, &right)?;
    Ok(Value {
        is_operator: true,
        ..Value::of(sql, Type::Float, &[&left, &right])
    })
}

fn written(op: ArithmeticOp, left: &Value, right: &Value) -> Result<String, Problem> {
    let op = match op {
        ArithmeticOp::Add => '+',
        ArithmeticOp::Subtract => '-',
        ArithmeticOp::Multiply => '*',
        ArithmeticOp::Divide => '/',
        ArithmeticOp::Remainder => return Ok(format!("MOD({}, {})", left.sql, right.sql)),
        _ => return Err(Problem::Unknown),
    };
    Ok(format!("{} {op} {}", left.operand(), right.operand()))
}

fn exactly(op: ArithmeticOp, left: Value, right: Value) -> Calculated {
    let (Some(l), Some(r)) = (left.value_type.digits(), right.value_type.digits()) else {
        return Err(Problem::Unknown);
    };
    let plan = match op {
        ArithmeticOp::Add | ArithmeticOp::Subtract => number::sum(l, r)?,
        ArithmeticOp::Multiply => number::product(l, r)?,
        ArithmeticOp::Divide => number::quotient(l, r)?,
        ArithmeticOp::Remainder => number::remainder(l, r)?,
        _ => return Err(Problem::Unknown),
    };
    let even = match (op, right.number_literal()) {
        (ArithmeticOp::Divide, Some((divisor, _))) => divisor.scale_after_dividing(l.after),
        _ => None,
    };
    let error = error(op, &left, &right, plan, even.is_some())?;
    let is_exact = left.error == Error::None;
    let value = with_plan(op, left, right, plan)?;
    let value = Value { error, ..value };
    Ok(match even {
        Some(after) if is_exact => match Digits::new(plan.result.before, after) {
            Some(digits) => value.with_digits(digits),
            None => value,
        },
        _ => value,
    })
}

/// Writes an operation with the casts of its plan.
fn with_plan(op: ArithmeticOp, left: Value, right: Value, plan: Plan) -> Calculated {
    let (left, right) = (left.with_digits(plan.left), right.with_digits(plan.right));
    let sql = written(op, &left, &right)?;
    Ok(Value {
        is_operator: op != ArithmeticOp::Remainder,
        ..Value::of(sql, Type::number(plan.result), &[&left, &right])
    })
}

/// `left / right` for whole numbers that divide evenly. The result is exact.
pub(super) fn divide_evenly(left: Value, right: Value) -> Calculated {
    let (Some(l), Some(r)) = (left.value_type.digits(), right.value_type.digits()) else {
        return Err(Problem::Unknown);
    };
    let plan = number::whole_quotient(l, r)?;
    let whole = Digits::new(plan.result.before, 0).ok_or(Problem::TooWide)?;
    Ok(with_plan(ArithmeticOp::Divide, left, right, plan)?.with_digits(whole))
}

fn error(
    op: ArithmeticOp,
    left: &Value,
    right: &Value,
    plan: Plan,
    is_even: bool,
) -> Result<Error, Problem> {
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
    let size = |it: &Value| {
        // The size of null does not matter.
        let null = Size::Exactly(Number::whole(1));
        if it.sql.starts_with("CAST(NULL ") {
            null
        } else {
            it.size().unwrap_or(null)
        }
    };
    let after = plan.result.after;
    let parts: [Option<Option<Bound>>; 2] = match op {
        ArithmeticOp::Multiply => {
            let scales = |it: &Value| it.value_type.digits().map_or(0, |it| it.after);
            let rounds = scales(left).saturating_add(scales(right)) > after;
            let grown = match (l, r) {
                (Some(_), Some(_)) => return Err(Problem::Inexact(Side::Right)),
                (Some(it), None) => Some(it.times(size(right))),
                (None, Some(it)) => Some(it.times(size(left))),
                (None, None) => None,
            };
            [grown, rounds.then(|| Bound::of_product(after))]
        }
        ArithmeticOp::Divide => {
            if r.is_some() {
                return Err(Problem::Inexact(Side::Right));
            }
            let grown = l.map(|it| it.over(size(right)));
            [grown, (!is_even).then(|| Bound::of_quotient(after))]
        }
        _ => [l.map(Some), r.map(Some)],
    };
    let mut total: Option<Bound> = None;
    for part in parts.into_iter().flatten() {
        let part = part.ok_or(Problem::TooInexact)?;
        total = Some(match total {
            Some(total) => total.plus(part).ok_or(Problem::TooInexact)?,
            None => part,
        });
    }
    Ok(total.map_or(Error::None, Error::at_most))
}
