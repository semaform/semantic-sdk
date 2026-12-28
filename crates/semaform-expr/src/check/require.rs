//! What later steps rely on and the document cannot prove.

use std::collections::HashMap;
use std::ops::Range;

use semaform_model::{DataType, Key, Related, Severity, Span};

use super::function::ValueRule;
use super::model::{CheckedModel, ExprId, Known, Owner, declaration};
use super::types::{Basis, Family, Typed};
use crate::error::{Code, Diagnostic, Subject};
use crate::names::{SqlName, excerpt};
use crate::place;
use crate::resolve::diagnostic;
use crate::resolve::ids::{DatasetId, KeyId, RelationshipId};
use crate::resolve::resolved::{FieldPair, KeyKind, ResolvedModel, Step, UniqueBy};
use crate::resolve::scope::Problem;
use crate::resolve::sink::Sink;

/// Something that the warehouse must confirm, because the document cannot prove it.
///
/// Nothing here has been checked, so never show it as passed.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Requirement {
    pub kind: RequirementKind,
    pub subject: RequirementSubject,
}

/// What a requirement is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum RequirementSubject {
    /// A part of an expression, or the beginning of a chain.
    Expr(ExprId),
    /// A field or metric.
    Owner(Owner),
    Key(KeyId),
    Relationship(RelationshipId),
}

/// What has to be true.
///
/// There may be more later. Treat one that you do not know as not confirmed.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RequirementKind {
    /// The part's value is in this family.
    Family(Family),
    /// Every value of the part keeps this rule, such as being a whole number. The part's
    /// stage tells whether that is one constant or a value for each row.
    Value(ValueRule),
    /// The values of both parts are in one family.
    SameFamily(ExprId),
    /// The warehouse can compare the two: they are in one family, or one is a string that it
    /// converts to the family of the other.
    Comparable(ExprId),
    /// The same for the three or more values that the part compares, such as those of `IN`,
    /// `BETWEEN` or a `CASE` with an operand. There is one family that each is in, or is a
    /// string that the warehouse converts to it.
    OneFamily,
    /// A string, or the warehouse converts it to one, beside `||` or in `CONCAT`.
    Text,
    /// The field or metric has its declared type.
    DeclaredType(DataType),
    /// The source has this column, and it is not a measure. There is one for each column of
    /// a dataset, at its first use.
    SourceColumn,
    /// The source has this measure. There is one for each measure of a dataset, at its first
    /// use.
    SourceMeasure,
    /// Only text for single dialects exists. Nothing about it was checked.
    DialectOnly,
    /// No two rows have the same values in the key's fields, among the rows where none of
    /// them is null.
    UniqueValues,
    /// The key tells every two rows apart: `UniqueValues`, and no field is ever null.
    RowIdentity,
    /// The warehouse can compare the two fields of this pair of a relationship, counted
    /// from 0.
    JoinComparable { pair: usize },
    /// Each row of the dataset that the step starts at matches at most one, as `unique_by`
    /// claims. Confirm it with the comparison that the join will really use: `'01'` and
    /// `'1'` are different strings but equal numbers.
    MatchesOne {
        step_from: DatasetId,
        unique_by: UniqueBy,
    },
}

impl Requirement {
    /// The place in the document. `None` for another model.
    #[must_use]
    pub fn place(&self, model: &CheckedModel) -> Option<Span> {
        let resolved = model.resolved();
        match self.subject {
            RequirementSubject::Expr(id) => model.place(id),
            RequirementSubject::Owner(owner) => Some(declaration(resolved, owner)?.name),
            RequirementSubject::Key(id) => key_place(resolved, id),
            RequirementSubject::Relationship(id) => Some(resolved.relationship(id)?.name().span),
        }
    }
}

/// Where a key names its first field.
fn key_place(model: &ResolvedModel, id: KeyId) -> Option<Span> {
    Some(key(model, id)?.fields().first()?.span)
}

fn key(model: &ResolvedModel, id: KeyId) -> Option<&Key> {
    let dataset = model.dataset(id.dataset)?;
    // An id from another model has no kind.
    model.key_kind(id)?;
    let mut keys = dataset
        .primary_key()
        .into_iter()
        .chain(dataset.unique_keys());
    keys.nth(id.index)
}

/// A name of a dataset's source.
pub(super) type SourceName = (DatasetId, SqlName);

/// What one part of an expression needs.
#[derive(Debug)]
pub(super) struct Noted {
    pub(super) kind: RequirementKind,
    /// The part, or the beginning of a chain.
    pub(super) index: usize,
    pub(super) range: Range<usize>,
    /// Of a source column or measure.
    pub(super) name: Option<SourceName>,
}

/// A place where nothing but a source column has to be in a family.
#[derive(Debug)]
pub(super) struct Use {
    pub(super) column: SourceName,
    pub(super) family: Family,
    pub(super) range: Range<usize>,
}

/// What one declaration needs.
#[derive(Debug)]
pub(super) struct Group {
    /// Where the declaration is in the document.
    offset: usize,
    requirements: Vec<Requirement>,
    of_parts: Option<OfParts>,
}

#[derive(Debug)]
struct OfParts {
    owner: Owner,
    noted: Vec<Noted>,
    uses: Vec<Use>,
}

impl Group {
    /// `span` is of the whole declaration, because its name can be an alias. `found` is
    /// what the parts of the expression need, or `None` if it was not read.
    pub(super) fn of_owner(
        owner: Owner,
        span: Span,
        declared: Option<DataType>,
        seen: Typed,
        found: Option<(Vec<Noted>, Vec<Use>)>,
    ) -> Self {
        let mut requirements = Vec::new();
        let mut require = |kind| {
            let subject = RequirementSubject::Owner(owner);
            requirements.push(Requirement { kind, subject });
        };
        if let Some(datatype) = declared.filter(|_| seen.basis != Basis::Proven) {
            require(RequirementKind::DeclaredType(datatype));
        }
        if found.is_none() {
            require(RequirementKind::DialectOnly);
        }
        Self {
            offset: span.start.offset,
            requirements,
            of_parts: found.map(|(noted, uses)| OfParts { owner, noted, uses }),
        }
    }
}

/// Puts groups of one list in its order. An alias has the place of what it stands for, which
/// is always before it. `start` is where the list can start at the earliest.
pub(super) fn keep_order(groups: &mut [Group], start: usize) {
    let mut last = start;
    for it in groups {
        it.offset = it.offset.max(last);
        last = it.offset;
    }
}

/// A part of an expression, as the place of an error.
#[derive(Clone, Debug)]
struct Place {
    owner: Owner,
    range: Range<usize>,
}

/// What is known about a name of a source.
#[derive(Debug, Default)]
struct Source {
    as_column: Option<Place>,
    as_measure: Option<Place>,
    has_both: bool,
    /// For each of [`FAMILIES`], the first use that the column cannot have with it.
    excluded: [Option<Place>; 5],
    has_none: bool,
}

const FAMILIES: [Family; 5] = [
    Family::Number,
    Family::String,
    Family::Boolean,
    Family::Date,
    Family::Time,
];

/// Puts everything in the order of the document, and reports what no warehouse can satisfy.
pub(super) fn all(
    model: &ResolvedModel,
    known: &Known,
    mut groups: Vec<Group>,
    sink: &mut Sink,
) -> Vec<Requirement> {
    groups.extend(of_keys(model));
    groups.extend(of_relationships(model, known, sink));
    // Stable, so two metrics with one YAML node stay apart.
    groups.sort_by_key(|it| it.offset);
    let mut found = Vec::new();
    let mut sources: HashMap<SourceName, Source> = HashMap::new();
    for group in groups {
        found.extend(group.requirements);
        let Some(OfParts { owner, noted, uses }) = group.of_parts else {
            continue;
        };
        for it in noted {
            let requirement = Requirement {
                kind: it.kind,
                subject: RequirementSubject::Expr(ExprId::new(owner, it.index)),
            };
            let Some(name) = it.name else {
                found.push(requirement);
                continue;
            };
            let source = sources.entry(name).or_default();
            let is_measure = requirement.kind == RequirementKind::SourceMeasure;
            let (own, other) = if is_measure {
                (&mut source.as_measure, &source.as_column)
            } else {
                (&mut source.as_column, &source.as_measure)
            };
            if own.is_some() {
                continue;
            }
            let place = Place {
                owner,
                range: it.range,
            };
            if let Some(other) = other.as_ref().filter(|_| !source.has_both) {
                sink.extend(column_and_measure(model, &place, other, is_measure));
                source.has_both = true;
            }
            *own = Some(place);
            found.push(requirement);
        }
        for it in uses {
            let place = Place {
                owner,
                range: it.range,
            };
            let source = sources.entry(it.column).or_default();
            sink.extend(source.exclude(model, it.family, &place));
        }
    }
    found
}

impl Source {
    /// Notes what the column cannot be, and reports it if nothing is left.
    fn exclude(&mut self, model: &ResolvedModel, needed: Family, at: &Place) -> Option<Diagnostic> {
        if self.has_none {
            return None;
        }
        // Whatever excluded a family that is needed here.
        let families = || FAMILIES.into_iter().map(|it| needed.contains(it));
        let mut before = self.excluded.iter().zip(families());
        let culprit = before.find_map(|(place, is_needed)| place.clone().filter(|_| is_needed));
        for (place, is_needed) in self.excluded.iter_mut().zip(families()) {
            if !is_needed {
                place.get_or_insert_with(|| at.clone());
            }
        }
        if self.excluded.iter().any(Option::is_none) {
            return None;
        }
        self.has_none = true;
        let message = |text: &str| {
            format!(
                "`{}` has to be {} here, but another use does not allow that",
                excerpt(text),
                needed.a()
            )
        };
        let related = format!("this cannot be {}", needed.a());
        report(
            model,
            Code::ContradictingUses,
            at,
            message,
            &culprit?,
            related,
        )
    }
}

fn column_and_measure(
    model: &ResolvedModel,
    at: &Place,
    other: &Place,
    is_measure: bool,
) -> Option<Diagnostic> {
    let (this, that) = if is_measure {
        ("measure", "column")
    } else {
        ("column", "measure")
    };
    let message = |text: &str| {
        format!(
            "`{}` is used as a {this} here, but elsewhere as a {that} of the source",
            excerpt(text)
        )
    };
    let related = format!("here it is a {that}");
    report(model, Code::ColumnAndMeasure, at, message, other, related)
}

/// `message` gets the text at the place.
fn report(
    model: &ResolvedModel,
    code: Code,
    at: &Place,
    message: impl Fn(&str) -> String,
    other: &Place,
    related: String,
) -> Option<Diagnostic> {
    let here = declaration(model, at.owner)?;
    let source = here.source?;
    let text = source.as_str().get(at.range.clone()).unwrap_or_default();
    let mut problem = Problem::new(code, at.range.clone(), message(text));
    let there = declaration(model, other.owner)?.source?;
    problem.related.push(Related {
        message: related,
        span: place(there, other.range.clone()).0,
    });
    Some(diagnostic(problem, Severity::Error, source, &here.subject))
}

fn of_keys(model: &ResolvedModel) -> Vec<Group> {
    let mut groups = Vec::new();
    for id in model.datasets() {
        let start = groups.len();
        groups.extend(model.keys(id).filter_map(|id| of_key(model, id)));
        let Some(dataset) = model.dataset(id) else {
            continue;
        };
        // The primary key is not in the list of the others, and can be after it.
        let unique = start + usize::from(dataset.primary_key().is_some());
        let from = dataset.span().start.offset;
        if let Some(unique) = groups.get_mut(unique..) {
            keep_order(unique, from);
        }
    }
    groups
}

fn of_key(model: &ResolvedModel, id: KeyId) -> Option<Group> {
    let kinds = match model.key_kind(id)? {
        KeyKind::Primary => &[RequirementKind::UniqueValues, RequirementKind::RowIdentity][..],
        KeyKind::Unique => &[RequirementKind::UniqueValues],
    };
    // The key can be an alias of one before this dataset.
    let start = model.dataset(id.dataset)?.span().start.offset;
    let requirements = kinds.iter().map(|kind| Requirement {
        kind: kind.clone(),
        subject: RequirementSubject::Key(id),
    });
    Some(Group {
        offset: key(model, id)?.span().start.offset.max(start),
        requirements: requirements.collect(),
        of_parts: None,
    })
}

fn of_relationships(model: &ResolvedModel, known: &Known, sink: &mut Sink) -> Vec<Group> {
    let mut steps: HashMap<RelationshipId, Vec<&Step>> = HashMap::new();
    for step in model
        .datasets()
        .filter_map(|id| model.steps_from(id))
        .flatten()
    {
        steps.entry(step.relationship).or_default().push(step);
    }
    let mut groups = Vec::new();
    for id in model.relationships() {
        let (Some(relationship), Some(pairs)) = (model.relationship(id), model.field_pairs(id))
        else {
            continue;
        };
        let mut kinds = Vec::new();
        for (index, pair) in pairs.iter().enumerate() {
            match can_compare(known, pair) {
                CanCompare::Proven => {}
                CanCompare::Perhaps => kinds.push(RequirementKind::JoinComparable { pair: index }),
                CanCompare::Never(from, to) => sink.extend(clash(model, id, pair, from, to)),
            }
        }
        let mut steps = steps.remove(&id).unwrap_or_default();
        // First the way that the relationship is written.
        let from = pairs.first().map(|it| it.from.dataset());
        steps.sort_by_key(|it| Some(it.from) != from);
        kinds.extend(steps.iter().map(|it| RequirementKind::MatchesOne {
            step_from: it.from,
            unique_by: it.unique_by,
        }));
        let requirements = kinds.into_iter().map(|kind| Requirement {
            kind,
            subject: RequirementSubject::Relationship(id),
        });
        groups.push(Group {
            offset: relationship.span().start.offset,
            requirements: requirements.collect(),
            of_parts: None,
        });
    }
    groups
}

enum CanCompare {
    Proven,
    Perhaps,
    Never(Family, Family),
}

fn can_compare(known: &Known, pair: &FieldPair) -> CanCompare {
    let seen = |id| known.field(id).map_or(Typed::UNKNOWN, |it| it.seen);
    let (from, to) = (seen(pair.from), seen(pair.to));
    match (from.value_type.family(), to.value_type.family()) {
        (Some(a), Some(b)) if a == b => match (from.basis, to.basis) {
            (Basis::Proven, Basis::Proven) => CanCompare::Proven,
            _ => CanCompare::Perhaps,
        },
        // A warehouse can convert a string.
        (Some(a), Some(b)) if a != Family::String && b != Family::String => CanCompare::Never(a, b),
        _ => CanCompare::Perhaps,
    }
}

fn clash(
    model: &ResolvedModel,
    id: RelationshipId,
    pair: &FieldPair,
    from: Family,
    to: Family,
) -> Option<Diagnostic> {
    let relationship = model.relationship(id)?;
    let (a, b) = (model.field(pair.from)?.name(), model.field(pair.to)?.name());
    let related = [(a, from), (b, to)].map(|(name, family)| Related {
        message: format!("this is {}", family.a()),
        span: name.span,
    });
    let message = format!(
        "the join compares `{}`, {}, with `{}`, {}",
        excerpt(&a.value),
        from.a(),
        excerpt(&b.value),
        to.a()
    );
    Some(Diagnostic {
        code: Code::WrongType,
        severity: Severity::Error,
        message,
        subject: Subject::relationship(relationship),
        range: None,
        span: relationship.name().span,
        span_is_exact: true,
        related: related.into(),
        hint: None,
    })
}
