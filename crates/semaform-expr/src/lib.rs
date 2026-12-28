//! Parses portable Apache Ossie expressions.

mod error;
#[allow(dead_code)] // The parser will use it.
mod token;

pub use error::{Code, ParseError};
