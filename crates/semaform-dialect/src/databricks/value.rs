//! Numbers as SQL, and their casts.

use super::Databricks;
use super::types::Type;
use crate::shared::dialect::Kind;
use crate::shared::error::Error;
use crate::shared::exact::{Digits, Number, TooWide};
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

    /// `CAST` as the author wrote it, which can fail just like theirs.
    pub(crate) fn cast_by_author(self, digits: Digits) -> Self {
        let can_overflow = self.can_overflow;
        let number = self.number_literal().map(|it| it.0);
        let made = if number.is_some_and(|it| it.has_place_in(digits)) {
            self.with_digits(digits)
        } else {
            Self {
                sql: cast(&self.sql, digits),
                is_operator: false,
                value_type: Type::decimal(digits),
                is_type_certain: true,
                literal: self.known_null(),
                ..self
            }
        };
        Self {
            can_overflow,
            // Of a literal, only its digits without zeros are known further on.
            has_point: digits.after > 0,
            ..made
        }
    }

    /// As a `DECIMAL` for sure, where it can be an integer or has an uncertain type.
    pub(crate) fn into_decimal(self) -> Self {
        match self.value_type.digits() {
            Some(digits) => self.with_digits(digits),
            None => self,
        }
    }

    /// As a `DECIMAL` with these digits. A literal that does not fit is refused, since casting
    /// it would fail for every row.
    pub(crate) fn within(self, digits: Digits) -> Result<Self, TooWide> {
        match self.number_literal() {
            Some((number, _)) if !number.has_place_in(digits) => Err(TooWide {
                room: digits.before,
            }),
            _ => Ok(self.with_digits(digits)),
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

    /// As a `DECIMAL` with these digits, for a value that is known to need no more.
    pub(crate) fn with_enough_digits(self, digits: Digits) -> Self {
        let can_overflow = self.can_overflow;
        Self {
            can_overflow,
            ..self.with_digits(digits)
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

/// A call that gives null if one of these operands is null, whatever its page says of that.
pub(crate) fn guarded(sql: String, value_type: Type, operands: &[&Value]) -> Value {
    let mut tests: Vec<String> = Vec::new();
    for operand in operands.iter().filter(|it| !it.is_never_null) {
        let test = format!("{} IS NOT NULL", operand.operand());
        if !tests.contains(&test) {
            tests.push(test);
        }
    }
    let sql = if tests.is_empty() {
        sql
    } else {
        format!("CASE WHEN {} THEN {sql} END", tests.join(" AND "))
    };
    Value {
        is_type_certain: value_type.digits().is_none(),
        ..Value::of(sql, value_type, operands)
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
