//! The declared names of a model.

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use semaform_model::{Related, SemanticModel, Severity, Span, Spanned};

use super::ids::{DatasetId, DatasetMetricId, FieldId, ModelId, ModelMetricId};
use super::sink::Sink;
use crate::error::{Code, Diagnostic, Subject};
use crate::names::{SqlName, excerpt, is_declared_too_long};

/// Something a dataset declares. Fields and metrics share their names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Member {
    Field(FieldId),
    Metric(DatasetMetricId),
}

/// What is known about a name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Lookup<T> {
    Found(T),
    /// It is declared, but something is wrong with the declaration. That has been
    /// reported, so a use of the name needs no error.
    Reported,
    Missing,
}

/// Declarations that must differ from each other.
#[derive(Debug)]
struct Names<T> {
    exact: HashMap<SqlName, Declaration<T>>,
    /// By [`SqlName::loose`]. `None` if there are several.
    loose: HashMap<SqlName, Option<T>>,
}

#[derive(Debug)]
struct Declaration<T> {
    id: T,
    span: Span,
    is_reported: bool,
}

impl<T: Copy> Names<T> {
    fn new() -> Self {
        Self {
            exact: HashMap::new(),
            loose: HashMap::new(),
        }
    }

    fn declare(&mut self, name: &Spanned<String>, id: T, subject: Subject, sink: &mut Sink) {
        let key = SqlName::declared(&name.value);
        self.loose
            .entry(key.loose())
            .and_modify(|id| *id = None)
            .or_insert(Some(id));
        let is_too_long = is_declared_too_long(&name.value);
        if is_too_long {
            let message = format!("the name `{}` is over 128 characters", excerpt(&name.value));
            sink.push(at_name(Code::NameTooLong, name, subject.clone(), message));
        }
        match self.exact.entry(key) {
            Entry::Vacant(entry) => {
                entry.insert(Declaration {
                    id,
                    span: name.span,
                    is_reported: is_too_long,
                });
            }
            Entry::Occupied(mut entry) => {
                let first = entry.get_mut();
                first.is_reported = true;
                let message = format!(
                    "SQL does not tell the name `{}` from another one declared here",
                    excerpt(&name.value)
                );
                let mut diagnostic = at_name(Code::NamesCollide, name, subject, message);
                diagnostic.related.push(Related {
                    message: "the other name".to_owned(),
                    span: first.span,
                });
                sink.push(diagnostic);
            }
        }
    }

    fn find(&self, name: &SqlName) -> Lookup<T> {
        match self.exact.get(name) {
            None => Lookup::Missing,
            Some(found) if found.is_reported => Lookup::Reported,
            Some(found) => Lookup::Found(found.id),
        }
    }

    /// The only declaration that differs from `name` just in case or quotes.
    fn near(&self, name: &SqlName) -> Option<T> {
        self.loose.get(&name.loose()).copied().flatten()
    }
}

fn at_name(code: Code, name: &Spanned<String>, subject: Subject, message: String) -> Diagnostic {
    Diagnostic {
        code,
        severity: Severity::Error,
        message,
        subject,
        range: None,
        span: name.span,
        span_is_exact: true,
        related: Vec::new(),
        hint: None,
    }
}

#[derive(Debug)]
pub(crate) struct Symbols {
    model: ModelId,
    datasets: Names<DatasetId>,
    /// For each dataset, in the order declared.
    members: Vec<Names<Member>>,
    metrics: Names<ModelMetricId>,
    /// The fields and metrics of all datasets by [`SqlName::loose`]. `None` if several
    /// datasets have one.
    all_fields: HashMap<SqlName, Option<FieldId>>,
    all_metrics: HashMap<SqlName, Option<DatasetMetricId>>,
}

fn note<T>(all: &mut HashMap<SqlName, Option<T>>, name: &str, id: T) {
    all.entry(SqlName::declared(name).loose())
        .and_modify(|id| *id = None)
        .or_insert(Some(id));
}

impl Symbols {
    /// Reports names that collide or are too long.
    pub(crate) fn build(source: &SemanticModel, model: ModelId, sink: &mut Sink) -> Self {
        let mut datasets = Names::new();
        let mut members = Vec::new();
        let (mut all_fields, mut all_metrics) = (HashMap::new(), HashMap::new());
        for (index, dataset) in source.datasets().iter().enumerate() {
            let id = DatasetId { model, index };
            datasets.declare(dataset.name(), id, Subject::dataset(dataset), sink);
            let mut names = Names::new();
            for (index, field) in dataset.fields().iter().enumerate() {
                let id = FieldId { dataset: id, index };
                note(&mut all_fields, &field.name().value, id);
                let subject = Subject::field(dataset, field);
                names.declare(field.name(), Member::Field(id), subject, sink);
            }
            for (index, metric) in dataset.metrics().iter().enumerate() {
                let id = DatasetMetricId { dataset: id, index };
                note(&mut all_metrics, &metric.name().value, id);
                let subject = Subject::dataset_metric(dataset, metric);
                names.declare(metric.name(), Member::Metric(id), subject, sink);
            }
            members.push(names);
        }
        let mut metrics = Names::new();
        for (index, metric) in source.metrics().iter().enumerate() {
            let id = ModelMetricId { model, index };
            metrics.declare(metric.name(), id, Subject::model_metric(metric), sink);
        }
        Self {
            model,
            datasets,
            members,
            metrics,
            all_fields,
            all_metrics,
        }
    }

    pub(crate) fn dataset(&self, name: &SqlName) -> Lookup<DatasetId> {
        self.datasets.find(name)
    }

    pub(crate) fn near_dataset(&self, name: &SqlName) -> Option<DatasetId> {
        self.datasets.near(name)
    }

    pub(crate) fn member(&self, dataset: DatasetId, name: &SqlName) -> Lookup<Member> {
        self.of(dataset)
            .map_or(Lookup::Missing, |members| members.find(name))
    }

    pub(crate) fn near_member(&self, dataset: DatasetId, name: &SqlName) -> Option<Member> {
        self.of(dataset)?.near(name)
    }

    /// `None` for a dataset of another model.
    fn of(&self, dataset: DatasetId) -> Option<&Names<Member>> {
        let members = self.members.get(dataset.index)?;
        (dataset.model == self.model).then_some(members)
    }

    pub(crate) fn model_metric(&self, name: &SqlName) -> Lookup<ModelMetricId> {
        self.metrics.find(name)
    }

    /// Whether any dataset has a field with about this name.
    pub(crate) fn is_field(&self, name: &SqlName) -> bool {
        self.all_fields.contains_key(&name.loose())
    }

    /// The field with about this name, if there is just one in all datasets.
    pub(crate) fn only_field(&self, name: &SqlName) -> Option<FieldId> {
        self.all_fields.get(&name.loose()).copied().flatten()
    }

    /// The metric with about this name, if there is just one in all datasets.
    pub(crate) fn only_metric(&self, name: &SqlName) -> Option<DatasetMetricId> {
        self.all_metrics.get(&name.loose()).copied().flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::Report;
    use semaform_model::{Format, load_str};

    /// Loads datasets and model metrics given as YAML in flow style.
    fn report(datasets: &str, metrics: &str) -> (String, Report) {
        let text = format!(
            "version: \"0.3.0.dev0\"\nname: m\ndatasets:\n{datasets}\nmetrics:\n{metrics}\n"
        );
        let loaded = load_str("m", &text, Format::Yaml).unwrap_or_else(|error| panic!("{error}"));
        let mut sink = Sink::new(1000, 1000);
        Symbols::build(&loaded.model, ModelId::new(), &mut sink);
        (text, sink.finish())
    }

    /// The code, the text at fault and the related text of each diagnostic.
    fn found((text, report): (String, Report)) -> Vec<(Code, String, Vec<String>)> {
        let slice = |span: Span| text[span.start.offset..span.end.offset].to_owned();
        let related = |it: &Diagnostic| it.related.iter().map(|it| slice(it.span)).collect();
        let diagnostics = report.diagnostics.iter();
        diagnostics
            .map(|it| (it.code, slice(it.span), related(it)))
            .collect()
    }

    fn dataset(name: &str, fields: &[&str], metrics: &[&str]) -> String {
        let list = |names: &[&str]| {
            let items = names.iter();
            let items = items.map(|name| format!("{{name: {name}, expression: {{sql: \"1\"}}}}"));
            items.collect::<Vec<_>>().join(", ")
        };
        format!(
            "  - {{name: {name}, source: a.b, fields: [{}], metrics: [{}]}}\n",
            list(fields),
            list(metrics)
        )
    }

    fn metric(name: &str) -> String {
        format!("  - {{name: {name}, expression: {{sql: \"1\"}}}}\n")
    }

    #[test]
    fn declarations_collide_in_sql() {
        let (i, dotless) = ("i", "\u{131}");
        let one = vec![(Code::NamesCollide, dotless.to_owned(), vec![i.to_owned()])];
        let none = metric("total");
        let two = [dataset(i, &["a"], &[]), dataset(dotless, &["a"], &[])].concat();
        assert_eq!(found(report(&two, &none)), one);
        assert_eq!(found(report(&dataset("d", &[i, dotless], &[]), &none)), one);
        assert_eq!(found(report(&dataset("d", &[i], &[dotless]), &none)), one);
        let metrics = [metric(i), metric(dotless)].concat();
        assert_eq!(found(report(&dataset("d", &["a"], &[]), &metrics)), one);
        // Each points to the first.
        let several = dataset("d", &["ii", "i\u{131}"], &["\u{131}i"]);
        let related = |name: &str| (Code::NamesCollide, name.to_owned(), vec!["ii".to_owned()]);
        let expected = [related("i\u{131}"), related("\u{131}i")];
        assert_eq!(found(report(&several, &none)), expected);
        // Different scopes.
        let apart = [dataset("a", &[i], &[]), dataset("b", &[dotless], &[])].concat();
        assert_eq!(found(report(&apart, &none)), []);
        assert_eq!(found(report(&dataset(i, &[dotless], &[]), &metric(i))), []);
    }

    #[test]
    fn a_collision_is_reported_at_the_later_name_in_model_order() {
        let datasets = "  - name: d\n    description: &early i\n    source: a.b\n    \
             metrics: [{name: \u{131}, expression: {sql: \"1\"}}]\n    \
             fields: [{name: *early, expression: {sql: a}}]\n";
        let expected = (
            Code::NamesCollide,
            "\u{131}".to_owned(),
            vec!["i".to_owned()],
        );
        assert_eq!(found(report(datasets, &metric("total"))), [expected]);
    }

    #[test]
    fn long_names_are_reported() {
        let (fits, long) = ("\u{e9}".repeat(128), "\u{e9}".repeat(129));
        let all = |name: &str| {
            let datasets = [dataset(name, &[name], &[]), dataset("d", &[], &[name])].concat();
            found(report(&datasets, &metric(name)))
        };
        assert_eq!(all(&fits), []);
        assert_eq!(all(&long), vec![(Code::NameTooLong, long, vec![]); 4]);
    }

    #[test]
    fn a_reported_name_is_neither_found_nor_missing() {
        let datasets = dataset("d", &["i", "\u{131}", "a"], &["b"]);
        let text = format!("version: \"0.3.0.dev0\"\nname: m\ndatasets:\n{datasets}");
        let model = load_str("m", &text, Format::Yaml).expect("it loads").model;
        let mut sink = Sink::new(10, 10);
        let symbols = Symbols::build(&model, ModelId::new(), &mut sink);
        let name = SqlName::declared;
        let Lookup::Found(dataset) = symbols.dataset(&name("D")) else {
            panic!("no dataset");
        };
        assert_eq!(symbols.member(dataset, &name("i")), Lookup::Reported);
        let foreign = Symbols::build(&model, ModelId::new(), &mut sink);
        assert_eq!(foreign.member(dataset, &name("a")), Lookup::Missing);
        assert_eq!(foreign.near_member(dataset, &name("a")), None);
        assert_eq!(symbols.member(dataset, &name("c")), Lookup::Missing);
        let is_field = |it| matches!(it, Lookup::Found(Member::Field(_)));
        assert!(is_field(symbols.member(dataset, &name("a"))));
        let is_metric = |it| matches!(it, Some(Member::Metric(_)));
        assert!(is_metric(symbols.near_member(dataset, &name("\"b\""))));
        assert_eq!(symbols.near_member(dataset, &name("\"i\"")), None);
        assert_eq!(symbols.model_metric(&name("a")), Lookup::Missing);
        assert_eq!(symbols.near_dataset(&name("\"d\"")), Some(dataset));
    }
}
