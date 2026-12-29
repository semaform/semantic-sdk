//! The examples in the repository's `docs/drivers.md` are read as they are. The package does not
//! have this test, because it does not have that document.

use semaform_adbc::{Connections, DriverPins};

#[test]
fn examples_are_valid() {
    let this = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(this.join("../../docs/drivers.md")).unwrap();
    let mut examples = text.split("```toml\n").skip(1);
    let mut next = || examples.next().unwrap().split("```").next().unwrap();
    let pins = DriverPins::from_text("pins", next()).unwrap();
    assert_eq!(pins.pins()[0].name, "databricks");
    let connections = Connections::from_text("connections", next()).unwrap();
    assert_eq!(connections.names().collect::<Vec<_>>(), ["dev", "other"]);
    assert_eq!(examples.count(), 0);
}
