//! Helpers for the tests that need native libraries.
#![allow(dead_code, reason = "each test file uses only some of them")]

use std::path::{Path, PathBuf};
use std::process::Command;

use semaform_adbc::{ConnectionProfile, Connections};

/// `libNAME.so` or `libNAME.dylib`.
pub fn library_name(name: &str) -> String {
    format!(
        "{}{name}{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    )
}

/// Compiles a file of `tests/fixtures` to a library in `folder`.
pub fn compile(folder: &Path, source: &str, output: &str, flags: &[&str]) -> PathBuf {
    let output = folder.join(output);
    let source = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(source);
    let result = Command::new("cc")
        .args(["-shared", "-fPIC", "-Wall", "-Werror", "-o"])
        .arg(&output)
        .arg(source)
        .args(flags)
        .output()
        .expect("the tests need a C compiler named `cc`");
    let errors = String::from_utf8_lossy(&result.stderr);
    assert!(result.status.success(), "{errors}");
    output
}

/// A flag that defines a C string.
pub fn define(name: &str, value: &Path) -> String {
    format!("-D{name}=\"{}\"", value.display())
}

/// A connection with this driver, `path` if there is one, and options as TOML.
pub fn profile(driver: &str, path: Option<&Path>, options: &str) -> ConnectionProfile {
    let path = path.map_or(String::new(), |path| {
        format!("path = '{}'\n", path.display())
    });
    let text = format!(
        "version = 1\n[connections.c]\ndriver = '{driver}'\n{path}[connections.c.options]\n{options}"
    );
    let connections = Connections::from_text("c.toml", &text).unwrap();
    connections.get("c").unwrap().clone()
}
