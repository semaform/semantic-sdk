//! The specification's own models, and models of any size.

mod common;

use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::checking::*;
use common::{assert_near_linear, on_a_small_stack};
use semaform_expr::*;
use semaform_model::{Format, LoadLimits, LoadOptions, load_path, load_str_with};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ossie-f04ba81")
}

fn published(path: &Path) -> CheckedModel {
    let loaded = load_path(path).unwrap_or_else(|error| panic!("{error}"));
    let resolved = resolve(Arc::new(loaded.model));
    let resolved = resolved.unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    let checked = check(resolved.model);
    let checked = checked.unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    assert!(checked.report.diagnostics.is_empty());
    checked.model
}

#[test]
fn published_models_check() {
    let mut open = vec![fixtures().join("examples"), fixtures().join("compliance")];
    let mut count = 0;
    while let Some(path) = open.pop() {
        if path.is_dir() {
            let entries = std::fs::read_dir(path).expect("a folder");
            open.extend(entries.map(|it| it.expect("a file").path()));
            continue;
        }
        let model = published(&path);
        assert!(!model.requirements().is_empty(), "{}", path.display());
        count += 1;
    }
    assert_eq!(count, 29);
}

#[test]
fn compliance_codes() {
    let model = published(&fixtures().join("compliance/wide_table/retail/retail_model.ossie.yaml"));
    let resolved = model.resolved();
    let mut found: Vec<_> = resolved
        .metrics()
        .filter_map(|id| {
            let blocker = model.metric(id).expect("the metric").primary_blocker()?;
            let name = resolved.metric(id).expect("the metric").name();
            Some((name.value.as_str(), blocker.specification_code()?))
        })
        .collect();
    found.sort_unstable();
    // The cases e11 to e14.
    let expected = [
        ("amount_less_order", "E_UNAGGREGATED_FINER_GRAIN_REFERENCE"),
        ("order_less_return", "E_AMBIGUOUS_MEASURE_GRAIN"),
        ("row_count", "E_AMBIGUOUS_MEASURE_GRAIN"),
        ("running_revenue", "E_DEFERRED_WINDOWED_METRIC"),
    ];
    assert_eq!(found, expected);
}

fn resolved(text: &str) -> ResolvedModel {
    let limits = LoadLimits::default()
        .with_max_nodes(10_000_000)
        .with_max_input_bytes(text.len());
    let loaded = load_str_with("m", text, Format::Yaml, &LoadOptions::with_limits(limits));
    let source = Arc::new(loaded.expect("it loads").model);
    resolve(source).expect("it resolves").model
}

/// Only the time that checking takes, and what reads the whole result.
fn time(text: &str, is_blocked: bool) -> Duration {
    let model = resolved(text);
    let (start, mut blockers) = (Instant::now(), 0);
    let model = check(model).expect("it checks").model;
    for id in model.resolved().metrics() {
        let metric = model.metric(id).expect("the metric");
        if let Queryable::No(found) = metric.queryable() {
            assert!(found.iter().all(|it| it.diagnostic(&model).is_some()));
            blockers += found.len();
        }
    }
    let elapsed = start.elapsed();
    assert_eq!(blockers > 0, is_blocked);
    elapsed
}

/// The same for a model with errors.
fn time_to_refuse(text: &str) -> Duration {
    let model = resolved(text);
    let start = Instant::now();
    let error = check(model).expect_err("it has errors");
    assert!(error.report.omitted_errors > 0);
    start.elapsed()
}

fn list(count: usize, separator: &str, item: impl Fn(usize) -> String) -> String {
    (0..count).map(item).collect::<Vec<_>>().join(separator)
}

fn field(sql: &str) -> String {
    with_fields(&[("f", sql, "")])
}

/// `t` with fields `x0`, `x1` and so on, each with this SQL, and these metrics.
fn wide(fields: usize, sql: &str, metrics: &str, of_model: &str) -> String {
    let fields = list(fields, "", |at| {
        format!("      - {{name: x{at}, expression: {{sql: {sql:?}}}}}\n")
    });
    format!(
        "version: \"0.3.0.dev0\"\nname: m\ndatasets:\n  - name: t\n    source: s.t\n    \
         fields:\n{fields}    metrics:\n{metrics}{of_model}"
    )
}

#[test]
fn checking_scales() {
    on_a_small_stack(|| {
        let chain = |count| time(&field(&list(count, " / ", |_| "a".to_owned())), false);
        assert_near_linear(24_000, chain);
        let wrong = |count| time_to_refuse(&field(&list(count, " + ", |_| "'a'".to_owned())));
        assert_near_linear(24_000, wrong);
        let unlike = |count| {
            time(
                &field(&format!("a IN ({})", list(count, ", ", |_| "1".to_owned()))),
                false,
            )
        };
        assert_near_linear(24_000, unlike);
        // As deep as it may be, many times over.
        let deep = |count| {
            let nested = format!("{}a{}", "ABS(".repeat(100), ")".repeat(100));
            time(&field(&list(count, " + ", |_| nested.clone())), false)
        };
        assert_near_linear(160, deep);
        let metrics = |count| {
            let metrics = list(count, "", |at| {
                format!("      - {{name: m{at}, expression: {{sql: SUM(x{at}) / COUNT(*)}}}}\n")
            });
            time(&wide(count, "a", &metrics, ""), false)
        };
        assert_near_linear(10_000, metrics);
        let windowed = |count: usize| {
            let sum = list(count, " + ", |at| format!("x{at}"));
            let metrics = format!("      - {{name: all, expression: {{sql: SUM({sum})}}}}\n");
            let calls = list(count, " + ", |_| "AGG(t.all)".to_owned());
            let of_model = format!("metrics:\n  - {{name: m, expression: {{sql: {calls}}}}}\n");
            time(&wide(count, "SUM(a) OVER ()", &metrics, &of_model), false)
        };
        assert_near_linear(8_000, windowed);
        let blocked = |count: usize| {
            let sum = list(count, " + ", |_| "SUM(SUM(x0)) OVER ()".to_owned());
            let metrics = format!("      - {{name: all, expression: {{sql: {sum}}}}}\n");
            let calls = list(count, " + ", |_| "AGG(t.all)".to_owned());
            let of_model = format!("metrics:\n  - {{name: m, expression: {{sql: {calls}}}}}\n");
            time(&wide(1, "a", &metrics, &of_model), true)
        };
        assert_near_linear(2_000, blocked);
        let relationships = |count| {
            let datasets = list(count + 1, "", |at| {
                format!(
                    "  - {{name: d{at}, source: s.d{at}, primary_key: [k], \
                     fields: [{{name: k, expression: {{sql: k}}}}]}}\n"
                )
            });
            let relationships = list(count, "", |at| {
                format!(
                    "  - {{name: r{at}, from: d0, to: d{}, from_columns: [k], \
                     to_columns: [k]}}\n",
                    at + 1
                )
            });
            time(
                &format!(
                    "version: \"0.3.0.dev0\"\nname: m\ndatasets:\n{datasets}relationships:\n\
                 {relationships}"
                ),
                false,
            )
        };
        assert_near_linear(10_000, relationships);
    });
}

#[test]
fn errors_are_limited() {
    let text = with_fields(&[
        ("a", "1 + 'a'", ""),
        ("b", "2 + 'b'", ""),
        ("c", "3 + 'c'", ""),
    ]);
    let limits = CheckLimits::default().with_max_errors(NonZeroUsize::MIN);
    let error = check_with(resolved(&text), &limits).expect_err("it has errors");
    assert_eq!(error.report.diagnostics.len(), 1);
    assert_eq!(error.report.omitted_errors, 2);
    let error = error.to_string();
    assert!(error.contains("EXP046") && error.lines().last().is_some_and(|it| it.contains('2')));
}
