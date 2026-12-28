//! Finds what the names in a model's expressions refer to.

mod explain_path;
pub(crate) mod ids;
mod joins;
pub(crate) mod limits;
pub(crate) mod path;
pub(crate) mod resolved;
mod scope;
mod sink;
mod symbols;
mod walk;

use std::collections::HashSet;
use std::fmt;
use std::sync::Arc;

use semaform_model::{Expression, Metric, SemanticModel, Severity, SourceText};

use crate::error::{Code, Diagnostic, ParseError, Report, Subject};
use crate::names::SqlName;
use crate::parser;
use crate::place;
use crate::token::lex;
use crate::tree::{Expr, ExprKind};
use ids::{DatasetId, DatasetMetricId, FieldId, ModelId};
use joins::{Columns, Joins};
use limits::ResolveLimits;
use resolved::{Inner, Reference, ResolvedExpression, ResolvedModel, ResolvedSql, Target};
use scope::{Outcome, Problem, Resolver, Scope};
use sink::Sink;
use symbols::{Lookup, Member, Symbols};
use walk::{Found, walk};

/// A resolved model and any warnings about it.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Resolved {
    pub model: ResolvedModel,
    pub report: Report,
}

/// Why a model did not resolve. The report has at least one error.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct ResolveError {
    pub report: Report,
}

impl fmt::Display for ResolveError {
    /// Writes one line for each error, followed by its hint if it has one, and a last line
    /// if some errors were left out.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let all = self.report.diagnostics.iter();
        for (index, error) in all.filter(|it| it.severity == Severity::Error).enumerate() {
            if index > 0 {
                writeln!(f)?;
            }
            write!(f, "{error}")?;
            if let Some(hint) = &error.hint {
                write!(f, "\n  hint: {hint}")?;
            }
        }
        match self.report.omitted_errors {
            0 => Ok(()),
            1 => write!(f, "\n1 more error"),
            more => write!(f, "\n{more} more errors"),
        }
    }
}

impl std::error::Error for ResolveError {}

/// Parses every portable expression of a model and finds what its names refer to.
///
/// To keep the model if this fails, pass `Arc::clone(&model)`.
///
/// # Errors
///
/// Returns everything found, if any of it is an error.
pub fn resolve(model: Arc<SemanticModel>) -> Result<Resolved, ResolveError> {
    resolve_with(model, &ResolveLimits::default())
}

/// Like [`resolve`], with other limits.
///
/// # Errors
///
/// Returns everything found, if any of it is an error.
pub fn resolve_with(
    model: Arc<SemanticModel>,
    limits: &ResolveLimits,
) -> Result<Resolved, ResolveError> {
    let id = ModelId::new();
    let mut sink = Sink::new(limits.max_errors().get(), limits.max_warnings());
    let symbols = Symbols::build(&model, id, &mut sink);
    let columns = Columns::resolve(&model, id, &symbols, &mut sink);
    let joins = columns.and_then(|columns| {
        let links = joins::links(&model, &columns, id, limits.max_key_lookups(), &mut sink)?;
        Some(Joins::new(links, columns.keys))
    });
    let mut reader = Reader {
        model: &model,
        symbols: &symbols,
        sink,
        max_tokens: limits.max_tokens(),
        tokens_left: Some(limits.max_tokens()),
    };

    let mut fields = Vec::new();
    let mut dataset_metrics = Vec::new();
    for (index, dataset) in model.datasets().iter().enumerate() {
        let id = DatasetId { model: id, index };
        let read = |field| {
            let subject = Subject::field(dataset, field);
            reader.read(field.expression(), Scope::Field(id), &subject)
        };
        let resolved: Vec<_> = dataset.fields().iter().map(read).collect();
        let columns: Vec<_> = resolved.iter().map(only_column).collect();
        for (index, field) in dataset.fields().iter().enumerate() {
            let own = FieldId { dataset: id, index };
            let subject = Subject::field(dataset, field);
            let sql = resolved.get(index).and_then(portable);
            reader.warn_of_shadows(field.expression(), own, sql, &columns, &subject);
        }
        fields.push(all(resolved));
        let read = |(index, metric): (usize, &Metric)| {
            let own = DatasetMetricId { dataset: id, index };
            let subject = Subject::dataset_metric(dataset, metric);
            reader.read(metric.expression(), Scope::DatasetMetric(own), &subject)
        };
        dataset_metrics.push(all(dataset.metrics().iter().enumerate().map(read)));
    }
    let read = |metric| {
        let subject = Subject::model_metric(metric);
        reader.read(metric.expression(), Scope::Model, &subject)
    };
    let metrics = all(model.metrics().iter().map(read));

    let failed = reader.sink.failed();
    let report = reader.sink.finish();
    let (Some(fields), Some(dataset_metrics), Some(metrics), Some(joins), false) =
        (all(fields), all(dataset_metrics), metrics, joins, failed)
    else {
        return Err(ResolveError { report });
    };
    let model = ResolvedModel::new(Inner {
        id,
        model,
        fields,
        dataset_metrics,
        metrics,
        joins,
    });
    Ok(Resolved { model, report })
}

/// Everything, unless something is missing.
fn all<T>(items: impl IntoIterator<Item = Option<T>>) -> Option<Vec<T>> {
    // Runs through all items first, since reading one can report problems.
    let items: Vec<_> = items.into_iter().collect();
    items.into_iter().collect()
}

struct Reader<'a> {
    model: &'a SemanticModel,
    symbols: &'a Symbols,
    sink: Sink,
    max_tokens: usize,
    /// `None` once an expression had more. No other is read then.
    tokens_left: Option<usize>,
}

impl Reader<'_> {
    /// `None` if the expression does not parse or the model is too long. If a name has no target, that is reported,
    /// and the name has no reference.
    fn read(
        &mut self,
        expression: &Expression,
        scope: Scope,
        subject: &Subject,
    ) -> Option<ResolvedExpression> {
        let Some(source) = expression.sql() else {
            return Some(ResolvedExpression::DialectOnly);
        };
        let left = self.tokens_left?;
        // Parsed for each use, even if a YAML alias repeats it, so that no two expressions
        // share a node.
        let text = source.as_str();
        let parsed = lex(text).and_then(|tokens| {
            // The last one only marks the end.
            let count = tokens.len().saturating_sub(1);
            self.tokens_left = left.checked_sub(count);
            match self.tokens_left {
                Some(_) => parser::parse(text, tokens).map(Some),
                None => Ok(None),
            }
        });
        let expr = match parsed {
            Ok(Some(expr)) => expr,
            Ok(None) => {
                let problem = Problem::over_limit(self.max_tokens, 0..text.len());
                let diagnostic = diagnostic(problem, Severity::Error, source, subject);
                self.sink.push(diagnostic);
                return None;
            }
            Err(error) => {
                self.sink.push(syntax_error(error, source, subject));
                return None;
            }
        };
        let references = self.references(&expr, source, scope, subject);
        Some(ResolvedExpression::Portable(ResolvedSql::new(
            expr, references,
        )))
    }

    fn references(
        &mut self,
        expr: &Expr,
        source: &SourceText,
        scope: Scope,
        subject: &Subject,
    ) -> Vec<Reference> {
        let resolver = Resolver {
            model: self.model,
            symbols: self.symbols,
            scope,
        };
        let mut references = Vec::new();
        let mut reported = HashSet::new();
        for found in walk(expr) {
            match (resolver.resolve(&found), &found) {
                (
                    Outcome::Target(target),
                    Found::Name { node, .. } | Found::DateUnit { node, .. },
                ) => references.push(Reference::new((*node).clone(), target)),
                (Outcome::Problem(problem), _) => {
                    if reported.insert(key(&problem, &found)) {
                        let diagnostic = diagnostic(problem, Severity::Error, source, subject);
                        self.sink.push(diagnostic);
                    }
                }
                (Outcome::Target(_) | Outcome::Nothing, _) => {}
            }
        }
        references
    }

    /// Warns where a field names a column, but another field with the same name was
    /// probably meant.
    fn warn_of_shadows(
        &mut self,
        expression: &Expression,
        own: FieldId,
        sql: Option<&ResolvedSql>,
        columns: &[Definition],
        subject: &Subject,
    ) {
        let Some(source) = expression.sql() else {
            return;
        };
        let mut warned = HashSet::new();
        for reference in sql.map_or(&[][..], ResolvedSql::references) {
            let Target::SourceColumn(column) = &reference.target else {
                continue;
            };
            let name = SqlName::written(column);
            let Lookup::Found(Member::Field(other)) = self.symbols.member(own.dataset, &name)
            else {
                continue;
            };
            let is_same = match columns.get(other.index) {
                None | Some(Definition::Unknown) => true,
                Some(Definition::Column(column)) => *column == name,
                Some(Definition::Computed) => false,
            };
            if other == own || is_same || !warned.insert(name) {
                continue;
            }
            let problem = Problem::shadow(column, reference.name.range());
            let diagnostic = diagnostic(problem, Severity::Warning, source, subject);
            self.sink.push(diagnostic);
        }
    }
}

/// What a field is, to tell whether its name could mislead.
enum Definition {
    /// Not portable, or it does not parse.
    Unknown,
    /// Just this column.
    Column(SqlName),
    Computed,
}

fn only_column(field: &Option<ResolvedExpression>) -> Definition {
    let Some(sql) = portable(field) else {
        return Definition::Unknown;
    };
    match sql.expr().kind() {
        ExprKind::Name(name) => match name.parts.as_slice() {
            [column] => Definition::Column(SqlName::written(column)),
            _ => Definition::Computed,
        },
        _ => Definition::Computed,
    }
}

fn portable(expression: &Option<ResolvedExpression>) -> Option<&ResolvedSql> {
    match expression {
        Some(ResolvedExpression::Portable(sql)) => Some(sql),
        _ => None,
    }
}

/// What makes two problems of one expression the same.
fn key(problem: &Problem, found: &Found<'_>) -> (Code, bool, Vec<SqlName>, Option<usize>) {
    let parts =
        |name: &crate::tree::QualifiedName| name.parts.iter().map(SqlName::written).collect();
    match found {
        Found::Name {
            name, inside_agg, ..
        } => (problem.code, *inside_agg, parts(name), None),
        Found::DateUnit { name, .. } => (problem.code, false, parts(name), None),
        // Calls are told apart by their place.
        Found::Quoted { written, .. } => {
            (problem.code, false, Vec::new(), Some(written.range.start))
        }
        Found::Agg { range, .. } | Found::Metric { range, .. } => {
            (problem.code, false, Vec::new(), Some(range.start))
        }
    }
}

fn diagnostic(
    problem: Problem,
    severity: Severity,
    source: &SourceText,
    subject: &Subject,
) -> Diagnostic {
    let (span, span_is_exact) = place(source, problem.range.clone());
    Diagnostic {
        code: problem.code,
        severity,
        message: problem.message,
        subject: subject.clone(),
        range: Some(problem.range),
        span,
        span_is_exact,
        related: problem.related,
        hint: problem.hint,
    }
}

fn syntax_error(error: ParseError, source: &SourceText, subject: &Subject) -> Diagnostic {
    let problem = Problem {
        code: error.code,
        range: error.range,
        message: error.message,
        hint: error.hint,
        related: Vec::new(),
    };
    diagnostic(problem, Severity::Error, source, subject)
}
