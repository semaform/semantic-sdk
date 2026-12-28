//! Loads pinned ADBC drivers and opens connections without exposing credentials.
//!
//! So far this has only the errors that the rest will use.
//!
//! # Error codes
//!
//! A code keeps its meaning across releases.
//!
//! | Code | Meaning |
//! |---|---|
//! | ADB001 | A file cannot be read, or is too large |
//! | ADB002 | A file is not TOML |

mod error;
#[cfg_attr(not(test), expect(dead_code, reason = "used from Task 2 on"))]
mod file;

pub use error::{Code, DriverFailure, Error, Location};
