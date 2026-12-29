//! Functions.

use semaform_expr::{Arguments, Call, Expr, Function, MetricId, Owner, Target};

use super::number::Digits;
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
            (_, Arguments::Ordinary(items) | Arguments::Distinct { items, .. }) => {
                self.values(items)?;
                Err(self.not_written(call, at))
            }
            _ => Err(self.not_written(call, at)),
        }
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
