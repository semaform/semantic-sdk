//! Casts and text.

use semaform_expr::{Cast, CastTarget, Expr};

use super::literals;
use super::number::MAX_SCALE;
use super::rounding::{Rounding, round};
use super::types::Type;
use super::value::{Value, cast};
use super::write::{At, Made, Stop, Walk};
use crate::refusal::Code;
use crate::shared::dialect::Kind;
use crate::shared::error::Error;
use crate::shared::exact::{Digits, MAX_DIGITS};

impl Walk<'_> {
    pub(super) fn cast(&mut self, it: &Cast, part: &Expr) -> Made {
        let target = self.target(&it.target, At::Part(part));
        let value = self.value(&it.operand);
        let (value, (target, is_integer)) = (value?, target?);
        let has_fraction = value.room().is_some_and(|it| it.after > 0);
        if is_integer && has_fraction {
            // Languages differ in how they round to a whole number.
            let at = At::Part(&it.operand);
            let message = format!("`{}` can have a fraction", self.short(at));
            let text = self.text(at);
            let name = if it.null_on_failure {
                "TRY_CAST"
            } else {
                "CAST"
            };
            let rounded = round(value, 0, Rounding::HalfAway);
            let is_possible = rounded.is_ok_and(|made| !(it.null_on_failure && made.can_overflow));
            let hint = is_possible
                .then(|| format!("say how to round, as in `{name}(ROUND({text}, 0) AS INTEGER)`"));
            return Err(self.refuse(at, Code::WrongType, message, hint));
        }
        self.convert_to(value, target, it.null_on_failure, &it.operand)
    }

    /// The type, and whether it is one of the whole numbers.
    fn target(&mut self, target: &CastTarget, at: At<'_>) -> Made<(Type, bool)> {
        let name = target.name.value.to_ascii_uppercase();
        let arguments: Vec<_> = target.arguments.iter().map(|it| it.text.as_str()).collect();
        let is_integer = matches!(name.as_str(), "INTEGER" | "INT" | "BIGINT");
        let found = match (name.as_str(), arguments.as_slice()) {
            ("VARCHAR" | "STRING", []) => Type::Text,
            // The portable language gives no limit for these.
            ("INTEGER" | "INT" | "BIGINT", []) => Type::Decimal {
                precision: MAX_DIGITS,
                scale: 0,
            },
            ("FLOAT" | "DOUBLE", []) => Type::Double,
            ("BOOLEAN", []) => Type::Boolean,
            ("DATE", []) => Type::Date,
            ("TIMESTAMP" | "TIMESTAMP_NTZ", []) => Type::Timestamp,
            ("TIME", []) => return Err(self.no_time(at)),
            ("DECIMAL" | "NUMERIC", [precision, scale]) => {
                let digits = precision.parse().ok().zip(scale.parse().ok());
                match digits
                    .and_then(|(precision, scale)| Digits::of_type(precision, scale, MAX_SCALE))
                {
                    Some(digits) => Type::decimal(digits),
                    None => {
                        let message = "a number can have at most 38 digits";
                        return Err(self.no_equivalent(at, message));
                    }
                }
            }
            ("DECIMAL" | "NUMERIC", _) => {
                let message = format!(
                    "`{}` without a scale would drop the fraction in Databricks",
                    self.short(at)
                );
                let hint = format!("give both, as in `{name}(18, 2)`");
                return Err(self.refuse(at, Code::NoEquivalent, message, Some(hint)));
            }
            _ => return Err(self.no_equivalent(at, "a type that is not known here")),
        };
        Ok((found, is_integer))
    }

    /// `CAST`, or `TRY_CAST` if it gives `null_on_failure` and can fail.
    pub(super) fn convert_to(
        &mut self,
        value: Value,
        target: Type,
        null_on_failure: bool,
        operand: &Expr,
    ) -> Made {
        let at = At::Part(operand);
        if let Some(text) = value.text_literal()
            && matches!(target, Type::Date | Type::Timestamp)
        {
            return self.temporal(text, target, at);
        }
        if null_on_failure && value.can_overflow {
            let message = format!(
                "`{}` can run out of digits before it is cast, which is an error and not null",
                self.short(at)
            );
            return Err(self.refuse(at, Code::WrongType, message, None));
        }
        if value.value_type == Type::Null {
            return Ok(typed_null(&value, target));
        }
        match (value.value_type, target) {
            (_, Type::Text) => self.as_text(value, at),
            (from, Type::Decimal { .. }) => match target.digits() {
                Some(digits) => self.cast_number(value, digits, null_on_failure, operand),
                None => Err(self.wrong_type(at, from, "an exact number")),
            },
            (_, Type::Double) if matches!(value.error, Error::AtMost(_)) => {
                Err(self.inexact_double(at))
            }
            (from, Type::Double) if from.is_number() => Ok(Value {
                sql: format!("CAST({} AS DOUBLE)", value.sql),
                is_operator: false,
                // The author asks for floating point by name.
                is_float_by_function: false,
                ..value.into_double()
            }),
            (Type::Boolean, Type::Boolean) => Ok(value),
            (Type::Date | Type::Timestamp, Type::Date) => Ok(as_type(&value, target, "DATE")),
            (Type::Date | Type::Timestamp, Type::Timestamp) => {
                Ok(as_type(&value, target, "TIMESTAMP_NTZ"))
            }
            (Type::Text, Type::Date | Type::Timestamp) => {
                let message = format!(
                    "which texts are {} differs between warehouses, so only a literal is read",
                    target.describe()
                );
                let hint = "give the source a column of that type".to_owned();
                Err(self.refuse(at, Code::WrongType, message, Some(hint)))
            }
            (from, _) => {
                let needed = format!("something that can become {}", target.describe());
                Err(self.wrong_type(at, from, &needed))
            }
        }
    }

    fn cast_number(
        &mut self,
        value: Value,
        digits: Digits,
        null_on_failure: bool,
        operand: &Expr,
    ) -> Made {
        let at = At::Part(operand);
        let Some(from) = value.room() else {
            return Err(self.wrong_type(at, value.value_type, "an exact number"));
        };
        let is_inexact = matches!(value.error, Error::AtMost(_));
        let rounds = is_inexact || digits.after < from.after;
        // 99.9 can become 100.
        let needed = from.before.saturating_add(u8::from(rounds));
        let places = i8::try_from(digits.after).unwrap_or(i8::MAX);
        let value = if rounds {
            round(value, places, Rounding::HalfAway)
                .map_err(|problem| self.not_calculated(problem, at, at, at, None))?
        } else {
            value
        };
        if null_on_failure && value.can_overflow {
            let message = format!(
                "`{}` can run out of digits before it is rounded, which is an error and not null",
                self.short(at)
            );
            return Err(self.refuse(at, Code::WrongType, message, None));
        }
        if !null_on_failure || needed <= digits.before {
            return Ok(value.cast_by_author(digits));
        }
        // It can be null now, whatever it was before.
        let sql = format!(
            "TRY_CAST({} AS DECIMAL({}, {}))",
            value.sql,
            digits.precision(),
            digits.after
        );
        Ok(Value {
            is_never_null: false,
            has_point: digits.after > 0,
            literal: value.known_null(),
            ..Value::of(sql, Type::decimal(digits), &[&value])
        })
    }

    /// A value as text, for the types that every warehouse writes in the same way.
    pub(super) fn as_text(&mut self, value: Value, at: At<'_>) -> Made {
        let value = match value.value_type {
            Type::Text => return Ok(value),
            Type::Null => return Ok(typed_null(&value, Type::Text)),
            Type::Date => value,
            it if it.is_integer() => value,
            Type::Decimal { scale: 0, .. } => {
                self.without_point(&value, at)?;
                value.into_decimal()
            }
            other => {
                let needed = "text, a whole number or a date, which warehouses write alike";
                return Err(self.wrong_type(at, other, needed));
            }
        };
        Ok(as_type(&value, Type::Text, "STRING"))
    }

    /// `left || right`
    pub(super) fn concat(
        &mut self,
        (left, left_at): (Value, At<'_>),
        (right, right_at): (Value, At<'_>),
    ) -> Made {
        let left = self.as_text(left, left_at);
        let right = self.as_text(right, right_at);
        let (left, right) = (left?, right?);
        let sql = format!("{} || {}", left.operand(), right.operand());
        Ok(Value {
            is_operator: true,
            ..Value::of(sql, Type::Text, &[&left, &right])
        })
    }

    pub(super) fn concat_all(&mut self, items: &[Expr]) -> Made {
        let mut operands = self.values(items)?.into_iter();
        let Some(mut left) = operands.next() else {
            return Err(Stop);
        };
        for (right, at) in operands {
            let made = self.concat(left, (right, at))?;
            self.within_limit(&made, at)?;
            left = (made, at);
        }
        Ok(left.0)
    }
    /// `TO_DATE` and `TO_TIMESTAMP` without a format, of a literal.
    pub(super) fn read(&mut self, item: &Expr, target: Type) -> Made {
        let value = self.text_argument(item)?;
        self.convert_to(value, target, false, item)
    }

    /// A literal that is read as a date or timestamp.
    pub(super) fn temporal(&mut self, text: &str, target: Type, at: At<'_>) -> Made {
        let (sql, form) = match target {
            Type::Date => (literals::date(text), "a date is written as `2024-01-15`"),
            _ => (
                literals::timestamp(text),
                "a timestamp is written as `2024-01-15 10:30:00`, with at most six digits of a \
                 second",
            ),
        };
        let Some(sql) = sql else {
            let text = self.short(at);
            let message = format!("`{text}` is not {} that exists; {form}", target.describe());
            return Err(self.refuse(at, Code::BadLiteral, message, None));
        };
        Ok(Value {
            is_never_null: true,
            ..Value::new(sql, target)
        })
    }

    pub(super) fn no_time(&mut self, at: At<'_>) -> Stop {
        self.no_equivalent(at, "a time needs a type of Databricks that is in Beta")
    }
}

/// Null of a type.
pub(super) fn null(target: Type) -> Value {
    typed_null(&Value::null(), target)
}

/// SQL that gives null without a type, with one.
pub(super) fn typed_null(value: &Value, target: Type) -> Value {
    let name = match target {
        Type::Float | Type::Double => "DOUBLE",
        Type::Boolean => "BOOLEAN",
        Type::Date => "DATE",
        Type::Timestamp => "TIMESTAMP_NTZ",
        _ => "STRING",
    };
    match target.digits() {
        Some(digits) => value.typed_null(cast(&value.sql, digits), Type::decimal(digits)),
        None => value.typed_null(format!("CAST({} AS {name})", value.sql), target),
    }
}

fn as_type(value: &Value, target: Type, name: &str) -> Value {
    Value::of(format!("CAST({} AS {name})", value.sql), target, &[value])
}
