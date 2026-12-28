//! What a field or metric reads.

use std::collections::HashSet;

use super::model::Owner;
use crate::names::SqlName;
use crate::resolve::ids::{DatasetId, DatasetMetricId, FieldId, MetricId};
use crate::resolve::resolved::{ResolvedExpression, ResolvedModel, Target};
use crate::tree::Ident;

/// What an expression reaches, directly or through others. Each is there once, in the order
/// first met.
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct Dependencies {
    pub fields: Vec<FieldId>,
    pub dataset_metrics: Vec<DatasetMetricId>,
    /// Each with the dataset that it is a source column of, as first written. Two names are
    /// the same if they are in SQL.
    pub source_columns: Vec<(DatasetId, Ident)>,
    pub source_measures: Vec<(DatasetId, Ident)>,
    /// False if part of the way is only text for single dialects. Then something that is
    /// missing here can still be used.
    pub is_complete: bool,
}

/// `None` for an owner from another resolved model.
pub(super) fn of(model: &ResolvedModel, owner: Owner) -> Option<Dependencies> {
    let expression = |owner| match owner {
        Owner::Field(id) => model.field_expression(id),
        Owner::Metric(id) => model.metric_expression(id),
    };
    expression(owner)?;
    let mut found = Dependencies {
        is_complete: true,
        ..Dependencies::default()
    };
    let mut met = HashSet::from([owner]);
    let (mut columns, mut measures) = (HashSet::new(), HashSet::new());
    // What a name leads to comes before the names after it.
    let mut open = Vec::new();
    let mut next = Some(owner);
    loop {
        if let Some(owner) = next.take() {
            let dataset = match owner {
                Owner::Field(id) => Some(id.dataset()),
                Owner::Metric(MetricId::Dataset(id)) => Some(id.dataset()),
                Owner::Metric(MetricId::Model(_)) => None,
            };
            match expression(owner) {
                Some(ResolvedExpression::Portable(sql)) => {
                    open.push((dataset, sql.references().iter()));
                }
                _ => found.is_complete = false,
            }
        }
        let Some((dataset, references)) = open.last_mut() else {
            return Some(found);
        };
        let Some(reference) = references.next() else {
            open.pop();
            continue;
        };
        match &reference.target {
            Target::Field(id) if met.insert(Owner::Field(*id)) => {
                found.fields.push(*id);
                next = Some(Owner::Field(*id));
            }
            Target::DatasetMetric(id) => {
                let owner = Owner::Metric(MetricId::Dataset(*id));
                if met.insert(owner) {
                    found.dataset_metrics.push(*id);
                    next = Some(owner);
                }
            }
            // Only a dataset's own expressions name what is in its source.
            Target::SourceColumn(name) => {
                if let Some(dataset) = *dataset
                    && columns.insert((dataset, SqlName::written(name)))
                {
                    found.source_columns.push((dataset, name.clone()));
                }
            }
            Target::SourceMeasure(name) => {
                if let Some(dataset) = *dataset
                    && measures.insert((dataset, SqlName::written(name)))
                {
                    found.source_measures.push((dataset, name.clone()));
                }
            }
            Target::Field(_) | Target::DatePart(_) => {}
        }
    }
}
