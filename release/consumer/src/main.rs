//! Uses each package once and compares with results that were written by hand.

use std::error::Error;
use std::sync::Arc;

use semaform_adbc::{Connections, SearchPaths};
use semaform_dialect::{Name, NameError, databricks, snowflake};
use semaform_expr::{DatasetId, DatasetMetricId, FieldId, Ident, Owner, check, resolve};
use semaform_model::{Format, load_str};

/// All columns are whole numbers, and every field is called `VALUE`.
struct View;

fn value() -> Result<Name, NameError> {
    Name::new(["VALUE"])
}

impl snowflake::Source for View {
    fn column(&self, _: DatasetId, column: &Ident) -> Option<snowflake::Column> {
        let name = Name::new([snowflake::part(column).ok()?]).ok()?;
        let column_type = snowflake::Type::from_catalog("NUMBER", Some(12), Some(0)).ok()?;
        Some(snowflake::Column { name, column_type })
    }

    fn field(&self, _: FieldId) -> Option<Name> {
        value().ok()
    }

    fn metric(&self, _: DatasetMetricId) -> Option<Name> {
        None
    }
}

impl databricks::Source for View {
    fn column(&self, _: DatasetId, column: &Ident) -> Option<databricks::Column> {
        let name = Name::new([databricks::part(column).ok()?]).ok()?;
        let column_type = databricks::Type::from_catalog("decimal(12,0)").ok()?;
        Some(databricks::Column { name, column_type })
    }

    fn field(&self, _: FieldId) -> Option<Name> {
        value().ok()
    }

    fn metric(&self, _: DatasetMetricId) -> Option<Name> {
        None
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let loaded = load_str("model.yaml", include_str!("../model.yaml"), Format::Yaml)?;
    let datasets = loaded.model.datasets().iter();
    let datasets: Vec<_> = datasets
        .map(|dataset| dataset.name().value.clone())
        .collect();
    assert_eq!(datasets, ["orders", "customers"]);

    let resolved = resolve(Arc::new(loaded.model))?.model;
    let metrics = resolved.metrics().filter_map(|id| resolved.metric(id));
    let metrics: Vec<_> = metrics.map(|metric| metric.name().value.clone()).collect();
    assert_eq!(metrics, ["revenue", "buyers"]);
    let shop = check(resolved)?.model;
    let revenue = shop.resolved().metrics().next().map(Owner::Metric);
    let revenue = revenue.ok_or("no metric")?;
    let snow = snowflake::render(&shop, revenue, &View)?;
    assert_eq!(snow.sql, r#"SUM("VALUE")"#);
    let brick = databricks::render(&shop, revenue, &View)?;
    assert!(brick.sql.contains(" THEN SUM(`VALUE`) ELSE "), "{}", brick.sql);

    let broken = load_str("broken.yaml", include_str!("../broken.yaml"), Format::Yaml);
    let message = broken.unwrap_err().to_string();
    assert!(
        message.starts_with("broken.yaml:9:19: error[OSS043]"),
        "{message}"
    );

    let text = "version = 1\n[connections.dev]\ndriver = \"nowhere\"\n";
    let connections = Connections::from_text("connections.toml", text)?;
    let missing = connections.get("dev")?.find_driver(&SearchPaths::new([]));
    assert_eq!(missing.unwrap_err().code().to_string(), "ADB010");

    println!("outside program: ok");
    Ok(())
}
