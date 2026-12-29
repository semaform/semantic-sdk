//! Functions.

use semaform_expr::{Arguments, Call, Expr, Function, MetricId, Owner, Target};

use super::Databricks;
use super::write::{At, Made, Stop, Walk};
use crate::shared::dialect::Dialect;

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
        match (function, &call.arguments) {
            (Function::Agg, Arguments::Ordinary(items)) => self.metric(items, at),
            _ => Err(self.not_written(call, at)),
        }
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
