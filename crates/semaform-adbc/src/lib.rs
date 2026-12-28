//! Loads pinned ADBC drivers and opens connections without exposing credentials.
//!
//! A project has two files. [`DriverPins`] say which drivers may be loaded, down to the
//! checksum, and are committed. [`Connections`] are everyone's own. They can refer to
//! credentials, which are looked up only when a connection is used.
//!
//! ```no_run
//! use std::path::Path;
//!
//! use semaform_adbc::{Connections, DriverPins, Error, SearchPaths, environment};
//!
//! # fn main() -> Result<(), Error> {
//! let pins = DriverPins::load(Path::new("dbc.lock"))?;
//! let connections = Connections::load(Path::new("connections.toml"))?;
//!
//! let profile = connections.get("dev")?;
//! // No code of the driver runs in these two steps.
//! let driver = profile.find_driver(&SearchPaths::from_env())?;
//! let driver = driver.check(&pins)?;
//! // SAFETY: the pins are the project's own and name ADBC drivers. Only trusted people can
//! // write to the driver folders, users are told not to update drivers meanwhile, and nothing
//! // else in this program loads any.
//! let driver = unsafe { driver.load() }?;
//! let connection = driver.open(&profile.resolve(environment)?)?;
//! # Ok(())
//! # }
//! ```
//!
//! `docs/drivers.md` in the repository describes both files for users.
//!
//! # What the caller vouches for
//!
//! A driver is native code, and nothing can check what it does. That is why
//! [`PinnedDriver::load`] is `unsafe`. Its documentation lists what has to be true. All else
//! is safe to call. Drivers can be loaded on Linux and macOS only.
//!
//! # Credentials
//!
//! Secrets are all values that were looked up, and all options that the file does not list
//! under `plain`. The crate's own errors and `Debug` output show none. Drivers do repeat them,
//! so they are taken out of a driver's message. What has 4 or more characters in a row in
//! common with a secret becomes `***`, also if it is escaped up to twice. A message with a
//! secret of 1 to 3 characters is withheld. The written text of `plain` options can be shown,
//! but not the values that they refer to.
//!
//! What a database returns is given as it is: rows, names of columns, tables and other objects.
//! It is not searched for secrets, also not when it is printed with `Debug`.
//!
//! This has limits. Up to 3 characters of a longer secret can be left, and a driver can show
//! one in an unknown form such as Base64, print it itself, or use credentials from elsewhere.
//! Memory is not wiped.
//!
//! # Limits
//!
//! | What | Limit |
//! |---|---|
//! | A connections, pins or manifest file | 1 MiB |
//! | An option after lookup | 256 KiB |
//! | All options of a connection after lookup, names included | 1 MiB |
//! | A driver's message that is searched and shown | 64 KiB |
//!
//! # Error codes
//!
//! A code keeps its meaning across releases.
//!
//! | Code | Meaning |
//! |---|---|
//! | ADB001 | A file cannot be read, or is too large |
//! | ADB002 | A file is not TOML |
//! | ADB003 | A connections file has a wrong or missing key or value |
//! | ADB004 | A pins file has a wrong or missing key or value |
//! | ADB005 | There is no such connection |
//! | ADB006 | A reference has no value |
//! | ADB007 | A reference's value cannot be used: the lookup failed, or it is not Unicode or has a NUL |
//! | ADB008 | An option or a connection is too large after lookup |
//! | ADB010 | The driver was not found |
//! | ADB011 | A driver's manifest is broken or does not fit this platform |
//! | ADB012 | The driver has no pin for this platform |
//! | ADB013 | The driver's version is not the pinned one |
//! | ADB014 | The driver's checksum is not the pinned one |
//! | ADB015 | The library does not have the initializer itself |
//! | ADB016 | The library cannot be loaded, or not on this system |
//! | ADB017 | The process already has a library from this path that may be another file. It has to be restarted |
//! | ADB020 | The driver failed to start |
//! | ADB021 | The driver failed to set up its database |
//! | ADB022 | The driver failed to connect |
//! | ADB023 | The connection is for another driver than the loaded one |
//! | ADB030 | The SQL is empty or has a NUL |
//! | ADB031 | The statement failed |
//! | ADB032 | The time limit was reached |
//! | ADB033 | The call was cancelled |
//! | ADB034 | A column has a type that is not supported |
//! | ADB035 | A lookup in the catalog failed |

// The tests in `held_back` use the helpers of the tests outside the crate.
#[cfg(test)]
extern crate self as semaform_adbc;

mod catalog;
mod connection;
mod connections;
mod control;
mod driver;
mod error;
mod file;
mod find;
#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod held_back;
mod load;
mod pin;
mod redact;
mod reference;
mod statement;
mod types;

pub use {arrow_array, arrow_schema};

pub use catalog::{CatalogObject, ObjectFilter, TableName};
pub use connection::Connection;
pub use connections::{ConnectionProfile, Connections};
pub use control::{Cancel, Control};
pub use error::{Code, DriverFailure, DriverStatus, Error, Location};
pub use find::{FoundDriver, Manifest, SearchPaths, platform};
pub use load::LoadedDriver;
pub use pin::{DriverPin, DriverPins, PinnedDriver};
pub use reference::{NotUnicode, ResolvedProfile, environment};
pub use statement::Rows;
