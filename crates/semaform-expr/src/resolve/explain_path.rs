//! What to tell people about a [`PathError`].

use std::fmt;
use std::ops::Range;

use semaform_model::{Related, Severity, Spanned};

use super::ids::{DatasetId, MetricId, RelationshipId};
use super::path::{Ambiguity, Crossing, CrossingKind, PathError};
use super::resolved::{ResolvedModel, Step, UniqueBy};
use crate::error::{Code, Diagnostic, Subject};
use crate::names::excerpt;

/// Most relationships that a message names for one path.
const MAX_NAMED: usize = 3;
const MAX_RELATED: usize = 16;

impl PathError {
    /// The code for a diagnostic about this. `None` for [`PathError::UnknownId`], which is a
    /// mistake of the caller and not of the document.
    #[must_use]
    pub fn code(&self) -> Option<Code> {
        match self {
            Self::UnknownId => None,
            Self::Ambiguous(_) => Some(Code::AmbiguousPath),
            Self::WrongDirection { .. } => Some(Code::WrongDirection),
            Self::Unconnected { .. } => Some(Code::UnconnectedDatasets),
        }
    }

    /// The error to report if a metric needs this path. `model` is the one that gave the
    /// error, and `range` is the part of the metric's portable text that needs the path, such
    /// as the [`range`](crate::Expr::range) of a name.
    ///
    /// If the text has no such range, this is about the whole text, or about the metric's name
    /// if it has only text for single dialects. `None` for [`PathError::UnknownId`], or if the
    /// metric or this error is from another resolved model.
    ///
    /// For a path that no metric needs, use [`code`](Self::code), [`message`](Self::message)
    /// and [`related`](Self::related).
    #[must_use]
    pub fn diagnostic(
        &self,
        model: &ResolvedModel,
        metric: MetricId,
        range: Range<usize>,
    ) -> Option<Diagnostic> {
        let declared = model.metric(metric)?;
        let subject = match metric {
            MetricId::Dataset(id) => Subject::dataset_metric(model.dataset(id.dataset)?, declared),
            MetricId::Model(_) => Subject::model_metric(declared),
        };
        let (range, (span, span_is_exact)) = match declared.expression().sql() {
            Some(source) if source.as_str().get(range.clone()).is_some() => {
                (Some(range.clone()), crate::place(source, range))
            }
            Some(source) => (Some(0..source.as_str().len()), (source.span(), false)),
            None => (None, (declared.name().span, true)),
        };
        Some(Diagnostic {
            code: self.code()?,
            severity: Severity::Error,
            message: self.explain(model)?,
            subject,
            range,
            span,
            span_is_exact,
            related: self.related(model),
            hint: None,
        })
    }

    /// The message for a diagnostic about this. `model` is the one that gave the error.
    #[must_use]
    pub fn message(&self, model: &ResolvedModel) -> String {
        self.explain(model)
            .unwrap_or_else(|| "the datasets are from another resolved model".to_owned())
    }

    /// `None` if the datasets are from another model.
    fn explain(&self, model: &ResolvedModel) -> Option<String> {
        match self {
            Self::UnknownId => None,
            Self::Ambiguous(found) => ambiguous(found, model),
            Self::WrongDirection { route } => wrong_direction(route, model),
            Self::Unconnected { from, to } => Names::of(model, &[*from, *to], &[]).map(|names| {
                let (from, to) = (names.dataset(*from), names.dataset(*to));
                format!("no relationships connect {from} and {to}")
            }),
        }
    }

    /// The relationships that matter most, up to 16. `model` is the one that gave the error.
    #[must_use]
    pub fn related(&self, model: &ResolvedModel) -> Vec<Related> {
        let related = match self {
            Self::UnknownId | Self::Unconnected { .. } => None,
            Self::Ambiguous(found) => ambiguous_places(found, model),
            Self::WrongDirection { route } => wrong_direction_places(route, model),
        };
        related.unwrap_or_default()
    }
}

impl fmt::Display for PathError {
    /// Names no dataset, since that takes the model. See [`PathError::message`].
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(code) = self.code() {
            write!(f, "{code}: ")?;
        }
        f.write_str(match self {
            Self::UnknownId => "a dataset is from another resolved model",
            Self::Ambiguous(_) => "several paths lead from one dataset to the other",
            Self::WrongDirection { .. } => {
                "the datasets are connected only against the direction of a relationship"
            }
            Self::Unconnected { .. } => "no relationships connect the datasets",
        })
    }
}

impl std::error::Error for PathError {}

/// Names as a message shows them. Those that look the same get their place as well.
struct Names<'a> {
    datasets: Vec<(DatasetId, &'a Spanned<String>)>,
    relationships: Vec<(RelationshipId, &'a Spanned<String>)>,
}

impl<'a> Names<'a> {
    /// `None` if any is from another model.
    fn of(
        model: &'a ResolvedModel,
        datasets: &[DatasetId],
        relationships: &[RelationshipId],
    ) -> Option<Self> {
        let datasets = datasets
            .iter()
            .map(|&id| Some((id, model.dataset(id)?.name())));
        let relationships = relationships
            .iter()
            .map(|&id| Some((id, model.relationship(id)?.name())));
        Some(Self {
            datasets: datasets.collect::<Option<_>>()?,
            relationships: relationships.collect::<Option<_>>()?,
        })
    }

    fn dataset(&self, id: DatasetId) -> String {
        shown(&self.datasets, id)
    }

    fn relationship(&self, id: RelationshipId) -> String {
        shown(&self.relationships, id)
    }
}

fn shown<I: Copy + PartialEq>(names: &[(I, &Spanned<String>)], id: I) -> String {
    let Some((_, name)) = names.iter().find(|it| it.0 == id) else {
        return String::new();
    };
    let short = excerpt(&name.value);
    let is_same =
        |other: &&(I, &Spanned<String>)| other.0 != id && excerpt(&other.1.value) == short;
    if names.iter().any(|other| is_same(&other)) {
        let at = name.span.start;
        format!("`{short}` (line {}, column {})", at.line, at.column)
    } else {
        format!("`{short}`")
    }
}

/// An ambiguity in parts: what both paths share, and the stretch where each differs.
struct Parts<'a> {
    before: &'a [Step],
    first: &'a [Step],
    second: &'a [Step],
    after: &'a [Step],
}

impl<'a> Parts<'a> {
    fn of(found: &'a Ambiguity) -> Self {
        let stretch = |steps: &'a [Step]| {
            let start = steps.iter().position(|it| it.from == found.parts_at);
            let end = steps.iter().position(|it| it.to == found.meets_at);
            let start = start.unwrap_or_default();
            let (before, rest) = steps.split_at_checked(start).unwrap_or((steps, &[]));
            let length = end.map_or(0, |end| (end + 1).saturating_sub(start));
            let (stretch, after) = rest.split_at_checked(length).unwrap_or((rest, &[]));
            (before, stretch, after)
        };
        let (before, first, after) = stretch(found.first.steps());
        let (_, second, _) = stretch(found.second.steps());
        Self {
            before,
            first,
            second,
            after,
        }
    }
}

fn ambiguous(found: &Ambiguity, model: &ResolvedModel) -> Option<String> {
    let parts = Parts::of(found);
    let (from, to) = (found.first.from(), found.first.to());
    let (parts_at, meets_at) = (found.parts_at, found.meets_at);
    let named = |steps: &[Step]| -> Vec<_> {
        let steps = steps.iter().take(MAX_NAMED);
        steps.map(|step| step.relationship).collect()
    };
    let (first, second) = (named(parts.first), named(parts.second));
    let all = [first.as_slice(), &second].concat();
    let names = Names::of(model, &[from, to, parts_at, meets_at], &all)?;
    let list = |ids: &[RelationshipId], steps: &[Step]| {
        let shown: Vec<_> = ids.iter().map(|&id| names.relationship(id)).collect();
        let more = steps.len() - ids.len();
        let more = (more > 0).then(|| format!(" and {more} more"));
        shown.join(", ") + &more.unwrap_or_default()
    };
    Some(format!(
        "several paths lead from {} to {}: from {} to {}, one goes over {}, and another over {}",
        names.dataset(from),
        names.dataset(to),
        names.dataset(parts_at),
        names.dataset(meets_at),
        list(&first, parts.first),
        list(&second, parts.second),
    ))
}

fn ambiguous_places(found: &Ambiguity, model: &ResolvedModel) -> Option<Vec<Related>> {
    let parts = Parts::of(found);
    let names = Names::of(model, &[found.parts_at, found.meets_at], &[])?;
    let (parts_at, meets_at) = (names.dataset(found.parts_at), names.dataset(found.meets_at));
    let both = [("one path", parts.first), ("another path", parts.second)];

    let mut places = Vec::new();
    for (path, steps) in both {
        if let [only] = steps {
            let message = format!("{path} goes from {parts_at} to {meets_at} here");
            places.push((only, message));
        } else if let Some(step) = steps.first() {
            places.push((step, format!("{path} leaves {parts_at} here")));
        }
    }
    for (path, steps) in both {
        if let [_, .., last] = steps {
            places.push((last, format!("{path} reaches {meets_at} here")));
        }
    }
    for at in 1..MAX_RELATED {
        for (path, steps) in both {
            if let Some(step) = steps.get(at)
                && at + 1 < steps.len()
            {
                places.push((step, format!("on {path}")));
            }
        }
    }
    let shared = parts.before.iter().chain(parts.after).take(MAX_RELATED);
    places.extend(shared.map(|step| (step, "on both paths".to_owned())));

    let places = places.into_iter().take(MAX_RELATED);
    places
        .map(|(step, message)| place(model, step.relationship, message))
        .collect()
}

/// The crossings that are not steps, those that can match several rows first.
fn wrong_crossings(route: &[Crossing]) -> impl Iterator<Item = &Crossing> {
    let several = route
        .iter()
        .filter(|it| it.kind == CrossingKind::MayMatchSeveral);
    let one = route
        .iter()
        .filter(|it| matches!(it.kind, CrossingKind::OneByKey { .. }));
    several.chain(one)
}

fn wrong_direction(route: &[Crossing], model: &ResolvedModel) -> Option<String> {
    let (from, to) = (route.first()?.from, route.last()?.to);
    let wrong: Vec<_> = wrong_crossings(route).take(MAX_NAMED).collect();
    let more = wrong_crossings(route).skip(MAX_NAMED).count();

    let mut datasets = vec![from, to];
    datasets.extend(wrong.iter().flat_map(|it| [it.from, it.to]));
    let relationships: Vec<_> = wrong.iter().map(|it| it.relationship).collect();
    let names = Names::of(model, &datasets, &relationships)?;
    let mut parts: Vec<_> = wrong
        .iter()
        .map(|it| wrong_crossing(it, &names, model))
        .collect();
    if more > 0 {
        parts.push(format!("and {more} more"));
    }
    let (from, to) = (names.dataset(from), names.dataset(to));
    let parts = parts.join("; ");
    Some(format!("no path leads from {from} to {to}: {parts}"))
}

fn wrong_crossing(crossing: &Crossing, names: &Names<'_>, model: &ResolvedModel) -> String {
    let name = names.relationship(crossing.relationship);
    // The direction that is allowed.
    let (start, end) = (names.dataset(crossing.to), names.dataset(crossing.from));
    let rest = match crossing.kind {
        CrossingKind::OneByKey {
            opposite: UniqueBy::DeclaredKey,
        } => "but `cardinality: OneToOne` would allow this crossing, since both ends have a \
              declared key"
            .to_owned(),
        // The model may well have the relationship the wrong way around.
        CrossingKind::OneByKey { .. } => {
            let relationship = model.relationship(crossing.relationship);
            let from = relationship.map(|it| &it.from().value);
            let starts_at_from = from == model.dataset(crossing.to).map(|it| &it.name().value);
            let reversed = if starts_at_from {
                "OneToMany"
            } else {
                "ManyToOne"
            };
            format!(
                "but its columns in {end} include no declared key, so if a row of {start} can \
                 match several of {end}, the cardinality is `{reversed}`, and only otherwise \
                 `OneToOne`"
            )
        }
        CrossingKind::Step | CrossingKind::MayMatchSeveral => {
            "and the other way a row can match several".to_owned()
        }
    };
    format!("{name} goes only from {start} to {end}, {rest}")
}

fn wrong_direction_places(route: &[Crossing], model: &ResolvedModel) -> Option<Vec<Related>> {
    let steps = route.iter().filter(|it| it.kind == CrossingKind::Step);
    let first = wrong_crossings(route).chain(steps).take(MAX_RELATED);
    let places = first.map(|it| {
        let names = Names::of(model, &[it.from, it.to], &[])?;
        let (from, to) = (names.dataset(it.from), names.dataset(it.to));
        let what = match it.kind {
            CrossingKind::Step => "this is allowed",
            CrossingKind::OneByKey { .. } => "a row matches at most one, but this is not allowed",
            CrossingKind::MayMatchSeveral => "a row can match several",
        };
        place(
            model,
            it.relationship,
            format!("from {from} to {to}, {what}"),
        )
    });
    places.collect()
}

fn place(model: &ResolvedModel, id: RelationshipId, message: String) -> Option<Related> {
    let span = model.relationship(id)?.name().span;
    Some(Related { message, span })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use semaform_model::{Format, load_str};

    use super::*;

    #[test]
    fn an_empty_route_does_no_harm() {
        let text = "{version: 0.3.0.dev0, name: m, datasets: [{name: d, source: s.t}]}";
        let model = load_str("m", text, Format::Yaml).expect("it loads").model;
        let model = crate::resolve(Arc::new(model)).expect("it resolves").model;
        let nothing = PathError::WrongDirection { route: Vec::new() };
        assert!(!nothing.message(&model).is_empty() && nothing.related(&model).is_empty());
    }
}
