//! Loads pinned ADBC drivers and opens connections without exposing credentials.
//!
//! So far this reads [`Connections`] and looks up what they refer to. Loading drivers follows.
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

mod connections;
mod error;
mod file;
#[cfg_attr(not(test), expect(dead_code, reason = "used from Task 7 on"))]
mod redact;
mod reference;

pub use connections::{ConnectionProfile, Connections};
pub use error::{Code, DriverFailure, Error, Location};
pub use reference::{NotUnicode, ResolvedProfile, environment};
