# semaform-dialect

Writes the checked expressions of [Apache Ossie](https://github.com/apache/ossie) semantic models as the SQL of
a warehouse: for Snowflake Semantic Views and for Databricks Metric Views. What cannot be written without
changing its meaning is refused, with the place in the document.

**No Snowflake account has run this SQL yet**, and a Databricks SQL warehouse has run only the test cases, once. It
rests on the documentation of both. For each rule,
[docs/snowflake.md](docs/snowflake.md) and [docs/databricks.md](docs/databricks.md) name the page, and say what is
still open. Compare the results with your own before you rely on them.

```rust
use std::sync::Arc;

use semaform_dialect::snowflake::{Column, Error, Source, Type, part, render};
use semaform_dialect::{Code, Name};
use semaform_expr::{DatasetId, DatasetMetricId, FieldId, Ident, Owner, check, resolve};
use semaform_model::{Format, load_str};

/// A real caller reads the types from the catalog, and names the fields as its view does.
struct View;

impl Source for View {
    fn column(&self, _: DatasetId, column: &Ident) -> Option<Column> {
        let name = part(column).ok()?;
        let (precision, scale) = match name.as_str() {
            "O_TOTALPRICE" => (12, 2),
            _ => return None,
        };
        let column_type = Type::from_catalog("NUMBER", Some(precision), Some(scale)).ok()?;
        Some(Column { name: Name::new([name]).ok()?, column_type })
    }

    fn field(&self, _: FieldId) -> Option<Name> {
        Name::new(["AMOUNT"]).ok()
    }

    fn metric(&self, _: DatasetMetricId) -> Option<Name> {
        None
    }
}

let text = r#"
version: "0.3.0.dev0"
name: shop
datasets:
  - name: orders
    source: sales.public.orders
    fields:
      - {name: amount, expression: {sql: o_totalprice}}
metrics:
  - {name: revenue, expression: {sql: SUM(orders.amount)}}
  - {name: thirds, expression: {sql: SUM(orders.amount / 3)}}
"#;
let model = load_str("shop.yaml", text, Format::Yaml)?.model;
let shop = check(resolve(Arc::new(model))?.model)?.model;
let metrics: Vec<_> = shop.resolved().metrics().map(Owner::Metric).collect();

let revenue = render(&shop, metrics[0], &View)?;
assert_eq!(revenue.sql, r#"SUM("AMOUNT")"#);
assert_eq!(revenue.error, Error::None);

// Each row would be rounded, and a sum adds up what that loses.
let refused = render(&shop, metrics[1], &View).unwrap_err();
assert_eq!(refused.refusals[0].code, Code::TooInexact);
assert_eq!(refused.refusals[0].place.expect("a place").start.line, 11);
println!("{refused}");
```

It reads the models of `semaform-expr`. It does not write the view around the expressions, and connects to no
warehouse.

## Versions

Before 1.0, a new second number, such as 0.2.0, can break callers. Rust 1.91 or later is needed.

## Security

Report security problems to <security@semaform.dev>, and not in a public issue.

## License

Licensed under the [Apache License, Version 2.0](LICENSE).

The files in `docs` quote single sentences from the documentation of Snowflake and Databricks, and lines from the source of
Apache Spark, with the address of each. Snowflake and Databricks are trademarks of their owners, who have no part in this project.
