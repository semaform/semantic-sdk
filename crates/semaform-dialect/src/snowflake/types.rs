//! The types of columns and results.

use std::fmt;

use super::number::MAX_SCALE;
use crate::shared::dialect::Kind;
use crate::shared::exact::Digits;

/// The type of a value in Snowflake, as far as it matters here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Type {
    /// `NUMBER(precision, scale)`, which is exact.
    Number {
        precision: u8,
        scale: u8,
    },
    /// `FLOAT`, which has about 15 digits.
    Float,
    /// `VARCHAR` that is compared by its characters. Text with a collation of its own is
    /// [`Type::Other`].
    Text,
    Boolean,
    Date,
    Time,
    /// `TIMESTAMP_NTZ`, which has no time zone.
    Timestamp,
    /// `TIMESTAMP_TZ`, with an offset for each value.
    OffsetTimestamp,
    /// `TIMESTAMP_LTZ`, which depends on the time zone of the session.
    LocalTimestamp,
    /// The type of `NULL` without a cast. No column has it.
    Null,
    /// Any other valid type. It can only be counted and tested for null.
    Other,
}

/// Why the catalog's description of a column cannot be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum CatalogError {
    /// A `NUMBER` without a precision or scale.
    NoDigits,
    /// A `NUMBER` with a precision or scale that does not exist.
    ImpossibleDigits,
}

impl fmt::Display for CatalogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NoDigits => "the catalog has no precision or scale for a number",
            Self::ImpossibleDigits => "the catalog has an impossible precision or scale",
        })
    }
}

impl std::error::Error for CatalogError {}

impl Type {
    /// Counts and parts of dates, which have far fewer digits. Snowflake documents only that
    /// they are numbers.
    pub(crate) const COUNT: Self = Self::Number {
        precision: 15,
        scale: 0,
    };

    /// The type of a column from `DATA_TYPE`, `NUMERIC_PRECISION` and `NUMERIC_SCALE` in
    /// `INFORMATION_SCHEMA.COLUMNS`.
    ///
    /// The view does not say whether text has a collation of its own. Look for one in
    /// another way, and use [`Type::Other`] for such a column, because its comparisons can
    /// ignore case.
    ///
    /// # Errors
    ///
    /// Fails for a `NUMBER` whose digits are missing or impossible. A type that is not known
    /// here is [`Type::Other`].
    pub fn from_catalog(
        data_type: &str,
        precision: Option<u32>,
        scale: Option<u32>,
    ) -> Result<Self, CatalogError> {
        Ok(match data_type.to_ascii_uppercase().as_str() {
            "NUMBER" => {
                let (Some(precision), Some(scale)) = (precision, scale) else {
                    return Err(CatalogError::NoDigits);
                };
                let (Ok(precision), Ok(scale)) = (precision.try_into(), scale.try_into()) else {
                    return Err(CatalogError::ImpossibleDigits);
                };
                let number = Self::Number { precision, scale };
                number.checked()?;
                number
            }
            "FLOAT" => Self::Float,
            "TEXT" => Self::Text,
            "BOOLEAN" => Self::Boolean,
            "DATE" => Self::Date,
            "TIME" => Self::Time,
            "TIMESTAMP_NTZ" => Self::Timestamp,
            "TIMESTAMP_TZ" => Self::OffsetTimestamp,
            "TIMESTAMP_LTZ" => Self::LocalTimestamp,
            _ => Self::Other,
        })
    }

    /// Fails for a number that no column can have.
    pub(crate) fn checked(self) -> Result<Self, CatalogError> {
        match self {
            Self::Number { precision, scale } => Digits::of_type(precision, scale, MAX_SCALE)
                .map(|_| self)
                .ok_or(CatalogError::ImpossibleDigits),
            _ => Ok(self),
        }
    }

    pub(crate) fn number(digits: Digits) -> Self {
        Self::Number {
            precision: digits.precision(),
            scale: digits.after,
        }
    }

    pub(crate) fn is_number(self) -> bool {
        matches!(self, Self::Number { .. } | Self::Float)
    }
}

impl Kind for Type {
    const BOOLEAN: Self = Self::Boolean;
    const NULL: Self = Self::Null;

    fn digits(self) -> Option<Digits> {
        match self {
            Self::Number { precision, scale } => Digits::of_type(precision, scale, MAX_SCALE),
            _ => None,
        }
    }

    fn describe(self) -> String {
        match self {
            Self::Number { precision, scale } => format!("`NUMBER({precision}, {scale})`"),
            Self::Float => "`FLOAT`".to_owned(),
            Self::Text => "text".to_owned(),
            Self::Boolean => "a boolean".to_owned(),
            Self::Date => "a date".to_owned(),
            Self::Time => "a time".to_owned(),
            Self::Timestamp => "a timestamp".to_owned(),
            Self::OffsetTimestamp | Self::LocalTimestamp => {
                "a timestamp with a time zone".to_owned()
            }
            Self::Null => "null".to_owned(),
            Self::Other => "of a type that is not supported".to_owned(),
        }
    }
}
