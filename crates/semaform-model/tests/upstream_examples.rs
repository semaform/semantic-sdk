//! Loads the examples published with the specification.

use std::fs;
use std::path::{Path, PathBuf};

use semaform_model::{AiContext, DataType, SemanticModel, Source, load_path};

fn folder() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ossie-f04ba81/examples")
}

fn load(name: &str) -> SemanticModel {
    match load_path(&folder().join(name)) {
        Ok(loaded) => loaded.model,
        Err(error) => panic!("{error}"),
    }
}

#[test]
fn every_example_loads() {
    let mut count = 0;
    for entry in fs::read_dir(folder()).expect("the examples") {
        let name = entry.expect("an entry").file_name().into_string().unwrap();
        if !name.ends_with(".yaml") && !name.ends_with(".json") {
            continue;
        }
        load(&name);
        count += 1;
    }
    assert_eq!(count, 8);
}

#[test]
fn both_formats_give_the_same_small_model() {
    let (yaml, json) = (load("minimal.yaml"), load("minimal.json"));
    for model in [&yaml, &json] {
        assert_eq!(model.name().value, "minimal");
        assert_eq!(model.datasets()[0].name().value, "orders");
        let sql = model.metrics()[0].expression().sql().expect("sql");
        assert_eq!(sql.as_str(), "COUNT(orders.order_id)");
    }
}

#[test]
fn the_retail_model_is_read_in_full() {
    let model = load("tpcds_semantic_model.yaml");
    assert_eq!(model.datasets().len(), 5);
    assert_eq!(model.relationships().len(), 4);
    assert_eq!(model.metrics().len(), 8);
    let sales = &model.metrics()[0];
    assert_eq!(sales.name().value, "total_sales");
    let sql = sales.expression().sql().expect("sql");
    assert_eq!(sql.as_str(), "SUM(store_sales.ss_ext_sales_price)");
    assert_eq!(sql.span().start.line, 505);
    assert_eq!(sql.span().start.column, 12);
    assert_eq!(
        sales.description().unwrap().value,
        "Total sales revenue across all transactions"
    );
    assert_eq!(sales.datatype(), Some(DataType::Decimal));
    let Some(AiContext::Structured(context)) = sales.ai_context() else {
        panic!("expected structured context");
    };
    let synonyms: Vec<_> = context
        .synonyms()
        .iter()
        .map(|s| s.value.as_str())
        .collect();
    assert_eq!(synonyms, ["total revenue", "gross sales", "sales amount"]);
}

#[test]
fn sources_come_in_two_forms() {
    let model = load("dataset_sources.yaml");
    let [customers, eu_customers, refunds] = model.datasets() else {
        panic!("expected three datasets");
    };
    assert!(
        matches!(customers.source(), Source::Text(text) if text.as_str() == "crm.public.customers")
    );
    let parts = |source: &Source| match source {
        Source::Table(table) => table.identifier().iter().map(|p| p.value.clone()).collect(),
        _ => Vec::new(),
    };
    assert_eq!(
        parts(eu_customers.source()),
        ["prod", "sales", "eu.customers"]
    );
    assert_eq!(parts(refunds.source()), ["refunds"]);
}

#[test]
fn field_names_can_differ_from_columns() {
    let model = load("renamed_fields.yaml");
    let field = &model.datasets()[0].fields()[0];
    assert_eq!(field.name().value, "order_id");
    assert!(field.expression().sql().is_none());
    let [dialect] = field.expression().nonportable_dialects() else {
        panic!("expected one dialect");
    };
    assert_eq!(dialect.dialect().value, "ANSI_SQL");
    assert_eq!(dialect.expression().as_str(), "o_orderkey");
}
