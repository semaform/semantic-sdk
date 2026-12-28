//! What names refer to, and what is reported when they refer to nothing.

mod common;

use std::sync::Arc;

use semaform_expr::*;
use semaform_model::{Format, SemanticModel, Span, load_str};

fn load(text: &str) -> Arc<SemanticModel> {
    let loaded = load_str("m", text, Format::Yaml);
    Arc::new(
        loaded
            .unwrap_or_else(|error| panic!("{error}\n{text}"))
            .model,
    )
}

fn resolved(text: &str) -> ResolvedModel {
    let resolved = resolve(load(text)).unwrap_or_else(|error| panic!("{error}\n{text}"));
    resolved.model
}

/// A model with one dataset, given its fields as pairs of a name and YAML after `sql:`.
fn with_fields(fields: &[(&str, &str)]) -> String {
    let fields: String = fields
        .iter()
        .map(|(name, sql)| format!("      - {{name: {name}, expression: {{sql: {sql}}}}}\n"))
        .collect();
    format!(
        "version: \"0.3.0.dev0\"\nname: m\ndatasets:\n  - name: orders\n    \
         source: a.b.orders\n    fields:\n{fields}"
    )
}

fn portable(expression: Option<&ResolvedExpression>) -> &ResolvedSql {
    match expression {
        Some(ResolvedExpression::Portable(sql)) => sql,
        other => panic!("not portable: {other:?}"),
    }
}

/// The references of an expression, with declarations by their names.
fn targets(model: &ResolvedModel, sql: &ResolvedSql) -> Vec<String> {
    let dataset = |id| &model.dataset(id).expect("a dataset").name().value;
    let show = |target: &Target| match target {
        Target::Field(id) => {
            let field = model.field(*id).expect("a field");
            format!("field {}.{}", dataset(id.dataset()), field.name().value)
        }
        Target::DatasetMetric(id) => {
            let metric = model.metric(MetricId::Dataset(*id)).expect("a metric");
            format!("metric {}.{}", dataset(id.dataset()), metric.name().value)
        }
        Target::SourceColumn(column) => format!("column {}", column.value),
        Target::SourceMeasure(measure) => format!("measure {}", measure.value),
        Target::DatePart(part) => format!("part {part:?}"),
        other => panic!("{other:?}"),
    };
    sql.references().iter().map(|it| show(&it.target)).collect()
}

fn slice(text: &str, span: Span) -> &str {
    &text[span.start.offset..span.end.offset]
}

#[test]
fn a_field_uses_source_columns() {
    let sql =
        r#"'CAST(amount - "Tax" AS DECIMAL(10, 2)) + COUNT(x) OVER (PARTITION BY y ORDER BY z)'"#;
    let model = resolved(&with_fields(&[("net", sql)]));
    let net = model.fields().next().expect("a field");
    let sql = portable(model.field_expression(net));
    let columns = ["amount", "Tax", "x", "y", "z"].map(|it| format!("column {it}"));
    assert_eq!(targets(&model, sql), columns);
}

#[test]
fn the_unit_of_a_date_function_is_no_reference() {
    let model = resolved(&with_fields(&[
        ("a", "'DATEADD(day, day, DATEDIFF(MONTH, b, c))'"),
        ("b", "'DATEADD(1, 2) + f(day)'"),
    ]));
    let shown: Vec<_> = model
        .fields()
        .map(|id| targets(&model, portable(model.field_expression(id))).join(", "))
        .collect();
    let first = "part Day, column day, part Month, column b, column c";
    assert_eq!(shown, [first, "column day"]);
}

#[test]
fn a_field_may_have_the_name_of_its_column() {
    let text = with_fields(&[("amount", "amount + 0")]);
    let resolved = resolve(load(&text)).expect("it resolves");
    assert_eq!(resolved.report, Report::default());
}

#[test]
fn ids_of_another_resolution_give_none() {
    let text = with_fields(&[("a", "x")])
        + "    metrics:\n      - {name: total, expression: {nonportable_dialects: [{dialect: SNOWFLAKE, \
           expression: SUM(a)}]}}\nmetrics:\n  - {name: grand, expression: {nonportable_dialects: \
           [{dialect: SNOWFLAKE, expression: SUM(orders.a)}]}}\n";
    let model = load(&text);
    let first = resolve(Arc::clone(&model)).expect("it resolves").model;
    let second = resolve(model).expect("it resolves").model;
    for (model, is_known) in [(&first, true), (&first.clone(), true), (&second, false)] {
        for id in first.datasets() {
            assert_eq!(model.dataset(id).is_some(), is_known);
        }
        for id in first.fields() {
            assert_eq!(model.field(id).is_some(), is_known);
            assert_eq!(model.field_expression(id).is_some(), is_known);
        }
        let metrics: Vec<_> = first.metrics().collect();
        assert_eq!(metrics.len(), 2);
        for id in metrics {
            assert_eq!(model.metric(id).is_some(), is_known);
            assert_eq!(model.metric_expression(id).is_some(), is_known);
        }
    }
    assert!(first.fields().zip(second.fields()).all(|(a, b)| a != b));
}

#[test]
fn a_name_of_another_expression_has_no_target() {
    let text = with_fields(&[("a", "&shared x"), ("b", "x"), ("c", "*shared")]);
    let model = resolved(&text);
    let all: Vec<_> = model
        .fields()
        .map(|id| portable(model.field_expression(id)))
        .collect();
    for (at, sql) in all.iter().enumerate() {
        for (other, from) in all.iter().enumerate() {
            let found = sql.target(&from.expr().clone());
            assert_eq!(found.is_some(), at == other, "{at} {other}");
        }
    }
}

#[test]
fn only_names_have_targets() {
    let model = resolved(&with_fields(&[("a", "x + 1")]));
    let id = model.fields().next().expect("a field");
    let sql = portable(model.field_expression(id));
    assert!(sql.target(sql.expr()).is_none());
    let children = common::children(sql.expr());
    assert!(sql.target(children[0]).is_some());
    assert!(sql.target(children[1]).is_none());
}

#[test]
fn datasets_without_members_are_listed() {
    let text = "version: \"0.3.0.dev0\"\nname: m\ndatasets:\n  - {name: a, source: x.a}\n  \
                - {name: b, source: x.b}\n";
    let model = resolved(text);
    let names = model
        .datasets()
        .map(|id| model.dataset(id).expect("a dataset"));
    let names: Vec<_> = names.map(|it| it.name().value.as_str()).collect();
    assert_eq!(names, ["a", "b"]);
    assert_eq!(model.fields().count() + model.metrics().count(), 0);
}

#[test]
fn dialect_only_expressions_are_kept() {
    let text = "version: \"0.3.0.dev0\"\nname: m\ndatasets:\n  - name: a\n    source: x.a\n    \
                fields:\n      - {name: f, expression: {nonportable_dialects: [{dialect: SNOWFLAKE, \
                expression: \"x:y::int\"}]}}\n";
    let model = resolved(text);
    let id = model.fields().next().expect("a field");
    let expression = model.field_expression(id);
    assert!(matches!(expression, Some(ResolvedExpression::DialectOnly)));
}

#[test]
fn the_result_can_cross_threads() {
    fn check<T: Send + Sync + 'static>() {}
    check::<Resolved>();
    check::<ResolveError>();
}

#[test]
fn json_escapes_keep_their_place() {
    let text = r#"{"version": "0.3.0.dev0", "name": "m", "datasets": [{"name": "o", "source": "s",
        "fields": [{"name": "f", "expression": {"sql": "\u00e9 + a.b"}}]}]}"#;
    let model = load_str("m", text, Format::Json).expect("it loads").model;
    let error = resolve(Arc::new(model)).expect_err("it is rejected");
    let [problem] = error.report.diagnostics.as_slice() else {
        panic!("{error}");
    };
    assert_eq!(problem.code, Code::WrongQualifier);
    assert_eq!(problem.range, Some(5..8));
    assert_eq!(slice(text, problem.span), "a.b");
    assert!(problem.span_is_exact);
}

#[test]
fn an_error_prints_everything_about_it() {
    let error = resolve(load(&with_fields(&[("net", "source.amount")])));
    let error = error.expect_err("it is rejected").to_string();
    let expected = "7:39: error[EXP023]: field `net` of `orders`: `source.amount` has a \
                    qualifier, but a field uses the columns of its dataset's source by their \
                    names alone\n  hint: write `amount`";
    assert_eq!(error, expected);
}
