//! A driver for the tests of this crate. It connects to nothing.
//!
//! These options control it:
//!
//! | Option | Meaning |
//! |---|---|
//! | `test.fail` | Fails when the database starts (`init`) or a connection opens (`open`) |
//! | `test.zz` | Fails when this option is set, which is after the others of `test.` |
//! | `test.say` | The message of the error. `{NAME}` stands for an option, `{NAME\|percent}` and `{NAME\|quoted}` for the ways to write it |
//! | `test.sqlstate` | The SQLSTATE of the error, `28000` if missing |
//! | `test.details` | With `true`, the error has a detail with all options instead of a vendor code |
//! | `test.seen` | A file that gets one line for each option |
//! | `test.closed` | A file that gets a line when the connection is released, and the database |
//! | `test.log` | A file that gets a line for each call for a statement or a lookup |
//! | `test.catalog` | How lookups answer, see `catalog.rs` |
//! | `test.statement` | Making a statement takes this many milliseconds, and then fails with `N fail` |
//!
//! The SQL of a statement says what it does, see `statement.rs`. The initializer
//! `TestDriverWithoutCancel` makes a driver that has no functions for cancelling, and
//! `TestDriverWithoutCatalog` one that has none for lookups.
//!
//! With the environment variable `TEST_DRIVER_FAIL_NEW` it fails before any option is set.
//!
//! It is written by hand, because the exporter of `adbc_ffi` does not pass options on when
//! they are set.
#![allow(
    clippy::missing_safety_doc,
    reason = "only ADBC's driver manager calls this"
)]

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::sync::Arc;

mod catalog;
mod result;
mod statement;

use adbc_core::constants::{
    ADBC_ERROR_VENDOR_CODE_PRIVATE_DATA, ADBC_STATUS_OK, ADBC_STATUS_UNAUTHENTICATED,
};
use adbc_core::error::AdbcStatusCode;
use adbc_ffi::{
    FFI_AdbcConnection, FFI_AdbcDatabase, FFI_AdbcDriver, FFI_AdbcError, FFI_AdbcErrorDetail,
};

use statement::Cancels;

type Options = Vec<(String, String)>;

fn option<'a>(options: &'a Options, name: &str) -> Option<&'a str> {
    let found = options.iter().find(|(key, _)| key == name);
    found.map(|(_, value)| value.as_str())
}

/// Adds a line to this file, if there is one.
fn note(path: Option<&str>, what: &str) {
    use std::io::Write;
    if let Some(path) = path {
        // The test misses the line if this fails. A panic would end the whole process.
        let file = std::fs::File::options()
            .create(true)
            .append(true)
            .open(path);
        let _ = file.and_then(|mut file| writeln!(file, "{what}"));
    }
}

/// The message of `test.say`.
fn message(options: &Options) -> String {
    filled(options, option(options, "test.say").unwrap_or("failed"))
}

/// This text with its placeholders filled in.
fn filled(options: &Options, text: &str) -> String {
    let mut text = text.to_owned();
    for (name, value) in options
        .iter()
        .filter(|(name, _)| !name.starts_with("test."))
    {
        let percent: String = value
            .bytes()
            .map(|byte| match byte {
                b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z' => char::from(byte).to_string(),
                _ => format!("%{byte:02X}"),
            })
            .collect();
        text = text
            .replace(&format!("{{{name}|percent}}"), &percent)
            .replace(&format!("{{{name}|quoted}}"), &format!("{value:?}"))
            .replace(&format!("{{{name}}}"), value);
    }
    text
}

unsafe extern "C" fn release_error(error: *mut FFI_AdbcError) {
    unsafe {
        let error = &mut *error;
        drop(CString::from_raw(error.message));
        if !error.private_data.is_null() {
            drop(Box::from_raw(error.private_data.cast::<Vec<u8>>()));
        }
        error.release = None;
    }
}

unsafe fn fail(
    error: *mut FFI_AdbcError,
    options: &Options,
    status: AdbcStatusCode,
    message: String,
) -> AdbcStatusCode {
    let error = unsafe { &mut *error };
    error.message = CString::new(message).unwrap().into_raw();
    let sqlstate = option(options, "test.sqlstate")
        .unwrap_or("28000")
        .as_bytes();
    error.sqlstate = std::array::from_fn(|i| *sqlstate.get(i).unwrap_or(&0) as c_char);
    error.release = Some(release_error);
    // ADBC reads details only with this vendor code. It has set `private_driver`.
    if option(options, "test.details") == Some("true") {
        let mut detail = b"ONLY-IN-DETAIL".to_vec();
        for (_, value) in options {
            detail.extend(value.bytes());
        }
        error.vendor_code = ADBC_ERROR_VENDOR_CODE_PRIVATE_DATA;
        error.private_data = Box::into_raw(Box::new(detail)).cast();
    } else {
        error.vendor_code = 7;
        error.private_data = std::ptr::null_mut();
    }
    status
}

/// A failure before there is a connection.
unsafe fn refuse(error: *mut FFI_AdbcError, options: &Options) -> AdbcStatusCode {
    unsafe {
        fail(
            error,
            options,
            ADBC_STATUS_UNAUTHENTICATED,
            message(options),
        )
    }
}

unsafe extern "C" fn detail_count(error: *const FFI_AdbcError) -> c_int {
    unsafe { (!(*error).private_data.is_null()).into() }
}

unsafe extern "C" fn detail(error: *const FFI_AdbcError, _: c_int) -> FFI_AdbcErrorDetail {
    let detail = unsafe { &*(*error).private_data.cast::<Vec<u8>>() };
    FFI_AdbcErrorDetail {
        key: c"test".as_ptr(),
        value: detail.as_ptr(),
        value_length: detail.len(),
    }
}

unsafe fn options<'a>(database: *mut FFI_AdbcDatabase) -> &'a mut Options {
    unsafe { &mut *(*database).private_data.cast::<Options>() }
}

unsafe extern "C" fn database_new(
    database: *mut FFI_AdbcDatabase,
    error: *mut FFI_AdbcError,
) -> AdbcStatusCode {
    if std::env::var_os("TEST_DRIVER_FAIL_NEW").is_some() {
        return unsafe { refuse(error, &Options::new()) };
    }
    let options = Box::new(Options::new());
    unsafe { (*database).private_data = Box::into_raw(options).cast() };
    ADBC_STATUS_OK
}

unsafe extern "C" fn database_set_option(
    database: *mut FFI_AdbcDatabase,
    name: *const c_char,
    value: *const c_char,
    error: *mut FFI_AdbcError,
) -> AdbcStatusCode {
    unsafe {
        let text = |text| CStr::from_ptr(text).to_str().unwrap().to_owned();
        let options = options(database);
        options.push((text(name), text(value)));
        match option(options, "test.zz") {
            Some(_) => refuse(error, options),
            None => ADBC_STATUS_OK,
        }
    }
}

unsafe extern "C" fn database_init(
    database: *mut FFI_AdbcDatabase,
    error: *mut FFI_AdbcError,
) -> AdbcStatusCode {
    let options = unsafe { options(database) };
    if let Some(path) = option(options, "test.seen") {
        let lines = options
            .iter()
            .map(|(name, value)| format!("{name}={value}\n"));
        std::fs::write(path, lines.collect::<String>()).unwrap();
    }
    match option(options, "test.fail") {
        Some("init") => unsafe { refuse(error, options) },
        _ => ADBC_STATUS_OK,
    }
}

unsafe extern "C" fn database_release(
    database: *mut FFI_AdbcDatabase,
    _: *mut FFI_AdbcError,
) -> AdbcStatusCode {
    unsafe {
        let options = Box::from_raw((*database).private_data.cast::<Options>());
        note(option(&options, "test.closed"), "database");
        (*database).private_data = std::ptr::null_mut();
    }
    ADBC_STATUS_OK
}

/// What an open connection has.
struct Connected {
    options: Options,
    cancels: Arc<Cancels>,
}

unsafe fn connected<'a>(connection: *mut FFI_AdbcConnection) -> &'a Connected {
    unsafe { &*(*connection).private_data.cast::<Connected>() }
}

unsafe extern "C" fn connection_release(
    connection: *mut FFI_AdbcConnection,
    _: *mut FFI_AdbcError,
) -> AdbcStatusCode {
    unsafe {
        let connected = (*connection).private_data.cast::<Connected>();
        if !connected.is_null() {
            let connected = Box::from_raw(connected);
            note(option(&connected.options, "test.closed"), "connection");
            (*connection).private_data = std::ptr::null_mut();
        }
    }
    ADBC_STATUS_OK
}

unsafe extern "C" fn connection_new(
    _: *mut FFI_AdbcConnection,
    _: *mut FFI_AdbcError,
) -> AdbcStatusCode {
    ADBC_STATUS_OK
}

unsafe extern "C" fn connection_init(
    connection: *mut FFI_AdbcConnection,
    database: *mut FFI_AdbcDatabase,
    error: *mut FFI_AdbcError,
) -> AdbcStatusCode {
    let options = unsafe { options(database) };
    match option(options, "test.fail") {
        Some("open") => unsafe { refuse(error, options) },
        _ => {
            let connected = Box::new(Connected {
                options: options.clone(),
                cancels: Arc::default(),
            });
            unsafe { (*connection).private_data = Box::into_raw(connected).cast() };
            ADBC_STATUS_OK
        }
    }
}

unsafe extern "C" fn release(_: *mut FFI_AdbcDriver, _: *mut FFI_AdbcError) -> AdbcStatusCode {
    ADBC_STATUS_OK
}

/// Starts the driver.
#[unsafe(no_mangle)]
#[allow(non_snake_case)]
pub unsafe extern "C" fn AdbcDriverInit(
    _: c_int,
    driver: *mut c_void,
    _: *mut FFI_AdbcError,
) -> AdbcStatusCode {
    unsafe { driver.cast::<FFI_AdbcDriver>().write_unaligned(functions()) };
    ADBC_STATUS_OK
}

/// Starts a driver without the functions for cancelling.
#[unsafe(no_mangle)]
#[allow(non_snake_case)]
pub unsafe extern "C" fn TestDriverWithoutCancel(
    _: c_int,
    driver: *mut c_void,
    _: *mut FFI_AdbcError,
) -> AdbcStatusCode {
    let functions = FFI_AdbcDriver {
        StatementCancel: None,
        ConnectionCancel: None,
        ..functions()
    };
    unsafe { driver.cast::<FFI_AdbcDriver>().write_unaligned(functions) };
    ADBC_STATUS_OK
}

/// Starts a driver without the functions for lookups.
#[unsafe(no_mangle)]
#[allow(non_snake_case)]
pub unsafe extern "C" fn TestDriverWithoutCatalog(
    _: c_int,
    driver: *mut c_void,
    _: *mut FFI_AdbcError,
) -> AdbcStatusCode {
    let functions = FFI_AdbcDriver {
        ConnectionGetObjects: None,
        ConnectionGetTableSchema: None,
        ..functions()
    };
    unsafe { driver.cast::<FFI_AdbcDriver>().write_unaligned(functions) };
    ADBC_STATUS_OK
}

fn functions() -> FFI_AdbcDriver {
    FFI_AdbcDriver {
        release: Some(release),
        DatabaseNew: Some(database_new),
        DatabaseSetOption: Some(database_set_option),
        DatabaseInit: Some(database_init),
        DatabaseRelease: Some(database_release),
        ConnectionNew: Some(connection_new),
        ConnectionInit: Some(connection_init),
        ConnectionRelease: Some(connection_release),
        ErrorGetDetailCount: Some(detail_count),
        ErrorGetDetail: Some(detail),
        ConnectionCancel: Some(catalog::cancel),
        ConnectionGetObjects: Some(catalog::get_objects),
        ConnectionGetTableSchema: Some(catalog::get_table_schema),
        StatementNew: Some(statement::new),
        StatementSetSqlQuery: Some(statement::set_sql_query),
        StatementExecuteQuery: Some(statement::execute_query),
        StatementCancel: Some(statement::cancel),
        StatementRelease: Some(statement::release),
        ..FFI_AdbcDriver::default()
    }
}
