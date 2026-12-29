//! Rounding.

use semaform_expr::ArithmeticOp;

use super::Databricks;
use super::arithmetic::Calculated;
use super::value::Value;
use crate::shared::problems::Problem;
use crate::shared::value;

pub(crate) type Quotient = value::Quotient<Databricks>;

/// How to round.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Rounding {
    HalfAway,
}

impl Quotient {
    pub(super) fn after(_: ArithmeticOp, _: &Value, _: &Value) -> Option<Box<Self>> {
        None
    }
}

pub(super) fn round(_: Value, _: i8, _: Rounding) -> Calculated {
    Err(Problem::Unknown)
}
