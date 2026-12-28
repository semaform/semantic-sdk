//! Time limits and cancelling, with the driver in `examples/test_driver`.
#![cfg(any(target_os = "linux", target_os = "macos"))]

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::channel;
use std::thread;
use std::time::{Duration, Instant};

use common::{lines, open, open_with};
use semaform_adbc::arrow_array::RecordBatch;
use semaform_adbc::{Cancel, Code, Connection, Control, Error, ObjectFilter, TableName};
use tempfile::TempDir;

const SOON: Duration = Duration::from_secs(5);
const WITHOUT_CANCEL: &str = "TestDriverWithoutCancel";

/// A folder with a log, which goes away with it.
fn log() -> (TempDir, PathBuf) {
    let folder = tempfile::tempdir().unwrap();
    let log = folder.path().join("log");
    (folder, log)
}

fn limit(milliseconds: u64) -> Control {
    Control {
        timeout: Some(Duration::from_millis(milliseconds)),
        ..Control::default()
    }
}

/// Is used by another thread as soon as each log has this line.
fn cancel_at(line: &'static str, logs: &[&Path]) -> Control {
    let cancel = Cancel::new();
    let control = Control {
        cancel: Some(cancel.clone()),
        ..Control::default()
    };
    let logs: Vec<PathBuf> = logs.iter().map(|log| log.to_path_buf()).collect();
    thread::spawn(move || {
        let start = Instant::now();
        // If it never comes, the calls take too long, and the test fails because of that.
        while start.elapsed() < SOON && logs.iter().any(|log| count(log, line) == 0) {
            thread::sleep(Duration::from_millis(1));
        }
        cancel.cancel();
    });
    control
}

/// One that stops a call with this code, once the log has this line.
fn control(code: Code, line: &'static str, log: &Path) -> Control {
    match code {
        Code::TimeLimit => limit(100),
        _ => cancel_at(line, &[log]),
    }
}

/// The error of a call that has to end soon.
fn soon<T>(call: impl FnOnce() -> Result<T, Error>) -> Error {
    let start = Instant::now();
    let error = call().err().expect("the call has to be stopped");
    assert!(start.elapsed() < SOON, "{:?}", start.elapsed());
    error
}

fn check(error: &Error, code: Code, may_have_run: bool) {
    assert_eq!(error.code(), code, "{error}");
    assert_eq!(error.may_have_run(), may_have_run, "{error}");
    assert_eq!(error.driver(), None);
    let hint = error
        .hint()
        .is_some_and(|hint| hint.contains("still be running"));
    assert_eq!(hint, may_have_run, "{error}");
}

fn count(log: &Path, line: &str) -> usize {
    lines(log).iter().filter(|other| *other == line).count()
}

#[test]
fn a_limit_or_a_cancel_stops_execute() {
    for (code, says) in [
        (Code::TimeLimit, "reached its time limit of 100ms"),
        (Code::Cancelled, "was cancelled"),
    ] {
        let (_folder, log) = log();
        let mut connection = open(&log, "");
        let error = soon(|| connection.execute("wait run 10000", &control(code, "run", &log)));
        check(&error, code, true);
        let message = format!("The statement on connection `c` {says}");
        assert_eq!(error.message(), message);
        assert_eq!(lines(&log)[2..], ["run", "cancel", "statement released"]);
        connection.execute("wait run 50", &limit(10_000)).unwrap();
        assert_eq!(count(&log, "cancel"), 1);
    }
}

#[test]
fn the_first_cancel_is_forgotten() {
    let (_folder, log) = log();
    let mut connection = open(&log, "");
    let error = soon(|| connection.execute("wait run 10000;deaf 1", &limit(100)));
    check(&error, Code::TimeLimit, true);
    assert_eq!(count(&log, "cancel"), 2);
}

#[test]
fn a_limit_covers_accepting_the_sql() {
    let (_folder, log) = log();
    let mut connection = open(&log, "");
    let error = soon(|| connection.execute("wait accept 10000", &limit(100)));
    check(&error, Code::TimeLimit, true);
    assert_eq!(count(&log, "run"), 0);
}

#[test]
fn a_driver_that_cannot_cancel() {
    for (options, sql, timeout, may_have_run, called) in [
        ("", "x", 0, false, &[][..]),
        ("'test.statement' = 300", "x", 100, false, &["new"]),
        ("", "wait accept 300;late", 100, true, &["new", "sql"]),
        ("", "wait run 300;late", 100, true, &["new", "sql", "run"]),
    ] {
        let (_folder, log) = log();
        let mut connection = open_with(WITHOUT_CANCEL, &log, options);
        let error = soon(|| connection.execute(sql, &limit(timeout)));
        check(&error, Code::TimeLimit, may_have_run);
        let mut lines = lines(&log);
        lines.retain(|line| line != "statement released");
        let calls: Vec<_> = lines.iter().map(|line| line.split(' ').next()).collect();
        assert_eq!(
            calls,
            called.iter().map(|call| Some(*call)).collect::<Vec<_>>()
        );
    }
}

#[test]
fn a_used_cancel_sends_nothing() {
    let (_folder, log) = log();
    let control = Control {
        cancel: Some(Cancel::new()),
        ..Control::default()
    };
    control.cancel.as_ref().unwrap().cancel();
    let error = open(&log, "").execute("x", &control).unwrap_err();
    check(&error, Code::Cancelled, false);
    assert!(lines(&log).is_empty());
}

#[test]
fn one_cancel_stops_two_connections() {
    let (_folder, first) = log();
    let (_folder2, second) = log();
    let control = cancel_at("run", &[&first, &second]);
    thread::scope(|scope| {
        for log in [&first, &second] {
            let control = &control;
            scope.spawn(move || {
                let mut connection = open(log, "");
                let error = soon(|| connection.execute("wait run 10000", control));
                check(&error, Code::Cancelled, true);
                assert_eq!(count(log, "cancel"), 1);
            });
        }
    });
}

#[test]
fn failing_too_late_is_the_limit() {
    let options = "'test.statement' = '300 fail'";
    for (options, sql, may_have_run) in [
        (options, "x", false),
        ("", "wait accept 300;late;fail accept no", true),
        ("", "wait run 300;late;fail run no", true),
    ] {
        let (_folder, log) = log();
        let mut connection = open(&log, options);
        let error = soon(|| connection.execute(sql, &limit(100)));
        check(&error, Code::TimeLimit, may_have_run);
    }
}

fn query(
    connection: &mut Connection,
    sql: &str,
    control: &Control,
) -> Result<Vec<RecordBatch>, Error> {
    connection.query(sql, control)?.collect()
}

#[test]
fn a_limit_or_a_cancel_stops_query() {
    for step in ["run", "batch 0", "batch 2"] {
        for code in [Code::TimeLimit, Code::Cancelled] {
            let (_folder, log) = log();
            let mut connection = open(&log, "");
            let sql = format!("result batches;wait {step} 10000");
            let control = control(code, step, &log);
            let error = soon(|| query(&mut connection, &sql, &control));
            check(&error, code, true);
            assert_eq!(count(&log, "cancel"), 1);
            let rest = query(&mut connection, "result batches", &limit(10_000));
            assert_eq!(rest.unwrap().len(), 3);
            assert_eq!(count(&log, "cancel"), 1);
        }
    }
}

#[test]
fn the_time_between_batches_counts() {
    let (_folder, log) = log();
    let mut connection = open(&log, "");
    let mut rows = connection.query("result batches", &limit(1000)).unwrap();
    rows.next().unwrap().unwrap();
    thread::sleep(Duration::from_millis(1100));
    let error = rows.next().unwrap().unwrap_err();
    check(&error, Code::TimeLimit, true);
    assert!(rows.next().is_none());
    assert_eq!(count(&log, "batch 0"), 1);
    assert_eq!(count(&log, "batch 1"), 0);
}

#[test]
fn a_result_cut_short_is_no_end() {
    let (_folder, log) = log();
    let mut connection = open(&log, "");
    let sql = "result batches;wait batch 1 10000;cut";
    let error = soon(|| query(&mut connection, sql, &limit(100)));
    check(&error, Code::TimeLimit, true);
}

#[test]
fn a_late_batch_is_not_given() {
    let (_folder, log) = log();
    let mut connection = open_with(WITHOUT_CANCEL, &log, "");
    let sql = "result batches;wait batch 0 300;late";
    let mut rows = connection.query(sql, &limit(100)).unwrap();
    check(&rows.next().unwrap().unwrap_err(), Code::TimeLimit, true);
    assert!(rows.next().is_none());
}

#[test]
fn a_forgotten_result_is_ended_first() {
    for next in ["wait run 600", ""] {
        let (_folder, log) = log();
        let mut connection = open(&log, "");
        let mut rows = connection.query("result batches", &limit(200)).unwrap();
        rows.next().unwrap().unwrap();
        std::mem::forget(rows);
        let result = connection.execute(next, &Control::default());
        let lines = lines(&log);
        let at = |line: &str| lines.iter().position(|other| other == line);
        let released = at("statement released").unwrap();
        assert!(at("result released").unwrap() < released);
        if next.is_empty() {
            assert_eq!(result.unwrap_err().code(), Code::InvalidStatement);
            assert_eq!(count(&log, "new"), 1);
        } else {
            result.unwrap();
            assert_eq!(lines[released + 1], "new");
            assert!(!lines[released..].contains(&"cancel".to_owned()));
        }
    }
}

#[test]
fn a_forgotten_result_is_closed_with_the_connection() {
    let (_folder, log) = log();
    let mut connection = open(&log, "");
    std::mem::forget(connection.query("result batches", &limit(10_000)).unwrap());
    drop(connection);
    assert_eq!(count(&log, "result released"), 1);
    assert_eq!(lines(&log).last().unwrap(), "statement released");
}

#[test]
fn dropping_rows_with_a_cancel_does_not_hang() {
    let (done, is_done) = channel();
    thread::spawn(move || {
        let (_folder, log) = log();
        let mut connection = open(&log, "");
        for _ in 0..100 {
            let cancel = Cancel::new();
            let control = Control {
                cancel: Some(cancel.clone()),
                ..Control::default()
            };
            let rows = connection.query("result batches", &control).unwrap();
            let cancels = thread::spawn(move || cancel.cancel());
            drop(rows);
            cancels.join().unwrap();
        }
        done.send(()).unwrap();
    });
    let ended = is_done.recv_timeout(Duration::from_secs(30));
    ended.expect("it hangs");
}

/// Runs a test of this file in a process in which no thread can be started. True in there.
fn without_threads(test: &str) -> bool {
    const INSIDE: &str = "TEST_WITHOUT_THREADS";
    if std::env::var_os(INSIDE).is_some() {
        assert!(thread::Builder::new().spawn(|| ()).is_err());
        return true;
    }
    let output = Command::new(std::env::current_exe().unwrap())
        .args([test, "--exact", "--test-threads=1", "--nocapture"])
        .env(INSIDE, "1")
        .env("RUST_MIN_STACK", (1_u64 << 60).to_string())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{text}{errors}");
    assert!(text.contains("1 passed"), "{text}{errors}");
    false
}

type Lookup = fn(&mut Connection, &Control) -> Result<(), Error>;

/// Both lookups, without what they find.
const LOOKUPS: [Lookup; 2] = [
    |connection, control| {
        let objects = connection.objects(&ObjectFilter::default(), control);
        objects.map(drop)
    },
    |connection, control| {
        let table = TableName {
            name: "t".to_owned(),
            ..TableName::default()
        };
        connection.table_schema(&table, control).map(drop)
    },
];

#[test]
fn lookups_stop_too() {
    for (lookup, line) in LOOKUPS
        .into_iter()
        .zip(["objects - - -", "table - - \"t\""])
    {
        for code in [Code::TimeLimit, Code::Cancelled] {
            let (_folder, log) = log();
            let mut connection = open(&log, "'test.catalog' = 'wait'");
            let control = control(code, line, &log);
            let error = soon(|| lookup(&mut connection, &control));
            check(&error, code, false);
            let start = "The lookup on connection `c` ";
            assert!(error.message().starts_with(start), "{error}");
            assert_eq!(lines(&log), [line, "cancel connection"]);
            // It has to be cancelled again, and is.
            check(
                &soon(|| lookup(&mut connection, &limit(100))),
                Code::TimeLimit,
                false,
            );
            assert_eq!(count(&log, "cancel connection"), 2);
            let rest = query(&mut connection, "result batches", &limit(10_000));
            assert_eq!(rest.unwrap().len(), 3);
        }
    }
}

#[test]
fn a_list_cut_short_is_no_end() {
    for code in [Code::TimeLimit, Code::Cancelled] {
        let (_folder, log) = log();
        let mut connection = open(&log, "'test.catalog' = 'cut'");
        let control = control(code, "second batch", &log);
        let error = soon(|| connection.objects(&ObjectFilter::default(), &control));
        check(&error, code, false);
        assert_eq!(count(&log, "second batch"), 1);
    }
}

#[test]
fn a_driver_that_cannot_cancel_a_lookup() {
    for lookup in LOOKUPS {
        for (timeout, called) in [(0, 0), (100, 1)] {
            let (_folder, log) = log();
            let options = "'test.catalog' = 'late'";
            let mut connection = open_with(WITHOUT_CANCEL, &log, options);
            let error = soon(|| lookup(&mut connection, &limit(timeout)));
            check(&error, Code::TimeLimit, false);
            assert_eq!(lines(&log).len(), called);
        }
    }
}

#[test]
fn a_lookup_ends_a_forgotten_result() {
    for lookup in LOOKUPS {
        let (_folder, log) = log();
        let mut connection = open(&log, "");
        std::mem::forget(connection.query("result batches", &limit(10_000)).unwrap());
        lookup(&mut connection, &Control::default()).unwrap();
        let lines = lines(&log);
        let released = lines.iter().position(|line| line == "statement released");
        assert_eq!(released, Some(lines.len() - 2));
    }
}

#[test]
fn no_helper_no_lookup() {
    if without_threads("no_helper_no_lookup") {
        for lookup in LOOKUPS {
            let (_folder, log) = log();
            let mut connection = open(&log, "");
            let error = lookup(&mut connection, &limit(10_000)).unwrap_err();
            assert_eq!(error.code(), Code::LookupFailed);
            assert!(!error.may_have_run());
            assert!(lines(&log).is_empty());
            lookup(&mut connection, &Control::default()).unwrap();
        }
    }
}

#[test]
fn no_helper_no_statement() {
    if without_threads("no_helper_no_statement") {
        let (_folder, log) = log();
        let mut connection = open(&log, "");
        let error = connection.execute("x", &limit(10_000)).unwrap_err();
        assert_eq!(error.code(), Code::StatementFailed);
        assert!(!error.may_have_run());
        assert_eq!(lines(&log), ["new", "statement released"]);
        connection.execute("x", &Control::default()).unwrap();
    }
}
