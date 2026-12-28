//! The examples in `docs/drivers.md` are read as they are.

use semaform_adbc::{Connections, DriverPins};

#[test]
fn examples_are_valid() {
    let text = include_str!("../../../docs/drivers.md");
    let mut examples = text.split("```toml\n").skip(1);
    let mut next = || examples.next().unwrap().split("```").next().unwrap();
    let pins = DriverPins::from_text("pins", next()).unwrap();
    assert_eq!(pins.pins()[0].name, "databricks");
    let connections = Connections::from_text("connections", next()).unwrap();
    assert_eq!(connections.names().collect::<Vec<_>>(), ["dev", "other"]);
    assert_eq!(examples.count(), 0);
}
