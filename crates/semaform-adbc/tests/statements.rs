//! Statements and their results, with the driver in `examples/test_driver`.
#![cfg(any(target_os = "linux", target_os = "macos"))]

mod common;

use std::path::PathBuf;

use common::{lines, open};
use semaform_adbc::arrow_array::cast::AsArray;
use semaform_adbc::arrow_array::types::{
    Decimal128Type, Int64Type, TimestampMicrosecondType, TimestampNanosecondType,
};
use semaform_adbc::arrow_array::{Array, RecordBatch};
use semaform_adbc::arrow_schema::{DataType, TimeUnit};
use semaform_adbc::{Code, Connection, Control, DriverStatus, Error};
use tempfile::TempDir;

/// A folder with a log, which goes away with it.
fn log() -> (TempDir, PathBuf) {
    let folder = tempfile::tempdir().unwrap();
    let log = folder.path().join("log");
    (folder, log)
}

fn execute(connection: &mut Connection, sql: &str) -> Result<Option<u64>, Error> {
    connection.execute(sql, &Control::default())
}

#[test]
fn execute_reports_rows() {
    let (_folder, log) = log();
    let mut connection = open(&log, "");
    for (sql, rows) in [("changed 5", Some(5)), ("changed 0", Some(0)), ("x", None)] {
        assert_eq!(execute(&mut connection, sql).unwrap(), rows);
    }
    let first = ["new", "sql changed 5", "run", "statement released"];
    assert_eq!(lines(&log)[..4], first);
}

#[test]
fn sql_is_passed_on_as_it_is() {
    let (_folder, log) = log();
    let sql = "-- ü 'x';\n\tselect 1;";
    execute(&mut open(&log, ""), sql).unwrap();
    assert_eq!(lines(&log)[1], format!("sql {}", sql.escape_debug()));
}

#[test]
fn nothing_to_run() {
    let (_folder, log) = log();
    let mut connection = open(&log, "");
    for sql in ["", " \n", "a\0b"] {
        let error = execute(&mut connection, sql).unwrap_err();
        assert_eq!(error.code(), Code::InvalidStatement);
        assert!(!error.may_have_run());
    }
    assert!(lines(&log).is_empty());
}

#[test]
fn failures_of_execute() {
    let (_folder, log) = log();
    let error = execute(&mut open(&log, "'test.statement' = '0 fail'"), "x").unwrap_err();
    assert_eq!(error.code(), Code::StatementFailed);
    assert_eq!(
        error.message(),
        "The driver of connection `c` failed to make a statement: failed"
    );
    assert!(!error.may_have_run());

    let mut connection = open(&log, "");
    for (sql, step) in [("fail accept no", "accept"), ("fail run no", "run")] {
        let error = execute(&mut connection, sql).unwrap_err();
        assert_eq!(error.code(), Code::StatementFailed);
        let status = error.driver().unwrap().status;
        assert_eq!(status, DriverStatus::InvalidArguments);
        let message = format!("The driver of connection `c` failed to {step} the statement: no");
        assert_eq!(error.message(), message);
        assert!(error.may_have_run());
    }
    execute(&mut connection, "x").unwrap();
}

#[test]
fn a_connection_can_be_sent() {
    fn send<T: Send>(_: T) {}
    let (_folder, log) = log();
    send(open(&log, ""));
}

fn query(connection: &mut Connection, sql: &str) -> Result<Vec<RecordBatch>, Error> {
    connection.query(sql, &Control::default())?.collect()
}

fn check_values(batch: &RecordBatch) {
    let schema = batch.schema();
    let fields = schema.fields().iter();
    let fields: Vec<_> = fields
        .map(|field| (field.name().as_str(), field.data_type().clone()))
        .collect();
    let berlin = Some("Europe/Berlin".into());
    assert_eq!(
        fields,
        [
            ("n", DataType::Int64),
            ("d", DataType::Decimal128(38, 2)),
            ("t", DataType::Timestamp(TimeUnit::Microsecond, None)),
            ("z", DataType::Timestamp(TimeUnit::Nanosecond, berlin)),
            ("s", DataType::Utf8),
        ]
    );
    let n: Vec<_> = batch.column(0).as_primitive::<Int64Type>().iter().collect();
    assert_eq!(n, [Some(i64::MIN), None, Some(i64::MAX)]);
    let d = batch.column(1).as_primitive::<Decimal128Type>();
    let d: Vec<_> = d.iter().collect();
    let largest = 99_999_999_999_999_999_999_999_999_999_999_999_999;
    assert_eq!(d, [Some(largest), None, Some(-largest)]);
    let times = [Some(-1), None, Some(1_700_000_000_123_456)];
    let t = batch.column(2).as_primitive::<TimestampMicrosecondType>();
    assert_eq!(t.iter().collect::<Vec<_>>(), times);
    let z = batch.column(3).as_primitive::<TimestampNanosecondType>();
    assert_eq!(z.iter().collect::<Vec<_>>(), times);
    let s: Vec<_> = batch.column(4).as_string::<i32>().iter().collect();
    assert_eq!(s, [Some("ü"), None, Some("")]);
    assert!(
        batch
            .columns()
            .iter()
            .all(|column| column.null_count() == 1)
    );
}

#[test]
fn values_are_unchanged() {
    let (_folder, log) = log();
    let batches = query(&mut open(&log, ""), "result values").unwrap();
    assert_eq!(batches.len(), 1);
    check_values(&batches[0]);
}

#[test]
fn batches_come_one_by_one() {
    let (_folder, log) = log();
    let mut connection = open(&log, "");
    let mut rows = connection
        .query("result batches", &Control::default())
        .unwrap();
    let mut numbers = Vec::new();
    for count in [2, 0, 1] {
        let batch = rows.next().unwrap().unwrap();
        assert_eq!(batch.num_rows(), count);
        numbers.extend_from_slice(batch.column(0).as_primitive::<Int64Type>().values());
    }
    assert_eq!(numbers, [1, 2, 3]);
    assert!(rows.next().is_none());
    assert!(rows.next().is_none());
    assert_eq!(rows.schema().field(0).name(), "n");
}

#[test]
fn empty_results() {
    let (_folder, log) = log();
    let mut connection = open(&log, "");
    for (sql, fields) in [("result empty", 1), ("result none", 0)] {
        let mut rows = connection.query(sql, &Control::default()).unwrap();
        assert_eq!(rows.schema().fields().len(), fields);
        assert!(rows.next().is_none());
    }
}

#[test]
fn failures_of_query() {
    let (_folder, log) = log();
    let mut connection = open(&log, "");
    for (sql, text) in [
        ("fail accept no", "accept the statement: no"),
        ("fail run no", "run the statement: no"),
        ("result unreadable", "no schema"),
    ] {
        let result = connection.query(sql, &Control::default());
        let error = result.err().unwrap();
        assert_eq!(error.code(), Code::StatementFailed);
        assert!(error.message().ends_with(text), "{error}");
        assert!(error.may_have_run());
    }
    for good in [0, 2] {
        let sql = format!("result batches;fail batch {good} no");
        let mut rows = connection.query(&sql, &Control::default()).unwrap();
        for _ in 0..good {
            rows.next().unwrap().unwrap();
        }
        let error = rows.next().unwrap().unwrap_err();
        assert_eq!(error.code(), Code::StatementFailed);
        let start = "The driver of connection `c` failed to read the result: ";
        assert!(error.message().starts_with(start), "{error}");
        assert!(error.message().ends_with(": no"), "{error}");
        assert!(error.may_have_run());
        assert_eq!(error.driver(), None);
        assert!(rows.next().is_none());
        assert!(rows.next().is_none());
    }
    query(&mut connection, "result values").unwrap();
}

#[test]
fn a_batch_outlives_everything() {
    let (_folder, log) = log();
    let released = || {
        let lines = lines(&log);
        lines
            .iter()
            .filter(|line| *line == "batch released")
            .count()
    };
    let mut connection = open(&log, "");
    let batch = query(&mut connection, "result values").unwrap().remove(0);
    // `open` has already dropped its `LoadedDriver`.
    drop(connection);
    check_values(&batch);
    assert_eq!(released(), 0);
    drop(batch);
    assert_eq!(released(), 1);
}

#[test]
fn dropping_rows_ends_the_statement() {
    let (_folder, log) = log();
    let mut connection = open(&log, "");
    let mut rows = connection
        .query("result batches", &Control::default())
        .unwrap();
    let batch = rows.next().unwrap().unwrap();
    drop(rows);
    let lines = lines(&log);
    let releases: Vec<_> = lines
        .iter()
        .filter(|line| line.ends_with("released"))
        .collect();
    assert_eq!(releases.last().unwrap().as_str(), "statement released");
    assert!(releases.iter().any(|line| *line == "result released"));
    drop(batch);
    query(&mut connection, "result batches").unwrap();
}

#[test]
fn a_refused_type_gives_no_row() {
    let (_folder, log) = log();
    let mut connection = open(&log, "");
    let result = connection.query("result union", &Control::default());
    let error = result.err().unwrap();
    assert_eq!(error.code(), Code::UnsupportedType);
    assert_eq!(
        error.message(),
        "Column 2, `u`, is a union, which is not supported"
    );
    assert_eq!(error.hint(), Some("convert the column in the SQL"));
    assert!(error.may_have_run());
    let lines = lines(&log);
    assert!(!lines.contains(&"batch 0".to_owned()));
    let released = lines.iter().filter(|line| *line == "batch released");
    assert_eq!(released.count(), 1);
    assert_eq!(lines.last().unwrap(), "statement released");
    query(&mut connection, "result values").unwrap();
}

#[test]
fn a_secret_as_a_column_name() {
    for (password, message) in [
        (
            "QXZQQXXZ",
            "Column 1, `a ***`, is a union, which is not supported",
        ),
        ("QX", "Column 1 is a union, which is not supported"),
    ] {
        let (_folder, log) = log();
        let mut connection = open(&log, &format!("password = '{password}'"));
        let error = query(&mut connection, "result named a {password}").unwrap_err();
        assert_eq!(error.message(), message);
    }
}
