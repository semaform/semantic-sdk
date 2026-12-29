//! Functions.

use semaform_expr::{Arguments, Call, Expr, ExprKind, Function, Literal, MetricId, Owner, Target};

use super::Databricks;
use super::number::{self, MAX_SCALE};
use super::rounding::{Rounding, round};
use super::value::Value;
use super::write::{At, Made, Stop, Walk};
use crate::shared::dialect::{Dialect, Kind};
use crate::shared::error::Error;
use crate::shared::exact::Number;
use crate::shared::problems::Problem;

impl Walk<'_> {
    pub(super) fn call(&mut self, call: &Call, part: &Expr) -> Made {
        let at = At::Part(part);
        let Some(function) = Function::named(&call.name.value) else {
            return Err(self.not_written(call, at));
        };
        if call.over.is_some() {
            let message = "window functions are not supported for Databricks yet";
            return Err(self.no_equivalent(at, message));
        }
        if let Some(made) = self.aggregate(function, call, at) {
            return made;
        }
        match (function, &call.arguments) {
            (Function::Agg, Arguments::Ordinary(items)) => self.metric(items, at),
            _ => self.scalar(function, call, at),
        }
    }

    /// The digits have to be a literal.
    pub(super) fn rounding(&mut self, items: &[Expr], how: Rounding, at: At<'_>) -> Made {
        let mut items = items.iter();
        let Some(operand) = items.next() else {
            return Err(self.no_equivalent(at, "there is nothing to round"));
        };
        let value = self.value(operand);
        let digits = items.next().map_or(Ok(0), |it| self.digits(it));
        self.rounded(value?, digits?, how, operand, at)
    }

    /// Not in `rounding`, so that nested ones need less of the stack.
    fn rounded(
        &mut self,
        value: Value,
        digits: i8,
        how: Rounding,
        operand: &Expr,
        at: At<'_>,
    ) -> Made {
        let of = At::Part(operand);
        if value.value_type.is_floating() && how != Rounding::HalfAway {
            let message = "no page says how Databricks cuts off digits of floating point";
            return Err(self.no_equivalent(at, message));
        }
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
                Number::parse(text, MAX_SCALE).and_then(|it| it.to_string().parse::<i8>().ok())
            }
            _ => None,
        };
        // More digits than a number can have are a mistake.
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
        let (mut texts, mut rounded) = (Vec::new(), Vec::new());
        for (value, at) in self.values(items).ok()? {
            let text = self.text(at);
            let is_same = value.error == Error::None
                && value
                    .room()
                    .is_none_or(|it| i8::try_from(it.after).is_ok_and(|it| it <= digits));
            rounded.push(round(value, digits, how).ok()?);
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
        // They also need one type, with a place for each literal.
        let all: Vec<_> = rounded
            .iter()
            .filter_map(|it| it.value_type.digits())
            .collect();
        let common = number::common(&all)?.ok()?;
        let mut literals = rounded.iter().filter_map(Value::number_literal);
        if !literals.all(|it| it.0.has_place_in(common)) {
            return None;
        }
        Some(format!(
            "round inside, as in `COALESCE({})`",
            texts.join(", ")
        ))
    }

    pub(super) fn not_written(&mut self, call: &Call, at: At<'_>) -> Stop {
        let name = semaform_expr::excerpt(&call.name.value).to_string();
        self.no_equivalent(at, format!("`{name}` cannot be written for Databricks"))
    }

    /// `AGG` of a metric.
    fn metric(&mut self, items: &[Expr], at: At<'_>) -> Made {
        match items.first().and_then(|it| self.names.target(it)) {
            Some(Target::DatasetMetric(id)) => {
                let name = Databricks::metric(self.source, *id);
                self.declared(Owner::Metric(MetricId::Dataset(*id)), name, at)
            }
            _ => {
                let message = "a measure of the source has no name in a Metric View";
                Err(self.no_equivalent(at, message))
            }
        }
    }
}
