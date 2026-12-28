//! No error and no `Debug` shows a part of a secret, whatever goes wrong.
#![cfg(any(target_os = "linux", target_os = "macos"))]

mod common;

use std::fmt::Debug;
use std::fs;

use common::{compile, load, profile, test_driver};
use proptest::prelude::*;
use semaform_adbc::{
    Cancel, Code, Connection, Connections, Control, DriverPins, Error, ObjectFilter, SearchPaths,
    TableName,
};

// None of our own texts has four of `Q`, `X` and `Z` in a row.
const WRITTEN: &str = "QXZQQXXZ";
const LOOKED_UP: &str = "ZZXQZXQX";

fn check(shown: &dyn Debug, secrets: &[&str]) {
    let text = format!("{shown:?}").to_uppercase();
    for secret in secrets {
        let secret: Vec<char> = secret.chars().collect();
        for run in secret.windows(4) {
            let run: String = run.iter().collect();
            assert!(!text.contains(&run), "{run} in {text}");
        }
    }
}

fn check_error(error: &Error, code: Code, secrets: &[&str]) {
    assert_eq!(error.code(), code, "{error}");
    check(error, secrets);
    check(&error.to_string(), secrets);
    assert!(std::error::Error::source(error).is_none());
}

/// Options with secrets, for a driver that repeats them in every way that it knows.
fn options(fail: &str) -> String {
    format!(
        "password = '{WRITTEN}'\nuri = 'x://u:${{SECRET}}@h/{WRITTEN}'\n{fail}\n\
         'test.say' = 'a {{password}} b {{uri}} c {{uri|percent}} d {{uri|quoted}}'\n"
    )
}

#[test]
fn every_failure() {
    let secrets = [WRITTEN, LOOKED_UP];
    let folder = tempfile::tempdir().unwrap();
    let at = |name: &str| folder.path().join(name);
    let found = |name| {
        let profile = profile("d", Some(&at(name)), &options(""));
        profile.find_driver(&SearchPaths::new([]))
    };
    let pins = |text: &str| DriverPins::from_text("p.toml", text);
    let connections = |text: &str| Connections::from_text("c.toml", text);
    let table = "version = 1\n[connections.c]\ndriver = 'd'\n[connections.c.options]\n";

    let unclosed = format!("{table}password = '{WRITTEN}\n");
    check_error(&connections(&unclosed).unwrap_err(), Code::Syntax, &secrets);
    for wrong in [
        format!("password = ['{WRITTEN}']"),
        format!("password = '${{{WRITTEN}-}}'"),
        format!("password = '{WRITTEN}${{'"),
        format!("password.a = '{WRITTEN}'"),
    ] {
        let error = connections(&format!("{table}{wrong}\n")).unwrap_err();
        check_error(&error, Code::InvalidConnections, &secrets);
    }
    let misplaced = format!("version = 1\npassword = '{WRITTEN}'\n[connections]\n");
    check_error(
        &connections(&misplaced).unwrap_err(),
        Code::InvalidConnections,
        &secrets,
    );
    check_error(
        &pins(&misplaced.replace('1', "2")).unwrap_err(),
        Code::InvalidPins,
        &secrets,
    );
    let good = connections(&format!("{table}{}", options(""))).unwrap();
    check(&good, &secrets);
    check_error(
        &good.get("x").unwrap_err(),
        Code::UnknownConnection,
        &secrets,
    );

    let good = good.get("c").unwrap();
    check(good, &secrets);
    let missing = good.resolve(|_| Ok::<_, ()>(None)).unwrap_err();
    check_error(&missing, Code::MissingValue, &secrets);
    let failed = good.resolve(|_| Err(LOOKED_UP)).unwrap_err();
    check_error(&failed, Code::UnusableValue, &secrets);
    let large = good
        .resolve(|_| Ok::<_, ()>(Some(LOOKED_UP.repeat(1 << 16))))
        .unwrap_err();
    check_error(&large, Code::TooLarge, &secrets);
    check(
        &good
            .resolve(|_| Ok::<_, ()>(Some(LOOKED_UP.to_owned())))
            .unwrap(),
        &secrets,
    );

    check_error(
        &found("missing").unwrap_err(),
        Code::DriverNotFound,
        &secrets,
    );
    fs::write(at("bad.toml"), format!("x = {WRITTEN}")).unwrap();
    check_error(
        &found("bad.toml").unwrap_err(),
        Code::InvalidManifest,
        &secrets,
    );
    fs::write(at("text"), WRITTEN).unwrap();
    let text = found("text").unwrap();
    let none = pins("version = 1\n").unwrap();
    check_error(
        &text.clone().check(&none).unwrap_err(),
        Code::MissingPin,
        &secrets,
    );
    let mut pin = text.to_pin();
    pin.checksum = "a".repeat(64);
    let other = DriverPins::new([pin]).unwrap();
    check_error(
        &text.check(&other).unwrap_err(),
        Code::ChecksumMismatch,
        &secrets,
    );
    let loading = |name| load(&profile("d", Some(&at(name)), &options(""))).unwrap_err();
    check_error(&loading("text"), Code::LoadFailed, &secrets);
    let mark = common::define("LOAD_MARK", &at("mark"));
    compile(folder.path(), "driver.c", "no", &["-DINIT=x"]);
    check_error(&loading("no"), Code::MissingInitializer, &secrets);
    compile(folder.path(), "fails.c", "fails", &[&mark, "-DBUILD=1"]);
    check_error(&loading("fails"), Code::StartFailed, &secrets);

    let library = test_driver();
    for (fail, code) in [
        ("'test.zz' = 1", Code::DatabaseFailed),
        ("'test.fail' = 'init'", Code::DatabaseFailed),
        ("'test.fail' = 'open'", Code::ConnectionFailed),
        (
            "'test.fail' = 'open'\n'test.details' = true",
            Code::ConnectionFailed,
        ),
    ] {
        // `test.zz` fails before `uri` is set, so the message has its placeholder.
        let profile = profile("d", Some(&library), &options(fail));
        let resolved = profile
            .resolve(|_| Ok::<_, ()>(Some(LOOKED_UP.to_owned())))
            .unwrap();
        let driver = load(&profile).unwrap();
        check(&driver, &secrets);
        let error = driver.open(&resolved).unwrap_err();
        check_error(&error, code, &secrets);
        assert!(error.message().contains("***"), "{error}");
    }
    let fine = profile("d", Some(&library), &options(""));
    let resolved = fine
        .resolve(|_| Ok::<_, ()>(Some(LOOKED_UP.to_owned())))
        .unwrap();
    check(&load(&fine).unwrap().open(&resolved).unwrap(), &secrets);
    let other = load(&profile("other", Some(&library), "")).unwrap();
    check_error(
        &other.open(&resolved).unwrap_err(),
        Code::OtherDriver,
        &secrets,
    );
}

/// A connection to the test driver with these options and the two secrets.
fn connect(control: &str) -> Connection {
    let profile = profile("d", Some(&test_driver()), &options(control));
    let lookup = |_: &str| Ok::<_, ()>(Some(LOOKED_UP.to_owned()));
    let resolved = profile.resolve(lookup).unwrap();
    load(&profile).unwrap().open(&resolved).unwrap()
}

#[test]
fn every_failure_of_a_statement_or_a_lookup() {
    const SAYS: &str = "a {password} b {uri} c {uri|percent} d {uri|quoted}";
    let secrets = [WRITTEN, LOOKED_UP];
    let check = |error: Error, code| {
        check_error(&error, code, &secrets);
        assert!(error.message().contains("***"), "{error}");
    };
    let control = Control::default();
    let error = connect("'test.statement' = '0 fail'").execute("x", &control);
    check(error.unwrap_err(), Code::StatementFailed);

    let mut connection = connect("");
    for step in ["accept", "run"] {
        let sql = format!("fail {step} {SAYS}");
        let error = connection.execute(&sql, &control).unwrap_err();
        check(error, Code::StatementFailed);
        let error = connection.query(&sql, &control).err().unwrap();
        check(error, Code::StatementFailed);
    }
    let sql = format!("result batches;fail batch 1 {SAYS}");
    let rows = connection.query(&sql, &control).unwrap();
    let error = rows.collect::<Result<Vec<_>, _>>().unwrap_err();
    check(error, Code::StatementFailed);
    let sql = format!("result named {SAYS}");
    let error = connection.query(&sql, &control).err().unwrap();
    check(error, Code::UnsupportedType);

    let table = TableName {
        name: "t".to_owned(),
        ..TableName::default()
    };
    for (form, describes) in [("fail", true), ("partial", false)] {
        let mut connection = connect(&format!("'test.catalog' = '{form}'"));
        let error = connection.objects(&ObjectFilter::default(), &control);
        check(error.unwrap_err(), Code::LookupFailed);
        if describes {
            let error = connection.table_schema(&table, &control).unwrap_err();
            check(error, Code::LookupFailed);
        }
    }
}

#[test]
fn debug_of_a_result() {
    let secrets = [WRITTEN, LOOKED_UP];
    let control = Control {
        cancel: Some(Cancel::new()),
        ..Control::default()
    };
    let mut connection = connect("");
    let sql = "result plain {password} {uri}";
    let rows = connection.query(sql, &control).unwrap();
    assert!(rows.schema().field(0).name().contains(WRITTEN));
    check(&rows, &secrets);
    drop(rows);
    check(&connection, &secrets);
    check(&control, &secrets);
}

#[test]
fn random_secrets() {
    let driver = load(&profile("d", Some(&test_driver()), "")).unwrap();
    proptest!(|(written in "[QXZ]{1,12}", looked_up in "[QXZ/% ]{1,12}")| {
        let text = format!(
            "password = '{written}'\nuri = 'x://${{SECRET}}'\n'test.fail' = 'open'\n\
             'test.say' = 'a {{password}} b {{uri}} c {{uri|percent}} {{uri|quoted}}'\n"
        );
        let profile = profile("d", Some(&test_driver()), &text);
        let lookup = |_: &str| Ok::<_, ()>(Some(looked_up.clone()));
        let resolved = profile.resolve(lookup).unwrap();
        let error = driver.open(&resolved).unwrap_err();
        check_error(&error, Code::ConnectionFailed, &[&written, &looked_up]);
    });
}
