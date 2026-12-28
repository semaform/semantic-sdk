//! Real drivers, with made-up credentials and an address where nothing listens.
//!
//! `SEMAFORM_TEST_DRIVERS` is a folder with the drivers `snowflake` and `databricks` as
//! `dbc sync` installs them, and the `dbc.lock` for them.
#![cfg(any(target_os = "linux", target_os = "macos"))]

mod common;

use std::path::PathBuf;

use common::profile;
use semaform_adbc::{Code, DriverPins, Error, SearchPaths};

const TOKEN: &str = "QXZQQXXZ";
const OTHER: &str = "ZZXQZXQX";

/// Opens a connection with the pins of `dbc.lock` as they are.
fn fails(driver: &str, options: &str) -> Error {
    let folder = std::env::var_os("SEMAFORM_TEST_DRIVERS").map(PathBuf::from);
    let folder = folder.expect("set SEMAFORM_TEST_DRIVERS to a folder with drivers and dbc.lock");
    let pins = DriverPins::load(&folder.join("dbc.lock")).unwrap();
    let profile = profile(driver, None, options);
    let found = profile.find_driver(&SearchPaths::new([folder])).unwrap();
    let pinned = found.check(&pins).unwrap();
    assert_eq!(pinned.initializer(), "AdbcDriverInit");
    // SAFETY: whoever sets the variable vouches for the drivers in the folder, and that they
    // are not changed meanwhile.
    let loaded = unsafe { pinned.load() }.unwrap();
    let resolved = profile.resolve(|_| Ok::<_, ()>(Some(TOKEN.to_owned())));
    let error = loaded.open(&resolved.unwrap()).unwrap_err();

    let failed = [Code::DatabaseFailed, Code::ConnectionFailed];
    assert!(failed.contains(&error.code()), "{error}");
    assert!(error.driver().is_some());
    let text = format!("{error}{error:?}").to_uppercase();
    for secret in [TOKEN, OTHER] {
        for i in 0..=secret.len() - 4 {
            assert!(!text.contains(&secret[i..i + 4]), "{error}");
        }
    }
    error
}

#[test]
#[ignore = "needs installed drivers"]
fn databricks() {
    let uri =
        |timeout| format!("uri = 'databricks://token:${{T}}@localhost:9/sql?timeout={timeout}'");
    fails("databricks", &uri("1"));
    // The driver repeats a value that it does not understand.
    let error = fails("databricks", &uri(OTHER));
    assert!(error.message().contains("***"), "{error}");
}

#[test]
#[ignore = "needs installed drivers"]
fn snowflake() {
    let options = |timeout| {
        format!(
            "username = 'someone'\npassword = '${{T}}'\n\
             'adbc.snowflake.sql.account' = 'none'\n\
             'adbc.snowflake.sql.uri.host' = 'localhost'\n\
             'adbc.snowflake.sql.uri.port' = '9'\n\
             'adbc.snowflake.sql.uri.protocol' = 'http'\n\
             'adbc.snowflake.sql.client_option.login_timeout' = '{timeout}'\n"
        )
    };
    let error = fails("snowflake", &options(OTHER));
    assert!(error.message().contains("***"), "{error}");
    fails("snowflake", &options("2s"));
}
