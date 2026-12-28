//! Lookups of objects and tables, with the driver in `examples/test_driver`.
#![cfg(any(target_os = "linux", target_os = "macos"))]

mod common;

use std::path::PathBuf;

use common::{lines, open, open_with};
use semaform_adbc::arrow_schema::DataType;
use semaform_adbc::{
    CatalogObject, Code, Connection, Control, DriverStatus, Error, ObjectFilter, TableName,
};
use tempfile::TempDir;

/// A folder with a log, which goes away with it.
fn log() -> (TempDir, PathBuf) {
    let folder = tempfile::tempdir().unwrap();
    let log = folder.path().join("log");
    (folder, log)
}

fn filter(catalog: Option<&str>, schema: Option<&str>, name: Option<&str>) -> ObjectFilter {
    ObjectFilter {
        catalog: catalog.map(str::to_owned),
        schema: schema.map(str::to_owned),
        name: name.map(str::to_owned),
    }
}

fn table(catalog: Option<&str>, schema: Option<&str>, name: &str) -> TableName {
    TableName {
        catalog: catalog.map(str::to_owned),
        schema: schema.map(str::to_owned),
        name: name.to_owned(),
    }
}

fn objects(
    connection: &mut Connection,
    filter: &ObjectFilter,
) -> Result<Vec<CatalogObject>, Error> {
    connection.objects(filter, &Control::default())
}

/// The names of the objects that are found.
fn names(connection: &mut Connection, filter: &ObjectFilter) -> Vec<String> {
    let objects = objects(connection, filter).unwrap();
    objects.into_iter().map(|object| object.name).collect()
}

#[test]
fn all_objects() {
    let (_folder, log) = log();
    let found = objects(&mut open(&log, ""), &ObjectFilter::default()).unwrap();
    let found: Vec<_> = found
        .iter()
        .map(|object| {
            (
                object.catalog.as_deref(),
                object.schema.as_deref(),
                object.name.as_str(),
                object.kind.as_deref(),
            )
        })
        .collect();
    let (db, main) = (Some("db"), Some("main"));
    let (table, view) = (Some("TABLE"), Some("VIEW"));
    assert_eq!(
        found,
        [
            (db, main, "a_b", table),
            (db, main, "a1b", view),
            (db, main, "A_B", table),
            (db, main, "a\\b", table),
            (db, main, "x%", None),
            (db, None, "loose", table),
            (None, None, "bare", table),
            (None, main, "free", view),
        ]
    );
    assert_eq!(lines(&log), ["objects - - -"]);
}

#[test]
fn names_are_exact() {
    let (_folder, log) = log();
    let mut connection = open(&log, "");
    for name in ["a_b", "A_B", "x%", "a\\b"] {
        let filter = filter(None, None, Some(name));
        assert_eq!(names(&mut connection, &filter), [name]);
    }
    let given = ["\"a_b\"", "\"A_B\"", "\"x%\"", "-"];
    assert_eq!(lines(&log), given.map(|name| format!("objects - - {name}")));
}

#[test]
fn without_a_catalog_or_schema() {
    let (_folder, log) = log();
    let mut connection = open(&log, "");
    let none = Some("");
    for (catalog, schema, expected) in [
        (none, None, &["bare", "free"][..]),
        (None, none, &["loose", "bare"]),
        (none, none, &["bare"]),
        (Some("db"), none, &["loose"]),
        (
            Some("db"),
            None,
            &["a_b", "a1b", "A_B", "a\\b", "x%", "loose"],
        ),
    ] {
        let filter = filter(catalog, schema, None);
        assert_eq!(names(&mut connection, &filter), expected);
    }
    assert_eq!(lines(&log)[2], "objects \"\" \"\" -");
}

#[test]
fn nothing_found() {
    let (_folder, log) = log();
    let mut connection = open(&log, "");
    for filter in [
        filter(None, None, Some("a")),
        filter(Some("DB"), None, None),
        filter(Some("hollow"), None, None),
    ] {
        assert!(names(&mut connection, &filter).is_empty());
    }
}

#[test]
fn names_that_cannot_be() {
    let (_folder, log) = log();
    let mut connection = open(&log, "");
    let nul = Some("a\0b");
    let mut errors = Vec::new();
    for filter in [
        filter(None, None, Some("")),
        filter(nul, None, None),
        filter(None, nul, None),
        filter(None, None, nul),
    ] {
        errors.push(objects(&mut connection, &filter).unwrap_err());
    }
    for table in [
        table(None, None, ""),
        table(nul, None, "t"),
        table(None, nul, "t"),
        table(None, None, "a\0b"),
    ] {
        let schema = connection.table_schema(&table, &Control::default());
        errors.push(schema.unwrap_err());
    }
    for error in errors {
        assert_eq!(error.code(), Code::LookupFailed);
        assert!(!error.may_have_run());
    }
    assert!(lines(&log).is_empty());
}

#[test]
fn answers_with_a_wrong_structure() {
    for form in [
        "untyped",
        "unnamed",
        "short",
        "empty short",
        "no table",
        "no schema",
    ] {
        let (_folder, log) = log();
        let mut connection = open(&log, &format!("'test.catalog' = '{form}'"));
        let error = objects(&mut connection, &ObjectFilter::default()).unwrap_err();
        assert_eq!(error.code(), Code::LookupFailed);
        let says = "did not answer in the form of ADBC";
        assert!(error.message().contains(says), "{error}");
    }
}

#[test]
fn an_answer_without_a_batch() {
    let (_folder, log) = log();
    let mut connection = open(&log, "'test.catalog' = 'empty'");
    assert!(names(&mut connection, &ObjectFilter::default()).is_empty());
}

#[test]
fn an_answer_that_breaks_off() {
    let (_folder, log) = log();
    let options = "password = 'QXZQQXXZ'\n'test.catalog' = 'partial'\n'test.say' = 'x {password}'";
    let error = objects(&mut open(&log, options), &ObjectFilter::default()).unwrap_err();
    assert_eq!(error.code(), Code::LookupFailed);
    assert!(error.message().ends_with("x ***"), "{error}");
    assert_eq!(error.driver(), None);
    assert!(!error.may_have_run());
}

#[test]
fn a_table() {
    let (_folder, log) = log();
    let mut connection = open(&log, "");
    let table = table(Some("db"), Some(""), "t");
    let schema = connection
        .table_schema(&table, &Control::default())
        .unwrap();
    assert_eq!(schema.fields().len(), 2);
    let (n, u) = (schema.field(0), schema.field(1));
    assert_eq!((n.name().as_str(), n.data_type()), ("n", &DataType::Int64));
    assert!(!n.is_nullable());
    assert_eq!(u.name(), "u");
    assert!(matches!(u.data_type(), DataType::Union(..)));
    assert_eq!(lines(&log), ["table \"db\" \"\" \"t\""]);
}

#[test]
fn failed_lookups() {
    let everything = ObjectFilter::default();
    let (_folder, log) = log();
    let mut fails = open(&log, "'test.catalog' = 'fail'");
    let mut without = open_with("TestDriverWithoutCatalog", &log, "");
    let mut usual = open(&log, "");
    let control = Control::default();
    let t = table(None, None, "t");
    let unknown = table(None, None, "nothere");
    let (list, describe) = ("list objects", "describe the table");
    for (error, step, status) in [
        (
            objects(&mut fails, &everything).err(),
            list,
            DriverStatus::Internal,
        ),
        (
            objects(&mut without, &everything).err(),
            list,
            DriverStatus::NotImplemented,
        ),
        (
            fails.table_schema(&t, &control).err(),
            describe,
            DriverStatus::Internal,
        ),
        (
            without.table_schema(&t, &control).err(),
            describe,
            DriverStatus::NotImplemented,
        ),
        (
            usual.table_schema(&unknown, &control).err(),
            describe,
            DriverStatus::NotFound,
        ),
    ] {
        let error = error.unwrap();
        assert_eq!(error.code(), Code::LookupFailed);
        assert_eq!(error.driver().unwrap().status, status);
        let start = format!("The driver of connection `c` failed to {step}: ");
        assert!(error.message().starts_with(&start), "{error}");
        assert!(!error.may_have_run());
    }
}
