//! Calls whose helper cannot notice anything until the calling thread has decided. So these
//! show that the decision does not need a helper. Also a state that no caller can bring about.

#[path = "../tests/common/mod.rs"]
mod common;

use std::sync::mpsc::channel;
use std::thread;
use std::time::{Duration, Instant};

use common::{lines, open};

use crate::{Cancel, Code, Connection, Control, Error, ObjectFilter};

/// Makes a call with a limit of 100 ms, and gives its error and the first words of the log.
fn too_late<T>(
    options: &str,
    call: impl FnOnce(&mut Connection, &Control) -> Result<T, Error>,
) -> (Error, Vec<String>) {
    let folder = tempfile::tempdir().unwrap();
    let log = folder.path().join("log");
    let mut connection = open(&log, options);
    let cancel = Cancel::new();
    let control = Control {
        timeout: Some(Duration::from_millis(100)),
        cancel: Some(cancel.clone()),
    };
    let (held, is_held) = channel();
    let holds = thread::spawn(move || {
        let guard = cancel.hold();
        held.send(()).unwrap();
        let start = Instant::now();
        while !cancel.is_ending() && start.elapsed() < Duration::from_secs(5) {
            thread::sleep(Duration::from_millis(1));
        }
        let in_time = cancel.is_ending();
        drop(guard);
        in_time
    });
    is_held.recv().unwrap();
    let error = call(&mut connection, &control).err().unwrap();
    assert!(holds.join().unwrap(), "the call has waited for its helper");
    let word = |line: String| line.split(' ').next().unwrap().to_owned();
    let mut lines: Vec<String> = lines(&log).into_iter().map(word).collect();
    // The helper may still have done this at the very end.
    lines.retain(|word| !["cancel", "statement"].contains(&word.as_str()));
    (error, lines)
}

fn execute(sql: &str) -> (Code, bool, Vec<String>) {
    let (error, lines) = too_late("", |connection, control| connection.execute(sql, control));
    (error.code(), error.may_have_run(), lines)
}

#[test]
fn accepting_took_too_long() {
    let (code, may_have_run, lines) = execute("wait accept 300;late");
    assert_eq!((code, may_have_run), (Code::TimeLimit, true));
    assert_eq!(lines, ["new", "sql"]);
}

#[test]
fn running_took_too_long() {
    let (code, may_have_run, lines) = execute("wait run 300;late");
    assert_eq!((code, may_have_run), (Code::TimeLimit, true));
    assert_eq!(lines, ["new", "sql", "run"]);
}

#[test]
fn a_batch_took_too_long() {
    let sql = "result batches;wait batch 0 300;late";
    let (error, lines) = too_late("", |connection, control| {
        let mut rows = connection.query(sql, control)?;
        rows.next().unwrap()
    });
    assert_eq!(
        (error.code(), error.may_have_run()),
        (Code::TimeLimit, true)
    );
    assert_eq!(lines[..4], ["new", "sql", "run", "batch"]);
}

#[test]
fn looking_took_too_long() {
    let (error, lines) = too_late("'test.catalog' = 'late'", |connection, control| {
        connection.objects(&ObjectFilter::default(), control)
    });
    assert_eq!(
        (error.code(), error.may_have_run()),
        (Code::TimeLimit, false)
    );
    assert_eq!(lines, ["objects"]);
}

/// Nothing can end the statement while its rows are read. If a change allows that, a part must
/// not look like the whole.
#[test]
fn rows_without_their_statement_are_not_complete() {
    let folder = tempfile::tempdir().unwrap();
    let mut connection = open(&folder.path().join("log"), "");
    let mut rows = connection
        .query("result batches", &Control::default())
        .unwrap();
    rows.next().unwrap().unwrap();
    rows.connection.end_running();
    let error = rows.next().expect("an error").unwrap_err();
    assert_eq!(
        (error.code(), error.may_have_run()),
        (Code::StatementFailed, true)
    );
    assert!(rows.next().is_none());
}
