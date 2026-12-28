//! Properties of references that hold for any model.

mod common;

use std::collections::BTreeSet;
use std::sync::Arc;

use proptest::prelude::*;
use proptest::sample::select;
use semaform_expr::{
    Expr, ExprKind, MetricId, ResolvedExpression, ResolvedModel, ResolvedSql, Subject, Target,
    resolve,
};
use semaform_model::{Format, SemanticModel, load_str};

fn load(text: &str) -> Arc<SemanticModel> {
    let loaded = load_str("m", text, Format::Yaml);
    Arc::new(
        loaded
            .unwrap_or_else(|error| panic!("{error}\n{text}"))
            .model,
    )
}

fn portable(expression: Option<&ResolvedExpression>) -> &ResolvedSql {
    match expression {
        Some(ResolvedExpression::Portable(sql)) => sql,
        other => panic!("not portable: {other:?}"),
    }
}

/// Every name in a tree, in the order written.
fn names(expr: &Expr) -> Vec<Expr> {
    let mut found = Vec::new();
    let mut open = vec![expr];
    while let Some(node) = open.pop() {
        if matches!(node.kind(), ExprKind::Name(_)) {
            found.push(node.clone());
        }
        open.extend(common::children(node));
    }
    found.sort_by_key(|name| name.range().start);
    found
}

/// Expressions in which every construct can hold names. `{}` stands for an operand.
const SHAPES: &[&str] = &[
    "({})",
    "(- {})",
    "({} + {} - {})",
    "({} * {})",
    "(NOT {})",
    "({} AND {} AND {})",
    "({} <= {})",
    "({} BETWEEN {} AND {})",
    "({} NOT IN ({}, {}))",
    "({} LIKE {})",
    "({} IS NOT NULL)",
    "({} IS DISTINCT FROM {})",
    "CASE WHEN {} THEN {} ELSE {} END",
    "CASE {} WHEN {} THEN {} END",
    "CAST({} AS DECIMAL(10, 2))",
    "EXTRACT(year FROM {})",
    "POSITION({} IN {})",
    "f({}, {})",
    "COUNT(DISTINCT {}) FILTER (WHERE {})",
    "DATEADD(day, {}, {})",
    "DATEDIFF(MONTH, {}, {})",
    "LISTAGG({}) WITHIN GROUP (ORDER BY {} DESC, {})",
    "SUM({}) OVER (PARTITION BY {}, {} ORDER BY {} ROWS BETWEEN {} PRECEDING AND {} FOLLOWING)",
];

fn expression() -> impl Strategy<Value = String> {
    let leaf = select(vec![
        "a",
        "B",
        "\"q.r\"",
        "day",
        "1",
        "'a'",
        "DATE '2026-01-01'",
    ]);
    leaf.prop_map(str::to_owned)
        .prop_recursive(5, 60, 6, |inner| {
            (select(SHAPES), prop::collection::vec(inner, 6)).prop_map(|(shape, operands)| {
                let mut parts = shape.split("{}");
                let mut text = parts.next().unwrap_or_default().to_owned();
                for (operand, part) in operands.iter().zip(parts) {
                    text += operand;
                    text += part;
                }
                text
            })
        })
}

/// What a metric of a small model uses: a dataset, a field or metric of it, and which.
type Use = (usize, bool, usize);

/// Two datasets with two fields and two metrics each, and three metrics of the model.
#[derive(Clone, Debug)]
struct Shop {
    /// The names of all declarations: for each dataset its own, its fields' and metrics'.
    names: Vec<[String; 5]>,
    /// The fields that each metric of a dataset uses.
    dataset_metrics: Vec<Vec<usize>>,
    model_metrics: Vec<Vec<Use>>,
    /// Metrics by name that are only `COUNT(*)`.
    cleared: BTreeSet<String>,
}

impl Shop {
    fn new(dataset_metrics: Vec<Vec<usize>>, model_metrics: Vec<Vec<Use>>) -> Self {
        let names = |at| ["d", "f", "g", "m", "n"].map(|name| format!("{name}{at}"));
        Self {
            names: vec![names(0), names(1)],
            dataset_metrics,
            model_metrics,
            cleared: BTreeSet::new(),
        }
    }

    /// The document, where declarations have the names `declared` and uses keep theirs.
    fn text(&self, declared: &[[String; 5]]) -> String {
        let sql = |name: &String, uses: Vec<String>| {
            let sum = uses.join(" + ");
            let sql = if self.cleared.contains(name) || uses.is_empty() {
                "COUNT(*)"
            } else {
                &sum
            };
            format!("{{name: {name}, expression: {{sql: \"{sql}\"}}}}")
        };
        let mut text = "version: \"0.3.0.dev0\"\nname: m\ndatasets:\n".to_owned();
        for (at, [dataset, f, g, m, n]) in declared.iter().enumerate() {
            let uses = |metric: usize| {
                let fields = self.dataset_metrics[at * 2 + metric].iter();
                fields
                    .map(|field| format!("SUM({})", self.names[at][1 + field]))
                    .collect()
            };
            let field = |name| format!("{{name: {name}, expression: {{sql: v}}}}");
            text += &format!(
                "  - name: {dataset}\n    source: s.t\n    fields: [{}, {}]\n    \
                 metrics: [{}, {}]\n",
                field(f),
                field(g),
                sql(m, uses(0)),
                sql(n, uses(1))
            );
        }
        text += "metrics:\n";
        for (at, uses) in self.model_metrics.iter().enumerate() {
            let uses = uses.iter().map(|(dataset, is_metric, which)| {
                let names = &self.names[*dataset];
                let name = &names[1 + usize::from(*is_metric) * 2 + which];
                let function = if *is_metric { "AGG" } else { "SUM" };
                format!("{function}({}.{name})", names[0])
            });
            text += &format!("  - {}\n", sql(&format!("top{at}"), uses.collect()));
        }
        text
    }
}

/// Each metric's name, and the names of what it uses with their datasets.
fn uses(model: &ResolvedModel) -> Vec<(String, Vec<[String; 2]>)> {
    let dataset = |id| model.dataset(id).expect("a dataset").name().value.clone();
    let metric = |id| model.metric(id).expect("a metric").name().value.clone();
    let show = |target: &Target| match target {
        Target::Field(id) => {
            let field = model.field(*id).expect("a field");
            [dataset(id.dataset()), field.name().value.clone()]
        }
        Target::DatasetMetric(id) => [dataset(id.dataset()), metric(MetricId::Dataset(*id))],
        other => panic!("{other:?}"),
    };
    let metrics = model.metrics().map(|id| {
        let sql = portable(model.metric_expression(id));
        let targets = sql.references().iter().map(|it| show(&it.target));
        (metric(id), targets.collect())
    });
    metrics.collect()
}

fn shop() -> impl Strategy<Value = Shop> {
    let fields = prop::collection::vec(0..2_usize, 0..3);
    let used = (0..2_usize, any::<bool>(), 0..2_usize);
    (
        prop::collection::vec(fields, 4),
        prop::collection::vec(prop::collection::vec(used, 0..4), 3),
    )
        .prop_map(|(dataset_metrics, model_metrics)| Shop::new(dataset_metrics, model_metrics))
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::with_cases(300) })]

    #[test]
    fn every_name_has_one_reference(sql in expression()) {
        let text = format!(
            "version: \"0.3.0.dev0\"\nname: m\ndatasets:\n  - name: d\n    source: s.d\n    \
             fields:\n      - {{name: f, expression: {{sql: {sql:?}}}}}\n"
        );
        let model = resolve(load(&text)).unwrap_or_else(|error| panic!("{error}\n{sql}")).model;
        let field = model.fields().next().expect("a field");
        let resolved = portable(model.field_expression(field));
        let names = names(resolved.expr());
        prop_assert_eq!(names.len(), resolved.references().len());
        for (name, reference) in names.iter().zip(resolved.references()) {
            prop_assert_eq!(name.range(), reference.name.range());
            let target = resolved.target(name).expect("a target");
            prop_assert!(std::ptr::eq(target, &raw const reference.target));
        }
    }

    #[test]
    fn renaming_a_declaration_breaks_only_its_uses(
        shop in shop(),
        dataset in 0..2_usize,
        which in 0..5_usize,
    ) {
        let before = resolve(load(&shop.text(&shop.names)));
        let before = uses(&before.unwrap_or_else(|error| panic!("{error}")).model);
        let mut names = shop.names.clone();
        let old = std::mem::replace(&mut names[dataset][which], "renamed".to_owned());
        let old_dataset = &shop.names[dataset][0];
        let new_name = |name: &String| if *name == old { "renamed".to_owned() } else { name.clone() };

        let is_model_metric = |name: &String| name.starts_with("top");
        let is_broken = |(name, uses): &(String, Vec<[String; 2]>)| {
            // A dataset's metrics use its fields without its name.
            let ignore = which == 0 && !is_model_metric(name);
            !ignore && uses.iter().any(|[qualifier, name]| {
                qualifier == old_dataset && (which == 0 || *name == old)
            })
        };
        let broken = before.iter().filter(|it| is_broken(it));
        let broken: BTreeSet<_> = broken.map(|(name, _)| new_name(name)).collect();

        let renamed = resolve(load(&shop.text(&names)));
        let reported: BTreeSet<_> = match &renamed {
            Ok(_) => BTreeSet::new(),
            Err(error) => error.report.diagnostics.iter().map(|it| match &it.subject {
                Subject::DatasetMetric { name, .. } | Subject::ModelMetric(name) => name.clone(),
                other => panic!("{other:?}"),
            }).collect(),
        };
        prop_assert_eq!(&reported, &broken);

        let cleared = Shop { cleared: broken.clone(), ..shop };
        let after = resolve(load(&cleared.text(&names)));
        let after = uses(&after.unwrap_or_else(|error| panic!("{error}")).model);
        for ((name, before), (_, after)) in before.iter().zip(&after) {
            if broken.contains(&new_name(name)) {
                prop_assert!(after.is_empty());
                continue;
            }
            let expected: Vec<_> = before.iter().map(|it| it.each_ref().map(new_name)).collect();
            prop_assert_eq!(&expected, after);
        }
    }
}
