//! Finds what a model's expressions mean, and whether they make sense.

mod call;
mod context;
pub(crate) mod depend;
mod empty;
pub(crate) mod function;
pub(crate) mod limits;
pub(crate) mod metric;
pub(crate) mod model;
mod parts;
pub(crate) mod require;
pub(crate) mod types;
mod walk;

use std::fmt;

use semaform_model::{DataType, Metric, Severity, SourceText};

use crate::error::{Code, Report, Subject};
use crate::place;
use crate::resolve::diagnostic;
use crate::resolve::ids::MetricId;
use crate::resolve::resolved::{ResolvedExpression, ResolvedModel};
use crate::resolve::scope::Problem;
use crate::resolve::sink::Sink;
use empty::Failure;
use limits::CheckLimits;
use metric::Outcome;
use model::{CheckedField, CheckedMetric, CheckedModel, Checking, Inner, Known, Owner};
use require::{Group, Noted, Use};
use types::{TypeEvidence, Typed, ValueType};
use walk::{Walked, walk};

/// A checked model and any warnings about it.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Checked {
    pub model: CheckedModel,
    pub report: Report,
}

/// Why a model's expressions do not make sense. The report has at least one error.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct CheckError {
    pub report: Report,
}

impl fmt::Display for CheckError {
    /// Writes one line for each error, followed by its hint if it has one, and a last line
    /// if some errors were left out.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.report.write_errors(f)
    }
}

impl std::error::Error for CheckError {}

/// Finds the type of every part of the model's expressions, and what does not fit.
///
/// # Errors
///
/// Returns everything found, if any of it is an error.
pub fn check(model: ResolvedModel) -> Result<Checked, CheckError> {
    check_with(model, &CheckLimits::default())
}

/// Like [`check`], with other limits.
///
/// # Errors
///
/// Returns everything found, if any of it is an error.
pub fn check_with(model: ResolvedModel, limits: &CheckLimits) -> Result<Checked, CheckError> {
    let mut sink = Sink::new(limits.max_errors().get(), limits.max_warnings());
    let mut known = Known::default();
    let mut groups = Vec::new();
    for id in model.datasets() {
        let Some(dataset) = model.dataset(id) else {
            continue;
        };
        let mut fields = Vec::new();
        let start = groups.len();
        for (id, field) in model.fields_of(id).zip(dataset.fields()) {
            let mut one = One {
                known: &known,
                sink: &mut sink,
                owner: Owner::Field(id),
                source: field.expression().sql(),
                subject: Subject::field(dataset, field),
            };
            let found = one.expression(model.field_expression(id));
            let (types, seen) = one.types(field.datatype(), found.as_ref());
            let has_type = field.datatype().is_some();
            let mut column = found.as_ref().and_then(|it| it.column.clone());
            if has_type {
                column = None;
            }
            let of_constants = found
                .as_ref()
                .map_or(Failure::Unknown, |it| it.of_constants);
            let (expression, needs) = split(found);
            groups.push(Group::of_owner(
                Owner::Field(id),
                field.span(),
                field.datatype(),
                seen,
                needs,
            ));
            fields.push(CheckedField {
                types,
                seen,
                of_constants,
                column,
                expression: expression.map(|it| it.0),
            });
        }
        require::keep_order(&mut groups[start..], dataset.span().start.offset);
        known.fields.push(fields);
    }
    for id in model.datasets() {
        let Some(dataset) = model.dataset(id) else {
            continue;
        };
        let start = groups.len();
        let metrics = model.metrics_of(id).zip(dataset.metrics());
        let metrics = metrics.map(|(id, metric)| {
            let subject = Subject::dataset_metric(dataset, metric);
            let id = MetricId::Dataset(id);
            let expression = model.metric_expression(id);
            let (metric, group) = check_metric(&known, &mut sink, metric, expression, id, subject);
            groups.push(group);
            metric
        });
        let metrics = metrics.collect();
        require::keep_order(&mut groups[start..], dataset.span().start.offset);
        known.dataset_metrics.push(metrics);
    }
    let start = groups.len();
    let metrics = model.model_metrics().zip(model.model().metrics());
    let metrics = metrics.map(|(id, metric)| {
        let subject = Subject::model_metric(metric);
        let id = MetricId::Model(id);
        let expression = model.metric_expression(id);
        let (metric, group) = check_metric(&known, &mut sink, metric, expression, id, subject);
        groups.push(group);
        metric
    });
    let metrics = metrics.collect();
    require::keep_order(&mut groups[start..], 0);
    known.metrics = metrics;

    let requirements = require::all(&model, &known, groups, &mut sink);
    let failed = sink.failed();
    let report = sink.finish();
    if failed {
        return Err(CheckError { report });
    }
    let model = CheckedModel::new(Inner {
        resolved: model,
        known,
        requirements,
    });
    Ok(Checked { model, report })
}

/// Checks one expression.
struct One<'a> {
    known: &'a Known,
    sink: &'a mut Sink,
    owner: Owner,
    /// `None` if there is only text for single dialects.
    source: Option<&'a SourceText>,
    subject: Subject,
}

fn check_metric(
    known: &Known,
    sink: &mut Sink,
    metric: &Metric,
    expression: Option<&ResolvedExpression>,
    id: MetricId,
    subject: Subject,
) -> (CheckedMetric, Group) {
    let mut one = One {
        known,
        sink,
        owner: Owner::Metric(id),
        source: metric.expression().sql(),
        subject,
    };
    let found = one.expression(expression);
    let (types, seen) = one.types(metric.datatype(), found.as_ref());
    let (expression, needs) = split(found);
    let (expression, outcome) = expression.unzip();
    let group = Group::of_owner(
        Owner::Metric(id),
        metric.span(),
        metric.datatype(),
        seen,
        needs,
    );
    let metric = CheckedMetric {
        types,
        seen,
        expression,
        outcome: outcome.flatten().unwrap_or_else(Outcome::unread),
    };
    (metric, group)
}

/// What the parts of an expression need.
type Needs = (Vec<Noted>, Vec<Use>);

/// The expression and the outcome of a metric, and what its parts need.
fn split(found: Option<Walked>) -> (Option<(Checking, Option<Outcome>)>, Option<Needs>) {
    match found {
        Some(it) => (Some((it.checking, it.outcome)), Some((it.noted, it.uses))),
        None => (None, None),
    }
}

impl One<'_> {
    fn push(&mut self, source: &SourceText, problem: Problem) {
        let found = diagnostic(problem, Severity::Error, source, &self.subject);
        self.sink.push(found);
    }

    fn expression(&mut self, expression: Option<&ResolvedExpression>) -> Option<Walked> {
        let source = self.source?;
        let Some(ResolvedExpression::Portable(sql)) = expression else {
            return None;
        };
        let mut found = walk(sql, source.as_str(), self.known, self.owner);
        for fault in std::mem::take(&mut found.faults) {
            let problem = fault.into_problem(|range| place(source, range).0);
            self.push(source, problem);
        }
        Some(found)
    }

    /// Compares the declared type with the one that the expression has, and gives also what
    /// a use of the declaration sees.
    fn types(
        &mut self,
        declared: Option<DataType>,
        found: Option<&Walked>,
    ) -> (TypeEvidence, Typed) {
        let typed = found.map_or(Typed::UNKNOWN, |it| it.checking.typed());
        let inferred = typed.value_type;
        let families = (
            declared.and_then(|it| ValueType::declared(it).family()),
            inferred.family(),
        );
        if let (Some(source), Some(datatype), (Some(claimed), Some(found))) =
            (self.source, declared, families)
            && claimed != found
        {
            let message = format!(
                "`datatype` is `{datatype}`, but the expression gives {}",
                found.a()
            );
            let range = 0..source.as_str().len();
            self.push(
                source,
                Problem::new(Code::WrongDeclaredType, range, message),
            );
        }
        let types = TypeEvidence { declared, inferred };
        (types, typed.declared_as(declared))
    }
}
