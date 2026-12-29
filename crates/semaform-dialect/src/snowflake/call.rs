//! Functions.

use semaform_expr::{Arguments, Call, Expr, ExprKind, Function, Literal, MetricId, Owner, Target};

use super::arithmetic::Problem;
use super::number::{Digits, Error, Number};
use super::quotient::{Rounding, round};
use super::types::Type;
use super::value::Value;
use super::walk::{At, Made, Walk};

impl Walk<'_> {
    pub(super) fn call(&mut self, call: &Call, part: &Expr) -> Made {
        let at = At::Part(part);
        let Some(function) = Function::named(&call.name.value) else {
            return Err(self.not_written(call, at));
        };
        if call.over.is_some() {
            let message = "window functions are not supported for Snowflake yet";
            return Err(self.no_equivalent(at, message));
        }
        if call.filter.is_some() {
            return Err(self.no_equivalent(at, "`FILTER` cannot be written yet"));
        }
        match (function, &call.arguments) {
            (Function::Agg, Arguments::Ordinary(items)) => self.metric(items, at),
            (Function::Sum, Arguments::Ordinary(items)) => {
                let operands = self.values(items)?;
                let Some((value, at)) = operands.first() else {
                    return Err(self.not_written(call, at));
                };
                let Some(digits) = value.value_type.digits() else {
                    return Err(self.wrong_type(*at, value.value_type, "a number"));
                };
                // Each row would add to the error.
                self.exact(value, *at)?;
                let before = super::number::MAX_DIGITS.saturating_sub(digits.after);
                let digits = Digits { before, ..digits };
                Ok(Value {
                    is_type_certain: false,
                    is_never_null: false,
                    ..Value::of(
                        format!("SUM({})", value.sql),
                        Type::number(digits),
                        &[value],
                    )
                })
            }
            (Function::Round, Arguments::Ordinary(items)) => {
                self.rounding(items, Rounding::HalfAway, at)
            }
            (Function::Trunc, Arguments::Ordinary(items)) => {
                self.rounding(items, Rounding::Truncate, at)
            }
            (Function::Floor, Arguments::Ordinary(items)) => {
                self.rounding(items, Rounding::Floor, at)
            }
            (Function::Ceil, Arguments::Ordinary(items)) => {
                self.rounding(items, Rounding::Ceiling, at)
            }
            (Function::Coalesce, Arguments::Ordinary(items)) => self.coalesce(items),
            (Function::Concat, Arguments::Ordinary(items)) => self.concat_all(items),
            (Function::ToDate, Arguments::Ordinary(items)) if items.len() == 1 => {
                self.read(items, Type::Date, at)
            }
            (Function::ToTimestamp, Arguments::Ordinary(items)) if items.len() == 1 => {
                self.read(items, Type::Timestamp, at)
            }
            (_, Arguments::Ordinary(items) | Arguments::Distinct { items, .. }) => {
                self.values(items)?;
                Err(self.not_written(call, at))
            }
            _ => Err(self.not_written(call, at)),
        }
    }

    /// `TO_DATE` and `TO_TIMESTAMP` without a format, of a literal.
    fn read(&mut self, items: &[Expr], target: Type, at: At<'_>) -> Made {
        let Some(item) = items.first() else {
            return Err(self.no_equivalent(at, "there is nothing to read"));
        };
        let value = self.value(item)?;
        match value.value_type {
            Type::Text | Type::Null => self.convert_to(value, target, false, item),
            other => Err(self.wrong_type(item.into(), other, "text")),
        }
    }

    /// The digits have to be a literal.
    fn rounding(&mut self, items: &[Expr], how: Rounding, at: At<'_>) -> Made {
        let mut items = items.iter();
        let Some(operand) = items.next() else {
            return Err(self.no_equivalent(at, "there is nothing to round"));
        };
        let value = self.value(operand);
        let digits = items.next().map_or(Ok(0), |it| self.digits(it));
        let (value, digits) = (value?, digits?);
        let of = At::Part(operand);
        round(value, digits, how).map_err(|problem| {
            let hint = match problem {
                Problem::Inexact(_) => self.round_inside(operand, digits, how),
                _ => None,
            };
            self.not_calculated(problem, at, of, of, hint)
        })
    }

    /// Reads digits for rounding, which are not a value in the SQL.
    fn digits(&mut self, part: &Expr) -> Made<i8> {
        let (mut unsigned, mut is_negative) = (part, false);
        while let ExprKind::Sign(it) = unsigned.kind() {
            unsigned = &it.operand;
            is_negative ^= it.negative;
        }
        let read = match unsigned.kind() {
            // It leaves out zeros after the point.
            ExprKind::Literal(Literal::Number(text)) => {
                Number::parse(text).and_then(|it| it.to_string().parse::<i8>().ok())
            }
            _ => None,
        };
        // Snowflake takes from -38 to 38.
        match read.filter(|it| (0..=38).contains(it)) {
            Some(it) if is_negative => Ok(it.saturating_neg()),
            Some(it) => Ok(it),
            None => {
                let message = "the digits have to be a whole literal from -38 to 38";
                Err(self.no_equivalent(part.into(), message))
            }
        }
    }

    /// How to round the arguments of `COALESCE` instead of its result, if that works.
    pub(super) fn round_inside(
        &mut self,
        operand: &Expr,
        digits: i8,
        how: Rounding,
    ) -> Option<String> {
        let ExprKind::Call(call) = operand.kind() else {
            return None;
        };
        let (Some(Function::Coalesce), Arguments::Ordinary(items)) =
            (Function::named(&call.name.value), &call.arguments)
        else {
            return None;
        };
        // They were written before without a refusal, and what is above is refused, so this
        // happens once for each part.
        let mut texts = Vec::new();
        for (value, at) in self.values(items).ok()? {
            let text = self.text(at);
            let is_same = value.error == Error::None
                && value
                    .room()
                    .is_none_or(|it| i8::try_from(it.after).is_ok_and(|it| it <= digits));
            round(value, digits, how).ok()?;
            if is_same {
                texts.push(text);
                continue;
            }
            texts.push(match how {
                Rounding::HalfAway => format!("ROUND({text}, {digits})"),
                Rounding::Truncate => format!("TRUNC({text}, {digits})"),
                Rounding::Floor => format!("FLOOR({text})"),
                Rounding::Ceiling => format!("CEIL({text})"),
            });
        }
        Some(format!(
            "round inside, as in `COALESCE({})`",
            texts.join(", ")
        ))
    }

    fn coalesce(&mut self, items: &[Expr]) -> Made {
        let operands = self.values(items)?;
        let (mut values, value_type) = self.one_type(operands, false)?;
        if values.len() == 1
            && let Some(value) = values.pop()
        {
            return Ok(value);
        }
        let sql: Vec<_> = values.iter().map(|it| it.sql.as_str()).collect();
        let sql = format!("COALESCE({})", sql.join(", "));
        Ok(Value {
            is_type_certain: false,
            is_never_null: values.iter().any(|it| it.is_never_null),
            ..Value::of(sql, value_type, &values.iter().collect::<Vec<_>>())
        })
    }

    fn not_written(&mut self, call: &Call, at: At<'_>) -> super::walk::Stop {
        let name = semaform_expr::excerpt(&call.name.value).to_string();
        self.no_equivalent(at, format!("`{name}` cannot be written for Snowflake"))
    }

    /// `AGG` of a metric, which in a view is its name.
    fn metric(&mut self, items: &[Expr], at: At<'_>) -> Made {
        match items.first().and_then(|it| self.names.target(it)) {
            Some(Target::DatasetMetric(id)) => {
                let name = self.source.metric(*id);
                self.declared(Owner::Metric(MetricId::Dataset(*id)), name, at)
            }
            _ => {
                let message = "a measure of the source has no name in a Semantic View";
                Err(self.no_equivalent(at, message))
            }
        }
    }
}
