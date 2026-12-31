# Semaform Semantic SDK

Shared Rust libraries for semantic models, SQL, expressions, dialects and ADBC connectivity.

`semaform-model` loads and checks [Apache Ossie](https://github.com/apache/ossie) semantic
models in YAML or JSON. It reads version `0.3.0.dev0` of the format, as of one commit that
[changes only on purpose](docs/ossie.md). SQL expressions are kept
as text and are not checked. Run `cargo doc -p semaform-model --open` for its documentation.

`semaform-expr` parses the portable SQL expressions of those models, finds which fields,
metrics and source columns their names refer to, and reports errors with their place in the
document. It also finds how two datasets join, or explains why there is not exactly one way. It checks functions, types and aggregates, finds what a query needs to compute each metric, and lists what only the warehouse can confirm, such as whether source columns exist.
Run `cargo doc -p semaform-expr --open` for its documentation.

`semaform-adbc` finds [ADBC](https://arrow.apache.org/adbc/) database drivers, compares them with
the checksums that a project has pinned, and opens connections, runs statements, reads
results as Arrow batches and looks up tables. Its errors show no credentials as far as they can be
recognized. [Database drivers](docs/drivers.md) explains how to install
and pin a driver and how to write connections.

`semaform-dialect` writes checked expressions as the SQL of a warehouse, or says at which place in the document that
is not possible without changing the meaning. It supports Snowflake Semantic Views and Databricks
Metric Views. It rests on the documentation of both, and what each rule rests on is listed for
[Snowflake](crates/semaform-dialect/docs/snowflake.md) and
[Databricks](crates/semaform-dialect/docs/databricks.md). No Snowflake account has run its SQL, and a
Databricks SQL warehouse has run only the test cases.
Run `cargo doc -p semaform-dialect --open` for its documentation.

`semaform-sql` is scaffolding only.

Run `cargo test --workspace --locked` to check the workspace.

## Security

Please report security problems as [SECURITY.md](SECURITY.md) says.

## License

Licensed under the [Apache License, Version 2.0](LICENSE).
