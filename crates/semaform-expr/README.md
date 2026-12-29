# semaform-expr

Parses and checks the portable SQL expressions of
[Apache Ossie](https://github.com/apache/ossie) semantic models. It finds what their names refer to,
how datasets join, the types, what a query needs to compute each metric, and what only the warehouse
can confirm. Errors say where they are.

```rust
use semaform_expr::{Code, ExprKind, parse_text};

let expr = parse_text("SUM(price) - SUM(cost)")?;
assert!(matches!(expr.kind(), ExprKind::Chain(_)));
assert_eq!(format!("{expr:?}"), "(chain (call SUM price) (- (call SUM cost)))");

let error = parse_text("a = b = c").unwrap_err();
assert_eq!(error.code, Code::NeedsParentheses);
assert_eq!(error.range, 6..7);
```

It reads the models of `semaform-model`, which are version `0.3.0.dev0` of the format. It writes no SQL for a
warehouse, and connects to none.

## Versions

Before 1.0, a new second number, such as 0.2.0, can break callers. Rust 1.91 or later is needed.

## Security

Report security problems to <security@semaform.dev>, and not in a public issue.

## License

Licensed under the [Apache License, Version 2.0](LICENSE).

The package has test files from Apache Ossie. `tests/fixtures/ossie-f04ba81/PROVENANCE.md` lists them.
