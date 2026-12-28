//! Documents for tests about how datasets join.

use std::sync::Arc;

use semaform_expr::*;
use semaform_model::{Format, SemanticModel, load_str};

pub fn load(text: &str) -> Arc<SemanticModel> {
    let loaded = load_str("m", text, Format::Yaml);
    Arc::new(
        loaded
            .unwrap_or_else(|error| panic!("{error}\n{text}"))
            .model,
    )
}

pub fn resolved(text: &str) -> ResolvedModel {
    let resolved = resolve(load(text)).unwrap_or_else(|error| panic!("{error}\n{text}"));
    resolved.model
}

/// A document from datasets and relationships, both in YAML's flow style.
pub fn document(datasets: &[String], relationships: &[String]) -> String {
    let list =
        |items: &[String]| -> String { items.iter().map(|item| format!("  - {item}\n")).collect() };
    let mut text = format!(
        "version: \"0.3.0.dev0\"\nname: m\ndatasets:\n{}",
        list(datasets)
    );
    if !relationships.is_empty() {
        text += &format!("relationships:\n{}", list(relationships));
    }
    text
}

/// A dataset with these fields and more YAML, such as its keys.
pub fn dataset(name: &str, fields: &[&str], more: &str) -> String {
    let fields: Vec<_> = fields
        .iter()
        .map(|field| format!("{{name: {field}, expression: {{sql: x}}}}"))
        .collect();
    let fields = fields.join(", ");
    format!("{{name: {name}, source: s.t, fields: [{fields}]{more}}}")
}

/// A relationship over these columns, such as `a, b`.
pub fn relationship(name: &str, from: (&str, &str), to: (&str, &str), more: &str) -> String {
    format!(
        "{{name: {name}, from: {}, to: {}, from_columns: [{}], to_columns: [{}]{more}}}",
        from.0, to.0, from.1, to.1
    )
}

pub fn find(model: &ResolvedModel, name: &str) -> DatasetId {
    let named = |id: &DatasetId| model.dataset(*id).expect("a dataset").name().value == name;
    model.datasets().find(named).expect(name)
}
