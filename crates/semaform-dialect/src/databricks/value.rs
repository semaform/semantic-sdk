//! Numbers as SQL, and their casts.

use super::Databricks;
use super::types::Type;
use crate::shared::dialect::Kind;
use crate::shared::error::Error;
use crate::shared::exact::{Digits, Number};
use crate::shared::value;
pub(crate) use crate::shared::value::Literal;

pub(crate) type Value = value::Value<Databricks>;

impl Value {
    pub(crate) fn number(number: Number, is_negative: bool) -> Self {
        Self {
            sql: written(number, is_negative, number.digits()),
            is_never_null: true,
            literal: Some(Literal::Number {
                number,
                is_negative,
            }),
            ..Self::new("", Type::decimal(number.digits()))
        }
    }

    /// As a `DECIMAL` with these digits, which have room for all of its scale.
    pub(crate) fn with_digits(self, digits: Digits) -> Self {
        let Some(given) = self.value_type.digits() else {
            return self;
        };
        if given == digits && self.is_type_certain && !self.value_type.is_integer() {
            return self;
        }
        let fits = match self.number_literal() {
            Some((number, _)) => number.has_place_in(digits),
            None => given.fits(digits),
        };
        let sql = match self.number_literal() {
            Some((number, is_negative)) if fits => written(number, is_negative, digits),
            _ => cast(&self.sql, digits),
        };
        Self {
            sql,
            is_operator: false,
            value_type: Type::decimal(digits),
            is_type_certain: true,
            can_overflow: self.can_overflow || !(fits || self.is_null()),
            ..self
        }
    }

    /// As a `DOUBLE`.
    pub(crate) fn into_double(self) -> Self {
        if self.value_type == Type::Double {
            return self;
        }
        Self {
            sql: format!("CAST({} AS DOUBLE)", self.sql),
            is_operator: false,
            value_type: Type::Double,
            is_type_certain: true,
            error: self.error.max(Error::Floating),
            literal: None,
            quotient: None,
            ..self
        }
    }
}

/// `CAST` to a `DECIMAL` with these digits.
pub(crate) fn cast(sql: &str, digits: Digits) -> String {
    format!(
        "CAST({sql} AS DECIMAL({}, {}))",
        digits.precision(),
        digits.after
    )
}

/// A literal, whose type has just these digits.
fn written(number: Number, is_negative: bool, digits: Digits) -> String {
    let sign = if is_negative { "-" } else { "" };
    cast(&format!("'{sign}{number}'"), digits)
}
