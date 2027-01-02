# Changes

All crates have the same version. `docs/compatibility.md` says what a version promises.

## Unreleased

What is accepted does not change.

Breaks, by the rules of `docs/compatibility.md`:

- `semaform-expr` has another code for some expressions that it refuses. More queries have `EXP004`, such as
  `SELECT (a), b FROM t`, `SELECT $1 FROM t` and `WITH t(a) AS (...)`. Before, they had `EXP001` or the code of
  something else in them, such as `EXP003` or `EXP005`. Names that only looked like a query or an interval have
  `EXP001` and not `EXP004`, such as `select.from` and `orders.interval '7 days'`.

Better messages:

- `semaform-expr` says how to write a reserved word as a name, such as `"ORDER"`, and its documentation lists them.
- In a metric of `orders`, it says of `orders.total` whether `total` is a metric or is not declared.
- All crates escape characters that cannot be seen, such as direction marks, where a message quotes a document, an
  expression, a name or a driver. In an expression, those that are often pasted by mistake also have a name and a hint.
- `semaform-model` has the declared name of a dataset in a hint only if it can show the whole name.

## 0.1.0

The first version. It supports Apache Ossie `0.3.0.dev0`, as of commit `f04ba81`, and needs Rust 1.91.

- `semaform-model` loads and checks semantic models in YAML and JSON.
- `semaform-expr` parses their portable SQL expressions, finds what names refer to and how datasets join, and
  checks types and metrics.
- `semaform-dialect` writes the checked expressions as SQL for Snowflake Semantic Views and Databricks Metric Views, or
  says why it cannot. No Snowflake account has run this SQL yet. A Databricks SQL warehouse has run the test cases
  once. Without ANSI mode, SQL for Databricks ends the query with an error when it is calculated.
- `semaform-adbc` finds and loads ADBC drivers with pinned checksums, opens connections, runs statements
  and looks up tables. Statements were tried by hand in a Databricks SQL warehouse, and not in a Snowflake account.
