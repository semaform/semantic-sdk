//! The specification's own expressions.

mod common;

use std::path::{Path, PathBuf};

use common::{show, sql};
use semaform_expr::parse_text;
use semaform_model::load_path;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ossie-f04ba81")
}

fn expressions(name: &str) -> Vec<String> {
    let text = std::fs::read_to_string(fixtures().join(name)).expect("the fixture is there");
    text.lines()
        .filter(|line| !line.trim().is_empty() && !line.starts_with('#'))
        .map(str::to_owned)
        .collect()
}

/// Every portable expression of the example models.
fn examples() -> Vec<String> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(fixtures().join("examples")).expect("the examples are there") {
        let path = entry.expect("a file").path();
        let loaded = load_path(&path).unwrap_or_else(|error| panic!("{error}"));
        let model = loaded.model;
        let fields = model.datasets().iter().flat_map(|dataset| {
            let fields = dataset.fields().iter().map(|field| field.expression());
            fields.chain(dataset.metrics().iter().map(|metric| metric.expression()))
        });
        let all = fields.chain(model.metrics().iter().map(|metric| metric.expression()));
        found.extend(all.filter_map(|it| Some(it.sql()?.as_str().to_owned())));
    }
    found
}

#[test]
fn valid_expressions_parse() {
    let all = expressions("valid.txt");
    assert_eq!(all.len(), 95);
    for text in &all {
        if let Err(error) = parse_text(text) {
            panic!("{text}: {error}");
        }
    }
}

#[test]
fn invalid_expressions_are_rejected() {
    let all = expressions("invalid.txt");
    assert_eq!(all.len(), 93);
    for text in &all {
        if let Ok(expr) = parse_text(text) {
            panic!("{text} gives {}", show(&expr));
        }
    }
}

#[test]
fn example_models_parse() {
    let all = examples();
    assert!(all.len() > 100, "{}", all.len());
    for text in &all {
        if let Err(error) = parse_text(text) {
            panic!("{text}: {error}");
        }
    }
}

#[test]
fn example_models_are_in_the_reference_recording() {
    let recorded = include_str!("reference.tsv");
    for text in examples() {
        assert!(recorded.contains(&format!("OK\t{text}\t")), "{text}");
    }
}

#[test]
fn upstream_expressions_can_be_printed_and_read_back() {
    for text in expressions("valid.txt").iter().chain(&examples()) {
        let expr = parse_text(text).unwrap_or_else(|error| panic!("{text}: {error}"));
        let printed = sql(&expr);
        match parse_text(&printed) {
            Ok(again) => assert_eq!(show(&again), show(&expr), "{text} as {printed}"),
            Err(error) => panic!("{text} as {printed}: {error}"),
        }
    }
}
