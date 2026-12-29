//! Uses each package once and compares with results that were written by hand.

use std::error::Error;
use std::sync::Arc;

use semaform_adbc::{Connections, SearchPaths};
use semaform_expr::{check, resolve};
use semaform_model::{Format, load_str};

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
    check(resolved)?;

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
