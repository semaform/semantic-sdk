//! Statements. Their SQL says what they do, as commands with `;` between them:
//!
//! | Command | Meaning |
//! |---|---|
//! | `fail STEP TEXT` | Fails at `accept`, `run` or `batch N`, which is after N batches |
//! | `wait STEP MS` | Waits until it is cancelled and then fails, or goes on after this time |
//! | `deaf N` | The first N cancels have no effect |
//! | `late` | Waits for the whole time and then goes on, cancelled or not |
//! | `cut` | Ends a result without an error when it is cancelled |
//! | `result NAME` | Which result it has, see `result.rs` |
//! | `changed N` | How many rows it reports as changed |

use std::ffi::{CStr, c_char};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Duration;

use adbc_core::constants::{
    ADBC_STATUS_CANCELLED, ADBC_STATUS_INTERNAL, ADBC_STATUS_INVALID_ARGUMENT, ADBC_STATUS_OK,
};
use adbc_core::error::AdbcStatusCode;
use adbc_ffi::{FFI_AdbcConnection, FFI_AdbcError, FFI_AdbcStatement};
use arrow_array::ffi_stream::FFI_ArrowArrayStream;

use crate::{Options, connected, fail, filled, message, note, option};

/// What a statement shares with those that cancel it.
#[derive(Default)]
pub struct Cancels {
    count: Mutex<u64>,
    changed: Condvar,
}

impl Cancels {
    pub fn add(&self) {
        *self.count.lock().unwrap() += 1;
        self.changed.notify_all();
    }

    pub fn count(&self) -> u64 {
        *self.count.lock().unwrap()
    }

    /// Waits for more cancels than this. False if the time is over before.
    pub fn wait(&self, more_than: u64, time: Duration) -> bool {
        let count = self.count.lock().unwrap();
        let too_few = |count: &mut u64| *count <= more_than;
        let waited = self.changed.wait_timeout_while(count, time, too_few);
        !waited.unwrap().1.timed_out()
    }
}

pub type Failure = (AdbcStatusCode, String);

#[derive(Clone, Default)]
pub struct Statement {
    pub options: Options,
    /// Set once. Another thread may cancel at the same time.
    sql: OnceLock<String>,
    cancels: Arc<Cancels>,
}

impl Statement {
    pub fn note(&self, what: &str) {
        note(option(&self.options, "test.log"), what);
    }

    /// What comes after this in a command that starts with it.
    pub fn command(&self, start: &str) -> Option<&str> {
        let sql = self.sql.get().map_or("", String::as_str);
        let mut commands = sql.split(';').map(str::trim);
        commands.find_map(|command| {
            let rest = command.strip_prefix(start)?;
            (rest.is_empty() || rest.starts_with(' ')).then(|| rest.trim_start())
        })
    }

    fn number(&self, start: &str) -> Option<u64> {
        self.command(start).map(|number| number.parse().unwrap())
    }

    /// Does what the SQL says for this step.
    pub fn step(&self, step: &str) -> Result<(), Failure> {
        if let Some(time) = self.number(&format!("wait {step}")) {
            let time = Duration::from_millis(time);
            if self.command("late").is_some() {
                std::thread::sleep(time);
            } else if self.cancels.wait(self.number("deaf").unwrap_or(0), time) {
                return Err((ADBC_STATUS_CANCELLED, "cancelled".to_owned()));
            }
        }
        match self.command(&format!("fail {step}")) {
            Some(text) => Err((ADBC_STATUS_INVALID_ARGUMENT, filled(&self.options, text))),
            None => Ok(()),
        }
    }
}

pub unsafe fn answer(
    result: Result<(), Failure>,
    error: *mut FFI_AdbcError,
    options: &Options,
) -> AdbcStatusCode {
    match result {
        Ok(()) => ADBC_STATUS_OK,
        Err((status, text)) => unsafe { fail(error, options, status, text) },
    }
}

unsafe fn statement<'a>(statement: *mut FFI_AdbcStatement) -> &'a Statement {
    unsafe { &*(*statement).private_data.cast::<Statement>() }
}

pub unsafe extern "C" fn new(
    connection: *mut FFI_AdbcConnection,
    statement: *mut FFI_AdbcStatement,
    error: *mut FFI_AdbcError,
) -> AdbcStatusCode {
    let made = Statement {
        options: unsafe { connected(connection) }.options.clone(),
        ..Statement::default()
    };
    made.note("new");
    if let Some(does) = option(&made.options, "test.statement") {
        let (time, fails) = does.split_once(' ').unwrap_or((does, ""));
        std::thread::sleep(Duration::from_millis(time.parse().unwrap()));
        if fails == "fail" {
            let text = message(&made.options);
            return unsafe { fail(error, &made.options, ADBC_STATUS_INTERNAL, text) };
        }
    }
    unsafe { (*statement).private_data = Box::into_raw(Box::new(made)).cast() };
    ADBC_STATUS_OK
}

pub unsafe extern "C" fn set_sql_query(
    statement: *mut FFI_AdbcStatement,
    sql: *const c_char,
    error: *mut FFI_AdbcError,
) -> AdbcStatusCode {
    unsafe {
        let sql = CStr::from_ptr(sql).to_str().unwrap();
        let statement = self::statement(statement);
        statement.note(&format!("sql {}", sql.escape_debug()));
        statement.sql.set(sql.to_owned()).unwrap();
        answer(statement.step("accept"), error, &statement.options)
    }
}

pub unsafe extern "C" fn execute_query(
    raw: *mut FFI_AdbcStatement,
    result: *mut FFI_ArrowArrayStream,
    changed: *mut i64,
    error: *mut FFI_AdbcError,
) -> AdbcStatusCode {
    let statement = unsafe { statement(raw) };
    statement.note("run");
    if let Err(failure) = statement.step("run") {
        return unsafe { answer(Err(failure), error, &statement.options) };
    }
    if !result.is_null() {
        unsafe { result.write_unaligned(crate::result::result(statement)) };
    }
    if !changed.is_null() {
        let rows = statement.command("changed");
        unsafe { *changed = rows.map_or(-1, |rows| rows.parse().unwrap()) };
    }
    ADBC_STATUS_OK
}

pub unsafe extern "C" fn cancel(
    raw: *mut FFI_AdbcStatement,
    _: *mut FFI_AdbcError,
) -> AdbcStatusCode {
    let statement = unsafe { statement(raw) };
    statement.note("cancel");
    statement.cancels.add();
    ADBC_STATUS_OK
}

pub unsafe extern "C" fn release(
    statement: *mut FFI_AdbcStatement,
    _: *mut FFI_AdbcError,
) -> AdbcStatusCode {
    let private = unsafe { &mut (*statement).private_data };
    if !private.is_null() {
        let statement = unsafe { Box::from_raw(private.cast::<Statement>()) };
        statement.note("statement released");
        *private = std::ptr::null_mut();
    }
    ADBC_STATUS_OK
}
