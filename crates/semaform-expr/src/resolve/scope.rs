//! What a name means where it is written, and what to say if it means nothing.

use std::ops::Range;

use semaform_model::{Field, Related, SemanticModel};

use super::ids::{DatasetId, FieldId};
use super::resolved::{DatePart, Target};
use super::symbols::{Lookup, Member, Symbols};
use super::walk::{AggProblem, Found};
use crate::error::Code;
use crate::names::{SqlName, as_written, excerpt, is_too_long, reference_to};
use crate::tree::{Ident, QualifiedName};

/// Whose expression it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Scope {
    Field(DatasetId),
    DatasetMetric(DatasetId),
    Model,
}

/// What is wrong with part of an expression.
#[derive(Debug)]
pub(crate) struct Problem {
    pub(crate) code: Code,
    pub(crate) range: Range<usize>,
    pub(crate) message: String,
    pub(crate) hint: Option<String>,
    pub(crate) related: Vec<Related>,
}

impl Problem {
    fn new(code: Code, range: Range<usize>, message: impl Into<String>) -> Self {
        Self {
            code,
            range,
            message: message.into(),
            hint: None,
            related: Vec::new(),
        }
    }

    /// A field uses a column that has the name of another field.
    pub(crate) fn shadow(column: &Ident, range: Range<usize>) -> Self {
        let message = format!(
            "`{0}` is the source column, not the field `{0}`",
            excerpt(&as_written(column))
        );
        Self::new(Code::ShadowedField, range, message)
    }

    /// Suggests what to write instead, if that is known and can be shown whole.
    fn write(mut self, instead: Option<String>) -> Self {
        let instead = instead.filter(|it| excerpt(it) == *it);
        self.hint = instead.map(|it| format!("write `{it}`"));
        self
    }
}

/// What came of a name.
#[derive(Debug)]
pub(crate) enum Outcome {
    Target(Target),
    Problem(Problem),
    /// Nothing to say: it is no name, or its declaration has been reported.
    Nothing,
}

impl From<Problem> for Outcome {
    fn from(problem: Problem) -> Self {
        Self::Problem(problem)
    }
}

pub(crate) struct Resolver<'a> {
    pub(crate) model: &'a SemanticModel,
    pub(crate) symbols: &'a Symbols,
    pub(crate) scope: Scope,
}

impl Resolver<'_> {
    pub(crate) fn resolve(&self, found: &Found<'_>) -> Outcome {
        match found {
            Found::Name {
                inside_agg: true, ..
            } if matches!(self.scope, Scope::Field(_)) => Outcome::Nothing,
            Found::Name {
                node,
                name,
                inside_agg,
            } => self.name(name, node.range(), *inside_agg),
            Found::DateUnit { node, name } => date_unit(name, node.range()),
            Found::Agg { range, problem } => self.agg(range.clone(), *problem),
            Found::Metric {
                range,
                can_drop_name,
            } => {
                let message =
                    "`METRIC` cannot be called: an entry in `metrics` is a metric already";
                let mut problem = Problem::new(Code::ReservedMetric, range.clone(), message);
                problem.hint = can_drop_name.then(|| "leave out the word `METRIC`".to_owned());
                problem.into()
            }
        }
    }

    fn agg(&self, range: Range<usize>, problem: Option<AggProblem>) -> Outcome {
        let takes = match self.scope {
            Scope::Field(_) => {
                let message = "`AGG` can be used only in metrics";
                return Problem::new(Code::MisplacedAgg, range, message).into();
            }
            Scope::DatasetMetric(_) => {
                "`AGG` in a dataset's metric takes one measure of the source, as in \
                 `AGG(source.total)`"
            }
            Scope::Model => {
                "`AGG` in the model's metrics takes one metric of a dataset, as in \
                 `AGG(orders.total)`"
            }
        };
        let message = match problem {
            None => return Outcome::Nothing,
            Some(AggProblem::Argument) => takes.to_owned(),
            Some(AggProblem::Distinct) => "`AGG` does not take `DISTINCT`".to_owned(),
            Some(AggProblem::Clause(clause)) => format!("`AGG` does not take `{clause}`"),
        };
        Problem::new(Code::MisplacedAgg, range, message).into()
    }

    fn name(&self, name: &QualifiedName, range: Range<usize>, inside_agg: bool) -> Outcome {
        match self.scope {
            Scope::Field(dataset) => self.in_field(dataset, name, range),
            Scope::DatasetMetric(dataset) if inside_agg => {
                self.source_measure(dataset, name, range)
            }
            Scope::DatasetMetric(dataset) => self.in_dataset_metric(dataset, name, range),
            Scope::Model => Outcome::Nothing,
        }
    }

    fn in_field(&self, dataset: DatasetId, name: &QualifiedName, range: Range<usize>) -> Outcome {
        let column = match name.parts.as_slice() {
            [column] => column,
            parts => {
                let message = format!(
                    "`{}` has a qualifier, but a field uses the columns of its dataset's \
                     source by their names alone",
                    show(name)
                );
                let instead = match parts {
                    [qualifier, column]
                        if is_source(qualifier) || self.names(qualifier, dataset) =>
                    {
                        Some(as_written(column))
                    }
                    _ => None,
                };
                let problem = Problem::new(Code::WrongQualifier, range, message);
                return problem.write(instead).into();
            }
        };
        match too_long(column) {
            Some(problem) => problem.into(),
            None => Outcome::Target(Target::SourceColumn(column.clone())),
        }
    }

    fn in_dataset_metric(
        &self,
        dataset: DatasetId,
        name: &QualifiedName,
        range: Range<usize>,
    ) -> Outcome {
        let field = match name.parts.as_slice() {
            [field] => field,
            [qualifier, column] if is_source(qualifier) => {
                return self.source_name(dataset, column, range, Target::SourceColumn);
            }
            parts => return self.wrong_qualifier(dataset, name, parts, range).into(),
        };
        let key = SqlName::written(field);
        match self.symbols.member(dataset, &key) {
            Lookup::Found(Member::Field(id)) => Outcome::Target(Target::Field(id)),
            Lookup::Found(Member::Metric(_)) => sibling_metric(name, range).into(),
            Lookup::Reported => Outcome::Nothing,
            Lookup::Missing => {
                if let Some(problem) = too_long(field) {
                    return problem.into();
                }
                let near = self.near_field(dataset, &key);
                let instead = near.or_else(|| self.source_column(dataset, field));
                let message = format!("the dataset declares no field `{}`", show(name));
                Problem::new(Code::UnknownField, range, message)
                    .write(instead)
                    .into()
            }
        }
    }

    /// The argument of `AGG` in a dataset's metric.
    fn source_measure(
        &self,
        dataset: DatasetId,
        name: &QualifiedName,
        range: Range<usize>,
    ) -> Outcome {
        let mut instead = None;
        match name.parts.as_slice() {
            [qualifier, measure] if is_source(qualifier) => {
                return self.source_name(dataset, measure, range, Target::SourceMeasure);
            }
            [measure] => match self.symbols.member(dataset, &SqlName::written(measure)) {
                Lookup::Found(Member::Metric(_)) => return sibling_metric(name, range).into(),
                Lookup::Reported => return Outcome::Nothing,
                Lookup::Found(Member::Field(_)) => {}
                Lookup::Missing => instead = self.source_column(dataset, measure),
            },
            _ => {}
        }
        let message = format!(
            "`{}` is not a measure of the source, which is written as in `source.total`",
            show(name)
        );
        Problem::new(Code::WrongQualifier, range, message)
            .write(instead)
            .into()
    }

    /// A column or measure after the qualifier `source`.
    fn source_name(
        &self,
        dataset: DatasetId,
        column: &Ident,
        range: Range<usize>,
        target: fn(Ident) -> Target,
    ) -> Outcome {
        let field = match self.symbols.member(dataset, &SqlName::source()) {
            Lookup::Found(Member::Field(field)) => field,
            Lookup::Reported => return Outcome::Nothing,
            Lookup::Found(Member::Metric(_)) | Lookup::Missing => {
                return match too_long(column) {
                    Some(problem) => problem.into(),
                    None => Outcome::Target(target(column.clone())),
                };
            }
        };
        let message = "`source` is a field of this dataset, so its metrics cannot use columns \
                       or measures of the source";
        let mut problem = Problem::new(Code::SourceIsField, range, message);
        problem
            .related
            .extend(self.field(field).map(|field| Related {
                message: "the field".to_owned(),
                span: field.name().span,
            }));
        problem.into()
    }

    /// A dataset's metric uses a qualifier other than `source`.
    fn wrong_qualifier(
        &self,
        dataset: DatasetId,
        name: &QualifiedName,
        parts: &[Ident],
        range: Range<usize>,
    ) -> Problem {
        let near_dataset = |qualifier| self.symbols.near_dataset(&SqlName::written(qualifier));
        let (rule, instead) = match parts {
            [qualifier, member] if near_dataset(qualifier) == Some(dataset) => (
                "a dataset's metric uses its own fields without a qualifier",
                self.near_field(dataset, &SqlName::written(member)),
            ),
            [qualifier, _] if near_dataset(qualifier).is_some() => (
                "a metric that uses another dataset belongs in the model's `metrics`",
                None,
            ),
            [qualifier, column] if SqlName::written(qualifier).loose().is("SOURCE") => (
                "in quotes, `source` must be in upper case",
                self.source_column(dataset, column),
            ),
            _ => (
                "a dataset's metric uses `field`, or `source.column` for a source column",
                None,
            ),
        };
        let message = format!("`{}` cannot be used here: {rule}", show(name));
        Problem::new(Code::WrongQualifier, range, message).write(instead)
    }

    /// How to write the field that a name misses only by case or quotes.
    fn near_field(&self, dataset: DatasetId, name: &SqlName) -> Option<String> {
        match self.symbols.near_member(dataset, name)? {
            Member::Field(id) => reference_to(&self.field(id)?.name().value),
            Member::Metric(_) => None,
        }
    }

    /// How a dataset's metric uses a source column, if it can.
    fn source_column(&self, dataset: DatasetId, column: &Ident) -> Option<String> {
        match self.symbols.member(dataset, &SqlName::source()) {
            Lookup::Found(Member::Field(_)) | Lookup::Reported => None,
            _ => Some(format!("source.{}", as_written(column))),
        }
    }

    fn field(&self, id: FieldId) -> Option<&Field> {
        let dataset = self.model.datasets().get(id.dataset.index)?;
        dataset.fields().get(id.index)
    }

    /// Whether a qualifier names this dataset.
    fn names(&self, qualifier: &Ident, dataset: DatasetId) -> bool {
        self.symbols.near_dataset(&SqlName::written(qualifier)) == Some(dataset)
    }
}

/// Whether a qualifier means the dataset's source, where that has a meaning.
fn is_source(qualifier: &Ident) -> bool {
    SqlName::written(qualifier) == SqlName::source()
}

fn sibling_metric(name: &QualifiedName, range: Range<usize>) -> Problem {
    let message = format!(
        "`{}` is a metric, and a dataset's metric cannot use another one or itself",
        show(name)
    );
    Problem::new(Code::MisplacedMetric, range, message)
}

fn too_long(ident: &Ident) -> Option<Problem> {
    is_too_long(&ident.value).then(|| {
        let message = format!(
            "the name `{}` is over 128 characters",
            excerpt(&as_written(ident))
        );
        Problem::new(Code::NameTooLong, ident.range.clone(), message)
    })
}

fn date_unit(name: &QualifiedName, range: Range<usize>) -> Outcome {
    let (quoted_part, part) = match name.parts.as_slice() {
        [unit] => (unit.quoted, DatePart::named(&unit.value)),
        _ => (false, None),
    };
    match part {
        Some(part) if !quoted_part => Outcome::Target(Target::DatePart(part)),
        _ => {
            let message = format!("`{}` is not a unit of time", show(name));
            let mut problem = Problem::new(Code::UnknownDatePart, range, message);
            let units = "`year`, `quarter`, `month`, `week`, `day`, `hour`, `minute` or `second`";
            problem.hint = Some(format!("use {units}, without quotes"));
            problem.into()
        }
    }
}

/// The whole name, short enough for a message.
fn show(name: &QualifiedName) -> String {
    let parts: Vec<_> = name.parts.iter().map(as_written).collect();
    excerpt(&parts.join("."))
}
