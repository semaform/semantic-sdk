//! Helpers for the tests that need native libraries.
#![allow(dead_code, reason = "each test file uses only some of them")]

use std::path::{Path, PathBuf};
use std::process::Command;

use semaform_adbc::{
    Connection, ConnectionProfile, Connections, DriverPins, Error, LoadedDriver, SearchPaths,
};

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

/// The library of `examples/test_driver`.
pub fn test_driver() -> PathBuf {
    let this = std::env::current_exe().unwrap();
    // Cargo puts tests somewhere in `deps` or `build` of the profile's folder, and examples in
    // `examples`. No other folder is searched, since someone else might have put a file there.
    let inner = this
        .ancestors()
        .find(|folder| folder.ends_with("deps") || folder.ends_with("build"));
    let library = inner
        .and_then(Path::parent)
        .map(|folder| folder.join("examples").join(library_name("test_driver")))
        .filter(|path| path.is_file());
    let sources = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/test_driver");
    let changed = |path: &Path| path.metadata().unwrap().modified().unwrap();
    let sources = std::fs::read_dir(sources).unwrap();
    let sources = sources.map(|file| file.unwrap().path());
    let sources = sources.filter(|path| path.extension().is_some_and(|end| end == "rs"));
    let newest = sources.map(|path| changed(&path)).max();
    match library {
        Some(library) if Some(changed(&library)) >= newest => library,
        _ => panic!("run `cargo build -p semaform-adbc --example test_driver` first"),
    }
}

/// Loads a driver of the tests with a pin of its own.
pub fn load(profile: &ConnectionProfile) -> Result<LoadedDriver, Error> {
    load_with(None, profile)
}

/// The same with this initializer in the pin.
fn load_with(
    initializer: Option<&str>,
    profile: &ConnectionProfile,
) -> Result<LoadedDriver, Error> {
    let found = profile.find_driver(&SearchPaths::new([])).unwrap();
    let mut pin = found.to_pin();
    pin.entrypoint = initializer.map(str::to_owned);
    let pins = DriverPins::new([pin]).unwrap();
    let pinned = found.check(&pins).unwrap();
    // SAFETY: tests load only fixtures of this crate, which are drivers with the usual
    // initializer, and do not change them meanwhile.
    unsafe { pinned.load() }
}

/// A connection with this driver, `path` if there is one, and options as TOML, one in a line.
/// Those that control the test driver are `plain`, so that nothing is redacted because of them.
pub fn profile(driver: &str, path: Option<&Path>, options: &str) -> ConnectionProfile {
    let path = path.map_or(String::new(), |path| {
        format!("path = '{}'\n", path.display())
    });
    let names = options.lines().filter_map(|line| line.split(" = ").next());
    let plain: Vec<&str> = names.filter(|name| name.starts_with("'test.")).collect();
    let plain = plain.join(", ");
    let text = format!(
        "version = 1\n[connections.c]\ndriver = '{driver}'\n{path}plain = [{plain}]\n\
         [connections.c.options]\n{options}"
    );
    let connections = Connections::from_text("c.toml", &text).unwrap();
    connections.get("c").unwrap().clone()
}

/// Opens the test driver. `log` gets a line for each call for a statement or a lookup.
/// `options` are as in [`profile`].
pub fn open(log: &Path, options: &str) -> Connection {
    opened(None, log, options)
}

/// The same with this initializer of the test driver.
pub fn open_with(initializer: &str, log: &Path, options: &str) -> Connection {
    opened(Some(initializer), log, options)
}

fn opened(initializer: Option<&str>, log: &Path, options: &str) -> Connection {
    let options = format!("'test.log' = '{}'\n{options}", log.display());
    let profile = profile("test", Some(&test_driver()), &options);
    let resolved = profile.resolve(|_| Ok::<_, ()>(None)).unwrap();
    let driver = load_with(initializer, &profile).unwrap();
    driver.open(&resolved).unwrap()
}

/// The lines of a log. It has none if there was no call.
pub fn lines(log: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(log).unwrap_or_default();
    text.lines().map(str::to_owned).collect()
}
