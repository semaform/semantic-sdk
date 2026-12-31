//! Finding drivers.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use adbc_driver_manager::search::DriverLibrary;
use common::{compile, define, library_name, profile};
use semaform_adbc::{Code, Error, FoundDriver, SearchPaths, platform};
use tempfile::TempDir;

/// Two folders for drivers, whose paths have no links in them.
struct Folders {
    _root: TempDir,
    a: PathBuf,
    b: PathBuf,
}

fn folders() -> Folders {
    let root = tempfile::tempdir().unwrap();
    let real = root.path().canonicalize().unwrap();
    let (a, b) = (real.join("a"), real.join("b"));
    fs::create_dir(&a).unwrap();
    fs::create_dir(&b).unwrap();
    Folders { _root: root, a, b }
}

impl Folders {
    fn find(&self, name: &str) -> Result<FoundDriver, Error> {
        profile(name, None, "").find_driver(&SearchPaths::new([self.a.clone(), self.b.clone()]))
    }
}

fn at(path: &Path) -> Result<FoundDriver, Error> {
    profile("d", Some(path), "").find_driver(&SearchPaths::new([]))
}

fn file(folder: &Path, name: &str) -> PathBuf {
    let path = folder.join(name);
    fs::write(&path, name).unwrap();
    path
}

fn manifest(folder: &Path, name: &str, body: &str) -> PathBuf {
    let path = folder.join(format!("{name}.toml"));
    fs::write(&path, body).unwrap();
    path
}

fn shared(library: &Path) -> String {
    format!(
        "manifest_version = 1\nversion = '1.2.3'\nname = 'Driver'\nlicense = 'Apache-2.0'\n\
         publisher = 'P'\n[Driver]\nentrypoint = 'XInit'\n[Driver.shared]\n{} = '{}'\n",
        platform(),
        library.display()
    )
}

#[test]
fn folders_in_order() {
    let folders = folders();
    let name = library_name("d");
    let second = file(&folders.b, &name);
    assert_eq!(folders.find("d").unwrap().library(), second);
    let first = file(&folders.a, &name);
    let found = folders.find("d").unwrap();
    assert_eq!((found.library(), found.driver()), (first.as_path(), "d"));
    assert!(found.manifest().is_none());
}

#[test]
fn a_manifest_comes_before_a_library() {
    let folders = folders();
    file(&folders.a, &library_name("d"));
    let library = file(&folders.b, "other.so");
    let path = manifest(&folders.a, "d", &shared(&library));
    let found = folders.find("d").unwrap();
    assert_eq!(found.library(), library);
    let manifest = found.manifest().unwrap();
    assert_eq!(manifest.path, path);
    assert_eq!(manifest.version.as_deref(), Some("1.2.3"));
    assert_eq!(manifest.name.as_deref(), Some("Driver"));
    assert_eq!(manifest.license.as_deref(), Some("Apache-2.0"));
    assert_eq!(manifest.publisher.as_deref(), Some("P"));
    assert_eq!(manifest.entrypoint.as_deref(), Some("XInit"));
    // The same manifest by its path.
    assert_eq!(at(&path).unwrap().library(), library);
}

#[test]
fn a_missing_folder_is_skipped() {
    let folders = folders();
    let library = file(&folders.b, &library_name("d"));
    fs::remove_dir(&folders.a).unwrap();
    assert_eq!(folders.find("d").unwrap().library(), library);
}

#[test]
fn finding_runs_nothing() {
    let folders = folders();
    let mark = folders.b.join("mark");
    let flag = define("MARK", &mark);
    let library = compile(&folders.a, "mark.c", &library_name("d"), &[&flag]);
    folders.find("d").unwrap();
    assert!(!mark.exists());
    // The fixture does what this test relies on.
    DriverLibrary::load_library(&library).unwrap();
    assert!(mark.exists());
}

#[cfg(unix)]
#[test]
fn links_are_followed() {
    use std::os::unix::fs::symlink;
    let folders = folders();
    let library = file(&folders.a, "real.so");
    let link = folders.b.join("link.so");
    symlink(&library, &link).unwrap();
    let folder = folders.b.join("folder");
    symlink(&folders.a, &folder).unwrap();
    for path in [link, folder.join("real.so")] {
        let found = at(&path).unwrap();
        assert_eq!(found.library(), library);
        let (program, flag) = match cfg!(target_os = "macos") {
            true => ("shasum", "-a256"),
            false => ("sha256sum", "-b"),
        };
        let output = Command::new(program)
            .arg(flag)
            .arg(&library)
            .output()
            .unwrap();
        let output = String::from_utf8(output.stdout).unwrap();
        assert_eq!(output.split_whitespace().next(), Some(found.checksum()));
    }
}

/// A link to itself cannot be read by anyone, also not by root.
#[cfg(unix)]
#[test]
fn a_path_that_cannot_be_read_is_not_missing() {
    let folders = folders();
    let path = folders.a.join("loop.so");
    std::os::unix::fs::symlink(&path, &path).unwrap();
    let error = at(&path).unwrap_err();
    assert_eq!(error.code(), Code::DriverNotFound);
    assert!(error.message().contains("cannot be read ("), "{error}");
}

#[test]
fn not_found() {
    let folders = folders();
    for name in ["d", "c"] {
        let error = folders.find(name).unwrap_err();
        assert_eq!(error.code(), Code::DriverNotFound);
        for folder in [&folders.a, &folders.b] {
            assert!(
                error.message().contains(folder.to_str().unwrap()),
                "{error}"
            );
        }
    }
    let pipe = folders.a.join("pipe");
    assert!(
        Command::new("mkfifo")
            .arg(&pipe)
            .status()
            .unwrap()
            .success()
    );
    for path in [
        &folders.a,
        &pipe,
        &folders.a.join("x.so"),
        &folders.a.join("x.toml"),
    ] {
        let error = at(path).unwrap_err();
        assert_eq!(error.code(), Code::DriverNotFound);
        assert!(error.message().contains(path.to_str().unwrap()), "{error}");
    }
}

#[test]
fn broken_manifests() {
    let folders = folders();
    file(&folders.b, &library_name("d"));
    let missing = folders.a.join("missing.so");
    let good = shared(&file(&folders.a, "good.so"));
    let table = format!("[Driver.shared]\n{} = ", platform());
    for (body, word) in [
        ("SENTINEL".to_owned(), "TOML"),
        (
            good.replace("manifest_version = 1", "manifest_version = 2"),
            "manifest_version",
        ),
        (
            good.replace("manifest_version = 1", "manifest_version = 'SENTINEL'"),
            "manifest_version",
        ),
        ("name = 'x'\n".to_owned(), "Driver.shared"),
        ("Driver = 1\n".to_owned(), "Driver.shared"),
        ("[Driver]\nshared = 1\n".to_owned(), "Driver.shared"),
        (
            "[Driver.shared]\nplan9_mips = '/x'\n".to_owned(),
            "`plan9_mips`",
        ),
        (format!("{table}''"), "empty"),
        (format!("{table}1"), "string"),
        (format!("{table}'lib/x.so'"), "absolute"),
        ("[Driver]\nshared = 'x.so'\n".to_owned(), "absolute"),
        (good.replace("'XInit'", "1"), "entrypoint"),
        (good.replace("'1.2.3'", "1"), "version"),
        (shared(&missing), "missing.so"),
        (shared(&folders.b), "regular file"),
    ] {
        let path = manifest(&folders.a, "d", &body);
        let error = folders.find("d").unwrap_err();
        assert_eq!(error.code(), Code::InvalidManifest, "{body}\n{error}");
        let text = error.to_string();
        assert!(text.contains(path.to_str().unwrap()), "{body}\n{text}");
        assert!(text.contains(word), "{body}\n{text}");
        assert!(!text.contains("SENTINEL"), "{text}");
    }
}

#[test]
fn a_manifest_over_the_limit() {
    let folders = folders();
    manifest(&folders.a, "d", &"#".repeat((1 << 20) + 1));
    assert_eq!(folders.find("d").unwrap_err().code(), Code::ReadFailed);
}

#[cfg(unix)]
#[test]
fn the_search_does_not_pass_over_broken_files() {
    use std::os::unix::fs::symlink;
    let folders = folders();
    file(&folders.b, &library_name("d"));
    for (name, code) in [
        ("d.toml".to_owned(), Code::InvalidManifest),
        (library_name("d"), Code::DriverNotFound),
    ] {
        let path = folders.a.join(name);
        fs::create_dir(&path).unwrap();
        let error = folders.find("d").unwrap_err();
        assert_eq!(error.code(), code);
        assert!(error.message().contains("regular"), "{error}");
        fs::remove_dir(&path).unwrap();
        symlink(folders.a.join("nowhere"), &path).unwrap();
        let error = folders.find("d").unwrap_err();
        assert_eq!(error.code(), code);
        assert!(error.message().contains("does not exist"), "{error}");
        fs::remove_file(&path).unwrap();
    }
    folders.find("d").unwrap();
}

#[test]
fn the_search_agrees_with_adbc() {
    let folders = folders();
    let name = |name: &str| library_name(name);
    let real = compile(&folders.a, "mark.c", "real.so", &["-DBUILD=1"]);
    let other = compile(&folders.b, "mark.c", &name("both"), &["-DBUILD=2"]);
    compile(&folders.b, "mark.c", &name("bare"), &["-DBUILD=3"]);
    compile(&folders.a, "mark.c", &name("beside"), &["-DBUILD=4"]);
    let text = format!("[Driver]\nshared = '{}'\n", real.display());
    manifest(&folders.a, "string", &text);
    manifest(&folders.a, "table", &shared(&real));
    manifest(&folders.a, "both", &shared(&real));
    manifest(&folders.a, "beside", &shared(&other));
    for driver in ["string", "table", "bare", "both", "beside"] {
        let paths = vec![folders.a.clone(), folders.b.clone()];
        let theirs = DriverLibrary::search(driver, 0, Some(paths)).unwrap();
        let ours = folders.find(driver).unwrap();
        assert_eq!(
            ours.library(),
            theirs.lib_path.canonicalize().unwrap(),
            "{driver}"
        );
    }
}

/// Runs only in the child process that the next test starts.
#[test]
#[ignore = "started by folders_of_the_environment"]
fn child_prints_folders() {
    for folder in SearchPaths::from_env().folders() {
        println!("FOLDER {}", folder.display());
    }
}

#[test]
fn folders_of_the_environment() {
    let run = |xdg: Option<&str>, drivers: Option<&str>| -> Vec<String> {
        let mut child = Command::new(std::env::current_exe().unwrap());
        child
            .args([
                "--exact",
                "child_prints_folders",
                "--ignored",
                "--nocapture",
            ])
            .env("HOME", "/h")
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("ADBC_DRIVER_PATH");
        for (name, value) in [("XDG_CONFIG_HOME", xdg), ("ADBC_DRIVER_PATH", drivers)] {
            if let Some(value) = value {
                child.env(name, value);
            }
        }
        let output = String::from_utf8(child.output().unwrap().stdout).unwrap();
        let lines = output.lines().filter_map(|line| line.split_once("FOLDER "));
        lines.map(|(_, folder)| folder.to_owned()).collect()
    };
    if cfg!(target_os = "macos") {
        let user = "/h/Library/Application Support/ADBC/Drivers";
        let system = "/Library/Application Support/ADBC/Drivers";
        assert_eq!(run(None, None), [user, system]);
        assert_eq!(run(Some("/x"), Some("/1:/2")), ["/1", "/2", user, system]);
    } else {
        let system = "/etc/adbc/drivers";
        assert_eq!(run(None, None), ["/h/.config/adbc/drivers", system]);
        assert_eq!(run(Some(""), Some("")), ["/h/.config/adbc/drivers", system]);
        assert_eq!(
            run(Some("/x"), Some("/1:/2")),
            ["/1", "/2", "/x/adbc/drivers", system]
        );
    }
    assert_eq!(run(None, Some("")), run(None, None));
}
