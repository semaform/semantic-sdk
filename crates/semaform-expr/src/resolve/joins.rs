//! The fields of keys and relationships, and the steps that relationships allow.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

use semaform_model::{Cardinality, Related, SemanticModel, Severity, Spanned, folded_name};

use super::all;
use super::ids::{DatasetId, FieldId, ModelId, RelationshipId};
use super::resolved::{FieldPair, Step, UniqueBy};
use super::sink::Sink;
use super::symbols::{Lookup, Member, Symbols};
use crate::error::{Code, Diagnostic, Subject};
use crate::names::{SqlName, excerpt};

/// The fields that a list of columns names.
#[derive(Debug)]
pub(crate) struct Side {
    pub(crate) dataset: DatasetId,
    pub(crate) fields: Vec<FieldId>,
}

/// Every key and relationship, with fields instead of names.
#[derive(Debug)]
pub(crate) struct Columns {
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
}

/// A relationship, with what is known about each direction.
#[derive(Debug)]
pub(crate) struct Link {
    /// From the `from` dataset to the `to` dataset.
    pub(crate) forward: Direction,
    pub(crate) backward: Direction,
}

#[derive(Debug)]
pub(crate) struct Direction {
    pub(crate) step: Step,
    /// Whether the cardinality allows the step.
    pub(crate) is_allowed: bool,
}

impl Link {
    pub(crate) fn directions(&self) -> [&Direction; 2] {
        [&self.forward, &self.backward]
    }
}

/// All relationships, and the steps from each dataset.
#[derive(Debug)]
pub(crate) struct Joins {
    pub(crate) links: Vec<Link>,
    /// For each dataset, in the order of the relationships.
    pub(crate) steps: Vec<Vec<Step>>,
    /// For each dataset, the primary key and the unique keys.
    pub(crate) keys: Vec<Vec<Vec<FieldId>>>,
}

impl Joins {
    pub(crate) fn new(links: Vec<Link>, keys: Vec<Vec<Vec<FieldId>>>) -> Self {
        let mut steps = vec![Vec::new(); keys.len()];
        for direction in links.iter().flat_map(Link::directions) {
            if let Some(steps) = steps.get_mut(direction.step.from.index)
                && direction.is_allowed
            {
                steps.push(direction.step.clone());
            }
        }
        Self { links, steps, keys }
    }
}

/// Finds what supports each direction of each relationship. `None` if that takes more than
/// `max_lookups`, which is reported.
pub(crate) fn links(
    source: &SemanticModel,
    columns: &Columns,
    model: ModelId,
    max_lookups: usize,
    sink: &mut Sink,
) -> Option<Vec<Link>> {
    if columns.relationships.is_empty() {
        return Some(Vec::new());
    }
    let datasets = source.datasets().iter().zip(&columns.keys);
    let keys: Vec<_> = datasets
        .map(|(dataset, keys)| {
            if keys.is_empty() {
                return Keys::default();
            }
            let fields = dataset.fields().iter();
            let names: Vec<_> = fields
                .map(|field| SqlName::declared(&field.name().value))
                .collect();
            Keys::new(keys, &names)
        })
        .collect();
    let mut lookups_left = max_lookups;
    let mut links = Vec::new();
    let relationships = source.relationships().iter().zip(&columns.relationships);
    for (index, (relationship, (from, to))) in relationships.enumerate() {
        let is_written = relationship.declared_cardinality().is_some();
        let mut unique_by = |side: &Side| {
            // Nothing uses a dataset's relationship with itself.
            let has_key = from.dataset != to.dataset
                && match keys.get(side.dataset.index) {
                    Some(keys) => keys.are_covered_by(&side.fields, &mut lookups_left)?,
                    None => false,
                };
            Some(match (has_key, is_written) {
                (true, _) => UniqueBy::DeclaredKey,
                (false, true) => UniqueBy::DeclaredCardinality,
                (false, false) => UniqueBy::DefaultCardinality,
            })
        };
        let (Some(from_unique_by), Some(to_unique_by)) = (unique_by(from), unique_by(to)) else {
            let name = relationship.name();
            sink.push(Diagnostic {
                code: Code::KeysOverLimit,
                severity: Severity::Error,
                message: format!(
                    "with `{}`, finding which relationships have a key takes over \
                     {max_lookups} lookups",
                    excerpt(&name.value)
                ),
                subject: Subject::relationship(relationship),
                range: None,
                span: name.span,
                span_is_exact: true,
                related: Vec::new(),
                hint: None,
            });
            return None;
        };
        let (allows_forward, allows_backward) = match relationship.cardinality() {
            Cardinality::ManyToOne => (true, false),
            Cardinality::OneToMany => (false, true),
            Cardinality::OneToOne => (true, true),
            // One added later must not join rows before this code knows what it means.
            _ => (false, false),
        };
        let is_between_two = from.dataset != to.dataset;
        let relationship = RelationshipId { model, index };
        let direction = |from: &Side, to: &Side, unique_by, is_allowed| {
            let pairs = from.fields.iter().zip(&to.fields);
            Direction {
                step: Step {
                    relationship,
                    from: from.dataset,
                    to: to.dataset,
                    unique_by,
                    pairs: pairs.map(|(&from, &to)| FieldPair { from, to }).collect(),
                },
                is_allowed: is_allowed && is_between_two,
            }
        };
        links.push(Link {
            forward: direction(from, to, to_unique_by, allows_forward),
            backward: direction(to, from, from_unique_by, allows_backward),
        });
    }
    Some(links)
}

/// The keys of a dataset, by one field of each.
#[derive(Default)]
struct Keys {
    /// Each key is under the field that the fewest keys have. Its fields are in the order
    /// of their names, so the number of lookups does not depend on the document's order.
    by_rarest_field: HashMap<FieldId, Vec<Vec<FieldId>>>,
}

impl Keys {
    fn new(keys: &[Vec<FieldId>], names: &[SqlName]) -> Self {
        let mut uses: HashMap<FieldId, usize> = HashMap::new();
        for field in keys.iter().flatten() {
            *uses.entry(*field).or_default() += 1;
        }
        let mut by_rarest_field: HashMap<_, Vec<_>> = HashMap::new();
        for key in keys {
            let mut key = key.clone();
            key.sort_by_key(|field| names.get(field.index));
            // The last of the greatest is the first by name of the rarest.
            let rarest = key
                .iter()
                .rev()
                .max_by_key(|field| Reverse(uses.get(*field)));
            if let Some(rarest) = rarest.copied() {
                by_rarest_field.entry(rarest).or_default().push(key);
            }
        }
        Self { by_rarest_field }
    }

    /// Whether the columns include all fields of some key. `None` if there are not enough
    /// lookups left.
    fn are_covered_by(&self, columns: &[FieldId], lookups_left: &mut usize) -> Option<bool> {
        let columns: HashSet<_> = columns.iter().collect();
        let mut is_covered = false;
        for column in &columns {
            for key in self.by_rarest_field.get(*column).into_iter().flatten() {
                let mut has_all = true;
                for field in key {
                    *lookups_left = lookups_left.checked_sub(1)?;
                    if !columns.contains(field) {
                        has_all = false;
                        break;
                    }
                }
                // Goes on, or the number of lookups would depend on the order of the keys.
                is_covered |= has_all;
            }
        }
        Some(is_covered)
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
        all(columns
            .iter()
            .map(|column| self.find(column, subject, sink)))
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
            Some(dataset.fields().get(id.index)?.name())
        });
        let member = |name| self.symbols.member(self.dataset, &SqlName::declared(name));
        // The column itself may not be found, though its field is reported.
        if declared.is_some_and(|name| member(&name.value) == Lookup::Reported) {
            return None;
        }
        if let (Some(matched), Lookup::Found(Member::Field(found))) =
            (matched, member(&column.value))
            && matched == found
        {
            return Some(matched);
        }
        let hint = declared.map(|name| {
            if excerpt(&name.value) == name.value {
                format!("write `{}`", name.value)
            } else {
                "write the name of the field exactly as it is declared".to_owned()
            }
        });
        let related = declared.map(|name| Related {
            message: "the field".to_owned(),
            span: name.span,
        });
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
            related: related.into_iter().collect(),
            hint,
        });
        None
    }
}
