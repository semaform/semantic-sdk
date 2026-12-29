# semaform-model

Loads and checks [Apache Ossie](https://github.com/apache/ossie) semantic models in YAML or JSON.
It gives either a complete, typed model or a report of the errors, with their places in the document
wherever they have one. It needs no network, database or query engine.

```rust
use semaform_model::{Format, load_str};

let text = "
version: 0.3.0.dev0
name: shop
datasets:
  - name: orders
    source: sales.orders
    fields:
      - name: id
        expression: {sql: order_id}
    primary_key: [ID]
";
let loaded = load_str("shop.yaml", text, Format::Yaml)?;
let orders = &loaded.model.datasets()[0];
assert_eq!(orders.name().value, "orders");
assert_eq!(orders.name().span.start.line, 5);

let error = load_str("shop.yaml", &text.replace("[ID]", "[key]"), Format::Yaml);
let message = error.unwrap_err().to_string();
assert!(message.starts_with("shop.yaml:10:19: error[OSS043]"));
```

Only version `0.3.0.dev0` of the format is read. Documents of other versions are rejected, not
converted.

SQL is kept as text and is not checked, and nobody asks a warehouse whether a source exists. So a
model that loads is not proven to be deployable. `semaform-expr` checks the expressions.

## Versions

Before 1.0, a new second number, such as 0.2.0, can break callers. Rust 1.91 or later is needed.

## Security

Report security problems to <security@semaform.dev>, and not in a public issue.

## License

Licensed under the [Apache License, Version 2.0](LICENSE).

The package has test files from Apache Ossie. `tests/fixtures/ossie-f04ba81/PROVENANCE.md` lists them.
