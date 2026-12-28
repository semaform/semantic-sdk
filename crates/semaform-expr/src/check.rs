//! Finds what a model's expressions mean, and whether they make sense.

mod call;
pub(crate) mod function;
pub(crate) mod limits;
pub(crate) mod model;
mod parts;
pub(crate) mod types;
mod walk;

use std::fmt;

use semaform_model::{DataType, Severity, SourceText};

use crate::error::{Code, Report, Subject};
use crate::place;
use crate::resolve::diagnostic;
use crate::resolve::resolved::{ResolvedExpression, ResolvedModel};
use crate::resolve::scope::Problem;
use crate::resolve::sink::Sink;
use limits::CheckLimits;
use model::{CheckedField, CheckedModel, Checking, Inner};
use types::{TypeEvidence, ValueType};
use walk::walk;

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

/// Finds the type of every part of the model's fields, and what does not fit.
///
/// Not everything is checked yet: metrics are not looked at, and in a field, aggregates and
/// window functions have an unknown type.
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
    let mut fields = Vec::new();
    for id in model.datasets() {
        let Some(dataset) = model.dataset(id) else {
            continue;
        };
        let of_dataset = model.fields_of(id).zip(dataset.fields());
        let of_dataset = of_dataset.map(|(id, field)| {
            let subject = Subject::field(dataset, field);
            let source = field.expression().sql();
            let mut reporter = Reporter {
                sink: &mut sink,
                source,
                subject,
            };
            let expression = reporter.expression(model.field_expression(id));
            let types = reporter.types(field.datatype(), expression.as_ref());
            CheckedField { types, expression }
        });
        fields.push(of_dataset.collect());
    }
    let failed = sink.failed();
    let report = sink.finish();
    if failed {
        return Err(CheckError { report });
    }
    let model = CheckedModel::new(Inner {
        resolved: model,
        fields,
    });
    Ok(Checked { model, report })
}

/// Reports what is wrong with one expression.
struct Reporter<'a> {
    sink: &'a mut Sink,
    /// `None` if there is only text for single dialects.
    source: Option<&'a SourceText>,
    subject: Subject,
}

impl Reporter<'_> {
    fn push(&mut self, source: &SourceText, problem: Problem) {
        let found = diagnostic(problem, Severity::Error, source, &self.subject);
        self.sink.push(found);
    }

    fn expression(&mut self, expression: Option<&ResolvedExpression>) -> Option<Checking> {
        let source = self.source?;
        let Some(ResolvedExpression::Portable(sql)) = expression else {
            return None;
        };
        let (checking, faults) = walk(sql, source.as_str());
        for fault in faults {
            let problem = fault.into_problem(|range| place(source, range).0);
            self.push(source, problem);
        }
        Some(checking)
    }

    /// Compares the declared type with the one that the expression has.
    fn types(&mut self, declared: Option<DataType>, checking: Option<&Checking>) -> TypeEvidence {
        let inferred = checking.map_or(ValueType::Unknown, |it| it.typed().value_type);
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
        TypeEvidence { declared, inferred }
    }
}
