//! Reports a missing path at the metric that needs it, as another crate would.

mod common;

use common::documents::{find, resolved};
use semaform_expr::*;
use semaform_model::Severity;

const DOCUMENT: &str = r#"version: "0.3.0.dev0"
name: shop
datasets:
  - name: orders
    source: s.orders
    fields: [{name: customer, expression: {sql: c}}]
    metrics: [{name: count, expression: {sql: COUNT(customer)}}]
  - name: returns
    source: s.returns
    fields: [{name: customer, expression: {sql: c}}]
  - name: customers
    source: s.customers
    fields: [{name: id, expression: {sql: c}}]
    primary_key: [id]
  - name: alone
    source: s.alone
    fields: [{name: id, expression: {sql: c}}]
relationships:
  - {name: o, from: orders, to: customers, from_columns: [customer], to_columns: [id]}
  - {name: o2, from: orders, to: customers, from_columns: [customer], to_columns: [id]}
  - {name: r, from: returns, to: customers, from_columns: [customer], to_columns: [id]}
metrics:
  - name: plain
    expression: {sql: COUNT(orders.customer) + COUNT(returns.customer)}
  - name: quoted
    expression: {sql: "COUNT(orders.customer)\x20+ COUNT(returns\u002Ecustomer)"}
  - name: block
    expression:
      sql: >-
        COUNT(orders.customer)
        + COUNT(returns.customer)
  - name: accents
    expression: {sql: COUNT(orders.customer) || 'é'}
  - name: snowflake
    expression: {nonportable_dialects: [{dialect: SNOWFLAKE, expression: x}]}
"#;

fn metric(model: &ResolvedModel, name: &str) -> MetricId {
    let is_it = |id: &MetricId| model.metric(*id).expect("a metric").name().value == name;
    model.metrics().find(is_it).expect(name)
}

fn error(model: &ResolvedModel, from: &str, to: &str) -> PathError {
    let path = model.path(find(model, from), find(model, to));
    path.expect_err("there is not one path")
}

/// The part of the document that a diagnostic points at.
fn pointed_at(diagnostic: &Diagnostic) -> &'static str {
    &DOCUMENT[diagnostic.span.start.offset..diagnostic.span.end.offset]
}

fn text(model: &ResolvedModel, metric: MetricId) -> &str {
    let metric = model.metric(metric).expect("a metric");
    metric.expression().sql().expect("portable text").as_str()
}

#[test]
fn each_error_becomes_a_diagnostic() {
    let model = resolved(DOCUMENT);
    let plain = metric(&model, "plain");
    for (from, to, code) in [
        ("orders", "customers", Code::AmbiguousPath),
        ("orders", "returns", Code::WrongDirection),
        ("orders", "alone", Code::UnconnectedDatasets),
    ] {
        let error = error(&model, from, to);
        let found = error
            .diagnostic(&model, plain, 6..21)
            .expect("a diagnostic");
        assert_eq!(found.code, code);
        assert_eq!(found.severity, Severity::Error);
        assert_eq!(found.message, error.message(&model));
        assert_eq!(found.related, error.related(&model));
        assert_eq!(found.subject, Subject::ModelMetric("plain".to_owned()));
        assert_eq!(found.range, Some(6..21));
        assert_eq!(pointed_at(&found), "orders.customer");
        assert!(found.span_is_exact && found.hint.is_none());
        assert!(
            found
                .to_string()
                .starts_with(&format!("24:29: error[{code}]: metric `plain`: "))
        );
    }
    let count = metric(&model, "count");
    let found = error(&model, "orders", "alone").diagnostic(&model, count, 0..5);
    let found = found.expect("a diagnostic");
    let (dataset, name) = ("orders".to_owned(), "count".to_owned());
    assert_eq!(found.subject, Subject::DatasetMetric { dataset, name });
    assert_eq!(pointed_at(&found), "COUNT");
}

#[test]
fn a_reference_is_found_in_every_style() {
    let model = resolved(DOCUMENT);
    let error = error(&model, "orders", "returns");
    for (name, written) in [
        ("plain", "returns.customer"),
        ("quoted", r"returns\u002Ecustomer"),
        ("block", "returns.customer"),
    ] {
        let id = metric(&model, name);
        let Some(ResolvedExpression::Portable(sql)) = model.metric_expression(id) else {
            panic!("it is portable");
        };
        let range = sql.references().last().expect("a reference").name.range();
        let found = error.diagnostic(&model, id, range).expect("a diagnostic");
        assert_eq!(pointed_at(&found), written, "{name}");
        assert!(found.span_is_exact);
    }
}

#[test]
fn a_range_that_does_not_fit_gives_the_whole_expression() {
    let model = resolved(DOCUMENT);
    let error = error(&model, "orders", "returns");
    let id = metric(&model, "accents");
    let text = text(&model, id);
    let accent = text.find('\u{e9}').expect("it");
    #[allow(clippy::reversed_empty_ranges)]
    let ranges = [
        0..text.len() + 1,
        5..2,
        accent..accent + 1,
        usize::MAX..usize::MAX,
    ];
    for range in ranges {
        let found = error.diagnostic(&model, id, range).expect("a diagnostic");
        assert_eq!(pointed_at(&found), text);
        assert_eq!(found.range, Some(0..text.len()));
        assert!(!found.span_is_exact);
    }
}

#[test]
fn a_metric_with_only_dialect_text_is_named() {
    let model = resolved(DOCUMENT);
    let id = metric(&model, "snowflake");
    let found = error(&model, "orders", "returns").diagnostic(&model, id, 0..1);
    let found = found.expect("a diagnostic");
    assert_eq!((pointed_at(&found), found.range), ("snowflake", None));
}

#[test]
fn another_model_gives_no_diagnostic() {
    let (model, other) = (resolved(DOCUMENT), resolved(DOCUMENT));
    let (own, foreign) = (metric(&model, "plain"), metric(&other, "plain"));
    for to in ["customers", "returns", "alone"] {
        let error = error(&model, "orders", to);
        assert!(error.diagnostic(&model, own, 0..1).is_some());
        assert!(error.diagnostic(&model.clone(), own, 0..1).is_some());
        assert_eq!(error.diagnostic(&model, foreign, 0..1), None);
        assert_eq!(error.diagnostic(&other, foreign, 0..1), None);
        assert_eq!(error.diagnostic(&other, own, 0..1), None);
    }
    assert_eq!(PathError::UnknownId.diagnostic(&model, own, 0..1), None);
}

/// Without `#[non_exhaustive]`, the last arms are unreachable, which the lints refuse.
#[test]
fn other_crates_match_with_a_safe_fallback() {
    let model = resolved(DOCUMENT);
    let is_trusted = |support| match support {
        UniqueBy::DeclaredKey => true,
        UniqueBy::DeclaredCardinality | UniqueBy::DefaultCardinality => false,
        _ => false,
    };
    let repeats_rows = |kind| match kind {
        CrossingKind::Step | CrossingKind::OneByKey { .. } => false,
        CrossingKind::MayMatchSeveral => true,
        _ => true,
    };
    let steps = model
        .steps_from(find(&model, "returns"))
        .expect("its steps");
    assert!(steps.iter().all(|step| is_trusted(step.unique_by)));
    let PathError::WrongDirection { route, .. } = error(&model, "orders", "returns") else {
        panic!("it goes the wrong way");
    };
    let kinds: Vec<_> = route.iter().map(|it| repeats_rows(it.kind)).collect();
    assert_eq!(kinds, [false, true]);
}
