//! A part of an expression as SQL, and what is known about it.

use super::quotient::Quotient;
use super::types::Type;
use crate::shared::error::Error;
use crate::shared::exact::{Digits, Number, Size, TooWide};

/// A part of an expression as SQL, and what is known about it.
#[derive(Clone, Debug)]
pub(crate) struct Value {
    pub(crate) sql: String,
    /// Whether the SQL is an operator, which needs parentheses inside another one.
    pub(crate) is_operator: bool,
    pub(crate) value_type: Type,
    /// Whether it is documented that the SQL has just this type. If not, its values fit the
    /// type, but it has to be cast where its type matters.
    pub(crate) is_type_certain: bool,
    pub(crate) error: Error,
    /// Whether a part of it was rounded. An estimate can have one, and its error does not say so.
    pub(crate) is_rounded: bool,
    /// Whether a function made it a floating-point number, and not the author.
    pub(crate) is_float_by_function: bool,
    pub(crate) is_never_null: bool,
    /// Whether it contains a cast to less room that the author did not write, which can
    /// fail.
    pub(crate) can_overflow: bool,
    pub(crate) has_aggregate: bool,
    /// Whether an aggregate of an operand is not in the SQL any more. Without it, a query
    /// could give other rows.
    pub(crate) has_lost_aggregate: bool,
    pub(crate) literal: Option<Literal>,
    /// What it is the quotient of, if it is not exact and this is known.
    pub(crate) quotient: Option<Box<Quotient>>,
}

#[derive(Clone, Debug)]
pub(crate) enum Literal {
    /// With a type.
    Null,
    Number {
        number: Number,
        is_negative: bool,
    },
    Text(String),
}

impl Value {
    /// SQL that needs no parentheses, exact and possibly null.
    pub(crate) fn new(sql: impl Into<String>, value_type: Type) -> Self {
        Self {
            sql: sql.into(),
            is_operator: false,
            value_type,
            is_type_certain: true,
            error: Error::None,
            is_rounded: false,
            is_float_by_function: false,
            is_never_null: false,
            can_overflow: false,
            has_aggregate: false,
            has_lost_aggregate: false,
            literal: None,
            quotient: None,
        }
    }

    /// Made from these operands: as inexact as the worst, and never null if they are not.
    pub(crate) fn of(sql: impl Into<String>, value_type: Type, operands: &[&Self]) -> Self {
        Self {
            error: operands
                .iter()
                .map(|it| it.error)
                .max()
                .unwrap_or(Error::None),
            is_rounded: operands.iter().any(|it| it.can_be_lost()),
            is_float_by_function: operands.iter().any(|it| it.is_float_by_function),
            is_never_null: operands.iter().all(|it| it.is_never_null),
            can_overflow: operands.iter().any(|it| it.can_overflow),
            has_aggregate: operands.iter().any(|it| it.has_aggregate),
            has_lost_aggregate: operands.iter().any(|it| it.has_lost_aggregate),
            ..Self::new(sql, value_type)
        }
    }

    /// Whether a small number could have lost all of its digits, so that it is 0.
    pub(crate) fn can_be_lost(&self) -> bool {
        matches!(self.error, Error::AtMost(_)) || (self.error != Error::None && self.is_rounded)
    }

    /// Whether it is null in every row.
    pub(crate) fn is_null(&self) -> bool {
        self.value_type == Type::Null || matches!(self.literal, Some(Literal::Null))
    }

    /// That it is null, for what is made of it.
    pub(crate) fn known_null(&self) -> Option<Literal> {
        self.literal
            .clone()
            .filter(|it| matches!(it, Literal::Null))
    }

    /// One of several results, chosen by these conditions.
    pub(crate) fn chosen_by(self, tests: &[Self]) -> Self {
        Self {
            can_overflow: self.can_overflow || tests.iter().any(|it| it.can_overflow),
            has_aggregate: self.has_aggregate || tests.iter().any(|it| it.has_aggregate),
            has_lost_aggregate: self.has_lost_aggregate
                || tests.iter().any(|it| it.has_lost_aggregate),
            ..self
        }
    }

    /// Instead of these operands, which are not in its SQL.
    pub(crate) fn instead_of(self, operands: &[Self]) -> Self {
        Self {
            has_lost_aggregate: self.has_lost_aggregate
                || operands
                    .iter()
                    .any(|it| it.has_aggregate || it.has_lost_aggregate),
            ..self
        }
    }

    /// A condition. It is exact, whatever it compares.
    pub(crate) fn condition(sql: impl Into<String>, operands: &[&Self]) -> Self {
        Self {
            is_operator: true,
            error: Error::None,
            is_float_by_function: false,
            ..Self::of(sql, Type::Boolean, operands)
        }
    }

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

    pub(crate) fn null() -> Self {
        Self::new("NULL", Type::Null)
    }

    /// This null with a type, as this SQL gives it.
    pub(crate) fn typed_null(&self, sql: String, value_type: Type) -> Self {
        Self {
            literal: Some(Literal::Null),
            ..Self::of(sql, value_type, &[self])
        }
    }

    /// The bytes of its SQL, with those of its quotient.
    pub(crate) fn length(&self) -> usize {
        let quotient = self.quotient.as_deref().map_or(0, |it| {
            let denominator = it.denominator.sql.len();
            it.numerator.sql.len().saturating_add(denominator)
        });
        self.sql.len().saturating_add(quotient)
    }

    /// The SQL, with parentheses if it is an operator.
    pub(crate) fn operand(&self) -> String {
        if self.is_operator {
            format!("({})", self.sql)
        } else {
            self.sql.clone()
        }
    }

    pub(crate) fn number_literal(&self) -> Option<(Number, bool)> {
        match self.literal {
            Some(Literal::Number {
                number,
                is_negative,
            }) => Some((number, is_negative)),
            _ => None,
        }
    }

    pub(crate) fn text_literal(&self) -> Option<&str> {
        match &self.literal {
            Some(Literal::Text(text)) => Some(text),
            _ => None,
        }
    }

    /// How large it can be, if it is an exact number.
    pub(crate) fn size(&self) -> Option<Size> {
        match self.literal {
            Some(Literal::Number { number, .. }) => Some(Size::Exactly(number)),
            Some(Literal::Null) => None,
            _ => self.value_type.digits().map(Size::Digits),
        }
    }

    /// The digits that its values have. A literal can have a type with more.
    pub(crate) fn room(&self) -> Option<Digits> {
        match self.number_literal() {
            Some((number, _)) => Some(number.digits()),
            None => self.value_type.digits(),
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
