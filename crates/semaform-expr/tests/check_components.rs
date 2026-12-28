//! What a metric consists of, or why no query can use it.

mod common;

use std::sync::Arc;

use common::checking::*;
use semaform_expr::*;

/// The shop with metrics of `orders` of every kind, and this as a metric of the model.
fn text(sql: &str) -> String {
    let of_orders = [
        ("total", "SUM(amount)", ""),
        ("mean", "SUM(amount) / NULLIF(COUNT(*), 0)", ""),
        ("running", "SUM(SUM(amount)) OVER (ORDER BY day)", ""),
        ("mean_share", "AVG(share) FILTER (WHERE active)", ""),
        ("measured", "AGG(source.x)", ""),
        ("of_foreign", "SUM(foreign)", ""),
        ("vendor", "VENDOR", ""),
    ];
    shop(&of_orders, &[("m", sql, "")]).replace(
        "expression: {sql: \"VENDOR\"}",
        "expression: {nonportable_dialects: [{dialect: SNOWFLAKE, expression: v}]}",
    )
}

fn blockers(model: &CheckedModel, id: MetricId) -> &[Blocker] {
    match model.metric(id).expect("the metric").queryable() {
        Queryable::No(blockers) => blockers,
        other => panic!("not blocked: {other:?}"),
    }
}

fn components(model: &CheckedModel, id: MetricId) -> &[Component] {
    match model.metric(id).expect("the metric").queryable() {
        Queryable::Yes(components) => components,
        other => panic!("not queryable: {other:?}"),
    }
}

fn metric(model: &CheckedModel, name: &str) -> MetricId {
    let resolved = model.resolved();
    let named = |id: &MetricId| resolved.metric(*id).expect("a metric").name().value == name;
    resolved.metrics().find(named).expect("the metric")
}

fn dataset_name(model: &CheckedModel, id: DatasetId) -> &str {
    &model
        .resolved()
        .dataset(id)
        .expect("a dataset")
        .name()
        .value
}

fn show_blocker(model: &CheckedModel, text: &str, blocker: &Blocker) -> String {
    let found = blocker.diagnostic(model).expect("a diagnostic");
    assert_eq!(found.code, blocker.code());
    assert!(found.span_is_exact);
    format!("{} {}", found.code, slice(text, found.span))
}

/// The components of a metric, or its blockers, or `unknown`.
fn show(text: &str, name: &str) -> String {
    let model = checked(text);
    let resolved = model.resolved();
    let part = |id: ExprId| {
        let range = model.expr(id).expect("the part").range();
        let id = metric(&model, name);
        let sql = resolved.metric(id).expect("it").expression().sql();
        sql.expect("SQL").as_str()[range].to_owned()
    };
    let shown: Vec<_> = match model.metric(metric(&model, name)).expect("it").queryable() {
        Queryable::Yes(components) => components
            .iter()
            .map(|it| {
                let source = match it.source {
                    ComponentSource::Metric(id) => {
                        assert_eq!(MetricId::Dataset(id), metric(&model, name));
                        "itself".to_owned()
                    }
                    ComponentSource::Aggregate(id) => part(id),
                    ComponentSource::Evaluated { call, metric } => {
                        let metric = resolved.metric(MetricId::Dataset(metric)).expect("it");
                        format!("{} = {}", part(call), metric.name().value)
                    }
                    ref other => panic!("{other:?}"),
                };
                let fields = it.windowed_fields.iter();
                let fields = fields.map(|id| &resolved.field(*id).expect("it").name().value);
                let fields: String = fields.map(|it| format!(" +{it}")).collect();
                format!("{}: {source}{fields}", dataset_name(&model, it.home))
            })
            .collect(),
        Queryable::No(blockers) => blockers
            .iter()
            .map(|it| show_blocker(&model, text, it))
            .collect(),
        Queryable::Unknown => vec!["unknown".to_owned()],
        other => panic!("{other:?}"),
    };
    shown.join(", ")
}

#[track_caller]
fn each(cases: &[(&str, &str)]) {
    for (sql, expected) in cases {
        assert_eq!(show(&text(sql), "m"), *expected, "{sql}");
    }
}

#[test]
fn a_dataset_metric_is_one_component() {
    for (name, expected) in [
        ("total", "orders: itself"),
        ("mean", "orders: itself"),
        ("measured", "orders: itself"),
        ("headcount", "customers: itself"),
    ] {
        assert_eq!(show(&text("SUM(orders.amount)"), name), expected);
    }
}

#[test]
fn each_aggregate_of_a_model_metric_is_one() {
    each(&[
        ("SUM(orders.amount)", "orders: SUM(orders.amount)"),
        (
            "SUM(orders.amount) / COUNT(DISTINCT customers.id)",
            "orders: SUM(orders.amount), customers: COUNT(DISTINCT customers.id)",
        ),
        (
            "SUM(orders.amount) + SUM(orders.amount)",
            "orders: SUM(orders.amount), orders: SUM(orders.amount)",
        ),
        (
            "COALESCE(CASE WHEN MAX(orders.active) THEN 1 END, 0)",
            "orders: MAX(orders.active)",
        ),
        (
            "PERCENTILE_CONT(0.5) WITHIN GROUP (ORDER BY orders.amount)",
            "orders: PERCENTILE_CONT(0.5) WITHIN GROUP (ORDER BY orders.amount)",
        ),
        (
            "SUM(orders.amount * orders.rate) FILTER (WHERE orders.active)",
            "orders: SUM(orders.amount * orders.rate) FILTER (WHERE orders.active)",
        ),
    ]);
    // The same call twice has two places.
    let model = checked(&text("SUM(orders.amount) + SUM(orders.amount)"));
    let found = components(&model, metric(&model, "m"));
    assert_ne!(found[0].source, found[1].source);
}

#[test]
fn agg_stays_a_reference() {
    each(&[
        ("AGG(orders.mean)", "orders: AGG(orders.mean) = mean"),
        (
            "AGG(orders.total) / AGG(customers.headcount)",
            "orders: AGG(orders.total) = total, \
             customers: AGG(customers.headcount) = headcount",
        ),
        (
            "AGG(orders.total) + SUM(orders.cost)",
            "orders: AGG(orders.total) = total, orders: SUM(orders.cost)",
        ),
    ]);
}

#[test]
fn blocked() {
    each(&[
        (
            "SUM(orders.amount) * customers.balance",
            "EXP060 customers.balance",
        ),
        ("orders.amount", "EXP060 orders.amount"),
        (
            "SUM(orders.amount) OVER ()",
            "EXP061 SUM(orders.amount) OVER ()",
        ),
        ("COUNT(*)", "EXP062 COUNT(*)"),
        ("SUM(1)", "EXP062 SUM(1)"),
        (
            "COUNT(*) FILTER (WHERE orders.active)",
            "EXP062 COUNT(*) FILTER (WHERE orders.active)",
        ),
        (
            "SUM(orders.amount * customers.balance)",
            "EXP063 SUM(orders.amount * customers.balance)",
        ),
        ("42", "EXP064 42"),
        ("COALESCE(NULL, 1)", "EXP064 COALESCE(NULL, 1)"),
        ("AGG(orders.running)", "EXP065 AGG(orders.running)"),
        // Fields in a window are no reason of their own, but aggregates are.
        (
            "RANK() OVER (PARTITION BY orders.status ORDER BY SUM(orders.amount))",
            "EXP061 RANK() OVER (PARTITION BY orders.status ORDER BY SUM(orders.amount))",
        ),
        (
            "SUM(COUNT(*)) OVER (ORDER BY orders.day) + orders.cost",
            "EXP061 SUM(COUNT(*)) OVER (ORDER BY orders.day), EXP062 COUNT(*), \
             EXP060 orders.cost",
        ),
        (
            "SUM(AGG(orders.running)) OVER ()",
            "EXP061 SUM(AGG(orders.running)) OVER (), EXP065 AGG(orders.running)",
        ),
    ]);
    let text = text("SUM(orders.amount)");
    let running = "EXP061 SUM(SUM(amount)) OVER (ORDER BY day)";
    assert_eq!(show(&text, "running"), running);
}

#[test]
fn known_reasons_win() {
    each(&[
        // Nothing blocks it and all was read.
        ("AGG(orders.total)", "orders: AGG(orders.total) = total"),
        // Something was not read.
        ("AGG(orders.vendor)", "unknown"),
        ("SUM(orders.foreign)", "unknown"),
        ("AGG(orders.of_foreign)", "unknown"),
        (
            "SUM(orders.amount) FILTER (WHERE orders.foreign)",
            "unknown",
        ),
        ("AGG(orders.vendor) + SUM(orders.amount)", "unknown"),
        // Both.
        ("AGG(orders.vendor) + COUNT(*)", "EXP062 COUNT(*)"),
        ("SUM(orders.foreign) + orders.cost", "EXP060 orders.cost"),
        ("orders.foreign", "EXP060 orders.foreign"),
        (
            "AGG(orders.running) + AGG(orders.vendor) + AGG(orders.running)",
            "EXP065 AGG(orders.running), EXP065 AGG(orders.running)",
        ),
        (
            "SUM(orders.foreign) OVER ()",
            "EXP061 SUM(orders.foreign) OVER ()",
        ),
        // Only blocked.
        ("AGG(orders.running) * 2", "EXP065 AGG(orders.running)"),
    ]);
    let text = text("SUM(orders.amount)");
    assert_eq!(show(&text, "vendor"), "unknown");
    assert_eq!(show(&text, "of_foreign"), "unknown");
    let model = checked(&text);
    let vendor = model.metric(metric(&model, "vendor")).expect("it");
    assert!(vendor.primary_blocker().is_none());
}

#[test]
fn the_reason_to_report() {
    let primary = |sql: &str| {
        let text = text(sql);
        let model = checked(&text);
        let found = model.metric(metric(&model, "m")).expect("it");
        show_blocker(&model, &text, found.primary_blocker().expect("a blocker"))
    };
    let (field, window, none) = ("orders.cost", "SUM(orders.amount) OVER ()", "COUNT(*)");
    for [a, b, c] in [
        [field, window, none],
        [field, none, window],
        [window, field, none],
        [window, none, field],
        [none, field, window],
        [none, window, field],
    ] {
        assert_eq!(primary(&format!("{a} + {b} + {c}")), "EXP060 orders.cost");
    }
    let several = "SUM(orders.amount * customers.balance)";
    let running = "AGG(orders.running)";
    for (sql, expected) in [
        (format!("{none} + {window}"), format!("EXP061 {window}")),
        (format!("{none} + {several}"), format!("EXP062 {none}")),
        (format!("{several} + {none}"), format!("EXP063 {several}")),
        (format!("{running} + {none}"), format!("EXP062 {none}")),
        (
            format!("{running} + {running} / 2"),
            format!("EXP065 {running}"),
        ),
        (
            "orders.cost - orders.amount".to_owned(),
            "EXP060 orders.cost".to_owned(),
        ),
    ] {
        assert_eq!(primary(&sql), expected, "{sql}");
    }
}

#[test]
fn blockers_have_the_codes_of_the_specification() {
    let codes = |sql: &str| {
        let model = checked(&text(sql));
        let found = blockers(&model, metric(&model, "m"));
        let codes = found.iter().map(|it| (it.kind, it.specification_code()));
        codes.collect::<Vec<_>>()
    };
    let grain = Some("E_AMBIGUOUS_MEASURE_GRAIN");
    let sql = "orders.cost + RANK() OVER (ORDER BY 1) + COUNT(*) + SUM(orders.id * customers.id) \
               + AGG(orders.running)";
    let expected = [
        (
            BlockerKind::UnaggregatedField,
            Some("E_UNAGGREGATED_FINER_GRAIN_REFERENCE"),
        ),
        (BlockerKind::Window, Some("E_DEFERRED_WINDOWED_METRIC")),
        (BlockerKind::NoHomeDataset, grain),
        (BlockerKind::SeveralHomeDatasets, grain),
        (BlockerKind::BlockedMetric, None),
    ];
    assert_eq!(codes(sql), expected);
    assert_eq!(codes("42"), [(BlockerKind::NoAggregate, None)]);
}

#[test]
fn diagnostics_of_blockers() {
    let text = text("COUNT(*) + AGG(orders.running)");
    let model = checked(&text);
    let found = blockers(&model, metric(&model, "m"));
    let first = found[0].diagnostic(&model).expect("a diagnostic");
    assert_eq!(first.subject, Subject::ModelMetric("m".to_owned()));
    let of_count = first.hint.expect("a hint");
    assert!(of_count.contains("AGG"), "{of_count}");
    // It leads to the reason in the other metric.
    let second = found[1].diagnostic(&model).expect("a diagnostic");
    let places: Vec<_> = second
        .related
        .iter()
        .map(|it| slice(&text, it.span))
        .collect();
    assert_eq!(places, ["SUM(SUM(amount)) OVER (ORDER BY day)"]);
    // Neither is in the report.
    let hint = |sql: &str| {
        let model = checked(&self::text(sql));
        let found = blockers(&model, metric(&model, "m"))[0].diagnostic(&model);
        found.expect("a diagnostic").hint.expect("a hint")
    };
    assert_eq!(hint("COUNT(*) FILTER (WHERE orders.active)"), of_count);
    // No dataset's metric can have this filter.
    let two = hint("COUNT(*) FILTER (WHERE orders.active AND customers.active)");
    assert!(!two.contains("AGG") && two.contains("one dataset"), "{two}");
    assert!(report(&text).diagnostics.is_empty());

    let other = checked(&text);
    assert!(found[0].diagnostic(&other).is_none());
    assert!(found[0].diagnostic(&model.clone()).is_some());
}

#[test]
fn windowed_fields() {
    each(&[
        ("AVG(orders.share)", "orders: AVG(orders.share) +share"),
        (
            "SUM(orders.amount) FILTER (WHERE orders.share > orders.share / 2)",
            "orders: SUM(orders.amount) FILTER (WHERE orders.share > orders.share / 2) +share",
        ),
        (
            "SUM(orders.amount) / AVG(orders.share)",
            "orders: SUM(orders.amount), orders: AVG(orders.share) +share",
        ),
        (
            "AGG(orders.mean_share)",
            "orders: AGG(orders.mean_share) = mean_share +share",
        ),
    ]);
    let calls = vec!["AGG(orders.mean_share)"; 1000].join(" + ");
    let model = checked(&text(&calls));
    let own = &components(&model, metric(&model, "mean_share"))[0].windowed_fields;
    let uses = components(&model, metric(&model, "m"));
    assert_eq!((own.len(), uses.len()), (1, 1000));
    assert!(uses.iter().all(|it| Arc::ptr_eq(&it.windowed_fields, own)));
}

#[test]
fn joins_that_repeat_measures() {
    let text = text("SUM(orders.amount) / COUNT(DISTINCT customers.id)").replace(
        "source: s.customers\n",
        "source: s.customers\n    primary_key: [id]\n",
    ) + "relationships:\n  - {name: buyer, from: orders, to: customers, \
           from_columns: [id], to_columns: [id]}\n";
    let model = checked(&text);
    let homes: Vec<_> = components(&model, metric(&model, "m"))
        .iter()
        .map(|it| it.home)
        .collect();
    let [orders, customers] = homes[..] else {
        panic!("{homes:?}");
    };
    let path = |from, to| model.resolved().path(from, to);
    assert_eq!(path(orders, customers).expect("a path").steps().len(), 1);
    assert_eq!(path(orders, orders).expect("a path").steps().len(), 0);
    assert_eq!(path(customers, customers).expect("a path").steps().len(), 0);
    // Grouping customers by a field of orders would count each several times.
    let refused = path(customers, orders);
    assert!(matches!(refused, Err(PathError::WrongDirection { .. })));
}
