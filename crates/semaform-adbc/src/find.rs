//! Finds a driver's library without loading it.
//!
//! The rules are those of ADBC's driver manager. That one cannot be used, because it loads
//! each library that it tries.
#![forbid(unsafe_code)]

use std::env::{self, consts};
use std::fmt::Write as _;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use sha2::{Digest, Sha256};
use toml::de::DeValue;

use crate::connections::ConnectionProfile;
use crate::error::{Code, Error, list, list_shown, shown, shown_path};
use crate::file::{integer, kind, open_regular, read, why};

const CODE: Code = Code::InvalidManifest;

/// This platform as ADBC and `dbc` name it, such as `linux_amd64` or `macos_arm64`.
#[must_use]
pub fn platform() -> &'static str {
    static NAME: LazyLock<String> = LazyLock::new(|| {
        let arch = match consts::ARCH {
            "x86_64" => "amd64",
            "aarch64" if cfg!(target_endian = "big") => "arm64be",
            "aarch64" => "arm64",
            "powerpc64" if cfg!(target_endian = "little") => "powerpc64le",
            "riscv32" => "riscv",
            other => other,
        };
        let extra = if cfg!(target_env = "musl") {
            "_musl"
        } else if cfg!(all(target_os = "windows", target_env = "gnu")) {
            "_mingw"
        } else {
            ""
        };
        format!("{}_{arch}{extra}", consts::OS)
    });
    &NAME
}

/// The folders that are searched for a driver, in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchPaths(Vec<PathBuf>);

impl SearchPaths {
    /// Searches only these folders.
    pub fn new(folders: impl IntoIterator<Item = PathBuf>) -> Self {
        Self(folders.into_iter().collect())
    }

    /// ADBC's folders: those of `ADBC_DRIVER_PATH`, then the user's and the system's.
    /// Empty variables count as not set.
    #[must_use]
    pub fn from_env() -> Self {
        let set = |name: &str| env::var_os(name).filter(|value| !value.is_empty());
        let mut folders: Vec<PathBuf> = set("ADBC_DRIVER_PATH")
            .iter()
            .flat_map(env::split_paths)
            .filter(|path| !path.as_os_str().is_empty())
            .collect();
        let home = set("HOME").map(PathBuf::from);
        if cfg!(target_os = "macos") {
            let folder = "Library/Application Support/ADBC/Drivers";
            folders.extend(home.map(|home| home.join(folder)));
            folders.push(Path::new("/").join(folder));
        } else if cfg!(unix) {
            let config = set("XDG_CONFIG_HOME").map(PathBuf::from);
            let config = config.or_else(|| home.map(|home| home.join(".config")));
            folders.extend(config.map(|config| config.join("adbc/drivers")));
            folders.push(PathBuf::from("/etc/adbc/drivers"));
        }
        Self(folders)
    }

    /// The folders in the order in which they are searched.
    #[must_use]
    pub fn folders(&self) -> &[PathBuf] {
        &self.0
    }
}

/// What a driver's manifest says. None of it is covered by the checksum.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Manifest {
    /// The manifest itself.
    pub path: PathBuf,
    /// The driver's name for people.
    pub name: Option<String>,
    /// The driver's version.
    pub version: Option<String>,
    /// Who published the driver.
    pub publisher: Option<String>,
    /// The driver's license.
    pub license: Option<String>,
    /// The initializer that the manifest names. It is only shown and never called.
    pub entrypoint: Option<String>,
}

/// A driver's library that was found and read, but not loaded. None of its code has run.
#[derive(Clone, Debug)]
pub struct FoundDriver {
    pub(crate) driver: String,
    /// The path as written in the profile.
    pub(crate) path: Option<PathBuf>,
    library: PathBuf,
    checksum: String,
    manifest: Option<Manifest>,
}

impl FoundDriver {
    /// The driver's name in the connections file, which is also the name of its pin.
    #[must_use]
    pub fn driver(&self) -> &str {
        &self.driver
    }

    /// The library, with all links followed.
    #[must_use]
    pub fn library(&self) -> &Path {
        &self.library
    }

    /// The SHA-256 of the library, as 64 small hexadecimal digits.
    #[must_use]
    pub fn checksum(&self) -> &str {
        &self.checksum
    }

    /// The manifest, if the driver was found through one.
    #[must_use]
    pub fn manifest(&self) -> Option<&Manifest> {
        self.manifest.as_ref()
    }
}

impl ConnectionProfile {
    /// Finds the driver of this connection and reads its library, without loading it.
    ///
    /// `paths` is not used if the connection has a `path`.
    ///
    /// # Errors
    ///
    /// ADB010 if there is no such driver, and ADB011 if its manifest is wrong.
    pub fn find_driver(&self, paths: &SearchPaths) -> Result<FoundDriver, Error> {
        if let Some(path) = &self.path {
            let wrong = match std::fs::metadata(path) {
                Ok(data) if data.is_file() => None,
                Ok(_) => Some(std::io::Error::other("")),
                Err(error) => Some(error),
            };
            if let Some(error) = wrong {
                let message = format!("The driver {} {}", shown_path(path), why(&error));
                return Err(Error::new(Code::DriverNotFound, message));
            }
        }
        let (library, manifest) = match &self.path {
            Some(path) if path.extension().is_some_and(|e| e == "toml") => from_manifest(path)?,
            Some(path) => (path.clone(), None),
            None => self.search(paths)?,
        };
        let unreadable = |error: std::io::Error| {
            let library = shown_path(&library);
            match &manifest {
                Some(manifest) => {
                    let manifest = shown_path(&manifest.path);
                    let what = why(&error);
                    let message = format!("{manifest} names a library that {what}: {library}");
                    Error::new(CODE, message)
                }
                None => {
                    let message = format!("The driver {library} {}", why(&error));
                    Error::new(Code::DriverNotFound, message)
                }
            }
        };
        let real = library.canonicalize().map_err(unreadable)?;
        let checksum = checksum(&real).map_err(unreadable)?;
        Ok(FoundDriver {
            driver: self.driver.clone(),
            path: self.path.clone(),
            library: real,
            checksum,
            manifest,
        })
    }

    fn search(&self, paths: &SearchPaths) -> Result<(PathBuf, Option<Manifest>), Error> {
        let library = format!(
            "{}{}{}",
            consts::DLL_PREFIX,
            self.driver,
            consts::DLL_SUFFIX
        );
        for folder in &paths.0 {
            let manifest = folder.join(format!("{}.toml", self.driver));
            if present(&manifest, CODE)? {
                return from_manifest(&manifest);
            }
            let library = folder.join(&library);
            if present(&library, Code::DriverNotFound)? {
                return Ok((library, None));
            }
        }
        let message = format!(
            "The driver {} was not found. Folders searched: {}",
            shown(&self.driver),
            list_shown(paths.0.iter().map(|path| shown_path(path)))
        );
        Err(Error::new(Code::DriverNotFound, message))
    }
}

/// Whether there is such a file. Something else in its place, such as a link to nowhere, is an
/// error, because the search would silently go on to another driver.
fn present(path: &Path, code: Code) -> Result<bool, Error> {
    use std::io::ErrorKind::{NotADirectory, NotFound};
    let wrong = |error: &std::io::Error| {
        let message = format!(
            "The search found {}, which {}",
            shown_path(path),
            why(error)
        );
        Err(Error::new(code, message))
    };
    match std::fs::symlink_metadata(path) {
        Err(error) if matches!(error.kind(), NotFound | NotADirectory) => return Ok(false),
        Err(error) => return wrong(&error),
        Ok(_) => {}
    }
    match std::fs::metadata(path) {
        Ok(data) if data.is_file() => Ok(true),
        Ok(_) => wrong(&std::io::Error::other("")),
        Err(error) => wrong(&error),
    }
}

/// The library that a manifest names for this platform.
fn from_manifest(path: &Path) -> Result<(PathBuf, Option<Manifest>), Error> {
    let document = read(path)?;
    let file = document.table().map_err(|error| error.with_code(CODE))?;
    let keys = file.get_ref();
    if let Some(version) = keys.get("manifest_version")
        && integer(version.get_ref()) != Some(1)
    {
        let message = "Only `manifest_version = 1` is supported";
        return Err(document.error(CODE, version.span(), message));
    }
    let driver = keys.get("Driver");
    let driver = driver.and_then(|driver| driver.get_ref().as_table());
    let Some((driver, shared)) = driver.and_then(|d| Some((d, d.get("shared")?))) else {
        return Err(document.error(CODE, 0..0, "The manifest has no `Driver.shared`"));
    };
    let library = match shared.get_ref() {
        DeValue::String(_) => document.string(driver, "shared", CODE)?,
        DeValue::Table(platforms) => document.string(platforms, platform(), CODE)?,
        other => {
            let message = format!(
                "`Driver.shared` must be a string or a table, not {}",
                kind(other)
            );
            return Err(document.error(CODE, shared.span(), message));
        }
    };
    let Some(library) = library else {
        let platforms = shared.get_ref().as_table();
        let platforms = platforms.into_iter().flat_map(|table| table.keys());
        let message = format!(
            "The driver is not for this platform, `{}`. It is for: {}",
            platform(),
            list(platforms.map(|key| key.get_ref().as_ref()))
        );
        return Err(document.error(CODE, shared.span(), message));
    };
    if !Path::new(library.get_ref()).is_absolute() {
        let message = "The path of the library must be absolute";
        return Err(document.error(CODE, library.span(), message));
    }
    let text = |table, key| -> Result<Option<String>, Error> {
        let value = document.string(table, key, CODE)?;
        Ok(value.map(|value| (*value.get_ref()).to_owned()))
    };
    let manifest = Manifest {
        path: path.to_owned(),
        name: text(keys, "name")?,
        version: text(keys, "version")?,
        publisher: text(keys, "publisher")?,
        license: text(keys, "license")?,
        entrypoint: text(driver, "entrypoint")?,
    };
    Ok((PathBuf::from(*library.get_ref()), Some(manifest)))
}

/// The SHA-256 of a file, as 64 small hexadecimal digits.
pub(crate) fn checksum(path: &Path) -> std::io::Result<String> {
    let mut file = open_regular(path)?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 64 << 10];
    loop {
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(length) => hash.update(&buffer[..length]),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(hash.finalize().iter().fold(String::new(), |mut out, byte| {
        // Writing to a string does not fail.
        let _ = write!(out, "{byte:02x}");
        out
    }))
}
