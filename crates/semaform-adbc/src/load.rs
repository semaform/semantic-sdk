//! Loads a pinned library and starts the driver in it.
//!
//! This is the only module with `unsafe` code.

use std::path::{Path, PathBuf};

use adbc_core::constants::ADBC_ERROR_VENDOR_CODE_PRIVATE_DATA;
use adbc_core::error::Status;
use adbc_core::options::{OptionDatabase, OptionValue};
use adbc_core::{Database as _, Driver as _};
use adbc_driver_manager::{ManagedConnection, ManagedDatabase, ManagedDriver};

use crate::error::{Code, DriverFailure, DriverStatus, Error, shown, shown_path};
use crate::pin::PinnedDriver;
use crate::redact::{MESSAGE_LIMIT, Reason, Redacted, Secrets};
use crate::reference::ResolvedProfile;

/// A driver that runs. Its library stays loaded until the process ends.
pub struct LoadedDriver {
    managed: ManagedDriver,
    driver: String,
    /// The path as written in the profile with which the driver was found.
    path: Option<PathBuf>,
    library: PathBuf,
}

impl LoadedDriver {
    /// The driver's name in the connections file.
    #[must_use]
    pub fn driver(&self) -> &str {
        &self.driver
    }

    /// The library, with all links followed.
    #[must_use]
    pub fn library(&self) -> &Path {
        &self.library
    }

    /// Opens a connection. All options go to the driver's database.
    ///
    /// # Errors
    ///
    /// ADB023 if the profile names another `driver` or `path` than the one with which this
    /// driver was found. The driver then sees no option. ADB021 if the driver fails to set up
    /// its database, and ADB022 if it fails to connect. The driver's message is included with
    /// all secrets removed, or withheld if that is not possible.
    pub fn open(&self, profile: &ResolvedProfile) -> Result<Connection, Error> {
        // `Path` would call `/a/./b` and `/a/b` equal.
        let written = |path: &Option<PathBuf>| path.clone().map(PathBuf::into_os_string);
        if self.driver != profile.driver || written(&self.path) != written(&profile.path) {
            let message = format!(
                "The connection {} uses {}, but the loaded driver is {}",
                shown(&profile.name),
                described(&profile.driver, profile.path.as_deref()),
                described(&self.driver, self.path.as_deref())
            );
            return Err(Error::new(Code::OtherDriver, message)
                .with_hint("find, check and load the driver for this connection"));
        }
        let secrets = Secrets::new(profile.secrets.iter().cloned());
        let failed = |code, error| driver_error(code, &profile.name, &error, &secrets);
        let options = profile.options.iter().map(|(name, value)| {
            let value = OptionValue::String(value.clone());
            (OptionDatabase::from(name.as_str()), value)
        });
        let database = self
            .managed
            .clone()
            .new_database_with_opts(options)
            .map_err(|error| failed(Code::DatabaseFailed, error))?;
        let connection = database
            .new_connection()
            .map_err(|error| failed(Code::ConnectionFailed, error))?;
        Ok(Connection {
            _connection: connection,
            _database: database,
            name: profile.name.clone(),
            driver: self.driver.clone(),
        })
    }
}

fn described(driver: &str, path: Option<&Path>) -> String {
    match path {
        Some(path) => format!("{} at {}", shown(driver), shown_path(path)),
        None => shown(driver),
    }
}

/// An open connection. It is closed when it is dropped.
pub struct Connection {
    // Fields are dropped in this order.
    _connection: ManagedConnection,
    _database: ManagedDatabase,
    name: String,
    driver: String,
}

impl Connection {
    /// The connection's name in the connections file.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The driver's name in the connections file.
    #[must_use]
    pub fn driver(&self) -> &str {
        &self.driver
    }
}

impl std::fmt::Debug for Connection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connection")
            .field("name", &self.name)
            .field("driver", &self.driver)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for LoadedDriver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoadedDriver")
            .field("driver", &self.driver)
            .field("library", &self.library)
            .finish_non_exhaustive()
    }
}

impl PinnedDriver {
    /// Loads the library and starts the driver. The library stays loaded until the process
    /// ends, even if the driver does not start.
    ///
    /// The file is compared with the pin once more right before it is loaded. If another
    /// file was loaded from the same path before, the program has to be restarted, because
    /// the system can go on using the old one. The same holds if something else has loaded
    /// the library, such as another one that depends on it.
    ///
    /// # Safety
    ///
    /// Nothing can check what native code does. The caller has to make sure that:
    ///
    /// - The pins come from a source that is trusted to choose native code.
    /// - Each pinned library is an ADBC driver, and the function that the pin names, or
    ///   `AdbcDriverInit`, is an initializer with the signature of ADBC's
    ///   `AdbcDriverInitFunc`.
    /// - The libraries that it depends on can be trusted as well. They run with it, and are
    ///   not checked.
    /// - The file is not replaced or changed during the call, also not by a trusted
    ///   installer that updates it.
    /// - Nothing writes into the file as long as the process runs, since its code is read from
    ///   there. After the call it may be replaced by renaming another one.
    /// - Nothing else in the process loads a library from the same path during the call.
    ///
    /// # Errors
    ///
    /// ADB014 if the file has changed, ADB015 if the library does not have the initializer
    /// itself, ADB016 if it cannot be loaded, ADB017 if another file was loaded from its path
    /// before, and ADB020 if the driver does not start.
    pub unsafe fn load(self) -> Result<LoadedDriver, Error> {
        // SAFETY: the caller vouches for the library, its initializer and its dependencies,
        // and that the file does not change meanwhile.
        let managed = unsafe { native::start(&self) }?;
        Ok(LoadedDriver {
            managed,
            driver: self.found.driver.clone(),
            library: self.found.library().to_owned(),
            path: self.found.path,
        })
    }
}

/// ADBC's status as ours. There is no arm for other ones, so that a new one is noticed.
fn status(status: Status) -> DriverStatus {
    match status {
        // A failure cannot be `Ok`.
        Status::Ok | Status::Unknown => DriverStatus::Unknown,
        Status::NotImplemented => DriverStatus::NotImplemented,
        Status::NotFound => DriverStatus::NotFound,
        Status::AlreadyExists => DriverStatus::AlreadyExists,
        Status::InvalidArguments => DriverStatus::InvalidArguments,
        Status::InvalidState => DriverStatus::InvalidState,
        Status::InvalidData => DriverStatus::InvalidData,
        Status::Integrity => DriverStatus::Integrity,
        Status::Internal => DriverStatus::Internal,
        Status::IO => DriverStatus::Io,
        Status::Cancelled => DriverStatus::Cancelled,
        Status::Timeout => DriverStatus::Timeout,
        Status::Unauthenticated => DriverStatus::Unauthenticated,
        Status::Unauthorized => DriverStatus::Unauthorized,
    }
}

/// What an ADBC error says beside its message.
fn failure(error: &adbc_core::error::Error) -> DriverFailure {
    let sqlstate = error.sqlstate.map(|c| char::from(c as u8));
    let valid = |c: &char| c.is_ascii_uppercase() || c.is_ascii_digit();
    DriverFailure {
        status: status(error.status),
        vendor_code: Some(error.vendor_code)
            .filter(|code| *code != ADBC_ERROR_VENDOR_CODE_PRIVATE_DATA),
        sqlstate: sqlstate
            .iter()
            .all(valid)
            .then(|| sqlstate.iter().collect()),
    }
}

/// The error of a call to the driver. ADBC's details are dropped, because they can have
/// anything in any encoding.
fn driver_error(
    code: Code,
    connection: &str,
    error: &adbc_core::error::Error,
    secrets: &Secrets,
) -> Error {
    let step = match code {
        Code::ConnectionFailed => "failed to connect",
        _ => "failed to set up its database",
    };
    let start = format!("The driver of connection {} {step}", shown(connection));
    let withheld = |why: &str| format!("{start}. Its message is withheld, because {why}");
    let (message, hint) = match secrets.redact(&error.message) {
        Redacted::Text(text) => match printable(&text) {
            Some(text) => (format!("{start}: {text}"), None),
            None => (withheld(TOO_LONG), None),
        },
        Redacted::Withheld(Reason::ShortSecret) => (
            withheld("the connection has a secret that is too short to be found in it"),
            Some("list options that are no secrets under `plain`"),
        ),
        Redacted::Withheld(Reason::TooLong) => (withheld(TOO_LONG), None),
    };
    let error = Error::new(code, message).with_driver(failure(error));
    match hint {
        Some(hint) => error.with_hint(hint),
        None => error,
    }
}

const TOO_LONG: &str = "it is longer than 64 KiB";

/// The text with control characters escaped, except for line breaks and tabs. A terminal could
/// take them as commands. `None` if that makes it too long.
fn printable(text: &str) -> Option<String> {
    let mut printable = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_control() && !matches!(c, '\n' | '\t') {
            printable.extend(c.escape_default());
        } else {
            printable.push(c);
        }
    }
    (printable.len() <= MESSAGE_LIMIT).then_some(printable)
}

/// The message is left out: no value has been looked up yet that it could be compared with,
/// and the driver can read the same environment variables.
fn not_started(driver: &str, error: &adbc_core::error::Error) -> Error {
    let message = format!(
        "The driver {} did not start: {}",
        shown(driver),
        status(error.status)
    );
    Error::new(Code::StartFailed, message).with_driver(failure(error))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod native {
    use std::collections::BTreeMap;
    use std::ffi::{CStr, CString, OsStr};
    use std::os::unix::ffi::OsStrExt;
    use std::sync::{Mutex, PoisonError};

    use adbc_core::options::AdbcVersion;
    use adbc_driver_manager::search::DriverLibrary;
    use adbc_ffi::FFI_AdbcDriverInitFunc;
    use libloading::Library;

    use super::*;
    use crate::file::why;
    use crate::find::checksum;
    use crate::pin::wrong_checksum;

    /// A library that is in the process for good.
    struct Resident {
        checksum: String,
        library: &'static Library,
    }

    /// Every library that was loaded, by its real path. An entry is made as soon as a library
    /// is loaded and never removed, whatever happens after that.
    static RESIDENT: Mutex<BTreeMap<PathBuf, Resident>> = Mutex::new(BTreeMap::new());

    /// # Safety
    ///
    /// As for [`PinnedDriver::load`].
    pub(super) unsafe fn start(driver: &PinnedDriver) -> Result<ManagedDriver, Error> {
        // SAFETY: the caller vouches for the library.
        let library = unsafe { resident(driver) }?;
        // SAFETY: the caller vouches for the initializer's signature.
        let init = unsafe { initializer(library, driver) }?;
        ManagedDriver::load_static(&init, AdbcVersion::V110)
            .map_err(|error| not_started(&driver.found.driver, &error))
    }

    /// The library, loaded now or before.
    ///
    /// # Safety
    ///
    /// Loading runs the library's code and that of its dependencies. The caller vouches for
    /// it, and that the file does not change meanwhile.
    unsafe fn resident(driver: &PinnedDriver) -> Result<&'static Library, Error> {
        let path = driver.found.library();
        let pinned = driver.found.checksum();
        // A panic cannot leave the table half changed, so a poisoned lock is still good.
        let mut resident = RESIDENT.lock().unwrap_or_else(PoisonError::into_inner);
        let is = checksum(path).map_err(|error| {
            let message = format!("The driver {} {}", shown_path(path), why(&error));
            Error::new(Code::LoadFailed, message)
        })?;
        if is != pinned {
            return Err(wrong_checksum(&driver.found, &is, pinned));
        }
        if let Some(known) = resident.get(path) {
            if known.checksum == pinned {
                return Ok(known.library);
            }
            let message = format!("Another file was loaded from {} before", shown_path(path));
            return Err(Error::new(Code::RestartNeeded, message)
                .with_hint("restart the program to use the new file"));
        }
        // Which file that library came from cannot be found out, so it is not used.
        if is_present(path) {
            let message = format!(
                "Something other than this connection has already loaded {}",
                shown_path(path)
            );
            return Err(Error::new(Code::RestartNeeded, message).with_hint(
                "restart the program. If another library depends on this one, install the \
                 driver a second time in another folder",
            ));
        }
        // The system's message is left out, because it can have text from the file.
        let library = DriverLibrary::load_library(path).map_err(|_| {
            let message = format!("The system cannot load {}", shown_path(path));
            Error::new(Code::LoadFailed, message).with_hint(
                "it may be damaged or for another platform, or a library that it needs is missing",
            )
        })?;
        let library: &'static Library = Box::leak(Box::new(library));
        let checksum = pinned.to_owned();
        resident.insert(path.to_owned(), Resident { checksum, library });
        Ok(library)
    }

    /// The driver's initializer, which must be in the library itself.
    ///
    /// # Safety
    ///
    /// The function that the pin names must have the signature of [`FFI_AdbcDriverInitFunc`].
    unsafe fn initializer(
        library: &'static Library,
        driver: &PinnedDriver,
    ) -> Result<FFI_AdbcDriverInitFunc, Error> {
        let path = driver.found.library();
        let name = &driver.initializer;
        let missing = |what: String| {
            let message = format!("The driver {} {what}", shown_path(path));
            let error = Error::new(Code::MissingInitializer, message);
            let manifest = driver.found.manifest();
            match manifest.and_then(|manifest| manifest.entrypoint.as_ref()) {
                Some(other) if other != name => error.with_hint(format!(
                    "its manifest names {}. If that is right, add it to the pin as `entrypoint`",
                    shown(other)
                )),
                _ => error,
            }
        };
        // SAFETY: the caller vouches for the type. `Option` covers a symbol at address zero.
        let symbol = unsafe { library.get::<Option<FFI_AdbcDriverInitFunc>>(name.as_bytes()) };
        let Some(init) = symbol.ok().and_then(|symbol| *symbol) else {
            return Err(missing(format!("has no function {}", shown(name))));
        };
        // The lookup also searches the libraries that this one depends on.
        match file_of(init) {
            // The loader's own record, which is the path that we gave it. The file system is not
            // asked, because a name can mean another file by now. `Path` would call `/a/./b` and
            // `/a/b` equal, which are two names to the loader.
            Some(file) if file.as_os_str() == path.as_os_str() => Ok(init),
            Some(file) => Err(missing(format!(
                "has no function {} itself. There is one in {}, which is not pinned",
                shown(name),
                shown_path(&file)
            ))),
            None => Err(missing(format!(
                "has a function {} of unknown origin",
                shown(name)
            ))),
        }
    }

    /// The file of the library that a function is in.
    fn file_of(function: FFI_AdbcDriverInitFunc) -> Option<PathBuf> {
        let mut info = std::mem::MaybeUninit::<libc::Dl_info>::zeroed();
        // SAFETY: `dladdr` only compares the address with those of the loaded libraries, and
        // writes to `info`, which is large enough.
        let found = unsafe { libc::dladdr(function as *const libc::c_void, info.as_mut_ptr()) };
        // SAFETY: all fields may be zero, and `dladdr` wrote them if it succeeded.
        let info = unsafe { info.assume_init() };
        if found == 0 || info.dli_fname.is_null() {
            return None;
        }
        // SAFETY: on success this is a C string that lives as long as the library, and ours
        // are never unloaded. It is copied at once.
        let name = unsafe { CStr::from_ptr(info.dli_fname) };
        Some(PathBuf::from(OsStr::from_bytes(name.to_bytes())))
    }

    /// Whether the process has a library from this path already. It can have come with another
    /// one that depends on it.
    fn is_present(path: &Path) -> bool {
        let Ok(path) = CString::new(path.as_os_str().as_bytes()) else {
            return false;
        };
        // SAFETY: the path is a C string. With `RTLD_NOLOAD` nothing is loaded and no code
        // runs. The handle that it may give is released at once.
        unsafe {
            let handle = libc::dlopen(path.as_ptr(), libc::RTLD_NOLOAD | libc::RTLD_LAZY);
            !handle.is_null() && {
                libc::dlclose(handle);
                true
            }
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod native {
    use super::*;

    /// # Safety
    ///
    /// This does nothing.
    pub(super) unsafe fn start(_: &PinnedDriver) -> Result<ManagedDriver, Error> {
        let message = "Drivers can be loaded only on Linux and macOS";
        Err(Error::new(Code::LoadFailed, message))
    }
}

#[cfg(test)]
mod tests {
    use adbc_core::error::Error as AdbcError;

    use super::*;

    #[test]
    fn every_status_has_its_own_name() {
        for (theirs, ours, text) in [
            (Status::Ok, DriverStatus::Unknown, "Unknown"),
            (Status::Unknown, DriverStatus::Unknown, "Unknown"),
            (
                Status::NotImplemented,
                DriverStatus::NotImplemented,
                "NotImplemented",
            ),
            (Status::NotFound, DriverStatus::NotFound, "NotFound"),
            (
                Status::AlreadyExists,
                DriverStatus::AlreadyExists,
                "AlreadyExists",
            ),
            (
                Status::InvalidArguments,
                DriverStatus::InvalidArguments,
                "InvalidArguments",
            ),
            (
                Status::InvalidState,
                DriverStatus::InvalidState,
                "InvalidState",
            ),
            (
                Status::InvalidData,
                DriverStatus::InvalidData,
                "InvalidData",
            ),
            (Status::Integrity, DriverStatus::Integrity, "Integrity"),
            (Status::Internal, DriverStatus::Internal, "Internal"),
            (Status::IO, DriverStatus::Io, "Io"),
            (Status::Cancelled, DriverStatus::Cancelled, "Cancelled"),
            (Status::Timeout, DriverStatus::Timeout, "Timeout"),
            (
                Status::Unauthenticated,
                DriverStatus::Unauthenticated,
                "Unauthenticated",
            ),
            (
                Status::Unauthorized,
                DriverStatus::Unauthorized,
                "Unauthorized",
            ),
        ] {
            assert_eq!(status(theirs), ours);
            assert_eq!((ours.as_str(), ours.to_string().as_str()), (text, text));
            let error = not_started("d", &AdbcError::with_message_and_status("", theirs));
            assert!(error.message().ends_with(&format!(": {text}")), "{error}");
        }
    }

    #[test]
    fn what_a_driver_reports_is_checked() {
        let mut error = AdbcError::with_message_and_status("SENTINEL", Status::Unauthenticated);
        for (sqlstate, vendor_code, expected) in [
            (b"28P01", 7, (Some("28P01"), Some(7))),
            (b"ab\"c1", ADBC_ERROR_VENDOR_CODE_PRIVATE_DATA, (None, None)),
            (b"\0\0\0\0\0", 0, (None, Some(0))),
            (b"\xff\xff000", -1, (None, Some(-1))),
        ] {
            error.sqlstate = sqlstate.map(|byte| byte as std::ffi::c_char);
            error.vendor_code = vendor_code;
            let failure = failure(&error);
            assert_eq!(failure.status, DriverStatus::Unauthenticated);
            assert_eq!((failure.sqlstate.as_deref(), failure.vendor_code), expected);
            assert!(!format!("{:?}", not_started("d", &error)).contains("SENTINEL"));
        }
    }
}
