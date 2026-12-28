//! Real drivers, with made-up credentials and an address where nothing listens.
//!
//! `SEMAFORM_TEST_DRIVERS` is a folder with the drivers `snowflake` and `databricks` as
//! `dbc sync` installs them, and the `dbc.lock` for them.
//!
//! `SEMAFORM_TEST_DUCKDB` is DuckDB's library, which needs no account and can do everything.
#![cfg(any(target_os = "linux", target_os = "macos"))]

mod common;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use common::profile;
use semaform_adbc::arrow_array::RecordBatch;
use semaform_adbc::arrow_schema::DataType;
use semaform_adbc::{
    Code, Connection, Control, DriverPins, Error, ObjectFilter, SearchPaths, TableName,
};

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

fn open_duckdb() -> Connection {
    let library = std::env::var_os("SEMAFORM_TEST_DUCKDB").map(PathBuf::from);
    let library = library.expect("set SEMAFORM_TEST_DUCKDB to the library of DuckDB");
    let profile = profile("duckdb", Some(&library), "path = ':memory:'\n");
    let found = profile.find_driver(&SearchPaths::new([])).unwrap();
    let mut pin = found.to_pin();
    pin.entrypoint = Some("duckdb_adbc_init".to_owned());
    let pinned = found.check(&DriverPins::new([pin]).unwrap()).unwrap();
    // SAFETY: whoever sets the variable vouches for the library, and that it is not changed
    // meanwhile. The initializer is the one that DuckDB documents.
    let loaded = unsafe { pinned.load() }.unwrap();
    let resolved = profile.resolve(|_| Ok::<_, ()>(None)).unwrap();
    loaded.open(&resolved).unwrap()
}

#[test]
#[ignore = "needs DuckDB"]
fn duckdb() {
    let control = Control::default();
    let mut connection = open_duckdb();
    let mut execute = |sql: &str| connection.execute(sql, &control).unwrap();
    execute("create table t(a int, b decimal(38,2), c timestamptz)");
    let insert = "insert into t select i, 1.25, now() from range(5000) x(i)";
    assert_eq!(execute(insert), Some(5000));
    execute("create table a_b(a int)");
    execute("create table a1b(a int)");

    let rows = connection.query("select * from t", &control).unwrap();
    let schema = rows.schema();
    assert_eq!(schema.field(1).data_type(), &DataType::Decimal128(38, 2));
    let batches: Vec<RecordBatch> = rows.collect::<Result<_, _>>().unwrap();
    let count: usize = batches.iter().map(RecordBatch::num_rows).sum();
    assert_eq!(count, 5000);

    let late = "select case when i = 4999 then error('boom') else i end from range(5000) x(i)";
    let result = connection.query(late, &control);
    let error = result.and_then(|rows| rows.collect::<Result<Vec<_>, _>>());
    let error = error.unwrap_err();
    assert_eq!(error.code(), Code::StatementFailed);
    assert!(error.message().contains("boom"), "{error}");
    assert!(error.may_have_run());

    let limit = Control {
        timeout: Some(Duration::from_millis(300)),
        ..Control::default()
    };
    let slow = "select sum(a.range * b.range) as s from range(1000000) a, range(1000000) b";
    for sql in [slow.to_owned(), format!("create table big as {slow}")] {
        let start = Instant::now();
        let error = if sql == slow {
            let result = connection.query(&sql, &limit);
            result
                .and_then(|rows| rows.collect::<Result<Vec<_>, _>>())
                .err()
        } else {
            connection.execute(&sql, &limit).err()
        };
        assert_eq!(error.unwrap().code(), Code::TimeLimit);
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    let mut names = |name: &str| -> Vec<String> {
        let filter = ObjectFilter {
            schema: Some("main".to_owned()),
            name: Some(name.to_owned()),
            ..ObjectFilter::default()
        };
        let objects = connection.objects(&filter, &control).unwrap();
        objects.into_iter().map(|object| object.name).collect()
    };
    assert_eq!(names("a_b"), ["a_b"]);
    assert!(names("big").is_empty());

    let mut table = TableName {
        name: "t".to_owned(),
        ..TableName::default()
    };
    let schema = connection.table_schema(&table, &control).unwrap();
    assert_eq!(schema.fields().len(), 3);
    table.name = "nothere".to_owned();
    let error = connection.table_schema(&table, &control).unwrap_err();
    assert_eq!(error.code(), Code::LookupFailed);
}
