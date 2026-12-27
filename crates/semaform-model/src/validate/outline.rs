//! The declared names and references of a document, including one whose model
//! could not be built.

use crate::diagnostic::ModelPath;
use crate::model::Cardinality;
use crate::span::{Span, Spanned};

#[derive(Debug, Default)]
pub(crate) struct Outline {
    pub(crate) datasets: Names<OutlineDataset>,
    pub(crate) relationships: Vec<OutlineRelationship>,
    pub(crate) metrics: Vec<Named>,
}

/// Declarations that references can be checked against.
#[derive(Debug)]
pub(crate) struct Names<T> {
    pub(crate) items: Vec<T>,
    /// False if a declaration could not be read, so a missing name proves nothing.
    pub(crate) complete: bool,
}

impl<T> Default for Names<T> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            complete: true,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Named {
    pub(crate) name: Spanned<String>,
    pub(crate) path: ModelPath,
}

#[derive(Debug)]
pub(crate) struct OutlineDataset {
    /// `None` if the name could not be read.
    pub(crate) named: Option<Named>,
    pub(crate) fields: Names<Named>,
    pub(crate) metrics: Vec<Named>,
    /// Whether `metrics` is written before `fields`.
    pub(crate) metrics_first: bool,
    pub(crate) primary_key: Option<OutlineKey>,
    pub(crate) unique_keys: Vec<OutlineKey>,
    /// False if a key could not be read at all.
    pub(crate) keys_complete: bool,
}

/// A list of field names.
#[derive(Debug)]
pub(crate) struct OutlineKey {
    /// As many entries as were written. `None` for one that could not be read.
    pub(crate) fields: Vec<Option<Named>>,
    pub(crate) span: Span,
    pub(crate) path: ModelPath,
}

/// A relationship. `None` marks a part that is missing or could not be read.
#[derive(Debug)]
pub(crate) struct OutlineRelationship {
    pub(crate) name: Option<Named>,
    pub(crate) from: Option<Named>,
    pub(crate) to: Option<Named>,
    pub(crate) from_columns: Option<OutlineKey>,
    pub(crate) to_columns: Option<OutlineKey>,
    pub(crate) cardinality: Option<Cardinality>,
}
