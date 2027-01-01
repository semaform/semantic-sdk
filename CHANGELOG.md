# Changes

All crates have the same version. `docs/compatibility.md` says what a version promises.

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
