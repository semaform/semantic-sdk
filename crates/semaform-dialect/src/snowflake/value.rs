//! Numbers as SQL, and their casts.

use super::Snowflake;
use super::types::Type;
use crate::shared::dialect::Kind;
use crate::shared::error::Error;
use crate::shared::exact::{Digits, Number, TooWide};
use crate::shared::value;
pub(crate) use crate::shared::value::Literal;

pub(crate) type Value = value::Value<Snowflake>;

impl Value {
    pub(crate) fn number(number: Number, is_negative: bool) -> Self {
        Self {
            sql: written(number, is_negative, number.digits()),
            is_never_null: true,
            literal: Some(Literal::Number {
                number,
                is_negative,
            }),
            ..Self::new("", Type::number(number.digits()))
        }
    }

    /// `CAST` as the author wrote it, which can fail just like theirs.
    pub(crate) fn cast_by_author(self, digits: Digits) -> Self {
        let can_overflow = self.can_overflow;
        let is_kept = self.room().is_some_and(|it| it.fits(digits));
        let made = match self.number_literal() {
            Some(_) if is_kept => self.with_digits(digits),
            _ => Self {
                sql: cast(&self.sql, digits),
                is_operator: false,
                value_type: Type::number(digits),
                is_type_certain: true,
                literal: self.known_null(),
                ..self
            },
        };
        Self {
            can_overflow,
            // Of a literal, only its digits without zeros are known further on.
            has_point: digits.after > 0,
            ..made
        }
    }

    /// As an exact number with these digits. A literal that does not fit is refused, since
    /// casting it would fail for every row.
    pub(crate) fn within(self, digits: Digits) -> Result<Self, TooWide> {
        match self.number_literal() {
            Some((number, _)) if !number.digits().fits(digits) => Err(TooWide {
                room: digits.before,
            }),
            _ => Ok(self.with_digits(digits)),
        }
    }

    /// As an exact number with these digits, which have room for all of its scale.
    pub(crate) fn with_digits(self, digits: Digits) -> Self {
        let Some(given) = self.value_type.digits() else {
            return self;
        };
        if given == digits && self.is_type_certain {
            return self;
        }
        let fits = self.room().is_some_and(|it| it.fits(digits));
        let sql = match self.number_literal() {
            Some((number, is_negative)) if fits => written(number, is_negative, digits),
            _ => cast(&self.sql, digits),
        };
        Self {
            sql,
            is_operator: false,
            value_type: Type::number(digits),
            is_type_certain: true,
            can_overflow: self.can_overflow || !(fits || self.is_null()),
            ..self
        }
    }

    /// As an exact number with these digits, for a value that is known to need no more.
    pub(crate) fn with_enough_digits(self, digits: Digits) -> Self {
        let can_overflow = self.can_overflow;
        Self {
            can_overflow,
            ..self.with_digits(digits)
        }
    }

    /// As a floating-point number.
    pub(crate) fn into_double(self) -> Self {
        if self.value_type == Type::Float {
            return self;
        }
        Self {
            sql: format!("CAST({} AS DOUBLE)", self.sql),
            is_operator: false,
            value_type: Type::Float,
            is_type_certain: true,
            error: self.error.max(Error::Floating),
            literal: None,
            quotient: None,
            ..self
        }
    }
}

/// `CAST` to a number with these digits.
pub(crate) fn cast(sql: &str, digits: Digits) -> String {
    format!(
        "CAST({sql} AS NUMBER({}, {}))",
        digits.precision(),
        digits.after
    )
}

/// A literal. It is not documented which type Snowflake gives to a number without quotes.
fn written(number: Number, is_negative: bool, digits: Digits) -> String {
    let sign = if is_negative { "-" } else { "" };
    cast(&format!("'{sign}{number}'"), digits)
}
