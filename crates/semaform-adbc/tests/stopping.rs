//! Time limits and cancelling, with the driver in `examples/test_driver`.
#![cfg(any(target_os = "linux", target_os = "macos"))]

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use common::{lines, open, open_with};
use semaform_adbc::{Cancel, Code, Control, Error};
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
