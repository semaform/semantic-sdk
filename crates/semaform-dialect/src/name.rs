//! Names in a warehouse.

use std::fmt;

/// A name with one or more parts, such as a table and its column.
///
/// Each part is exactly as the warehouse stores it, so `AMOUNT` and `amount` differ. It
/// is not SQL: quotes are added when it is written.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Name(Vec<String>);

impl Name {
    /// # Errors
    ///
    /// Fails if there are no parts, or if one is empty. What else a name may have depends on
    /// the warehouse and is checked when it is written.
    pub fn new<I, S>(parts: I) -> Result<Self, NameError>
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let parts: Vec<String> = parts.into_iter().map(Into::into).collect();
        if parts.is_empty() {
            return Err(NameError::NoParts);
        }
        if parts.iter().any(String::is_empty) {
            return Err(NameError::EmptyPart);
        }
        Ok(Self(parts))
    }

    #[must_use]
    pub fn parts(&self) -> &[String] {
        &self.0
    }
}

/// Why something cannot be a name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum NameError {
    NoParts,
    EmptyPart,
    /// A part has more characters than the warehouse allows.
    TooLong,
    /// A part has a line break, a NUL or another control character that the warehouse does
    /// not allow.
    Control,
    /// A name without quotes has letters outside ASCII, for which the warehouse does not
    /// say how it changes their case.
    NotAscii,
}

impl fmt::Display for NameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NoParts => "the name has no parts",
            Self::EmptyPart => "part of the name is empty",
            Self::TooLong => "part of the name is too long for the warehouse",
            Self::Control => "the name has a control character, such as a line break",
            Self::NotAscii => "the name has letters outside ASCII and no quotes",
        })
    }
}

impl std::error::Error for NameError {}
