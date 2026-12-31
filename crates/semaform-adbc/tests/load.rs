//! Loading drivers. Every test has a folder of its own, because the crate remembers for the
//! whole process what it loaded from which path.
#![cfg(any(target_os = "linux", target_os = "macos"))]

mod common;

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::Barrier;
use std::thread;

use common::{compile, define, library_name, profile};
use semaform_adbc::{
    Code, DriverPins, DriverStatus, Error, LoadedDriver, PinnedDriver, SearchPaths,
};
use tempfile::TempDir;

struct Folder {
    _temp: TempDir,
    path: PathBuf,
}

impl Folder {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().canonicalize().unwrap();
        Self { _temp: temp, path }
    }

    fn at(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }

    /// How often this was done.
    fn count(&self, mark: &str) -> usize {
        fs::read_to_string(self.at(mark)).map_or(0, |text| text.lines().count())
    }

    /// Builds a library and puts it in place of the one with this name. It is renamed,
    /// because writing into a loaded library would change the running code.
    fn build(&self, name: &str, source: &str, build: u32, flags: &[&str]) -> PathBuf {
        let marks = [
            define("LOAD_MARK", &self.at(&format!("loaded{build}"))),
            define("INIT_MARK", &self.at(&format!("started{build}"))),
            define("OTHER_MARK", &self.at(&format!("other{build}"))),
            format!("-DBUILD={build}"),
        ];
        let mut all: Vec<&str> = marks.iter().map(String::as_str).collect();
        all.extend(flags);
        let new = compile(&self.path, source, "new", &all);
        let path = self.at(name);
        fs::rename(new, &path).unwrap();
        path
    }
}

/// Finds the library and pins it as it is, with this initializer.
fn pinned(path: &Path, entrypoint: Option<&str>) -> PinnedDriver {
    let found = profile("d", Some(path), "")
        .find_driver(&SearchPaths::new([]))
        .unwrap();
    let mut pin = found.to_pin();
    pin.entrypoint = entrypoint.map(str::to_owned);
    found.check(&DriverPins::new([pin]).unwrap()).unwrap()
}

fn load(driver: PinnedDriver) -> Result<LoadedDriver, Error> {
    // SAFETY: the libraries are those of `tests/fixtures`, whose initializers have the right
    // signature, and no test changes a file while it is loaded.
    unsafe { driver.load() }
}

fn code(result: Result<LoadedDriver, Error>) -> Code {
    result.unwrap_err().code()
}

#[test]
fn a_pinned_driver_loads() {
    let folder = Folder::new();
    let inner = folder.at("a b ü");
    fs::create_dir(&inner).unwrap();
    let path = folder.build("a b ü/d.so", "driver.c", 1, &[]);
    let link = folder.at("link.so");
    symlink(&path, &link).unwrap();
    let linked_folder = folder.at("folder");
    symlink(&inner, &linked_folder).unwrap();
    for (i, path) in [path.clone(), link, linked_folder.join("d.so"), path.clone()]
        .iter()
        .enumerate()
    {
        let driver = load(pinned(path, None)).unwrap();
        assert_eq!(
            (driver.driver(), driver.library()),
            ("d", inner.join("d.so").as_path())
        );
        assert_eq!(
            (folder.count("loaded1"), folder.count("started1")),
            (1, i + 1)
        );
    }
}

#[test]
fn the_pin_names_the_initializer() {
    let folder = Folder::new();
    let library = folder.build("d.so", "driver.c", 1, &["-DINIT=duckdb_adbc_init"]);
    let manifest = folder.at("d.toml");
    let text = format!(
        "[Driver]\nentrypoint = 'duckdb_adbc_init'\nshared = '{}'\n",
        library.display()
    );
    fs::write(&manifest, text).unwrap();
    let error = load(pinned(&manifest, None)).unwrap_err();
    assert_eq!(error.code(), Code::MissingInitializer);
    assert!(error.message().contains("`AdbcDriverInit`"), "{error}");
    assert!(
        error.hint().unwrap().contains("`duckdb_adbc_init`"),
        "{error}"
    );
    assert_eq!(folder.count("started1"), 0);
    load(pinned(&manifest, Some("duckdb_adbc_init"))).unwrap();
    assert_eq!(folder.count("started1"), 1);
}

#[test]
fn nothing_else_is_called() {
    let folder = Folder::new();
    let library = folder.build(&library_name("other"), "driver.c", 1, &[]);
    let manifest = folder.at("d.toml");
    let text = format!(
        "[Driver]\nentrypoint = 'other'\nshared = '{}'\n",
        library.display()
    );
    fs::write(&manifest, text).unwrap();
    load(pinned(&manifest, None)).unwrap();
    assert_eq!((folder.count("started1"), folder.count("other1")), (1, 0));

    // The same without the right initializer.
    let folder = Folder::new();
    let name = library_name("other");
    let library = folder.build(&name, "driver.c", 1, &["-DINIT=something"]);
    assert_eq!(code(load(pinned(&library, None))), Code::MissingInitializer);
    assert_eq!((folder.count("started1"), folder.count("other1")), (0, 0));
}

#[test]
fn an_initializer_of_a_dependency_is_refused() {
    let folder = Folder::new();
    // Not renamed, because macOS writes the name of the output into the library.
    let mark = define("INIT_MARK", &folder.at("started"));
    let dependency = compile(
        &folder.path,
        "driver.c",
        &library_name("dependency"),
        &[&mark],
    );
    let flags = [dependency.to_str().unwrap()];
    let library = compile(&folder.path, "depends.c", "d.so", &flags);
    for entrypoint in [None, Some("AdbcDriverInit")] {
        let error = load(pinned(&library, entrypoint)).unwrap_err();
        assert_eq!(error.code(), Code::MissingInitializer);
        assert!(
            error.message().contains(dependency.to_str().unwrap()),
            "{error}"
        );
        assert_eq!(folder.count("started"), 0);
    }
    // What the name of the dependency means now says nothing about the loaded one.
    fs::rename(&dependency, folder.at("moved")).unwrap();
    symlink(&library, &dependency).unwrap();
    assert_eq!(code(load(pinned(&library, None))), Code::MissingInitializer);
    assert_eq!(folder.count("started"), 0);
    // The dependency itself is a driver that starts, so the mark would have been seen.
    fs::copy(folder.at("moved"), folder.at("copy.so")).unwrap();
    load(pinned(&folder.at("copy.so"), None)).unwrap();
    assert_eq!(folder.count("started"), 1);
}

#[test]
fn a_library_that_came_with_another_one() {
    for replaced in [false, true] {
        let folder = Folder::new();
        let name = library_name("dependency");
        let mark = define("INIT_MARK", &folder.at("started1"));
        let dependency = compile(&folder.path, "driver.c", &name, &[&mark]);
        let flags = [dependency.to_str().unwrap()];
        let library = compile(&folder.path, "depends.c", "d.so", &flags);
        assert_eq!(code(load(pinned(&library, None))), Code::MissingInitializer);
        if replaced {
            folder.build(&name, "driver.c", 2, &[]);
        }
        // Only the build that is pinned may start. Whether the system can tell the two
        // apart depends on the system.
        match load(pinned(&dependency, None)) {
            Err(error) => assert_eq!(error.code(), Code::RestartNeeded),
            Ok(_) => assert_eq!((replaced, folder.count("started2")), (true, 1)),
        }
        assert_eq!(folder.count("started1"), 0);
    }
}

#[test]
fn an_older_library_under_nearly_the_same_name() {
    let folder = Folder::new();
    let mark = define("INIT_MARK", &folder.at("started"));
    // Loaded as `./d.so`, which is another name for the loader but an equal `Path`.
    let odd = compile(&folder.path, "driver.c", "./d.so", &[&mark]);
    let odd = odd.to_str().unwrap();
    assert!(odd.ends_with("/./d.so"));
    let first = compile(&folder.path, "depends.c", "first.so", &[odd]);
    assert_eq!(code(load(pinned(&first, None))), Code::MissingInitializer);

    let old = folder.at("old.so");
    fs::rename(folder.at("d.so"), &old).unwrap();
    let second = compile(&folder.path, "depends.c", "d.so", &[old.to_str().unwrap()]);
    let result = code(load(pinned(&second, None)));
    let refused = [Code::MissingInitializer, Code::RestartNeeded];
    assert!(refused.contains(&result), "{result}");
    assert_eq!(folder.count("started"), 0);
}

#[test]
fn a_missing_initializer_in_the_pin_is_not_replaced() {
    let folder = Folder::new();
    let path = folder.build("d.so", "driver.c", 1, &[]);
    let driver = pinned(&path, Some("AdbcDriverTypoInit"));
    assert_eq!(code(load(driver)), Code::MissingInitializer);
    assert_eq!(folder.count("started1"), 0);
}

#[test]
fn a_file_that_is_no_library() {
    let folder = Folder::new();
    let path = folder.at("d.so");
    fs::write(&path, "text").unwrap();
    let error = load(pinned(&path, None)).unwrap_err();
    assert_eq!(error.code(), Code::LoadFailed);
    assert!(error.message().contains(path.to_str().unwrap()), "{error}");
    folder.build("d.so", "driver.c", 1, &[]);
    load(pinned(&path, None)).unwrap();
}

#[test]
fn changed_after_the_check() {
    let folder = Folder::new();
    let path = folder.build("d.so", "driver.c", 1, &[]);
    let driver = pinned(&path, None);
    folder.build("d.so", "driver.c", 2, &[]);
    assert_eq!(code(load(driver)), Code::ChecksumMismatch);
    fs::remove_file(&path).unwrap();
    folder.build("d.so", "driver.c", 1, &[]);
    let driver = pinned(&path, None);
    fs::remove_file(&path).unwrap();
    assert_eq!(code(load(driver)), Code::LoadFailed);
    assert_eq!((folder.count("loaded1"), folder.count("loaded2")), (0, 0));
}

/// After the first build was loaded with this result, another one at its path is refused.
fn changed_after(source: &str, flags: &[&str], expected: Option<Code>) {
    let folder = Folder::new();
    let path = folder.build("d.so", source, 1, flags);
    let first = pinned(&path, None);
    let result = |driver| load(driver).err().map(|error| error.code());
    assert_eq!(result(first.clone()), expected);
    fs::copy(&path, folder.at("kept")).unwrap();

    folder.build("d.so", "driver.c", 2, &[]);
    let error = load(pinned(&path, None)).unwrap_err();
    assert_eq!(error.code(), Code::RestartNeeded);
    assert!(error.hint().unwrap().contains("restart"), "{error}");
    assert_eq!(folder.count("loaded2"), 0);

    fs::rename(folder.at("kept"), &path).unwrap();
    assert_eq!(result(first), expected);
    assert_eq!(folder.count("loaded1"), 1);
}

#[test]
fn changed_after_loading() {
    changed_after("driver.c", &[], None);
}

#[test]
fn changed_after_a_failed_start() {
    changed_after("fails.c", &[], Some(Code::StartFailed));
}

#[test]
fn changed_after_a_missing_initializer() {
    changed_after("driver.c", &["-DINIT=x"], Some(Code::MissingInitializer));
}

#[test]
fn many_threads() {
    let folder = Folder::new();
    let path = folder.build("d.so", "driver.c", 1, &[]);
    let old = pinned(&path, None);
    let barrier = Barrier::new(16);
    let round = |drivers: [&PinnedDriver; 2]| -> Vec<Option<Code>> {
        thread::scope(|scope| {
            let threads: Vec<_> = (0..16)
                .map(|i| {
                    let (barrier, driver) = (&barrier, drivers[i % 2].clone());
                    scope.spawn(move || {
                        barrier.wait();
                        load(driver).err().map(|error| error.code())
                    })
                })
                .collect();
            threads
                .into_iter()
                .map(|thread| thread.join().unwrap())
                .collect()
        })
    };
    assert_eq!(round([&old, &old]), [None; 16]);
    assert_eq!((folder.count("loaded1"), folder.count("started1")), (1, 16));

    // The file does not change during a round, only between two of them.
    fs::copy(&path, folder.at("kept")).unwrap();
    folder.build("d.so", "driver.c", 2, &[]);
    let new = pinned(&path, None);
    fs::rename(&path, folder.at("second")).unwrap();
    fs::rename(folder.at("kept"), &path).unwrap();
    let mismatch = Some(Code::ChecksumMismatch);
    assert_eq!(round([&old, &new]), [None, mismatch].repeat(8));
    fs::rename(folder.at("second"), &path).unwrap();
    let restart = Some(Code::RestartNeeded);
    assert_eq!(round([&old, &new]), [mismatch, restart].repeat(8));
    assert_eq!((folder.count("loaded1"), folder.count("loaded2")), (1, 0));
}

#[test]
fn a_driver_that_refuses_the_version_gets_a_hint() {
    let folder = Folder::new();
    let path = folder.build("old.so", "old.c", 1, &[]);
    let error = load(pinned(&path, None)).unwrap_err();
    assert_eq!(error.code(), Code::StartFailed);
    assert_eq!(error.driver().unwrap().status, DriverStatus::NotImplemented);
    assert!(error.hint().unwrap().contains("ADBC 1.1.0"), "{error}");
    // Any other reason is not known.
    let path = folder.build("fails.so", "fails.c", 2, &[]);
    assert_eq!(load(pinned(&path, None)).unwrap_err().hint(), None);
}

#[test]
fn a_failed_start_has_no_text() {
    let folder = Folder::new();
    let path = folder.build("d.so", "fails.c", 1, &[]);
    let error = load(pinned(&path, None)).unwrap_err();
    assert_eq!(error.code(), Code::StartFailed);
    let driver = error.driver().unwrap();
    assert_eq!(driver.status, DriverStatus::InvalidArguments);
    assert_eq!(driver.vendor_code, Some(7));
    assert_eq!(driver.sqlstate.as_deref(), Some("28000"));
    assert!(
        !format!("{error}{error:?}").contains("SENTINEL"),
        "{error:?}"
    );
}
