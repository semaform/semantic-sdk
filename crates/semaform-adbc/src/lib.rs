//! Loads pinned ADBC drivers and opens connections without exposing credentials.
//!
//! So far this reads [`Connections`] and looks up what they refer to. It also
//! finds drivers and compares them with their [pins](DriverPins). A driver
//! runs only from [`PinnedDriver::load`] on, which gives
//! [connections](LoadedDriver::open).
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

mod connections;
mod error;
mod file;
mod find;
mod load;
mod pin;
mod redact;
mod reference;

pub use connections::{ConnectionProfile, Connections};
pub use error::{Code, DriverFailure, Error, Location};
pub use find::{FoundDriver, Manifest, SearchPaths, platform};
pub use load::{Connection, LoadedDriver};
pub use pin::{DriverPin, DriverPins, PinnedDriver};
pub use reference::{NotUnicode, ResolvedProfile, environment};
