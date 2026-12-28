//! What a query needs to compute a metric, or why none can.

use std::collections::BTreeSet;
use std::sync::Arc;

use semaform_model::{Related, Severity};

use super::context::CallKind;
use super::empty::Empty;
use super::model::{CheckedMetric, CheckedModel, ExprId, Owner, Stage};
use super::parts::{Part, Role, parts};
use super::walk::Walk;
use crate::error::{Code, Diagnostic, Subject};
use crate::place;
use crate::resolve::diagnostic;
use crate::resolve::ids::{DatasetId, DatasetMetricId, FieldId, MetricId};
use crate::resolve::resolved::{ResolvedExpression, Target};
use crate::resolve::scope::Problem;
use crate::tree::{Arguments, Call, Expr, ExprKind};

/// Whether a query can use a metric.
///
/// There may be more later. Refuse one that you do not know.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub enum Queryable<'a> {
    /// The query computes each of these apart from the others, and then combines them.
    Yes(&'a [Component]),
    /// At least one reason, in the order written. What was not read could add more.
    No(&'a [Blocker]),
    /// No reason is known, but something that the metric reaches is only text for single
    /// dialects, which was not read.
    Unknown,
}

/// What is aggregated over the rows of one dataset, before anything else is joined.
///
/// Its results can be grouped by a field of another dataset only if
/// [`ResolvedModel::path`](crate::ResolvedModel::path) finds the way there from `home`.
/// Refuse any other query, since rows could be counted several times.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Component {
    pub home: DatasetId,
    pub source: ComponentSource,
    /// What it gives for a group without any of its rows. That is not the same as whether
    /// it can be null.
    pub empty_input: EmptyInput,
    /// The fields read, directly or through a dataset's metric, that contain a window. Each
    /// has to be computed over the whole source first. Writing its expression into the
    /// aggregate would give another result.
    ///
    /// All uses of a dataset's metric share one list.
    pub windowed_fields: Arc<[FieldId]>,
}

/// There may be more later. Refuse one that you do not know.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ComponentSource {
    /// The whole expression of a dataset's metric.
    Metric(DatasetMetricId),
    /// The call of an aggregate in a model's metric.
    Aggregate(ExprId),
    /// `AGG(dataset.metric)` in a model's metric.
    Evaluated {
        call: ExprId,
        metric: DatasetMetricId,
    },
}

/// The value of a component for a group that has none of its rows.
///
/// There may be more later. Treat one that you do not know like `Unknown`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum EmptyInput {
    Null,
    Zero,
    /// Neither is certain. Evaluate the component's expression, or that of the dataset's
    /// metric it refers to, with the value over no rows for each aggregate. The result can
    /// still be null.
    Evaluate,
    /// It depends on something that is not known here. Ask the warehouse, or refuse.
    Unknown,
}

/// A reason why no query can use a metric.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Blocker {
    pub kind: BlockerKind,
    pub at: ExprId,
}

/// There may be more later.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum BlockerKind {
    /// A field outside every aggregate, as in `SUM(orders.amount) * customers.rate`.
    UnaggregatedField,
    /// A window function.
    Window,
    /// An aggregate whose arguments read no dataset, as in `COUNT(*)`.
    NoHomeDataset,
    /// An aggregate whose arguments read several datasets.
    SeveralHomeDatasets,
    /// The metric has no aggregate.
    NoAggregate,
    /// `AGG` of a metric that is blocked.
    BlockedMetric,
}

impl BlockerKind {
    /// Those that a query has to report before others come first.
    fn rank(self) -> u8 {
        match self {
            Self::UnaggregatedField => 0,
            Self::Window => 1,
            Self::NoHomeDataset | Self::SeveralHomeDatasets => 2,
            Self::NoAggregate | Self::BlockedMetric => 3,
        }
    }

    fn message(self) -> &'static str {
        match self {
            Self::UnaggregatedField => {
                "no query can use this metric, because this field is outside every aggregate"
            }
            Self::Window => "no query can use this metric, because it has a window function",
            Self::NoHomeDataset => {
                "no query can use this metric, because the arguments of this aggregate read \
                 no dataset"
            }
            Self::SeveralHomeDatasets => {
                "no query can use this metric, because the arguments of this aggregate read \
                 several datasets"
            }
            Self::NoAggregate => "no query can use this metric, because it has no aggregate",
            Self::BlockedMetric => {
                "no query can use this metric, because none can use the one in this `AGG`"
            }
        }
    }
}

impl Blocker {
    #[must_use]
    pub fn code(&self) -> Code {
        match self.kind {
            BlockerKind::UnaggregatedField => Code::UnaggregatedField,
            BlockerKind::Window => Code::WindowInMetric,
            BlockerKind::NoHomeDataset => Code::NoHomeDataset,
            BlockerKind::SeveralHomeDatasets => Code::SeveralHomeDatasets,
            BlockerKind::NoAggregate => Code::NoAggregate,
            BlockerKind::BlockedMetric => Code::BlockedMetric,
        }
    }

    /// The error that the specification has for this. `None` if it has none.
    #[must_use]
    pub fn specification_code(&self) -> Option<&'static str> {
        match self.kind {
            BlockerKind::UnaggregatedField => Some("E_UNAGGREGATED_FINER_GRAIN_REFERENCE"),
            BlockerKind::Window => Some("E_DEFERRED_WINDOWED_METRIC"),
            BlockerKind::NoHomeDataset | BlockerKind::SeveralHomeDatasets => {
                Some("E_AMBIGUOUS_MEASURE_GRAIN")
            }
            BlockerKind::NoAggregate | BlockerKind::BlockedMetric => None,
        }
    }

    /// An error to show if something needs the metric. `None` for another model.
    #[must_use]
    pub fn diagnostic(&self, model: &CheckedModel) -> Option<Diagnostic> {
        let Owner::Metric(id) = self.at.owner() else {
            return None;
        };
        let part = model.expr(self.at)?;
        let resolved = model.resolved();
        let metric = resolved.metric(id)?;
        let subject = match id {
            MetricId::Dataset(id) => {
                Subject::dataset_metric(resolved.dataset(id.dataset())?, metric)
            }
            MetricId::Model(_) => Subject::model_metric(metric),
        };
        let mut problem = Problem::new(self.code(), part.range(), self.kind.message());
        if self.kind == BlockerKind::NoHomeDataset {
            problem.hint = Some(self.hint(model)?.to_owned());
        }
        problem.related.extend(self.reason(model));
        let source = metric.expression().sql()?;
        Some(diagnostic(problem, Severity::Error, source, &subject))
    }

    /// How to give an aggregate a home.
    fn hint(&self, model: &CheckedModel) -> Option<&'static str> {
        let Owner::Metric(id) = self.at.owner() else {
            return None;
        };
        let ResolvedExpression::Portable(sql) = model.resolved().metric_expression(id)? else {
            return None;
        };
        let call = model.expr(self.at)?;
        // Its arguments read no dataset, so these are all in the filter.
        let inside = parts(call);
        let datasets = inside.iter().filter_map(|it| match sql.target(it.expr) {
            Some(Target::Field(id)) => Some(id.dataset()),
            _ => None,
        });
        let datasets: BTreeSet<_> = datasets.collect();
        Some(if datasets.len() > 1 {
            "choose the one dataset whose rows are meant, and let the `FILTER` read only that one"
        } else {
            "give the dataset whose rows are meant a metric with this aggregate, and use it \
             as `AGG(dataset.metric)`"
        })
    }

    /// Why the metric in `AGG` is blocked.
    fn reason(&self, model: &CheckedModel) -> Option<Related> {
        if self.kind != BlockerKind::BlockedMetric {
            return None;
        }
        let ExprKind::Call(call) = model.expr(self.at)?.kind() else {
            return None;
        };
        let Owner::Metric(owner) = self.at.owner() else {
            return None;
        };
        let resolved = model.resolved();
        let ResolvedExpression::Portable(sql) = resolved.metric_expression(owner)? else {
            return None;
        };
        let Some(Target::DatasetMetric(id)) = sql.target(first_argument(call)?) else {
            return None;
        };
        let id = MetricId::Dataset(*id);
        let blocker = model.metric(id)?.primary_blocker()?;
        let source = resolved.metric(id)?.expression().sql()?;
        let (span, _) = place(source, model.expr(blocker.at)?.range());
        Some(Related {
            message: "the reason is here".to_owned(),
            span,
        })
    }
}

/// What a metric's expression comes to.
#[derive(Debug)]
pub(super) struct Outcome {
    components: Vec<Component>,
    blockers: Vec<Blocker>,
    /// The position of the blocker to report.
    primary: Option<usize>,
    /// Whether everything that the metric reaches was read.
    is_complete: bool,
    /// Of the whole metric.
    empty: Empty,
    /// The position of each aggregate and what it gives over no rows, in order.
    on_empty: Vec<(usize, EmptyInput)>,
}

impl Outcome {
    /// Of a metric that has only text for single dialects.
    pub(super) fn unread() -> Self {
        Self {
            components: Vec::new(),
            blockers: Vec::new(),
            primary: None,
            is_complete: false,
            empty: Empty::UNREAD,
            on_empty: Vec::new(),
        }
    }

    /// `empties` has one for each part.
    pub(super) fn of(walk: &Walk<'_>, empties: &[Empty]) -> Self {
        let is_aggregate = |index| walk.stage(index) == Stage::Aggregate;
        let is_call = |index| {
            let part: Option<&Part<'_>> = walk.parts.get(index);
            part.is_some_and(|it| matches!(it.expr.kind(), ExprKind::Call(_)))
        };
        let on_empty = empties.iter().enumerate();
        let mut found = Self {
            is_complete: true,
            empty: empties.first().copied().unwrap_or(Empty::UNREAD),
            on_empty: on_empty
                .filter(|(index, _)| is_aggregate(*index) && is_call(*index))
                .map(|(index, it)| (index, it.public()))
                .collect(),
            ..Self::unread()
        };
        let home = match walk.owner {
            Owner::Metric(MetricId::Dataset(id)) => Some(id),
            _ => None,
        };
        for index in 0..walk.parts.len() {
            found.add(walk, index, home.is_some());
        }
        if let Some(id) = home {
            found.components.push(Component {
                home: id.dataset(),
                source: ComponentSource::Metric(id),
                empty_input: found.empty.public(),
                windowed_fields: windowed_fields(walk, 0),
            });
        }
        let has_aggregate = walk.parts.iter().any(|it| match it.expr.kind() {
            ExprKind::Call(call) => CallKind::of(call) != CallKind::Scalar,
            _ => false,
        });
        if found.blockers.is_empty() && !has_aggregate {
            found.block(walk, 0, BlockerKind::NoAggregate);
        }
        // The first of equals.
        let blockers = found.blockers.iter().enumerate();
        let primary = blockers.min_by_key(|(_, it)| it.kind.rank());
        found.primary = primary.map(|it| it.0);
        found
    }

    fn block(&mut self, walk: &Walk<'_>, index: usize, kind: BlockerKind) {
        let at = ExprId::new(walk.owner, index);
        self.blockers.push(Blocker { kind, at });
    }

    /// Looks at one part. In a dataset's metric only windows can block.
    fn add(&mut self, walk: &Walk<'_>, index: usize, is_of_dataset: bool) {
        let Some(part) = walk.parts.get(index) else {
            return;
        };
        let context = walk.context(index);
        let call = match part.expr.kind() {
            ExprKind::Name(_) => {
                let Some(Target::Field(id)) = walk.target(part.expr) else {
                    return;
                };
                self.is_complete &= walk.known.field(*id).is_some_and(|it| it.stage().is_some());
                if !is_of_dataset && !context.in_aggregate && context.in_window.is_none() {
                    self.block(walk, index, BlockerKind::UnaggregatedField);
                }
                return;
            }
            ExprKind::Call(call) => call,
            _ => return,
        };
        match CallKind::of(call) {
            CallKind::Window => self.block(walk, index, BlockerKind::Window),
            CallKind::Aggregate if !is_of_dataset => {
                let mut homes = BTreeSet::new();
                for (role, parts) in walk.inside(index) {
                    if matches!(role, Role::Argument(_) | Role::WithinGroup) {
                        homes.extend(walk.datasets(parts).into_keys());
                    }
                }
                match (homes.pop_first(), homes.is_empty()) {
                    (None, _) => self.block(walk, index, BlockerKind::NoHomeDataset),
                    (Some(_), false) => {
                        self.block(walk, index, BlockerKind::SeveralHomeDatasets);
                    }
                    (Some(home), true) => self.components.push(Component {
                        home,
                        source: ComponentSource::Aggregate(ExprId::new(walk.owner, index)),
                        empty_input: self.on_empty(index).unwrap_or(EmptyInput::Unknown),
                        windowed_fields: windowed_fields(walk, index),
                    }),
                }
            }
            CallKind::Agg => {
                let name = first_argument(call);
                if let Some(Target::DatasetMetric(id)) = name.and_then(|it| walk.target(it)) {
                    self.evaluate(walk, index, *id);
                }
            }
            _ => {}
        }
    }

    /// `AGG` of a dataset's metric.
    fn evaluate(&mut self, walk: &Walk<'_>, index: usize, metric: DatasetMetricId) {
        let used = walk.known.metric(MetricId::Dataset(metric));
        match used.map(CheckedMetric::queryable) {
            Some(Queryable::Yes([component])) => self.components.push(Component {
                source: ComponentSource::Evaluated {
                    call: ExprId::new(walk.owner, index),
                    metric,
                },
                ..component.clone()
            }),
            Some(Queryable::No(_)) => self.block(walk, index, BlockerKind::BlockedMetric),
            _ => self.is_complete = false,
        }
    }

    pub(super) fn queryable(&self) -> Queryable<'_> {
        match (self.blockers.as_slice(), self.is_complete) {
            ([], true) => Queryable::Yes(&self.components),
            ([], false) => Queryable::Unknown,
            (blockers, _) => Queryable::No(blockers),
        }
    }

    pub(super) fn primary_blocker(&self) -> Option<&Blocker> {
        self.blockers.get(self.primary?)
    }

    pub(super) fn empty(&self) -> Empty {
        self.empty
    }

    /// `None` if the part is no aggregate.
    pub(super) fn on_empty(&self, index: usize) -> Option<EmptyInput> {
        let at = self.on_empty.binary_search_by_key(&index, |it| it.0).ok()?;
        self.on_empty.get(at).map(|it| it.1)
    }
}

fn first_argument(call: &Call) -> Option<&Expr> {
    match &call.arguments {
        Arguments::Ordinary(items) | Arguments::Distinct { items, .. } => items.first(),
        Arguments::Star(_) => None,
    }
}

/// The fields with a window that a part reads.
fn windowed_fields(walk: &Walk<'_>, index: usize) -> Arc<[FieldId]> {
    let end = walk.parts.get(index).map_or(index, |it| it.end);
    let parts = walk.parts.get(index..end).unwrap_or_default();
    let fields: BTreeSet<FieldId> = parts
        .iter()
        .filter_map(|it| match walk.target(it.expr) {
            Some(Target::Field(id)) => Some(*id),
            _ => None,
        })
        .filter(|id| {
            let field = walk.known.field(*id);
            field.is_some_and(|it| it.stage() == Some(Stage::Windowed))
        })
        .collect();
    fields.into_iter().collect()
}
