//! Reading connections, through the public interface.

use semaform_adbc::{Code, Connections, Error};

const EXAMPLE: &str = r#"
version = 1

[connections.dev]
driver = "databricks"
plain = ["uri"]

[connections.dev.options]
uri = "databricks://token:${DATABRICKS_TOKEN}@example.cloud.databricks.com:443/sql/1.0/warehouses/1"

[connections.other]
driver = "snowflake"
path = "/opt/adbc/libadbc_driver_snowflake.so"

[connections.other.options]
username = "${SNOWFLAKE_USER}"
password = "${SNOWFLAKE_PASSWORD}"
"#;

fn read(text: &str) -> Result<Connections, Error> {
    Connections::from_text("c.toml", text)
}

fn one(body: &str) -> String {
    format!("version = 1\n[connections.dev]\n{body}")
}

#[test]
fn reads_the_example() {
    let connections = read(EXAMPLE).unwrap();
    assert_eq!(connections.names().collect::<Vec<_>>(), ["dev", "other"]);
    let dev = connections.get("dev").unwrap();
    assert_eq!(
        (dev.name(), dev.driver(), dev.path()),
        ("dev", "databricks", None)
    );
    assert_eq!(dev.options().collect::<Vec<_>>(), ["uri"]);
    assert_eq!(dev.references().collect::<Vec<_>>(), ["DATABRICKS_TOKEN"]);
    let other = connections.get("other").unwrap();
    assert_eq!(
        other.path().unwrap().to_str(),
        Some("/opt/adbc/libadbc_driver_snowflake.so")
    );
    assert_eq!(
        other.references().collect::<Vec<_>>(),
        ["SNOWFLAKE_PASSWORD", "SNOWFLAKE_USER"]
    );
    let error = connections.get("prod").unwrap_err();
    assert_eq!(error.code(), Code::UnknownConnection);
    assert!(error.message().contains("`prod`"));
    assert!(error.message().contains("`dev`, `other`"));
}

#[test]
fn loads_a_file() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("connections.toml");
    std::fs::write(&path, EXAMPLE).unwrap();
    assert_eq!(Connections::load(&path).unwrap().names().count(), 2);
}

#[test]
fn wrong_files_are_refused() {
    let d = "driver = \"d\"\n";
    let options = |text: &str| one(&format!("{d}[connections.dev.options]\n{text}"));
    for (text, line, word) in [
        ("[connections]\n".to_owned(), 1, "`version`"),
        ("version = 2\n[connections]\n".to_owned(), 1, "version"),
        ("version = \"1\"\n[connections]\n".to_owned(), 1, "version"),
        ("version = 1\n".to_owned(), 1, "`connections`"),
        ("version = 1\nconnections = 1\n".to_owned(), 2, "table"),
        ("version = 1\n[connections]\nx = 1\n".to_owned(), 3, "table"),
        (
            "version = 1\nother = 1\n[connections]\n".to_owned(),
            2,
            "`other`",
        ),
        (
            one("driver = \"d\"\npassword = \"SENTINEL\"\n"),
            4,
            "`password`",
        ),
        (
            one("entrypoint = \"x\"\ndriver = \"d\"\n"),
            3,
            "`entrypoint`",
        ),
        (one(""), 2, "`driver`"),
        (one("driver = \"\"\n"), 3, "empty"),
        (one("driver = 5\n"), 3, "string"),
        (one("driver = \"${SENTINEL}\"\n"), 3, "`driver`"),
        (one("driver = \"a/b\"\n"), 3, "`path`"),
        (one("driver = \"a\\\\b\"\n"), 3, "`path`"),
        (one("driver = \"a.so\"\n"), 3, "`path`"),
        (one("driver = \"a\\u0000b\"\n"), 3, "NUL"),
        (one(&format!("{d}path = \"lib/x.so\"\n")), 4, "absolute"),
        (
            one(&format!("{d}path = \"/a/${{SENTINEL}}\"\n")),
            4,
            "`path`",
        ),
        (one(&format!("{d}path = \"/a\\u0000\"\n")), 4, "NUL"),
        (one(&format!("{d}plain = [\"uri\"]\n")), 4, "`uri`"),
        (one(&format!("{d}plain = \"uri\"\n")), 4, "array"),
        (one(&format!("{d}plain = [1]\n")), 4, "string"),
        (options("a = 1.5\n"), 5, "`a`"),
        (options("a = 1979-05-27\n"), 5, "`a`"),
        (options("a = [\"SENTINEL\"]\n"), 5, "`a`"),
        (options("a.b = \"SENTINEL\"\n"), 5, "`a`"),
        (options("a = 99999999999999999999\n"), 5, "`a`"),
        (options("\"a\\u0000\" = \"x\"\n"), 5, "NUL"),
        (options("a = \"SENTINEL\\u0000\"\n"), 5, "NUL"),
    ] {
        let error = read(&text).unwrap_err();
        assert_eq!(error.code(), Code::InvalidConnections, "{text}\n{error}");
        assert_eq!(error.location().unwrap().line, line, "{text}\n{error}");
        assert!(error.to_string().contains(word), "{text}\n{error}");
        assert!(!format!("{error}{error:?}").contains("SENT"), "{error}");
    }
}

#[test]
fn a_driver_with_a_path_can_have_any_name() {
    let text = one("driver = \"my.driver/2\"\npath = \"/a/b.so\"\n");
    assert_eq!(
        read(&text).unwrap().get("dev").unwrap().driver(),
        "my.driver/2"
    );
}

#[test]
fn nothing_is_looked_up_on_loading_and_then_each_name_once() {
    let text =
        one("driver = \"d\"\n[connections.dev.options]\na = \"${A}${A}${B}\"\nb = \"${A}\"\n");
    let connections = read(&text).unwrap();
    let mut seen = Vec::new();
    let profile = connections.get("dev").unwrap();
    let resolved = profile.resolve(|name| {
        seen.push(name.to_owned());
        Ok::<_, ()>(Some("x".to_owned()))
    });
    resolved.unwrap();
    assert_eq!(seen, ["A", "B"]);
}

#[test]
fn all_missing_names_are_reported() {
    let text =
        one("driver = \"d\"\n[connections.dev.options]\na = \"${A}${B}${A}\"\nb = \"${A}${C}\"\n");
    let connections = read(&text).unwrap();
    let lookup = |name: &str| Ok::<_, ()>((name == "C").then(|| "SENTINEL".to_owned()));
    let error = connections.get("dev").unwrap().resolve(lookup).unwrap_err();
    assert_eq!(error.code(), Code::MissingValue);
    assert_eq!(
        error.message(),
        "Connection `dev` refers to names that have no value: \
         `A`, `B` in option `a`; `A` in option `b`"
    );
}

#[test]
fn unusable_values() {
    let text = one("driver = \"d\"\n[connections.dev.options]\na = \"${FAILS}${NUL}${FINE}\"\n");
    let connections = read(&text).unwrap();
    let error = connections
        .get("dev")
        .unwrap()
        .resolve(|name| match name {
            "FAILS" => Err("SENTINEL"),
            "NUL" => Ok(Some("SENTINEL\0".to_owned())),
            _ => Ok(Some("SENTINEL".to_owned())),
        })
        .unwrap_err();
    assert_eq!(error.code(), Code::UnusableValue);
    let text = format!("{error}{error:?}");
    assert!(text.contains("`FAILS`") && text.contains("`NUL`"), "{text}");
    assert!(!text.contains("SENT") && !text.contains("FINE"), "{text}");
}

#[test]
fn debug_shows_no_values() {
    let text = one(
        "driver = \"d\"\nplain = [\"shown\"]\n[connections.dev.options]\n\
         shown = \"PLAIN-${A}\"\nhidden = \"WRITTEN-${B}\"\n",
    );
    let connections = read(&text).unwrap();
    let profile = connections.get("dev").unwrap();
    for debug in [format!("{connections:?}"), format!("{profile:?}")] {
        assert!(debug.contains("PLAIN-${A}"), "{debug}");
        assert!(
            debug.contains("hidden") && debug.contains("${B}"),
            "{debug}"
        );
        assert!(!debug.contains("WRITTEN"), "{debug}");
    }
    let resolved = profile
        .resolve(|_| Ok::<_, ()>(Some("LOOKED-UP".to_owned())))
        .unwrap();
    let debug = format!("{resolved:?}");
    assert!(
        debug.contains("shown") && debug.contains("hidden"),
        "{debug}"
    );
    for word in ["PLAIN", "WRITTEN", "LOOKED"] {
        assert!(!debug.contains(word), "{debug}");
    }
}

/// Runs only in the child process that the next test starts.
#[test]
#[ignore = "started by environment_variables"]
fn child_reads_its_environment() {
    use semaform_adbc::environment;
    assert_eq!(environment("SEMAFORM_SET").unwrap().as_deref(), Some("x"));
    assert_eq!(environment("SEMAFORM_EMPTY").unwrap().as_deref(), Some(""));
    assert_eq!(environment("SEMAFORM_UNSET").unwrap(), None);
    if cfg!(target_os = "linux") {
        environment("SEMAFORM_BYTES").unwrap_err();
    }
}

#[test]
fn environment_variables() {
    let mut child = std::process::Command::new(std::env::current_exe().unwrap());
    child
        .args(["--exact", "child_reads_its_environment", "--ignored"])
        .env("SEMAFORM_SET", "x")
        .env("SEMAFORM_EMPTY", "")
        .env_remove("SEMAFORM_UNSET");
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::ffi::OsStrExt;
        child.env("SEMAFORM_BYTES", std::ffi::OsStr::from_bytes(&[0xff]));
    }
    let output = child.output().unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && text.contains("1 passed"),
        "{text}"
    );
}

#[test]
fn a_resolved_connection_has_its_names() {
    let text = "version = 1\n[connections.dev]\ndriver = 'd'\n\
                [connections.dev.options]\npassword = '${P}'\n";
    let connections = Connections::from_text("c.toml", text).unwrap();
    let profile = connections.get("dev").unwrap();
    let lookup = |_: &str| Ok::<_, ()>(Some("SENTINEL".to_owned()));
    let resolved = profile.resolve(lookup).unwrap();
    assert_eq!((resolved.name(), resolved.driver()), ("dev", "d"));
    assert_eq!((profile.name(), profile.driver()), ("dev", "d"));
}
