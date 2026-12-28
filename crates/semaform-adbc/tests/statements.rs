//! Statements and their results, with the driver in `examples/test_driver`.
#![cfg(any(target_os = "linux", target_os = "macos"))]

mod common;

use std::path::PathBuf;

use common::{lines, open};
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
