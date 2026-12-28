//! Opening connections with the driver in `examples/test_driver.rs`.
#![cfg(any(target_os = "linux", target_os = "macos"))]

mod common;

use std::fs;
use std::path::Path;
use std::process::Command;

use adbc_core::options::{AdbcVersion, OptionDatabase, OptionValue};
use adbc_core::{Database as _, Driver as _};
use adbc_driver_manager::ManagedDriver;
use common::{load, profile, test_driver};
use semaform_adbc::{Code, Connection, ConnectionProfile, Connections, DriverStatus, Error};

const CONTROL: [&str; 8] = [
    "test.closed",
    "test.details",
    "test.fail",
    "test.say",
    "test.seen",
    "test.sqlstate",
    "test.zz",
    "shown",
];

/// A profile with the test driver. The options that control it are `plain`, so that nothing
/// is redacted because of them.
fn connection(options: &[(&str, &str)]) -> ConnectionProfile {
    let quote = |text: &str| {
        let mut quoted = "\"".to_owned();
        for c in text.chars() {
            match c {
                '"' | '\\' => quoted.extend(['\\', c]),
                c if c.is_control() => quoted += &format!("\\u{:04X}", u32::from(c)),
                c => quoted.push(c),
            }
        }
        quoted + "\""
    };
    let plain = options
        .iter()
        .map(|(name, _)| *name)
        .filter(|name| CONTROL.contains(name));
    let plain: Vec<String> = plain.map(quote).collect();
    let mut text = format!(
        "version = 1\n[connections.dev]\ndriver = \"test\"\npath = {}\nplain = [{}]\n\
         [connections.dev.options]\n",
        quote(test_driver().to_str().unwrap()),
        plain.join(", ")
    );
    for (name, value) in options {
        text += &format!("{} = {}\n", quote(name), quote(value));
    }
    let connections = Connections::from_text("c.toml", &text).unwrap();
    connections.get("dev").unwrap().clone()
}

/// Opens it with `${SECRET}` standing for this.
fn open(options: &[(&str, &str)], secret: &str) -> Result<Connection, Error> {
    let profile = connection(options);
    let lookup = |_: &str| Ok::<_, ()>(Some(secret.to_owned()));
    load(&profile)
        .unwrap()
        .open(&profile.resolve(lookup).unwrap())
}

#[test]
fn opens_and_closes() {
    let folder = tempfile::tempdir().unwrap();
    let seen = folder.path().join("seen");
    let seen_text = seen.to_str().unwrap();
    let options = [
        ("password", "a${SECRET}"),
        ("test.seen", seen_text),
        ("uri", "x://ü"),
    ];
    let connection = open(&options, "=1").unwrap();
    assert_eq!((connection.name(), connection.driver()), ("dev", "test"));
    assert_eq!(
        format!("{connection:?}"),
        "Connection { name: \"dev\", driver: \"test\", .. }"
    );
    let expected = format!("password=a=1\ntest.seen={seen_text}\nuri=x://ü\n");
    assert_eq!(fs::read_to_string(&seen).unwrap(), expected);
}

fn check_failure(error: &Error, code: Code) {
    assert_eq!(error.code(), code, "{error}");
    let driver = error.driver().unwrap();
    assert_eq!(driver.status, DriverStatus::Unauthenticated);
    assert_eq!(driver.vendor_code, Some(7));
    assert_eq!(driver.sqlstate.as_deref(), Some("28000"));
    assert!(error.message().contains("`dev`"), "{error}");
    let text = error.message().to_lowercase();
    assert!(
        !text.contains("credential") && !text.contains("password"),
        "{error}"
    );
}

#[test]
fn the_code_says_which_call_failed() {
    for (option, code) in [
        (("test.zz", "1"), Code::DatabaseFailed),
        (("test.fail", "init"), Code::DatabaseFailed),
        (("test.fail", "open"), Code::ConnectionFailed),
    ] {
        let error = open(&[option, ("test.say", "said this")], "").unwrap_err();
        check_failure(&error, code);
        assert!(error.message().ends_with(": said this"), "{error}");
    }
    for sqlstate in ["ab\"c1", "28", ""] {
        let options = [("test.fail", "open"), ("test.sqlstate", sqlstate)];
        let error = open(&options, "").unwrap_err();
        assert_eq!(error.driver().unwrap().sqlstate, None);
    }
}

/// Runs only in the child process that the next test starts.
#[test]
#[ignore = "started by a_failure_before_any_option"]
fn child_fails_before_any_option() {
    check_failure(&open(&[], "").unwrap_err(), Code::DatabaseFailed);
}

#[test]
fn a_failure_before_any_option() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "child_fails_before_any_option", "--ignored"])
        .env("TEST_DRIVER_FAIL_NEW", "1")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && text.contains("1 passed"),
        "{text}"
    );
}

#[test]
fn another_profile_is_refused() {
    let folder = tempfile::tempdir().unwrap();
    let seen = folder.path().join("seen");
    let options = format!("'test.seen' = '{}'\n", seen.display());
    let library = test_driver();
    let resolved = |driver: &str, path: Option<&Path>| {
        let profile = profile(driver, path, &options);
        profile.resolve(|_| Ok::<_, ()>(None)).unwrap()
    };
    let copy = folder.path().join("copy");
    fs::copy(&library, &copy).unwrap();
    let loaded = load(&profile("test", Some(&library), "")).unwrap();
    let text = library.to_str().unwrap();
    let (parent, name) = text.rsplit_once('/').unwrap();
    // They are equal as `Path`, but not as written.
    let odd = [
        format!("{parent}/./{name}"),
        format!("{parent}//{name}"),
        format!("{text}/"),
    ];
    let odd = odd.each_ref().map(|path| ("test", Some(Path::new(path))));
    for (driver, path) in odd.into_iter().chain([
        ("other", Some(library.as_path())),
        ("test", Some(copy.as_path())),
        ("test", None),
        ("other", None),
    ]) {
        let error = loaded.open(&resolved(driver, path)).unwrap_err();
        assert_eq!(error.code(), Code::OtherDriver);
        assert!(!seen.exists());
    }
    let first = loaded.open(&resolved("test", Some(&library))).unwrap();
    let second = loaded.open(&resolved("test", Some(&library))).unwrap();
    assert!(seen.exists());
    drop((first, second));
}

#[test]
fn a_driver_found_by_name_is_for_that_name_only() {
    let folder = tempfile::tempdir().unwrap();
    let library = folder.path().join(common::library_name("test"));
    fs::copy(test_driver(), &library).unwrap();
    let paths = semaform_adbc::SearchPaths::new([folder.path().to_owned()]);
    let named = profile("test", None, "");
    let found = named.find_driver(&paths).unwrap();
    let pins = semaform_adbc::DriverPins::new([found.to_pin()]).unwrap();
    // SAFETY: this is a copy of the test driver, and nothing changes it.
    let loaded = unsafe { found.check(&pins).unwrap().load() }.unwrap();
    let resolve = |profile: &ConnectionProfile| profile.resolve(|_| Ok::<_, ()>(None)).unwrap();
    loaded.open(&resolve(&named)).unwrap();
    for (driver, path) in [("other", None), ("test", Some(library.as_path()))] {
        let error = loaded
            .open(&resolve(&profile(driver, path, "")))
            .unwrap_err();
        assert_eq!(error.code(), Code::OtherDriver);
    }
}

fn said(say: &str, secret: &str) -> Error {
    let options = [
        ("password", "${SECRET}"),
        ("test.fail", "open"),
        ("test.say", say),
    ];
    open(&options, secret).unwrap_err()
}

#[test]
fn messages_are_redacted() {
    for (say, shown) in [
        ("no {password}!", "no ***!"),
        ("no {password|percent}!", "no ***!"),
        ("no {password|quoted}!", "no \"***\"!"),
    ] {
        let error = said(say, "S/nt\\n\"l ü");
        assert_eq!(error.code(), Code::ConnectionFailed);
        let expected = format!("The driver of connection `dev` failed to connect: {shown}");
        assert_eq!(error.message(), expected);
    }

    let error = said("no {password}!", "abc");
    check_withheld(&error);
    assert!(error.hint().unwrap().contains("`plain`"), "{error}");

    let long = "x".repeat(65_537);
    let error = said(&long, "secret");
    check_withheld(&error);
    assert!(error.message().contains("64 KiB") && error.message().len() < 1000);
}

fn check_withheld(error: &Error) {
    assert_eq!(error.code(), Code::ConnectionFailed);
    assert_eq!(error.driver().unwrap().vendor_code, Some(7));
    assert!(error.message().contains("withheld"), "{error}");
    assert!(!format!("{error}{error:?}").contains("abc"), "{error:?}");
}

#[test]
fn control_characters_are_escaped() {
    let error = said("red \u{1b}[31m\nnext", "secret");
    assert!(
        error.message().ends_with("red \\u{1b}[31m\nnext"),
        "{error}"
    );
    // The limit is for what is shown, too.
    check_withheld(&said(&"\u{1b}".repeat(12_000), "secret"));
}

#[test]
fn the_template_hides_nothing() {
    let options = [
        ("shown", "visible-text"),
        ("test.fail", "open"),
        ("test.say", "{shown}"),
    ];
    let error = open(&options, "").unwrap_err();
    assert!(error.message().ends_with(": visible-text"), "{error}");
}

#[test]
fn adbc_delivers_details() {
    const SECRET: &str = "SENTINEL";
    let options = [
        ("password", "${SECRET}"),
        ("test.details", "true"),
        ("test.fail", "open"),
    ];
    // ADBC itself delivers the detail. It gets a copy, because `load` refuses a library that
    // something else has loaded.
    let folder = tempfile::tempdir().unwrap();
    let copy = folder.path().join("copy");
    fs::copy(test_driver(), &copy).unwrap();
    let mut driver =
        ManagedDriver::load_dynamic_from_filename(copy, Some(b"AdbcDriverInit"), AdbcVersion::V110)
            .unwrap();
    let raw = options.map(|(name, value)| {
        let value = value.replace("${SECRET}", SECRET);
        (
            OptionDatabase::Other(name.to_owned()),
            OptionValue::String(value),
        )
    });
    let error = driver.new_database_with_opts(raw).unwrap();
    let error = error.new_connection().err().unwrap();
    let details = error.details.unwrap();
    let detail = String::from_utf8(details[0].1.clone()).unwrap();
    assert!(
        detail.contains("ONLY-IN-DETAIL") && detail.contains(SECRET),
        "{detail}"
    );
    assert_eq!(error.vendor_code, i32::MIN);
}

#[test]
fn names_of_references_are_no_secrets() {
    let say = "Incorrect username or password for the Snowflake user {username}.";
    let options = [
        ("password", "x-${SNOWFLAKE_PASSWORD}-literal"),
        ("test.fail", "open"),
        ("test.say", say),
        ("username", "${SNOWFLAKE_USER}"),
    ];
    let error = open(&options, "SENTINEL").unwrap_err();
    let expected = "Incorrect username or password for the Snowflake user ***.";
    assert!(error.message().ends_with(expected), "{error}");

    // What is written around a reference still is one.
    let options = [
        ("password", "x-${SNOWFLAKE_PASSWORD}-literal"),
        ("test.fail", "open"),
        ("test.say", "got -literal and {password}."),
    ];
    let error = open(&options, "SENTINEL").unwrap_err();
    assert!(error.message().ends_with("got *** and ***."), "{error}");
}

#[test]
fn details_are_dropped_by_open() {
    let options = [
        ("password", "${SECRET}"),
        ("test.details", "true"),
        ("test.fail", "open"),
    ];
    let error = open(&options, "SENTINEL").unwrap_err();
    assert_eq!(error.driver().unwrap().vendor_code, None);
    let text = format!("{error}{error:?}");
    assert!(
        !text.contains("ONLY-IN") && !text.contains("SENT"),
        "{text}"
    );
}

#[test]
fn a_connection_outlives_its_driver() {
    let folder = tempfile::tempdir().unwrap();
    let closed = folder.path().join("closed");
    let profile = connection(&[("test.closed", closed.to_str().unwrap())]);
    let resolved = profile.resolve(|_| Ok::<_, ()>(None)).unwrap();
    let driver = load(&profile).unwrap();
    let connection = driver.open(&resolved).unwrap();
    drop((driver, resolved, profile));
    assert!(!closed.exists());
    drop(connection);
    let closed = fs::read_to_string(&closed).unwrap();
    assert_eq!(closed, "connection\ndatabase\n");
}
