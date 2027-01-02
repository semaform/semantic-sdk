//! What names refer to, and what is reported when they refer to nothing.

mod common;

use std::fmt::Write as _;
use std::num::NonZeroUsize;
use std::sync::Arc;
use std::time::{Duration, Instant};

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
        ("c", "'DATEADD(DISTINCT day, d)'"),
    ]));
    let shown: Vec<_> = model
        .fields()
        .map(|id| targets(&model, portable(model.field_expression(id))).join(", "))
        .collect();
    let first = "part Day, column day, part Month, column b, column c";
    assert_eq!(shown, [first, "column day", "part Day, column d"]);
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

const SHOP: &str = "\
version: \"0.3.0.dev0\"
name: shop
datasets:
  - name: orders
    source: sales.public.orders
    fields:
      - {name: amount, expression: {sql: amount_cents / 100}}
      - {name: order, expression: {sql: order_number}}
      - {name: id, expression: {sql: o_id}}
    metrics:
      - {name: total, expression: {sql: SUM(amount)}}
      - {name: foreign, expression: {nonportable_dialects: [{dialect: SNOWFLAKE, expression: x}]}}
";
const CUSTOMERS: &str = "  - name: customers
    source: sales.public.customers
    fields:
      - {name: id, expression: {sql: c_id}}
      - {name: region, expression: {sql: c_region}}
    metrics:
      - {name: headcount, expression: {sql: COUNT(id)}}
";

/// The shop with `sql` as the metric `mine` of `orders`.
fn as_dataset_metric(sql: &str) -> String {
    format!("{SHOP}      - {{name: mine, expression: {{sql: {sql:?}}}}}\n{CUSTOMERS}")
}

/// The targets of the last metric, or the codes of the errors, each with what its hint
/// says to write.
fn outcome(text: &str) -> String {
    match resolve(load(text)) {
        Ok(Resolved { model, .. }) => {
            let of_datasets = |id: &MetricId| matches!(id, MetricId::Dataset(_));
            let last = match model.model().metrics() {
                [] => model.metrics().filter(of_datasets).nth(2),
                _ => model.metrics().last(),
            };
            let sql = portable(last.and_then(|id| model.metric_expression(id)));
            targets(&model, sql).join(", ")
        }
        Err(error) => {
            let show = |it: &Diagnostic| match instead(it) {
                Some(instead) => format!("{} -> {instead}", it.code),
                None => it.code.to_string(),
            };
            let shown: Vec<_> = error.report.diagnostics.iter().map(show).collect();
            shown.join(", ")
        }
    }
}

fn instead(diagnostic: &Diagnostic) -> Option<&str> {
    let hint = diagnostic.hint.as_ref()?;
    hint.strip_prefix("write `")?.strip_suffix('`')
}

/// Checks each outcome, and that doing what a hint says works.
#[track_caller]
fn check(document: impl Fn(&str) -> String, cases: &[(&str, &str)]) {
    for (sql, expected) in cases {
        assert_eq!(outcome(&document(sql)), *expected, "{sql}");
        let Err(error) = resolve(load(&document(sql))) else {
            continue;
        };
        if let [problem] = error.report.diagnostics.as_slice()
            && let (Some(instead), Some(range)) = (instead(problem), problem.range.clone())
        {
            let mut fixed = (*sql).to_owned();
            fixed.replace_range(range, instead);
            if let Err(error) = resolve(load(&document(&fixed))) {
                panic!("{sql} became {fixed}, which is no better: {error}");
            }
        }
    }
}

#[test]
fn a_dataset_metric_uses_its_dataset() {
    check(
        as_dataset_metric,
        &[
            ("SUM(amount)", "field orders.amount"),
            (
                "SUM(AMOUNT) / COUNT(\"AMOUNT\")",
                "field orders.amount, field orders.amount",
            ),
            ("SUM(\"ORDER\")", "field orders.order"),
            ("SUM(source.amount)", "column amount"),
            ("SUM(SOURCE.\"Tax\")", "column Tax"),
            ("SUM(\"SOURCE\".amount)", "column amount"),
            ("AGG(source.sales)", "measure sales"),
            (
                "agg((source.sales)) / COUNT(id)",
                "measure sales, field orders.id",
            ),
            ("SUM(\"source\".amount)", "EXP023 -> source.amount"),
            ("SUM(gross)", "EXP020 -> source.gross"),
            ("SUM(\"amount\")", "EXP020 -> amount"),
            ("SUM(\"order\")", "EXP020 -> \"ORDER\""),
            ("SUM(orders.amount)", "EXP023 -> amount"),
            ("SUM(orders.\"order\")", "EXP023 -> \"ORDER\""),
            ("SUM(orders.gross)", "EXP023 -> source.gross"),
            ("SUM(\"orders\".gross)", "EXP023 -> source.gross"),
            ("orders.total", "EXP023"),
            ("orders.\"total\"", "EXP023 -> source.\"total\""),
            ("orders.mine", "EXP023 -> source.mine"),
            ("SUM(customers.id)", "EXP023"),
            ("SUM(nope.id)", "EXP023"),
            ("SUM(source.a.b)", "EXP023"),
            ("total", "EXP024"),
            ("AGG(total)", "EXP024"),
            ("mine", "EXP024 -> source.mine"),
            ("AGG(amount)", "EXP023"),
            ("AGG(sales)", "EXP023 -> source.sales"),
            ("AGG(orders.total)", "EXP023"),
            ("AGG()", "EXP025"),
            ("AGG(*)", "EXP025"),
            ("AGG(DISTINCT source.a)", "EXP025"),
            ("AGG(source.a, source.b)", "EXP025"),
            ("AGG(SUM(source.a, nope))", "EXP025"),
            ("AGG(source.a) FILTER (WHERE x.y)", "EXP025"),
            ("AGG(source.a) OVER (ORDER BY nope)", "EXP025"),
            ("AGG(source.a) WITHIN GROUP (ORDER BY nope)", "EXP025"),
            ("METRIC(SUM(amount))", "EXP026"),
            ("METRIC(SUM(total))", "EXP026, EXP024"),
            (
                "nope + NOPE + AGG(nope)",
                "EXP020 -> source.nope, EXP023 -> source.nope",
            ),
        ],
    );
}

#[test]
fn the_own_qualifier_is_explained_by_what_follows_it() {
    let message = |sql: &str| {
        let error = resolve(load(&as_dataset_metric(sql))).expect_err("it is rejected");
        error.report.diagnostics[0].message.clone()
    };
    for (sql, rule) in [
        (
            "SUM(orders.amount)",
            "`orders.amount` cannot be used here: a dataset's metric uses its own fields \
             without a qualifier",
        ),
        (
            "orders.total",
            "`orders.total` cannot be used here: `total` is a metric, and a dataset's metric \
             cannot use another one or itself",
        ),
        (
            "SUM(orders.gross)",
            "`orders.gross` cannot be used here: the dataset declares no field `gross`",
        ),
    ] {
        assert!(message(sql).ends_with(rule), "{}", message(sql));
    }
}

#[test]
fn a_field_named_source_hides_the_source() {
    let document = |sql: &str| as_dataset_metric(sql).replace("name: amount,", "name: Source,");
    let document = |sql: &str| document(sql).replace("SUM(amount)", "COUNT(id)");
    let hidden = [
        ("SUM(source)", "field orders.Source"),
        ("SUM(source.amount)", "EXP028"),
        ("AGG(source.sales)", "EXP028"),
        // No hint, since `source.gross` would not work.
        ("SUM(gross)", "EXP020"),
        ("SUM(orders.gross)", "EXP023"),
        ("AGG(sales)", "EXP023"),
        ("SUM(\"source\".amount)", "EXP023"),
    ];
    check(document, &hidden);
    let text = document("SUM(source.amount)");
    let error = resolve(load(&text)).expect_err("it is rejected");
    let related = &error.report.diagnostics[0].related;
    assert_eq!(slice(&text, related[0].span), "Source");
}

#[test]
fn a_shared_expression_resolves_in_each_dataset() {
    let document = |second_field: &str| {
        format!(
            "version: \"0.3.0.dev0\"\nname: m\ndatasets:\n  - name: a\n    source: x.a\n    \
             fields: [{{name: amount, expression: {{sql: x}}}}]\n    \
             metrics: [{{name: total, expression: &total {{sql: SUM(amount)}}}}]\n  \
             - name: b\n    source: x.b\n    \
             fields: [{{name: {second_field}, expression: {{sql: x}}}}]\n    \
             metrics: [{{name: total, expression: *total}}]\n"
        )
    };
    let model = resolved(&document("amount"));
    let found: Vec<_> = model
        .metrics()
        .map(|id| targets(&model, portable(model.metric_expression(id))).join(", "))
        .collect();
    assert_eq!(found, ["field a.amount", "field b.amount"]);

    let text = document("other");
    let error = resolve(load(&text)).expect_err("it is rejected");
    let [problem] = error.report.diagnostics.as_slice() else {
        panic!("{error}");
    };
    assert_eq!(slice(&text, problem.span), "amount");
    let (dataset, name) = ("b".to_owned(), "total".to_owned());
    assert_eq!(problem.subject, Subject::DatasetMetric { dataset, name });
}

#[test]
fn a_shadow_is_only_a_warning() {
    let text = with_fields(&[("amount", "gross / 100"), ("net", "amount - amount")]);
    let resolved = resolve(load(&text)).expect("it resolves");
    let [warning] = resolved.report.diagnostics.as_slice() else {
        panic!("{:?}", resolved.report);
    };
    let found = (warning.code, warning.severity);
    assert_eq!(
        found,
        (Code::ShadowedField, semaform_model::Severity::Warning)
    );
    let net = resolved.model.fields().nth(1).expect("a field");
    let sql = portable(resolved.model.field_expression(net));
    let columns = ["column amount", "column amount"];
    assert_eq!(targets(&resolved.model, sql), columns);
}

/// The shop with `sql` as the last metric of the model.
fn as_model_metric(sql: &str) -> String {
    format!(
        "{SHOP}{CUSTOMERS}metrics:\n  \
         - {{name: grand, expression: {{sql: SUM(orders.amount)}}}}\n  \
         - {{name: amount, expression: {{sql: SUM(orders.amount)}}}}\n  \
         - {{name: mine, expression: {{sql: {sql:?}}}}}\n"
    )
}

#[test]
fn a_model_metric_uses_any_dataset() {
    check(
        as_model_metric,
        &[
            (
                "SUM(orders.amount) / COUNT(customers.id)",
                "field orders.amount, field customers.id",
            ),
            ("SUM(ORDERS.\"ORDER\")", "field orders.order"),
            ("AGG(orders.total) / 2", "metric orders.total"),
            ("agg((\"ORDERS\".foreign))", "metric orders.foreign"),
            ("orders.total", "EXP024 -> AGG(orders.total)"),
            ("grand", "EXP024"),
            ("AGG(grand)", "EXP024"),
            ("mine", "EXP024"),
            // Also a metric, but only the field makes sense here.
            ("SUM(amount)", "EXP023 -> orders.amount"),
            ("SUM(\"order\")", "EXP023 -> orders.\"ORDER\""),
            // Two datasets have it.
            ("COUNT(id)", "EXP023"),
            ("total", "EXP023 -> AGG(orders.total)"),
            ("AGG(total)", "EXP023 -> orders.total"),
            ("AGG(id)", "EXP023"),
            ("nope", "EXP023"),
            ("SUM(source.amount)", "EXP021"),
            ("SUM(orders.gross)", "EXP020"),
            ("SUM(orders.\"amount\")", "EXP020 -> orders.amount"),
            ("SUM(\"orders\".amount)", "EXP021 -> orders.amount"),
            ("SUM(\"orders\".\"amount\")", "EXP021 -> orders.amount"),
            ("SUM(\"orders\".total)", "EXP021"),
            ("AGG(\"orders\".amount)", "EXP021"),
            ("SUM(nope.amount)", "EXP021"),
            ("AGG(nope.total)", "EXP021"),
            ("AGG(\"orders\".total)", "EXP021 -> orders.total"),
            ("AGG(orders.\"total\")", "EXP022 -> orders.total"),
            ("AGG(orders.amount)", "EXP022"),
            ("AGG(orders.nope)", "EXP022"),
            ("SUM(a.orders.amount)", "EXP023"),
            ("AGG(orders.total) FILTER (WHERE x)", "EXP025"),
            ("METRIC(SUM(orders.amount))", "EXP026"),
            (
                "DATEDIFF(day, orders.id, orders.id)",
                "part Day, field orders.id, field orders.id",
            ),
            (
                "orders.amount + AGG(orders.amount) + orders.amount",
                "EXP022",
            ),
            // The parts differ, though the text without quotes does not.
            ("\"A.B\".c + a.\"B.C\" + A.\"B.C\"", "EXP021, EXP021"),
        ],
    );
}

#[test]
fn a_dataset_can_be_named_source() {
    let document = |sql: &str, model_sql: &str| {
        format!(
            "version: \"0.3.0.dev0\"\nname: m\ndatasets:\n  - name: source\n    source: x.a\n    \
             fields: [{{name: amount, expression: {{sql: x}}}}]\n    \
             metrics: [{{name: total, expression: {{sql: {sql}}}}}]\nmetrics:\n  \
             - {{name: grand, expression: {{sql: {model_sql}}}}}\n"
        )
    };
    let model = resolved(&document("SUM(source.amount)", "SUM(source.amount)"));
    let found: Vec<_> = model
        .metrics()
        .map(|id| targets(&model, portable(model.metric_expression(id))).join(", "))
        .collect();
    assert_eq!(found, ["column amount", "field source.amount"]);
}

/// Version 0.3 has no reference that could close a cycle, so there is no search for one.
#[test]
fn references_cannot_form_a_cycle() {
    let fields = resolved(&with_fields(&[("a", "b"), ("b", "a")]));
    let first = fields.fields().next().expect("a field");
    let sql = portable(fields.field_expression(first));
    assert_eq!(targets(&fields, sql), ["column b"]);
    check(
        as_dataset_metric,
        &[("total", "EXP024"), ("mine", "EXP024 -> source.mine")],
    );
    check(as_model_metric, &[("grand", "EXP024"), ("mine", "EXP024")]);
    check(as_model_metric, &[("AGG(mine)", "EXP024")]);
}

#[test]
fn one_broken_expression_gives_one_error() {
    let use_total = "AGG(orders.total) + AGG(orders.mine)";
    let with = |own: &str| {
        format!(
            "{}metrics:\n  - {{name: grand, expression: {{sql: {use_total}}}}}\n",
            as_dataset_metric(own)
        )
    };
    assert_eq!(outcome(&with("SUM(amount")), "EXP001");
    assert_eq!(outcome(&with("SUM(nope)")), "EXP020 -> source.nope");
    // Two fields collide, and both kinds of metric use one of them.
    let text = with("SUM(id)").replace("name: order,", "name: \u{131}d,");
    let text = text.replace(use_total, "SUM(orders.id)");
    assert_eq!(outcome(&text), "EXP027");
}

#[test]
fn a_long_name_is_an_error_even_if_it_matches() {
    // In upper case the declared name has 130 characters, though it was written with 65.
    let declared = "\u{df}".repeat(65);
    let document =
        |sql: &str| as_dataset_metric(sql).replace("name: order,", &format!("name: {declared},"));
    let long = "S".repeat(130);
    check(
        document,
        &[(
            &format!("SUM({declared})"),
            &format!("field orders.{declared}"),
        )],
    );
    check(document, &[(&format!("SUM({long})"), "EXP030")]);
    let in_model =
        |sql: &str| as_model_metric(sql).replace("name: order,", &format!("name: {declared},"));
    check(in_model, &[(&format!("SUM(orders.{long})"), "EXP030")]);
    check(in_model, &[(&format!("SUM({long}.id)"), "EXP030")]);
    // Other mistakes come first.
    check(document, &[(&format!("SUM(customers.{long})"), "EXP023")]);
    let hidden = |sql: &str| document(sql).replace("name: id,", "name: source,");
    check(
        hidden,
        &[(&format!("SUM(source.{long})"), "EXP028, EXP020")],
    );
}

fn error_with(text: &str, limits: &ResolveLimits) -> Report {
    let error = resolve_with(load(text), limits);
    error.expect_err("it is rejected").report
}

#[test]
fn the_model_has_a_token_limit() {
    let text = with_fields(&[("one", "a.b"), ("c", "c")])
        + "    metrics:\n      - {name: total, expression: {sql: SUM(c)}}\n\
           metrics:\n  - {name: grand, expression: {sql: nope}}\n";
    let found = |tokens| {
        let limits = ResolveLimits::default().with_max_tokens(tokens);
        let report = error_with(&text, &limits);
        let all = report.diagnostics.iter();
        all.map(|it| (it.code, slice(&text, it.span).to_owned()))
            .collect::<Vec<_>>()
    };
    let first = (Code::WrongQualifier, "a.b".to_owned());
    let over = |sql: &str| (Code::ModelOverLimit, sql.to_owned());
    assert_eq!(found(7), [first.clone(), over("SUM(c)")]);
    assert_eq!(found(8), [first.clone(), over("nope")]);
    let last = (Code::WrongQualifier, "nope".to_owned());
    assert_eq!(found(9), [first, last]);
}

#[test]
fn the_default_limit_holds_a_large_model() {
    let sum = |terms: usize| format!("a{}", "+a".repeat(terms - 1));
    let model = |count: usize, sql: &str| {
        let names: Vec<_> = (0..count).map(|at| format!("f{at}")).collect();
        let fields: Vec<_> = names.iter().map(|name| (name.as_str(), sql)).collect();
        with_fields(&fields)
    };
    let large = resolved(&model(10_000, &(sum(10) + "+1")));
    assert_eq!(large.fields().count(), 10_000);
    let report = error_with(&model(11, &sum(50_000)), &ResolveLimits::default());
    let codes: Vec<_> = report.diagnostics.iter().map(|it| it.code).collect();
    assert_eq!(codes, [Code::ModelOverLimit]);
}

#[test]
fn diagnostics_are_limited_and_sorted() {
    let long = "n".repeat(1 << 20);
    let wrong = format!("{}.x", &long[10..]);
    let text = with_fields(&[
        ("a", "b + 1"),
        ("b", "a + 1"),
        ("c", "a"),
        ("d", &wrong),
        ("e", "x.y"),
        (&long, "z.y"),
        ("f", "z.y"),
    ]);
    let two = NonZeroUsize::new(2).expect("not zero");
    let limits = ResolveLimits::default().with_max_errors(two);
    let limits = limits.with_max_warnings(1);
    let report = error_with(&text, &limits);
    let found: Vec<_> = report.diagnostics.iter().map(|it| it.code).collect();
    let warning = Code::ShadowedField;
    assert_eq!(found, [warning, Code::WrongQualifier, Code::NameTooLong]);
    let omitted = (report.omitted_errors, report.omitted_warnings);
    assert_eq!(omitted, (3, 2));
    assert!(format!("{report:?}").len() < 10_000);
}

#[test]
fn resolving_takes_linear_time() {
    let time = |text: String| -> Duration {
        let model = load(&text);
        let start = Instant::now();
        let _ = resolve(model);
        start.elapsed()
    };
    let columns = |count: usize| {
        let names: Vec<_> = (0..count).map(|at| format!("f{at}")).collect();
        let fields: Vec<_> = names.iter().map(|it| (it.as_str(), "x")).collect();
        (names.join(" + "), with_fields(&fields))
    };
    let metric = |sql: &str| format!("    metrics: [{{name: m, expression: {{sql: {sql}}}}}]\n");
    common::assert_near_linear(8_000, |count| time(columns(count).1));
    common::assert_near_linear(8_000, |count| {
        let (sum, text) = columns(count);
        time(text + &metric(&sum))
    });
    common::assert_near_linear(16_000, |count| {
        time(columns(1).1 + &metric(&"nope + ".repeat(count)).replace("+ }", "+ 1}"))
    });
    // A long declared name must not be read again for each use.
    common::assert_near_linear(16_000, |count| {
        let mut text = columns(1).1.replace("orders", &"o".repeat(count * 8));
        let sql = "f0 + ".repeat(count) + "1";
        let _ = writeln!(text, "metrics: [{{name: m, expression: {{sql: {sql}}}}}]");
        time(text)
    });
}

#[test]
fn a_metric_named_after_what_it_uses_gets_the_right_hint() {
    check(
        as_dataset_metric,
        &[
            ("SUM(mine)", "EXP024 -> source.mine"),
            ("AGG(mine)", "EXP024 -> source.mine"),
            // Another metric may well be what was meant, and cannot be used.
            ("SUM(total)", "EXP024"),
            ("AGG(total)", "EXP024"),
        ],
    );
    let hidden = |sql: &str| as_dataset_metric(sql).replace("name: id,", "name: source,");
    let hidden = |sql: &str| hidden(sql).replace("COUNT(id)", "COUNT(*)");
    check(hidden, &[("SUM(mine)", "EXP024")]);
    let document = |sql: &str| as_model_metric(sql).replace("name: grand,", "name: total,");
    check(
        document,
        &[
            ("AGG(total) / 2", "EXP024 -> orders.total"),
            ("total / 2", "EXP024 -> AGG(orders.total)"),
        ],
    );
    let same = |sql: &str| as_model_metric(sql).replace("name: mine,", "name: total,");
    check(same, &[("AGG(total)", "EXP024 -> orders.total")]);
    // Two datasets have it.
    let both = |sql: &str| document(sql).replace("name: headcount,", "name: total,");
    check(both, &[("AGG(total)", "EXP024"), ("total", "EXP024")]);
}

#[test]
fn uses_of_a_reported_name_are_not_reported_again() {
    let dotless = "\u{131}";
    // Two datasets.
    let datasets = |sql: &str| {
        let text = as_model_metric(sql).replace("orders", "i");
        text.replace("name: customers", &format!("name: {dotless}"))
    };
    check(
        datasets,
        &[("SUM(i.amount) + SUM(i.zz) + AGG(i.zz)", "EXP027")],
    );
    // Two metrics of a dataset.
    let named = |text: String| {
        let text = text.replace("name: total,", "name: i,");
        text.replace("name: foreign,", &format!("name: {dotless},"))
    };
    check(
        |sql| named(as_dataset_metric(sql)),
        &[("i + AGG(i)", "EXP027")],
    );
    check(
        |sql| named(as_model_metric(sql)),
        &[("orders.i + AGG(orders.i)", "EXP027")],
    );
    // Two metrics of the model.
    let metrics = |sql: &str| {
        let text = as_model_metric(sql).replace("name: grand,", "name: i,");
        text.replace(
            "name: amount, expression: {sql: SUM",
            &format!("name: {dotless}, expression: {{sql: SUM"),
        )
    };
    check(metrics, &[("i + AGG(i)", "EXP027")]);
    // A name that is too long.
    let long = "n".repeat(129);
    let too_long = |text: String| {
        text.replace(
            "name: id, expression: {sql: o_id}",
            &format!("name: {long}, expression: {{sql: o_id}}"),
        )
    };
    let (own, qualified) = (format!("SUM({long})"), format!("SUM(orders.{long})"));
    check(|sql| too_long(as_dataset_metric(sql)), &[(&own, "EXP030")]);
    check(
        |sql| too_long(as_model_metric(sql)),
        &[(&qualified, "EXP030")],
    );
}

#[test]
fn a_name_is_reported_once_inside_agg_and_once_outside() {
    check(
        as_model_metric,
        &[("nope + AGG(nope) + NOPE + AGG(NOPE)", "EXP023, EXP023")],
    );
}

#[test]
fn hints_are_left_out_when_they_would_mislead() {
    // `id` alone would be another column.
    let field = |sql: &str| as_dataset_metric("COUNT(*)").replace("amount_cents / 100", sql);
    let error = resolve(load(&field("customers.id"))).expect_err("it is rejected");
    assert_eq!(error.report.diagnostics[0].code, Code::WrongQualifier);
    assert_eq!(error.report.diagnostics[0].hint, None);

    // Two datasets have a field `id`, so the one metric `id` may not be what was meant.
    let returns = "  - name: returns\n    source: s.returns\n    \
                   metrics: [{name: id, expression: {sql: COUNT(*)}}]\nmetrics:\n";
    let text = as_model_metric("id").replace(
        "metrics:\n  - {name: grand",
        &format!("{returns}  - {{name: grand"),
    );
    assert!(text.contains("returns"));
    assert_eq!(outcome(&text), "EXP023");

    let hint = |sql: &str| {
        let error = resolve(load(&as_model_metric(sql))).expect_err("it is rejected");
        let [problem] = error.report.diagnostics.as_slice() else {
            panic!("{error}");
        };
        assert_eq!(problem.code, Code::ReservedMetric);
        problem.hint.is_some()
    };
    assert!(hint("METRIC(SUM(orders.id))"));
    assert!(!hint("METRIC(orders.id, orders.id)"));
    assert!(!hint("METRIC(DISTINCT orders.id)"));
    assert!(!hint("METRIC(orders.id) FILTER (WHERE orders.id > 1)"));
    assert!(!hint("METRIC(orders.id) OVER (ORDER BY orders.id)"));
    assert!(!hint("METRIC(orders.id) WITHIN GROUP (ORDER BY orders.id)"));
}

#[test]
fn a_field_with_only_dialect_text_shadows_nothing() {
    let text = with_fields(&[("a", "x"), ("b", "a + 1")]).replace(
        "{sql: x}",
        "{nonportable_dialects: [{dialect: SNOWFLAKE, expression: x}]}",
    );
    let resolved = resolve(load(&text)).expect("it resolves");
    assert_eq!(resolved.report, Report::default());
}

#[test]
fn diagnostics_at_one_place_are_sorted_by_code() {
    let (first, second) = ("i".repeat(129), "\u{131}".repeat(129));
    let text = with_fields(&[(&first, "x"), (&second, "x")]);
    assert_eq!(outcome(&text), "EXP030, EXP027, EXP030");
}

#[test]
fn quoted_functions_that_change_names_are_reported() {
    let cases = [
        (r#""AGG"(orders.total)"#, "EXP040 -> AGG"),
        (r#""agg"((orders.total))"#, "EXP040 -> AGG"),
        (r#""DATEADD"(day, 1, orders.id)"#, "EXP040 -> DATEADD"),
        (
            r#""DateDiff"(day, orders.id, orders.id)"#,
            "EXP040 -> DATEDIFF",
        ),
        (r#""metric"(nope)"#, "EXP040"),
        // Others do not change what their names mean, so only `check` refuses them.
        (r#""SUM"(orders.amount)"#, "field orders.amount"),
        (r#""SUM"(nope)"#, "EXP023"),
    ];
    check(as_model_metric, &cases);

    let hints = |document: String| {
        let error = resolve(load(&document)).expect_err("a quoted function");
        let [problem] = error.report.diagnostics.as_slice() else {
            panic!("{error}");
        };
        assert_eq!(problem.code, Code::UnknownFunction);
        let written = slice(&document, problem.span).replace('\\', "");
        assert!(problem.message.contains(&written), "{}", problem.message);
        problem.hint.clone()
    };
    let without = Some("leave out the quoted word".to_owned());
    assert_eq!(
        hints(as_model_metric(r#""metric"(SUM(orders.amount))"#)),
        without
    );
    assert_eq!(
        hints(as_model_metric(r#""METRIC"(orders.id, orders.id)"#)),
        None
    );
    // Nothing inside is looked at.
    let write = |name| Some(format!("write `{name}`"));
    assert_eq!(
        hints(as_model_metric(r#""AGG"(DISTINCT nope)"#)),
        write("AGG")
    );
    assert_eq!(
        hints(as_model_metric(r#""DATEADD"(nope, a.b.c)"#)),
        write("DATEADD")
    );
    // Without quotes it would be the next error.
    assert_eq!(hints(with_fields(&[("a", r#"'"AGG"(x)'"#)])), None);
}
