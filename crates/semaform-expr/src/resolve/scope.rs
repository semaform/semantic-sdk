//! What a name means where it is written, and what to say if it means nothing.

use std::ops::Range;

use semaform_model::{Field, Related, SemanticModel};

use super::ids::{DatasetId, DatasetMetricId, FieldId};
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
    DatasetMetric(DatasetMetricId),
    Model,
}

impl Scope {
    /// Whose source the expression can name.
    pub(crate) fn dataset(self) -> Option<DatasetId> {
        match self {
            Self::Field(id) => Some(id),
            Self::DatasetMetric(id) => Some(id.dataset()),
            Self::Model => None,
        }
    }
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
    pub(crate) fn new(code: Code, range: Range<usize>, message: impl Into<String>) -> Self {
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

    /// The expressions up to this one have too many tokens.
    pub(crate) fn over_limit(max_tokens: usize, range: Range<usize>) -> Self {
        let message = format!(
            "with this expression, those of the model have over {max_tokens} tokens \
             together, so it and the ones after it were not read"
        );
        Self::new(Code::ModelOverLimit, range, message)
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
            Found::Quoted {
                written,
                name,
                can_drop_name,
            } => {
                let message = format!(
                    "`{}` is no function, since no function has quotes",
                    excerpt(&as_written(written))
                );
                let mut problem =
                    Problem::new(Code::UnknownFunction, written.range.clone(), message);
                problem.hint = match *name {
                    "METRIC" => can_drop_name.then(|| "leave out the quoted word".to_owned()),
                    // It would be the next error.
                    "AGG" if matches!(self.scope, Scope::Field(_)) => None,
                    _ => Some(format!("write `{name}`")),
                };
                problem.into()
            }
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
        let outcome = self.meaning(name, range, inside_agg);
        match &outcome {
            Outcome::Nothing => return outcome,
            Outcome::Problem(it)
                if matches!(it.code, Code::WrongQualifier | Code::SourceIsField) =>
            {
                return outcome;
            }
            Outcome::Problem(_) | Outcome::Target(_) => {}
        }
        // Even a match can be too long, since a letter can be several in upper case.
        name.parts
            .iter()
            .find_map(too_long)
            .map_or(outcome, Outcome::Problem)
    }

    fn meaning(&self, name: &QualifiedName, range: Range<usize>, inside_agg: bool) -> Outcome {
        match self.scope {
            Scope::Field(dataset) => self.in_field(dataset, name, range),
            Scope::DatasetMetric(id) if inside_agg => self.source_measure(id.dataset, name, range),
            Scope::DatasetMetric(id) => self.in_dataset_metric(id.dataset, name, range),
            Scope::Model if inside_agg => self.dataset_metric(name, range),
            Scope::Model => self.in_model_metric(name, range),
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
        Outcome::Target(Target::SourceColumn(column.clone()))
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
            Lookup::Found(Member::Metric(id)) => self.sibling_metric(id, name, range).into(),
            Lookup::Reported => Outcome::Nothing,
            Lookup::Missing => {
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
                Lookup::Found(Member::Metric(id)) => {
                    return self.sibling_metric(id, name, range).into();
                }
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
                return Outcome::Target(target(column.clone()));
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

    fn in_model_metric(&self, name: &QualifiedName, range: Range<usize>) -> Outcome {
        let (dataset, field) = match name.parts.as_slice() {
            [name_alone] => return self.unqualified(name, name_alone, range),
            [qualifier, field] => match self.qualifying(qualifier, field, false) {
                Ok(dataset) => (dataset, field),
                Err(outcome) => return outcome,
            },
            _ => return too_many_parts(name, range).into(),
        };
        let key = SqlName::written(field);
        match self.symbols.member(dataset, &key) {
            Lookup::Found(Member::Field(id)) => Outcome::Target(Target::Field(id)),
            Lookup::Found(Member::Metric(_)) => {
                let message = format!("`{}` is a metric, which needs `AGG`", show(name));
                let instead = format!("AGG({})", whole(name));
                Problem::new(Code::MisplacedMetric, range, message)
                    .write(Some(instead))
                    .into()
            }
            Lookup::Reported => Outcome::Nothing,
            Lookup::Missing => {
                let near = self.symbols.near_member(dataset, &key);
                let near = near.filter(|it| matches!(it, Member::Field(_)));
                let message = format!(
                    "{} declares no field `{}`",
                    self.describe(dataset),
                    excerpt(&as_written(field))
                );
                Problem::new(Code::UnknownField, range, message)
                    .write(near.and_then(|it| self.reference(it)))
                    .into()
            }
        }
    }

    /// The argument of `AGG` in the model's metrics.
    fn dataset_metric(&self, name: &QualifiedName, range: Range<usize>) -> Outcome {
        let (dataset, metric) = match name.parts.as_slice() {
            [metric] => {
                let key = SqlName::written(metric);
                match self.symbols.model_metric(&key) {
                    Lookup::Found(_) => return self.model_metric(name, range, true).into(),
                    Lookup::Reported => return Outcome::Nothing,
                    Lookup::Missing => {}
                }
                let near = self.symbols.only_metric(&key).map(Member::Metric);
                let message = format!(
                    "`{}` needs the name of a dataset before it, as in `orders.total`",
                    show(name)
                );
                return Problem::new(Code::WrongQualifier, range, message)
                    .write(near.and_then(|it| self.reference(it)))
                    .into();
            }
            [qualifier, metric] => match self.qualifying(qualifier, metric, true) {
                Ok(dataset) => (dataset, metric),
                Err(outcome) => return outcome,
            },
            _ => return too_many_parts(name, range).into(),
        };
        let key = SqlName::written(metric);
        let message = match self.symbols.member(dataset, &key) {
            Lookup::Found(Member::Metric(id)) => {
                return Outcome::Target(Target::DatasetMetric(id));
            }
            Lookup::Reported => return Outcome::Nothing,
            Lookup::Found(Member::Field(_)) => {
                format!("`{}` is a field, and `AGG` takes a metric", show(name))
            }
            Lookup::Missing => {
                format!(
                    "{} declares no metric `{}`",
                    self.describe(dataset),
                    excerpt(&as_written(metric))
                )
            }
        };
        let near = self.symbols.near_member(dataset, &key);
        let near = near.filter(|it| matches!(it, Member::Metric(_)));
        Problem::new(Code::UnknownMetric, range, message)
            .write(near.and_then(|it| self.reference(it)))
            .into()
    }

    /// A name without a dataset in a model's metric, outside `AGG`.
    fn unqualified(&self, name: &QualifiedName, alone: &Ident, range: Range<usize>) -> Outcome {
        let key = SqlName::written(alone);
        let is_field = self.symbols.is_field(&key);
        // A metric is often named after the field it adds up. The field was meant then.
        if !is_field {
            match self.symbols.model_metric(&key) {
                Lookup::Found(_) => return self.model_metric(name, range, false).into(),
                Lookup::Reported => return Outcome::Nothing,
                Lookup::Missing => {}
            }
        }
        let field = self.symbols.only_field(&key).map(Member::Field);
        let field = field.and_then(|it| self.reference(it));
        let metric = self.symbols.only_metric(&key).map(Member::Metric);
        let metric = metric.filter(|_| !is_field);
        let metric = metric.and_then(|it| self.reference(it));
        let message = format!(
            "`{}` needs the name of a dataset before it, as in `orders.amount`",
            show(name)
        );
        Problem::new(Code::WrongQualifier, range, message)
            .write(field.or_else(|| metric.map(|it| format!("AGG({it})"))))
            .into()
    }

    /// A dataset's metric uses a metric of the same dataset.
    fn sibling_metric(
        &self,
        used: DatasetMetricId,
        name: &QualifiedName,
        range: Range<usize>,
    ) -> Problem {
        // Many metrics have the name of the column they add up. That was meant then.
        let own = name
            .parts
            .first()
            .filter(|_| self.scope == Scope::DatasetMetric(used));
        let instead = own.and_then(|column| self.source_column(used.dataset, column));
        let message = format!(
            "`{}` is a metric, and a dataset's metric cannot use another one or itself",
            show(name)
        );
        Problem::new(Code::MisplacedMetric, range, message).write(instead)
    }

    /// Something uses a metric of the model. A dataset's metric may have the same name.
    fn model_metric(&self, name: &QualifiedName, range: Range<usize>, inside_agg: bool) -> Problem {
        let key = name.parts.first().map(SqlName::written);
        let meant = key.and_then(|key| self.symbols.only_metric(&key));
        let meant = meant.and_then(|id| self.reference(Member::Metric(id)));
        let message = format!(
            "`{}` is a metric of the model, which no expression can use",
            show(name)
        );
        let instead = meant.map(|it| if inside_agg { it } else { format!("AGG({it})") });
        Problem::new(Code::MisplacedMetric, range, message).write(instead)
    }

    /// The dataset that a qualifier names, or what to say instead.
    fn qualifying(
        &self,
        qualifier: &Ident,
        member: &Ident,
        inside_agg: bool,
    ) -> Result<DatasetId, Outcome> {
        let key = SqlName::written(qualifier);
        match self.symbols.dataset(&key) {
            Lookup::Found(dataset) => return Ok(dataset),
            Lookup::Reported => return Err(Outcome::Nothing),
            Lookup::Missing => {}
        }
        let near = self.symbols.near_dataset(&key).and_then(|dataset| {
            let member = SqlName::written(member);
            self.symbols.near_member(dataset, &member)
        });
        let near = near.filter(|it| matches!(it, Member::Metric(_)) == inside_agg);
        let range = qualifier.range.start..member.range.end;
        let message = format!(
            "the model declares no dataset `{}`",
            excerpt(&as_written(qualifier))
        );
        Err(Problem::new(Code::UnknownDataset, range, message)
            .write(near.and_then(|it| self.reference(it)))
            .into())
    }

    /// How the model's metrics write a field or metric of a dataset.
    fn reference(&self, member: Member) -> Option<String> {
        let (dataset, index, is_field) = match member {
            Member::Field(id) => (id.dataset, id.index, true),
            Member::Metric(id) => (id.dataset, id.index, false),
        };
        let dataset = self.model.datasets().get(dataset.index)?;
        let name = if is_field {
            dataset.fields().get(index)?.name()
        } else {
            dataset.metrics().get(index)?.name()
        };
        let (dataset, name) = (
            reference_to(&dataset.name().value)?,
            reference_to(&name.value)?,
        );
        Some(format!("{dataset}.{name}"))
    }

    fn describe(&self, dataset: DatasetId) -> String {
        let dataset = self.model.datasets().get(dataset.index);
        let name = dataset.map_or("", |it| it.name().value.as_str());
        format!("the dataset `{}`", excerpt(name))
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
        let problem = |rule: &str| {
            let message = format!("`{}` cannot be used here: {rule}", show(name));
            Problem::new(Code::WrongQualifier, range.clone(), message)
        };
        let (rule, instead) = match parts {
            [qualifier, member] if near_dataset(qualifier) == Some(dataset) => {
                let (rule, instead) = self.own_member(dataset, member);
                return problem(&rule).write(instead);
            }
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
        problem(rule).write(instead)
    }

    /// Why a dataset's metric cannot use `member` after the name of its own dataset, and
    /// what to write instead.
    fn own_member(&self, dataset: DatasetId, member: &Ident) -> (String, Option<String>) {
        let key = SqlName::written(member);
        let shown = excerpt(&as_written(member));
        let near = self.near_field(dataset, &key);
        match self.symbols.member(dataset, &key) {
            Lookup::Found(Member::Metric(id)) => {
                // As in `sibling_metric`.
                let is_itself = self.scope == Scope::DatasetMetric(id);
                let column = is_itself.then(|| self.source_column(dataset, member));
                let rule = format!(
                    "`{shown}` is a metric, and a dataset's metric cannot use another one or itself"
                );
                (rule, column.flatten())
            }
            Lookup::Missing if near.is_none() => (
                format!("the dataset declares no field `{shown}`"),
                self.source_column(dataset, member),
            ),
            _ => (
                "a dataset's metric uses its own fields without a qualifier".to_owned(),
                near,
            ),
        }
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

fn too_many_parts(name: &QualifiedName, range: Range<usize>) -> Problem {
    let message = format!(
        "`{}` has too many parts: the model's metrics use names like `orders.amount`",
        show(name)
    );
    Problem::new(Code::WrongQualifier, range, message)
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

fn whole(name: &QualifiedName) -> String {
    let parts: Vec<_> = name.parts.iter().map(as_written).collect();
    parts.join(".")
}

/// The whole name, short enough for a message.
fn show(name: &QualifiedName) -> String {
    excerpt(&whole(name))
}
