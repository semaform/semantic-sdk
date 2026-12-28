//! Loads pinned ADBC drivers and opens connections without exposing credentials.
//!
//! So far this reads [`Connections`] and looks up what they refer to. It also
//! finds drivers. None of a driver's code runs yet.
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
//! | ADB005 | There is no such connection |
//! | ADB006 | A reference has no value |
//! | ADB007 | A reference's value cannot be used: the lookup failed, or it is not Unicode or has a NUL |
//! | ADB008 | An option or a connection is too large after lookup |
//! | ADB010 | The driver was not found |
//! | ADB011 | A driver's manifest is broken or does not fit this platform |

mod connections;
mod error;
mod file;
mod find;
#[cfg_attr(not(test), expect(dead_code, reason = "used from Task 7 on"))]
mod redact;
mod reference;

pub use connections::{ConnectionProfile, Connections};
pub use error::{Code, DriverFailure, Error, Location};
pub use find::{FoundDriver, Manifest, SearchPaths, platform};
pub use reference::{NotUnicode, ResolvedProfile, environment};
