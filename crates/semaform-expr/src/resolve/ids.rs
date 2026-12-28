//! What identifies a declaration of a resolved model.

use std::sync::atomic::{AtomicU64, Ordering};

/// One call to [`resolve`](crate::resolve).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct ModelId(u64);

impl ModelId {
    /// An identity that no other call in this process has.
    pub(crate) fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

/// A dataset of one [`ResolvedModel`](crate::ResolvedModel) and its clones.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DatasetId {
    pub(crate) model: ModelId,
    pub(crate) index: usize,
}

/// A field of one [`ResolvedModel`](crate::ResolvedModel) and its clones.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FieldId {
    pub(crate) dataset: DatasetId,
    pub(crate) index: usize,
}

impl FieldId {
    /// The dataset that declares the field.
    #[must_use]
    pub fn dataset(self) -> DatasetId {
        self.dataset
    }
}

/// A dataset's metric in one [`ResolvedModel`](crate::ResolvedModel) and its clones.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DatasetMetricId {
    pub(crate) dataset: DatasetId,
    pub(crate) index: usize,
}

impl DatasetMetricId {
    /// The dataset that declares the metric.
    #[must_use]
    pub fn dataset(self) -> DatasetId {
        self.dataset
    }
}

/// A metric of the whole model in one [`ResolvedModel`](crate::ResolvedModel) and its
/// clones.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ModelMetricId {
    pub(crate) model: ModelId,
    pub(crate) index: usize,
}

/// A relationship of one [`ResolvedModel`](crate::ResolvedModel) and its clones.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RelationshipId {
    pub(crate) model: ModelId,
    pub(crate) index: usize,
}

/// A key of a dataset in one [`ResolvedModel`](crate::ResolvedModel) and its clones.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct KeyId {
    pub(crate) dataset: DatasetId,
    pub(crate) index: usize,
}

impl KeyId {
    /// The dataset that declares the key.
    #[must_use]
    pub fn dataset(self) -> DatasetId {
        self.dataset
    }
}

/// A metric of a dataset or of the whole model.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum MetricId {
    Dataset(DatasetMetricId),
    Model(ModelMetricId),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_know_their_model() {
        let field = |model| FieldId {
            dataset: DatasetId { model, index: 0 },
            index: 0,
        };
        let (a, b) = (ModelId::new(), ModelId::new());
        assert_eq!(field(a), field(a));
        assert_ne!(field(a), field(b));
    }
}
