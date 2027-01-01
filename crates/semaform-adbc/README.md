# semaform-adbc

Loads [ADBC](https://arrow.apache.org/adbc/) database drivers whose checksums a project has pinned,
opens connections, runs statements, reads results as Arrow batches and looks up tables. Its own errors show no
credentials, and those that a driver repeats are taken out as far as they can be recognized.

```rust
use std::path::Path;

use semaform_adbc::{Connections, Control, DriverPins, Error, SearchPaths, environment};

let pins = DriverPins::load(Path::new("dbc.lock"))?;
let connections = Connections::load(Path::new("connections.toml"))?;

let profile = connections.get("dev")?;
// No code of the driver runs in these two steps.
let driver = profile.find_driver(&SearchPaths::from_env())?;
let driver = driver.check(&pins)?;
// SAFETY: the pins are the project's own and name ADBC drivers. Only trusted people can
// write to the driver folders, users are told not to update drivers meanwhile, and nothing
// else in this program loads any.
let driver = unsafe { driver.load() }?;
let mut connection = driver.open(&profile.resolve(environment)?)?;

let control = Control {
    timeout: Some(std::time::Duration::from_secs(60)),
    ..Control::default()
};
connection.execute("CREATE VIEW v AS SELECT 1 AS a", &control)?;
for batch in connection.query("SELECT a FROM v", &control)? {
    println!("{} rows", batch?.num_rows());
}
```

It comes with no driver. A driver is native code that nothing can check, which is why loading one is
`unsafe`. Drivers can be loaded on Linux and macOS only.

The tests run statements and cancel them with DuckDB and a driver made for tests. Statements and the time limit were
also tried by hand in a Databricks SQL warehouse, and not in a Snowflake account.

## Versions

Before 1.0, a new second number, such as 0.2.0, can break callers. Rust 1.91 or later is needed.

## Security

Report security problems to <security@semaform.dev>, and not in a public issue.

## License

Licensed under the [Apache License, Version 2.0](LICENSE).
