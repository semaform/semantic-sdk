//! A model whose expressions have been checked.

use std::cmp::Reverse;
use std::sync::Arc;

use super::empty::Failure;
use super::function::Function;
use super::metric::{Blocker, EmptyInput, Outcome, Queryable};
use super::types::{Basis, Nullability, TypeEvidence, Typed, ValueType};
use crate::resolve::ids::{FieldId, MetricId};
use crate::resolve::resolved::ResolvedModel;
use crate::resolve::scope::Scope;
use crate::tree::{Expr, ExprKind};

/// A model whose expressions make sense, and what is known about each part of them.
///
/// Not everything is known: a source column has no type here, and text for single dialects
/// was not read. Clones are cheap and accept each other's ids.
#[derive(Clone, Debug)]
pub struct CheckedModel(Arc<Inner>);

#[derive(Debug)]
pub(super) struct Inner {
    pub(super) resolved: ResolvedModel,
    pub(super) known: Known,
}

/// What has been checked so far. Each kind of declaration uses only those before it.
#[derive(Debug, Default)]
pub(super) struct Known {
    /// For each dataset, one for each of its fields.
    pub(super) fields: Vec<Vec<CheckedField>>,
    pub(super) dataset_metrics: Vec<Vec<CheckedMetric>>,
    pub(super) metrics: Vec<CheckedMetric>,
}

impl Known {
    /// The id must be from the same model.
    pub(super) fn field(&self, id: FieldId) -> Option<&CheckedField> {
        self.fields.get(id.dataset.index)?.get(id.index)
    }

    /// The id must be from the same model.
    pub(super) fn metric(&self, id: MetricId) -> Option<&CheckedMetric> {
        match id {
            MetricId::Dataset(id) => {
                let metrics = self.dataset_metrics.get(id.dataset.index)?;
                metrics.get(id.index)
            }
            MetricId::Model(id) => self.metrics.get(id.index),
        }
    }
}

/// Whose expression it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Owner {
    Field(FieldId),
    Metric(MetricId),
}

impl Owner {
    /// Where names in the expression are looked up.
    pub(super) fn scope(self) -> Scope {
        match self {
            Self::Field(id) => Scope::Field(id.dataset()),
            Self::Metric(MetricId::Dataset(id)) => Scope::DatasetMetric(id),
            Self::Metric(MetricId::Model(_)) => Scope::Model,
        }
    }
}

/// A part of one expression of a [`CheckedModel`] and its clones.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ExprId {
    owner: Owner,
    /// A part, or after all parts, a beginning of a chain.
    index: usize,
}

impl ExprId {
    /// `index` is that of a part.
    pub(super) fn new(owner: Owner, index: usize) -> Self {
        Self { owner, index }
    }

    /// The field or metric that has the expression.
    #[must_use]
    pub fn owner(self) -> Owner {
        self.owner
    }
}

/// What is known about a part of an expression.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ExprFacts {
    pub value_type: ValueType,
    pub basis: Basis,
    pub nullability: Nullability,
    pub stage: Stage,
    /// The function of a call, and also of `EXTRACT` and `POSITION`.
    pub function: Option<Function>,
}

/// What a value is computed from.
///
/// There may be more later. Refuse one that you do not know.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Stage {
    /// No rows, as in `1 + 2`.
    Constant,
    /// One value for each row.
    Row,
    /// A call that aggregates rows, including `AGG`.
    Aggregate,
    /// A scalar expression over aggregates.
    Combined,
    /// A call with `OVER`, or an expression that contains one.
    Windowed,
    /// Both a row and an aggregate, as in `SUM(a) - a`.
    Mixed,
}

impl Stage {
    /// Of a scalar expression that reads what both of these read.
    pub(crate) fn with(self, other: Self) -> Self {
        let rank = |it: Self| match it {
            Self::Constant => 0,
            Self::Row => 1,
            Self::Aggregate | Self::Combined => 2,
            Self::Mixed => 3,
            Self::Windowed => 4,
        };
        match (rank(self), rank(other)) {
            (1, 2) | (2, 1) => Self::Mixed,
            (2, 0..=2) | (0, 2) => Self::Combined,
            (a, b) if a >= b => self,
            _ => other,
        }
    }
}

/// A field, and what its expression gives.
#[derive(Debug)]
pub struct CheckedField {
    pub(super) types: TypeEvidence,
    /// What a use of the field sees.
    pub(super) seen: Typed,
    /// Whether a constant in the expression can fail.
    pub(super) of_constants: Failure,
    /// `None` if there is only text for single dialects.
    pub(super) expression: Option<Checking>,
}

impl CheckedField {
    #[must_use]
    pub fn types(&self) -> &TypeEvidence {
        &self.types
    }

    /// What the field is computed from. `Windowed` means that a window runs over all rows
    /// of the source, so the field cannot be written into an aggregate. `None` if there is
    /// only text for single dialects.
    #[must_use]
    pub fn stage(&self) -> Option<Stage> {
        self.expression.as_ref().map(Checking::stage)
    }
}

/// A metric, and what its expression gives.
#[derive(Debug)]
pub struct CheckedMetric {
    pub(super) types: TypeEvidence,
    /// What a use of the metric sees.
    pub(super) seen: Typed,
    /// `None` if there is only text for single dialects.
    pub(super) expression: Option<Checking>,
    pub(super) outcome: Outcome,
}

impl CheckedMetric {
    #[must_use]
    pub fn types(&self) -> &TypeEvidence {
        &self.types
    }

    /// What a query needs to compute the metric, or why none can. A blocked metric is not
    /// an error in the model, so it is not in the report of `check`.
    #[must_use]
    pub fn queryable(&self) -> Queryable<'_> {
        self.outcome.queryable()
    }

    /// The reason that a query must report, by the order of the specification.
    #[must_use]
    pub fn primary_blocker(&self) -> Option<&Blocker> {
        self.outcome.primary_blocker()
    }
}

/// The facts about one expression.
#[derive(Debug)]
pub(super) struct Checking {
    /// Each part, before what it contains.
    pub(super) parts: Vec<Expr>,
    /// For each part, and then for the beginnings of chains.
    pub(super) facts: Vec<ExprFacts>,
    /// Each chain with several steps, and the position in `facts` of its first beginning.
    pub(super) chains: Vec<(usize, usize)>,
}

impl Checking {
    fn stage(&self) -> Stage {
        // An expression has at least one part.
        self.facts.first().map_or(Stage::Constant, |it| it.stage)
    }

    /// The type of the whole expression.
    pub(super) fn typed(&self) -> Typed {
        self.facts.first().map_or(Typed::UNKNOWN, |it| Typed {
            value_type: it.value_type,
            basis: it.basis,
        })
    }

    fn find(&self, part: &Expr) -> Option<usize> {
        // No two parts have the same range, and an outer part comes before an inner one.
        let place = |it: &Expr| (it.range().start, Reverse(it.range().end));
        let index = self.parts.binary_search_by_key(&place(part), place).ok()?;
        self.parts.get(index)?.is_same_node(part).then_some(index)
    }

    fn chain_step(&self, chain: usize, step: usize) -> Option<usize> {
        let ExprKind::Chain(it) = self.parts.get(chain)?.kind() else {
            return None;
        };
        let last = it.rest.len().checked_sub(1)?;
        if step >= last {
            return (step == last).then_some(chain);
        }
        let at = self.chains.binary_search_by_key(&chain, |it| it.0).ok()?;
        self.chains.get(at).map(|(_, first)| first + step)
    }
}

impl CheckedModel {
    pub(super) fn new(inner: Inner) -> Self {
        Self(Arc::new(inner))
    }

    #[must_use]
    pub fn resolved(&self) -> &ResolvedModel {
        &self.0.resolved
    }

    /// `None` for an id from another resolved model.
    #[must_use]
    pub fn field(&self, id: FieldId) -> Option<&CheckedField> {
        self.resolved().field(id)?;
        self.0.known.field(id)
    }

    /// `None` for an id from another resolved model.
    #[must_use]
    pub fn metric(&self, id: MetricId) -> Option<&CheckedMetric> {
        self.resolved().metric(id)?;
        self.0.known.metric(id)
    }

    fn checking(&self, owner: Owner) -> Option<&Checking> {
        match owner {
            Owner::Field(id) => self.field(id)?.expression.as_ref(),
            Owner::Metric(id) => self.metric(id)?.expression.as_ref(),
        }
    }

    /// Finds a part of the owner's expression.
    ///
    /// `None` unless `part` is from this very expression, or a clone of such a part. Also
    /// `None` for the unit in `DATEADD(day, …)`, which is not a value. The time it takes
    /// grows with the logarithm of the number of parts.
    #[must_use]
    pub fn expr_id(&self, owner: Owner, part: &Expr) -> Option<ExprId> {
        let index = self.checking(owner)?.find(part)?;
        Some(ExprId { owner, index })
    }

    /// The part of the tree. `None` for the beginning of a chain, which is no part of it,
    /// and for an id from another model.
    #[must_use]
    pub fn expr(&self, id: ExprId) -> Option<&Expr> {
        self.checking(id.owner)?.parts.get(id.index)
    }

    /// `None` for an id from another model.
    #[must_use]
    pub fn facts(&self, id: ExprId) -> Option<&ExprFacts> {
        self.checking(id.owner)?.facts.get(id.index)
    }

    /// What an aggregate gives over no rows, also `AGG`. `None` for any other part, and for
    /// an id from another model.
    #[must_use]
    pub fn on_empty(&self, id: ExprId) -> Option<EmptyInput> {
        let Owner::Metric(metric) = id.owner else {
            return None;
        };
        self.metric(metric)?.outcome.on_empty(id.index)
    }

    /// The beginning of a chain up to and including a step, counted from 0. In `a / b / c`,
    /// step 0 is `a / b`, and the last step is the chain itself. `None` for any other
    /// expression, and if there is no such step.
    #[must_use]
    pub fn chain_step(&self, chain: ExprId, step: usize) -> Option<ExprId> {
        let index = self.checking(chain.owner)?.chain_step(chain.index, step)?;
        Some(ExprId {
            owner: chain.owner,
            index,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::Stage::{self, *};

    #[test]
    fn stages_combine_in_any_order() {
        let cases = [
            (Constant, Constant, Constant),
            (Constant, Row, Row),
            (Constant, Aggregate, Combined),
            (Row, Row, Row),
            (Row, Aggregate, Mixed),
            (Row, Combined, Mixed),
            (Aggregate, Aggregate, Combined),
            (Aggregate, Combined, Combined),
            (Mixed, Aggregate, Mixed),
            (Mixed, Row, Mixed),
            (Mixed, Windowed, Windowed),
            (Windowed, Row, Windowed),
        ];
        for (a, b, both) in cases {
            assert_eq!((a.with(b), b.with(a)), (both, both), "{a:?} {b:?}");
        }
        assert_eq!(Stage::Constant.with(Combined), Combined);
    }
}
