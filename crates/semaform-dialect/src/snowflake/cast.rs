//! Casts and text.

use semaform_expr::{Cast, CastTarget, Expr};

use super::convert;
use super::number::MAX_SCALE;
use super::quotient::{Rounding, round};
use super::types::Type;
use super::value::{Value, cast};
use super::write::{At, Made, Stop, Walk, date_or_time};
use crate::refusal::Code;
use crate::shared::dialect::Kind;
use crate::shared::error::Error;
use crate::shared::exact::{Digits, MAX_DIGITS};
use crate::shared::problems::Problem;

/// Writes a whole number without spaces or an exponent.
const WHOLE: &str = "TM9";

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
            let hint = format!("say how to round, as in `CAST(ROUND({text}, 0) AS INTEGER)`");
            return Err(self.refuse(at, Code::WrongType, message, Some(hint)));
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
            ("INTEGER" | "INT" | "BIGINT", []) => Type::Number {
                precision: MAX_DIGITS,
                scale: 0,
            },
            ("FLOAT" | "DOUBLE", []) => Type::Float,
            ("BOOLEAN", []) => Type::Boolean,
            ("DATE", []) => Type::Date,
            ("TIMESTAMP" | "TIMESTAMP_NTZ", []) => Type::Timestamp,
            ("TIME", []) => Type::Time,
            ("DECIMAL" | "NUMERIC", [precision, scale]) => {
                let digits = precision.parse().ok().zip(scale.parse().ok());
                match digits
                    .and_then(|(precision, scale)| Digits::of_type(precision, scale, MAX_SCALE))
                {
                    Some(digits) => Type::number(digits),
                    None => {
                        let message = "a number can have at most 38 digits, and 37 after the \
                                       point";
                        return Err(self.no_equivalent(at, message));
                    }
                }
            }
            ("DECIMAL" | "NUMERIC", _) => {
                let message = format!(
                    "`{}` without a scale would drop the fraction in Snowflake",
                    self.short(at)
                );
                let hint = format!("give both, as in `{name}(18, 2)`");
                return Err(self.refuse(at, Code::NoEquivalent, message, Some(hint)));
            }
            _ => return Err(self.no_equivalent(at, "a type that is not known here")),
        };
        Ok((found, is_integer))
    }

    /// `CAST`, or `TRY_CAST` if it gives `null_on_failure`. Snowflake's own `TRY_CAST` takes
    /// only text, so the types have to prove that `CAST` cannot fail.
    pub(super) fn convert_to(
        &mut self,
        value: Value,
        target: Type,
        null_on_failure: bool,
        operand: &Expr,
    ) -> Made {
        let at = At::Part(operand);
        if value.value_type == Type::Null {
            return Ok(typed_null(&value, target));
        }
        if let Some(text) = value.text_literal()
            && matches!(target, Type::Date | Type::Time | Type::Timestamp)
        {
            let sql = match target {
                Type::Timestamp => convert::timestamp(text),
                _ => date_or_time(target, text),
            };
            return self.temporal(sql, target, at);
        }
        if null_on_failure && value.can_overflow {
            return Err(self.can_fail(at));
        }
        match (value.value_type, target) {
            (_, Type::Text) => self.as_text(value, at),
            (from, Type::Number { .. }) => {
                let Some(digits) = target.digits() else {
                    return Err(self.wrong_type(at, from, "an exact number"));
                };
                self.as_decimal(value, digits, null_on_failure, operand)
            }
            (_, Type::Float) if matches!(value.error, Error::AtMost(_)) => {
                Err(self.inexact_double(at))
            }
            (Type::Number { .. } | Type::Float, Type::Float) => Ok(Value {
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
            (Type::Time | Type::Timestamp, Type::Time) => Ok(as_type(&value, target, "TIME")),
            (Type::Text, Type::Date | Type::Time | Type::Timestamp) => {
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

    fn can_fail(&mut self, at: At<'_>) -> Stop {
        let message = format!(
            "`{}` can have too many digits, and Snowflake gives null for that only if it is text",
            self.short(at)
        );
        self.refuse(at, Code::WrongType, message, None)
    }

    fn as_decimal(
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
            round(value, places, Rounding::HalfAway).map_err(|problem| {
                let hint = match problem {
                    Problem::Inexact(_) => self.round_inside(operand, places, Rounding::HalfAway),
                    _ => None,
                };
                self.not_calculated(problem, at, at, at, hint)
            })?
        } else {
            value
        };
        if null_on_failure && (needed > digits.before || value.can_overflow) {
            return Err(self.can_fail(at));
        }
        Ok(value.cast_by_author(digits))
    }

    /// A value as text, for the types that every warehouse writes in the same way.
    pub(super) fn as_text(&mut self, value: Value, at: At<'_>) -> Made {
        let format = match value.value_type {
            Type::Text => return Ok(value),
            Type::Null => return Ok(typed_null(&value, Type::Text)),
            Type::Number { scale: 0, .. } => {
                self.without_point(&value, at)?;
                WHOLE
            }
            Type::Date => convert::DATE,
            other => {
                let needed = "text, a whole number or a date, which warehouses write alike";
                return Err(self.wrong_type(at, other, needed));
            }
        };
        let value = match value.value_type.digits() {
            Some(digits) => value.with_digits(digits),
            None => value,
        };
        let sql = format!("TO_CHAR({}, '{format}')", value.sql);
        Ok(Value::of(sql, Type::Text, &[&value]))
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
}

/// Null of a type.
pub(super) fn null(target: Type) -> Value {
    typed_null(&Value::null(), target)
}

/// SQL that gives null without a type, with one.
pub(super) fn typed_null(value: &Value, target: Type) -> Value {
    let name = match target {
        Type::Float => "DOUBLE",
        Type::Boolean => "BOOLEAN",
        Type::Date => "DATE",
        Type::Time => "TIME",
        Type::Timestamp => "TIMESTAMP_NTZ",
        _ => "VARCHAR",
    };
    let sql = match target.digits() {
        Some(digits) => cast(&value.sql, digits),
        None => format!("CAST({} AS {name})", value.sql),
    };
    value.typed_null(sql, target)
}

fn as_type(value: &Value, target: Type, name: &str) -> Value {
    Value::of(format!("CAST({} AS {name})", value.sql), target, &[value])
}
