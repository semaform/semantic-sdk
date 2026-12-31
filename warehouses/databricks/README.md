# The dialect cases in a Databricks workspace

Runs the SQL that `semaform-dialect` writes for Databricks, and compares what it gives with
`crates/semaform-dialect/tests/cases/results.tsv`. It is no part of the normal tests, since it needs a
workspace and uses paid time of its SQL warehouse. It needs Python 3.11 or later, and no packages.

Put a profile in `~/.databrickscfg`, readable only by you:

```ini
[semaform]
host = https://<workspace>
token = <token>
warehouse_id = <id>
```

Then name an existing schema that is there for tests, and some cases:

```sh
python3 -I -B warehouses/databricks/run.py --schema CATALOG.SCHEMA --case ratio-rows --case trunc-week
python3 -I -B warehouses/databricks/run.py --schema CATALOG.SCHEMA --all --report results.tsv
```

It makes a table with the rows of all sets, and a Metric View for each case, reads each view in every session
of `databricks-sessions.tsv` (or those named with `--session`), and drops what it made. The names of a run
start with `run_` and a random part. If something is left behind, it says so.

| Verdict | Meaning |
|---|---|
| right | The value, or the error, is the one in the file |
| wrong | It is not, or Databricks does not accept the view |
| noted | The file leaves the result open, or it is an estimate. It is shown, and is no pass |

It ends with 0 if nothing is wrong, 1 if something is or nothing was asked, and 2 if the run had to stop. A run
with only noted results ends with 0, so read the counts.

## The rules

`--probes`, in place of `--case` or `--all`, asks for what each row of the rule table in
`crates/semaform-dialect/docs/databricks.md` claims, with the statements in `probes.tsv`. It takes about three minutes.

## Readers without ANSI mode

The dialect puts each expression inside of a guard, which is in `databricks-guard.tsv` for the tests and this
runner. `--session no-ansi` reads the views with the mode off, where every query has to fail with the error of
the guard. It is only run if it is named.
