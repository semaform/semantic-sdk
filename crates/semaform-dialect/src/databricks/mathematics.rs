//! Mathematical functions.

use semaform_expr::{ArithmeticOp, Expr};

use super::arithmetic::{absolute, calculate};
use super::functions::{null_of, of_arguments, strict};
use super::types::Type;
use super::value::Value;
use super::write::{At, Made, Walk};
use crate::shared::conditions::joined;
use crate::shared::error::Error;
use crate::shared::exact::Number;

/// A number in floating point, and the literal that it was.
struct Double {
    value: Value,
    literal: Option<(Number, bool)>,
}

impl Walk<'_> {
    pub(super) fn size(&mut self, x: &Expr) -> Made {
        Ok(absolute(self.number(x)?))
    }

    pub(super) fn remainder(&mut self, x: &Expr, y: &Expr, at: At<'_>) -> Made {
        let (left, right) = (self.value(x), self.value(y));
        calculate(ArithmeticOp::Remainder, left?, right?)
            .map_err(|it| self.not_calculated(it, at, x.into(), y.into(), None))
    }

    /// -1, 0 or 1 are exact, also for a floating-point number.
    pub(super) fn sign_of(&mut self, x: &Expr) -> Made {
        let value = self.number(x)?;
        self.exact(&value, x.into())?;
        let one = Number::whole(1).digits();
        let sql = format!("CAST(SIGN({}) AS DECIMAL(1, 0))", value.sql);
        Ok(Value {
            error: Error::None,
            is_float_by_function: false,
            has_point: false,
            ..of_arguments(sql, Type::decimal(one), &[value])
        })
    }

    fn double_arguments(&mut self, items: &[Expr]) -> Made<Vec<Double>> {
        let values: Vec<_> = items.iter().map(|it| self.double_argument(it)).collect();
        values.into_iter().collect()
    }

    fn double_argument(&mut self, item: &Expr) -> Made<Double> {
        let value = self.number(item)?;
        let literal = value.number_literal();
        let value = match value.value_type {
            Type::Null => value,
            _ => self.double(value, item.into())?,
        };
        Ok(Double { value, literal })
    }

    /// A function that takes every number.
    pub(super) fn floating(&mut self, name: &str, items: &[Expr]) -> Made {
        let values = self.double_arguments(items)?;
        let values: Vec<_> = values.into_iter().map(|it| it.value).collect();
        Ok(by_function(strict(name, Type::Double, &values)))
    }

    /// A function that gives null or `NaN` outside of its range, where this gives an error.
    pub(super) fn in_range(&mut self, name: &str, items: &[Expr]) -> Made {
        let values = self.double_arguments(items)?;
        let Some(last) = values.last() else {
            return self.floating(name, items);
        };
        let mut wrong = Vec::new();
        match name {
            "SQRT" => {
                if !last.is_not_negative() {
                    wrong.push(last.compared("<", 0));
                }
            }
            "ASIN" | "ACOS" => {
                if last.literal.is_none_or(|it| !it.0.is_at_most_one()) {
                    wrong.push(last.compared("<", -1));
                    wrong.push(last.compared(">", 1));
                }
            }
            _ => {
                if let [base, _] = values.as_slice()
                    && !(base.is_above_zero() && !base.is_one())
                {
                    wrong.push(base.compared("<=", 0));
                    wrong.push(base.compared("=", 1));
                }
                if !last.is_above_zero() {
                    wrong.push(last.compared("<=", 0));
                }
            }
        }
        Ok(checked(name, values, wrong))
    }

    /// No page says what a number below zero gives to a fraction, or zero to one below zero.
    pub(super) fn power(&mut self, x: &Expr, y: &Expr) -> Made {
        let (x, y) = (self.double_argument(x), self.double_argument(y));
        let (x, y) = (x?, y?);
        let mut wrong = Vec::new();
        let is_whole = y.literal.is_some_and(|it| it.0.scale == 0);
        if !x.is_not_negative() && !is_whole {
            let rounded = format!("ROUND({}, 0)", y.value.sql);
            let fraction =
                Value::condition(format!("{rounded} <> {}", y.value.operand()), &[&y.value]);
            wrong.push(joined(&[x.compared("<", 0), fraction], " AND "));
        }
        if !x.is_above_zero() && !y.is_not_negative() {
            let both = [x.compared("=", 0), y.compared("<", 0)];
            wrong.push(joined(&both, " AND "));
        }
        Ok(checked("POWER", vec![x, y], wrong))
    }
}

impl Double {
    fn is_not_negative(&self) -> bool {
        self.literal
            .is_some_and(|(it, is_negative)| !is_negative || it.is_zero())
    }

    fn is_above_zero(&self) -> bool {
        self.literal
            .is_some_and(|(it, is_negative)| !is_negative && !it.is_zero())
    }

    fn is_one(&self) -> bool {
        self.literal == Some((Number::whole(1), false))
    }

    /// A comparison with a whole number.
    fn compared(&self, op: &str, number: i8) -> Value {
        let whole = Number::whole(number.unsigned_abs().into());
        let number = Value::number(whole, number < 0).into_double();
        joined(&[self.value.clone(), number], &format!(" {op} "))
    }
}

/// `name(values)`, or an error where one of these conditions is true.
fn checked(name: &str, values: Vec<Double>, wrong: Vec<Value>) -> Value {
    let values: Vec<_> = values.into_iter().map(|it| it.value).collect();
    if values.iter().any(|it| it.value_type == Type::Null) {
        return null_of(Type::Double, &values);
    }
    if wrong.is_empty() {
        return by_function(strict(name, Type::Double, &values));
    }
    let nulls: Vec<_> = values
        .iter()
        .filter(|it| !it.is_never_null)
        .map(|it| Value::condition(format!("{} IS NULL", it.operand()), &[it]))
        .collect();
    let any = |mut all: Vec<Value>| match all.len() {
        1 => all.pop(),
        _ => Some(joined(&all, " OR ")),
    };
    let mut sql = "CASE".to_owned();
    if !nulls.is_empty()
        && let Some(it) = any(nulls)
    {
        sql.push_str(&format!(" WHEN {} THEN NULL", it.sql));
    }
    if let Some(it) = any(wrong) {
        let message = format!("RAISE_ERROR('the number is outside the range of {name}')");
        sql.push_str(&format!(" WHEN {} THEN {message}", it.sql));
    }
    let arguments: Vec<_> = values.iter().map(|it| it.sql.as_str()).collect();
    sql.push_str(&format!(" ELSE {name}({}) END", arguments.join(", ")));
    by_function(Value::of(
        sql,
        Type::Double,
        &values.iter().collect::<Vec<_>>(),
    ))
}

/// The result of a function in floating point.
pub(super) fn by_function(made: Value) -> Value {
    Value {
        error: made.error.max(Error::Floating),
        is_float_by_function: true,
        ..made
    }
}
