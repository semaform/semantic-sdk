//! The fields of keys and relationships.

use std::collections::HashMap;

use semaform_model::{SemanticModel, Severity, Spanned, folded_name};

use super::ids::{DatasetId, FieldId, ModelId};
use super::resolved::FieldPair;
use super::sink::Sink;
use super::symbols::{Lookup, Member, Symbols};
use crate::error::{Code, Diagnostic, Subject};
use crate::names::{SqlName, excerpt};

/// The fields that a list of columns names.
#[derive(Debug)]
pub(crate) struct Side {
    #[expect(dead_code)] // For steps.
    pub(crate) dataset: DatasetId,
    pub(crate) fields: Vec<FieldId>,
}

/// Every key and relationship, with fields instead of names.
#[derive(Debug)]
pub(crate) struct Columns {
    #[expect(dead_code)] // For what supports steps.
    /// For each dataset, the primary key and the unique keys.
    pub(crate) keys: Vec<Vec<Vec<FieldId>>>,
    /// The `from` and `to` side of each relationship.
    pub(crate) relationships: Vec<(Side, Side)>,
}

impl Columns {
    /// `None` if a column names no field, or not the one that the loader took it for.
    /// That is reported, unless something is already reported about the field.
    pub(crate) fn resolve(
        source: &SemanticModel,
        model: ModelId,
        symbols: &Symbols,
        sink: &mut Sink,
    ) -> Option<Self> {
        let datasets = source.datasets().iter().enumerate();
        let fields = datasets.map(|(index, dataset)| {
            let fields = dataset.fields().iter().enumerate();
            Fields {
                source,
                symbols,
                dataset: DatasetId { model, index },
                by_folded_name: fields
                    .map(|(index, field)| (folded_name(&field.name().value), index))
                    .collect(),
            }
        });
        let fields: Vec<_> = fields.collect();
        let by_name: HashMap<_, _> = fields
            .iter()
            .zip(source.datasets())
            .map(|(fields, dataset)| (dataset.name().value.as_str(), fields))
            .collect();

        let mut is_complete = true;
        let mut keys = Vec::new();
        for (fields, dataset) in fields.iter().zip(source.datasets()) {
            let subject = Subject::dataset(dataset);
            let mut found = Vec::new();
            for key in dataset
                .primary_key()
                .into_iter()
                .chain(dataset.unique_keys())
            {
                match fields.find_all(key.fields(), &subject, sink) {
                    Some(key) => found.push(key),
                    None => is_complete = false,
                }
            }
            keys.push(found);
        }
        let mut relationships = Vec::new();
        for relationship in source.relationships() {
            let subject = Subject::relationship(relationship);
            let mut side = |dataset: &Spanned<String>, columns| {
                // The loader makes sure that the dataset exists.
                let fields = by_name.get(dataset.value.as_str())?;
                Some(Side {
                    dataset: fields.dataset,
                    fields: fields.find_all(columns, &subject, sink)?,
                })
            };
            let from = side(relationship.from(), relationship.from_columns());
            let to = side(relationship.to(), relationship.to_columns());
            match (from, to) {
                (Some(from), Some(to)) => relationships.push((from, to)),
                _ => is_complete = false,
            }
        }
        is_complete.then_some(Self {
            keys,
            relationships,
        })
    }

    pub(crate) fn pairs(&self) -> Vec<Vec<FieldPair>> {
        let pairs = |(from, to): &(Side, Side)| {
            let pairs = from.fields.iter().zip(&to.fields);
            pairs.map(|(&from, &to)| FieldPair { from, to }).collect()
        };
        self.relationships.iter().map(pairs).collect()
    }
}

/// The fields of a dataset, by the names that the loader compares.
struct Fields<'a> {
    source: &'a SemanticModel,
    symbols: &'a Symbols,
    dataset: DatasetId,
    by_folded_name: HashMap<String, usize>,
}

impl Fields<'_> {
    fn find_all(
        &self,
        columns: &[Spanned<String>],
        subject: &Subject,
        sink: &mut Sink,
    ) -> Option<Vec<FieldId>> {
        // Runs through all columns, to report each one.
        let found: Vec<_> = columns
            .iter()
            .map(|column| self.find(column, subject, sink))
            .collect();
        found.into_iter().collect()
    }

    fn find(
        &self,
        column: &Spanned<String>,
        subject: &Subject,
        sink: &mut Sink,
    ) -> Option<FieldId> {
        let matched = self.by_folded_name.get(&folded_name(&column.value));
        let matched = matched.map(|index| FieldId {
            dataset: self.dataset,
            index: *index,
        });
        let declared = matched.and_then(|id| {
            let dataset = self.source.datasets().get(id.dataset.index)?;
            Some(&dataset.fields().get(id.index)?.name().value)
        });
        let member = |name| self.symbols.member(self.dataset, &SqlName::declared(name));
        // The column itself may not be found, though its field is reported.
        if declared.is_some_and(|name| member(name) == Lookup::Reported) {
            return None;
        }
        if let (Some(matched), Lookup::Found(Member::Field(found))) =
            (matched, member(&column.value))
            && matched == found
        {
            return Some(matched);
        }
        let hint = declared.map(|name| (excerpt(name), name));
        let hint = hint.filter(|(shown, name)| shown == *name);
        sink.push(Diagnostic {
            code: Code::ColumnMismatch,
            severity: Severity::Error,
            message: format!(
                "in SQL, `{}` is not the name of the field it stands for",
                excerpt(&column.value)
            ),
            subject: subject.clone(),
            range: None,
            span: column.span,
            span_is_exact: true,
            related: Vec::new(),
            hint: hint.map(|(name, _)| format!("write `{name}`")),
        });
        None
    }
}
