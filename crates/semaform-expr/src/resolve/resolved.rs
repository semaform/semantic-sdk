//! A model whose names have meanings.

use std::sync::Arc;

use semaform_model::{Dataset, Field, Metric, Relationship, SemanticModel};

use super::ids::{
    DatasetId, DatasetMetricId, FieldId, KeyId, MetricId, ModelId, ModelMetricId, RelationshipId,
};
use super::joins::Joins;
use crate::tree::{Expr, Ident};

/// A model, and what every name in its portable expressions refers to.
///
/// Clones are cheap and accept each other's ids. Each call to
/// [`resolve`](crate::resolve) gives a model that accepts no other ids, even for the same
/// document, so an id kept from before an edit cannot lead to another field after it. To
/// find a declaration again, look for its name.
#[derive(Clone, Debug)]
pub struct ResolvedModel(Arc<Inner>);

#[derive(Debug)]
pub(super) struct Inner {
    pub(super) id: ModelId,
    pub(super) model: Arc<SemanticModel>,
    /// For each dataset, one for each of its fields.
    pub(super) fields: Vec<Vec<ResolvedExpression>>,
    pub(super) dataset_metrics: Vec<Vec<ResolvedExpression>>,
    pub(super) metrics: Vec<ResolvedExpression>,
    pub(super) joins: Joins,
}

impl ResolvedModel {
    pub(super) fn new(inner: Inner) -> Self {
        Self(Arc::new(inner))
    }

    #[must_use]
    pub fn model(&self) -> &SemanticModel {
        &self.0.model
    }

    /// The datasets, in the order declared.
    pub fn datasets(&self) -> impl Iterator<Item = DatasetId> {
        let model = self.0.id;
        (0..self.0.fields.len()).map(move |index| DatasetId { model, index })
    }

    /// The fields of each dataset in turn.
    pub fn fields(&self) -> impl Iterator<Item = FieldId> {
        self.datasets()
            .zip(&self.0.fields)
            .flat_map(|(dataset, fields)| {
                (0..fields.len()).map(move |index| FieldId { dataset, index })
            })
    }

    /// The fields of one dataset.
    pub(crate) fn fields_of(&self, dataset: DatasetId) -> impl Iterator<Item = FieldId> + use<> {
        let fields = self.own(dataset).and_then(|it| self.0.fields.get(it));
        (0..fields.map_or(0, Vec::len)).map(move |index| FieldId { dataset, index })
    }

    /// The metrics of one dataset.
    pub(crate) fn metrics_of(
        &self,
        dataset: DatasetId,
    ) -> impl Iterator<Item = DatasetMetricId> + use<> {
        let metrics = self
            .own(dataset)
            .and_then(|it| self.0.dataset_metrics.get(it));
        (0..metrics.map_or(0, Vec::len)).map(move |index| DatasetMetricId { dataset, index })
    }

    pub(crate) fn model_metrics(&self) -> impl Iterator<Item = ModelMetricId> + use<> {
        let model = self.0.id;
        (0..self.0.metrics.len()).map(move |index| ModelMetricId { model, index })
    }

    /// The metrics of each dataset in turn, and then those of the model.
    pub fn metrics(&self) -> impl Iterator<Item = MetricId> {
        let model = self.0.id;
        let of_datasets = self.datasets().zip(&self.0.dataset_metrics);
        let of_datasets = of_datasets.flat_map(|(dataset, metrics)| {
            (0..metrics.len())
                .map(move |index| MetricId::Dataset(DatasetMetricId { dataset, index }))
        });
        let of_model = 0..self.0.metrics.len();
        of_datasets
            .chain(of_model.map(move |index| MetricId::Model(ModelMetricId { model, index })))
    }

    /// `None` for an id from another resolved model.
    #[must_use]
    pub fn dataset(&self, id: DatasetId) -> Option<&Dataset> {
        self.model().datasets().get(self.own(id)?)
    }

    /// `None` for an id from another resolved model.
    #[must_use]
    pub fn field(&self, id: FieldId) -> Option<&Field> {
        self.dataset(id.dataset)?.fields().get(id.index)
    }

    /// `None` for an id from another resolved model.
    #[must_use]
    pub fn metric(&self, id: MetricId) -> Option<&Metric> {
        match id {
            MetricId::Dataset(id) => self.dataset(id.dataset)?.metrics().get(id.index),
            MetricId::Model(id) if id.model == self.0.id => self.model().metrics().get(id.index),
            MetricId::Model(_) => None,
        }
    }

    /// `None` for an id from another resolved model.
    #[must_use]
    pub fn field_expression(&self, id: FieldId) -> Option<&ResolvedExpression> {
        self.0.fields.get(self.own(id.dataset)?)?.get(id.index)
    }

    /// `None` for an id from another resolved model.
    #[must_use]
    pub fn metric_expression(&self, id: MetricId) -> Option<&ResolvedExpression> {
        match id {
            MetricId::Dataset(id) => {
                let metrics = self.0.dataset_metrics.get(self.own(id.dataset)?)?;
                metrics.get(id.index)
            }
            MetricId::Model(id) if id.model == self.0.id => self.0.metrics.get(id.index),
            MetricId::Model(_) => None,
        }
    }

    /// The primary key, if there is one, and then the unique keys. None for an id from
    /// another resolved model.
    pub fn keys(&self, id: DatasetId) -> impl Iterator<Item = KeyId> + use<> {
        let keys = self.own(id).and_then(|index| self.0.joins.keys.get(index));
        (0..keys.map_or(0, Vec::len)).map(move |index| KeyId { dataset: id, index })
    }

    /// `None` for an id from another resolved model.
    #[must_use]
    pub fn key_kind(&self, id: KeyId) -> Option<KeyKind> {
        let has_primary = self.dataset(id.dataset)?.primary_key().is_some();
        Some(match id.index {
            0 if has_primary => KeyKind::Primary,
            _ => KeyKind::Unique,
        })
    }

    /// The fields of a key, in the order written. `None` for an id from another resolved
    /// model.
    #[must_use]
    pub fn key_fields(&self, id: KeyId) -> Option<&[FieldId]> {
        let keys = self.0.joins.keys.get(self.own(id.dataset)?)?;
        keys.get(id.index).map(Vec::as_slice)
    }

    /// The relationships, in the order declared.
    pub fn relationships(&self) -> impl Iterator<Item = RelationshipId> {
        let model = self.0.id;
        (0..self.0.joins.links.len()).map(move |index| RelationshipId { model, index })
    }

    /// `None` for an id from another resolved model.
    #[must_use]
    pub fn relationship(&self, id: RelationshipId) -> Option<&Relationship> {
        let relationships = self.model().relationships();
        relationships.get(self.own_relationship(id)?)
    }

    /// The fields that a relationship equates, in the order written. `None` for an id from
    /// another resolved model.
    #[must_use]
    pub fn field_pairs(&self, id: RelationshipId) -> Option<&[FieldPair]> {
        let link = self.0.joins.links.get(self.own_relationship(id)?)?;
        Some(link.forward.step.pairs())
    }

    /// The steps that start at a dataset, in the order of the relationships. `None` for an
    /// id from another resolved model.
    #[must_use]
    pub fn steps_from(&self, id: DatasetId) -> Option<&[Step]> {
        let steps = self.0.joins.steps.get(self.own(id)?)?;
        Some(steps)
    }

    pub(super) fn joins(&self) -> &Joins {
        &self.0.joins
    }

    fn own_relationship(&self, id: RelationshipId) -> Option<usize> {
        (id.model == self.0.id).then_some(id.index)
    }

    fn own(&self, id: DatasetId) -> Option<usize> {
        (id.model == self.0.id).then_some(id.index)
    }
}

/// What a model claims about a key. Nothing is checked against data.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KeyKind {
    /// No two rows have the same values, and none of the fields is ever null.
    Primary,
    /// No two rows have the same values, but any number of rows can have nulls.
    Unique,
}

/// Two fields that must be equal for rows to match.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FieldPair {
    pub from: FieldId,
    pub to: FieldId,
}

/// A relationship in a direction in which each row matches at most one row, if the model
/// is right about its data.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Step {
    pub relationship: RelationshipId,
    /// Where the step starts. For a relationship that is `OneToMany`, that is its `to`.
    pub from: DatasetId,
    pub to: DatasetId,
    pub unique_by: UniqueBy,
    pub(super) pairs: Arc<[FieldPair]>,
}

impl Step {
    /// The fields that must be equal, from where the step starts to where it ends.
    #[must_use]
    pub fn pairs(&self) -> &[FieldPair] {
        &self.pairs
    }
}

/// The best reason to believe that a step matches at most one row. The model only claims
/// it: nothing is checked against data.
///
/// There may be more reasons later. One that you do not know is not good enough if you need
/// a certain one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum UniqueBy {
    /// The columns where the step ends include all fields of a declared key.
    DeclaredKey,
    /// The relationship has a `cardinality`, but the columns include no declared key.
    DeclaredCardinality,
    /// Neither. The specification takes a relationship without `cardinality` for
    /// `ManyToOne`, but its author has not said so.
    DefaultCardinality,
}

/// The expression of a field or metric.
///
/// A portable expression can use a field or metric that has only text for single dialects.
/// Before translating one, check what it uses, and what that uses:
///
/// ```
/// use std::sync::Arc;
///
/// use semaform_expr::{MetricId, ResolvedExpression, ResolvedModel, Target, resolve};
/// use semaform_model::{Format, load_str};
///
/// fn is_portable(model: &ResolvedModel, expression: Option<&ResolvedExpression>) -> bool {
///     let Some(ResolvedExpression::Portable(sql)) = expression else {
///         return false;
///     };
///     // This ends, because fields use only source columns, a dataset's metrics only its
///     // fields, and nothing can use the model's metrics.
///     sql.references().iter().all(|reference| match &reference.target {
///         Target::Field(id) => is_portable(model, model.field_expression(*id)),
///         Target::DatasetMetric(id) => {
///             is_portable(model, model.metric_expression(MetricId::Dataset(*id)))
///         }
///         Target::SourceColumn(_) | Target::SourceMeasure(_) | Target::DatePart(_) => true,
///         _ => false,
///     })
/// }
///
/// let text = r#"
/// version: "0.3.0.dev0"
/// name: shop
/// datasets:
///   - name: orders
///     source: sales.public.orders
///     metrics:
///       - name: revenue
///         expression:
///           nonportable_dialects: [{dialect: SNOWFLAKE, expression: "SUM(v:amount::int)"}]
/// metrics:
///   - {name: doubled, expression: {sql: AGG(orders.revenue) * 2}}
/// "#;
/// let model = load_str("shop.yaml", text, Format::Yaml)?.model;
/// let shop = resolve(Arc::new(model))?.model;
/// let doubled = shop.metrics().last().expect("the metric");
/// let expression = shop.metric_expression(doubled);
/// assert!(matches!(expression, Some(ResolvedExpression::Portable(_))));
/// assert!(!is_portable(&shop, expression));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Debug)]
pub enum ResolvedExpression {
    Portable(ResolvedSql),
    /// There is only text for single dialects. It was not read, so nothing is known about
    /// its names.
    DialectOnly,
}

/// A portable expression and what its names refer to.
#[derive(Clone, Debug)]
pub struct ResolvedSql {
    expr: Expr,
    references: Vec<Reference>,
}

impl ResolvedSql {
    /// `references` must be in the order written.
    pub(super) fn new(expr: Expr, references: Vec<Reference>) -> Self {
        Self { expr, references }
    }

    #[must_use]
    pub fn expr(&self) -> &Expr {
        &self.expr
    }

    /// One for each name in the expression, in the order written, even if a name is used
    /// again.
    #[must_use]
    pub fn references(&self) -> &[Reference] {
        &self.references
    }

    /// What a name in this expression refers to.
    ///
    /// `None` unless `name` is a name from this very expression, or a clone of one. A name
    /// from another expression has no target here, even if it has the same text and place.
    /// The time it takes grows with the logarithm of the number of names.
    #[must_use]
    pub fn target(&self, name: &Expr) -> Option<&Target> {
        let start = name.range().start;
        let at = self
            .references
            .binary_search_by_key(&start, |it| it.name.range().start);
        let reference = self.references.get(at.ok()?)?;
        reference
            .name
            .is_same_node(name)
            .then_some(&reference.target)
    }
}

/// A name in an expression and what it refers to.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Reference {
    /// The name's own node in the tree.
    pub name: Expr,
    pub target: Target,
}

impl Reference {
    pub(super) fn new(name: Expr, target: Target) -> Self {
        Self { name, target }
    }
}

/// What a name refers to.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum Target {
    /// A declared field.
    Field(FieldId),
    /// A dataset's metric, inside `AGG`.
    DatasetMetric(DatasetMetricId),
    /// A column of the dataset's source, without the qualifier `source`. Whether it exists
    /// is not checked, because the document does not list the columns.
    SourceColumn(Ident),
    /// A measure of the dataset's source, inside `AGG`. Whether it exists, and is a
    /// measure, is not checked.
    SourceMeasure(Ident),
    /// No reference, but the unit in `DATEADD(day, …)` or `DATEDIFF(day, …)`.
    DatePart(DatePart),
}

/// A unit of time that `DATEADD` and `DATEDIFF` take.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum DatePart {
    Year,
    Quarter,
    Month,
    Week,
    Day,
    Hour,
    Minute,
    Second,
}

impl DatePart {
    /// Finds a part by its name, in any case.
    pub(super) fn named(name: &str) -> Option<Self> {
        let parts = [
            ("year", Self::Year),
            ("quarter", Self::Quarter),
            ("month", Self::Month),
            ("week", Self::Week),
            ("day", Self::Day),
            ("hour", Self::Hour),
            ("minute", Self::Minute),
            ("second", Self::Second),
        ];
        let part = parts
            .iter()
            .find(|(text, _)| text.eq_ignore_ascii_case(name));
        part.map(|(_, part)| *part)
    }
}
