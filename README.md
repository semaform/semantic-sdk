# Semaform Semantic SDK

Shared Rust libraries for semantic models, SQL, expressions, dialects and ADBC connectivity.

`semaform-model` loads and checks [Apache Ossie](https://github.com/apache/ossie) semantic
models in YAML or JSON. It reads version `0.3.0.dev0` of the format. SQL expressions are kept
as text and are not checked. Run `cargo doc -p semaform-model --open` for its documentation.

The other crates are scaffolding only.

Run `cargo test --workspace --locked` to check the workspace.

## License

Licensed under the [Apache License, Version 2.0](LICENSE).
