//! The types of columns and results.

use std::fmt;

use super::number::MAX_SCALE;
use crate::shared::dialect::Kind;
use crate::shared::exact::Digits;

/// The type of a value in Databricks, as far as it matters here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Type {
    /// `DECIMAL(precision, scale)`, which is exact.
    Decimal {
        precision: u8,
        scale: u8,
    },
    /// `TINYINT`, with 1 byte.
    TinyInt,
    /// `SMALLINT`, with 2 bytes.
    SmallInt,
    /// `INT`, with 4 bytes.
    Int,
    /// `BIGINT`, with 8 bytes.
    BigInt,
    /// `FLOAT`, with 4 bytes.
    Float,
    /// `DOUBLE`, which has about 15 digits.
    Double,
    /// `STRING` or `VARCHAR(n)` with the collation `UTF8_BINARY`. Text with any other is
    /// [`Type::Other`].
    Text,
    /// `CHAR(n)` with the collation `UTF8_BINARY`. It is read as [`Type::Text`], without the
    /// spaces at its end.
    Char,
    Boolean,
    Date,
    /// `TIME`, which is in Beta. It can only be counted, passed on and tested for null.
    Time,
    /// `TIMESTAMP_NTZ`, which has no time zone.
    Timestamp,
    /// `TIMESTAMP`, which depends on the time zone of the session. It can only be counted,
    /// passed on and tested for null.
    LocalTimestamp,
    /// The type of `NULL` without a cast. No column has it.
    Null,
    /// `VARIANT`, `GEOGRAPHY`, `GEOMETRY`, and any type with one of them inside. It can only be
    /// counted and tested for null. No field can have it, since Databricks groups by every
    /// field of a Metric View, and then refuses the whole view.
    Ungroupable,
    /// Any other valid type. It can only be counted, passed on and tested for null.
    Other,
}

/// Why the catalog's description of a column cannot be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum CatalogError {
    /// A `DECIMAL` without a precision or scale.
    NoDigits,
    /// A `DECIMAL` with a precision or scale that does not exist.
    ImpossibleDigits,
}

impl fmt::Display for CatalogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NoDigits => "the catalog has no precision or scale for a `DECIMAL`",
            Self::ImpossibleDigits => "the catalog has an impossible precision or scale",
        })
    }
}

impl std::error::Error for CatalogError {}

impl Type {
    /// A count, which is a `BIGINT`. That many rows do not exist, and so more digits are left
    /// to calculate with.
    pub(crate) const COUNT: Self = Self::Decimal {
        precision: 15,
        scale: 0,
    };

    /// The type of a column from `FULL_DATA_TYPE` in `INFORMATION_SCHEMA.COLUMNS`, such as
    /// `decimal(12,2)`. The column `DATA_TYPE` leaves out what is in the parentheses.
    ///
    /// # Errors
    ///
    /// Fails for a `DECIMAL` whose digits are missing or impossible. What is not known here in
    /// full is [`Type::Other`], or [`Type::Ungroupable`].
    pub fn from_catalog(full_data_type: &str) -> Result<Self, CatalogError> {
        let words: Vec<_> = full_data_type.split_whitespace().collect();
        let mut text = words.join(" ").to_ascii_lowercase();
        // The default collation, and whether there can be nulls, do not change the type.
        for more in [" not null", " collate utf8_binary"] {
            text.truncate(text.strip_suffix(more).map_or(text.len(), str::len));
        }
        let (name, arguments) = match text.split_once('(') {
            Some((name, rest)) => (name.trim_end(), rest.strip_suffix(')')),
            None => (text.as_str(), None),
        };
        if name == "decimal" {
            let digits = arguments.and_then(|it| it.split_once(','));
            let read = |it: &str| it.trim().parse::<u32>().ok();
            let digits = digits.and_then(|(p, s)| read(p).zip(read(s)));
            let (precision, scale) = digits.ok_or(CatalogError::NoDigits)?;
            let (Ok(precision), Ok(scale)) = (precision.try_into(), scale.try_into()) else {
                return Err(CatalogError::ImpossibleDigits);
            };
            return Self::Decimal { precision, scale }.checked();
        }
        let has_micros = |it: &str| it.trim().parse::<u8>().is_ok_and(|it| it <= 6);
        Ok(match (name, arguments) {
            ("timestamp_ntz", Some(digits)) if has_micros(digits) => Self::Timestamp,
            ("time", Some(_)) => Self::Time,
            ("varchar", Some(length)) if length.trim().parse::<u32>().is_ok() => Self::Text,
            ("char", Some(length)) if length.trim().parse::<u32>().is_ok() => Self::Char,
            _ => match text.as_str() {
                "tinyint" => Self::TinyInt,
                "smallint" => Self::SmallInt,
                "int" => Self::Int,
                "bigint" => Self::BigInt,
                "float" => Self::Float,
                "double" => Self::Double,
                "string" => Self::Text,
                "boolean" => Self::Boolean,
                "date" => Self::Date,
                "time" => Self::Time,
                "timestamp_ntz" => Self::Timestamp,
                "timestamp" => Self::LocalTimestamp,
                _ if is_ungroupable(&text) => Self::Ungroupable,
                _ => Self::Other,
            },
        })
    }

    /// Fails for a number that no column can have.
    pub(crate) fn checked(self) -> Result<Self, CatalogError> {
        match self {
            Self::Decimal { precision, scale } => Digits::of_type(precision, scale, MAX_SCALE)
                .map(|_| self)
                .ok_or(CatalogError::ImpossibleDigits),
            _ => Ok(self),
        }
    }

    pub(crate) fn decimal(digits: Digits) -> Self {
        Self::Decimal {
            precision: digits.precision(),
            scale: digits.after,
        }
    }

    /// Whether the warehouse stores it as an integer. `/` and `*` of those are not what is
    /// needed, so they are cast before they are calculated with.
    pub(crate) fn is_integer(self) -> bool {
        matches!(
            self,
            Self::TinyInt | Self::SmallInt | Self::Int | Self::BigInt
        )
    }

    pub(crate) fn is_floating(self) -> bool {
        matches!(self, Self::Float | Self::Double)
    }

    pub(crate) fn is_number(self) -> bool {
        self.is_integer() || self.is_floating() || matches!(self, Self::Decimal { .. })
    }

    /// The type of a result, where an integer is the `DECIMAL` that its values fit.
    pub(crate) fn of_result(self) -> Self {
        match self.digits() {
            Some(digits) => Self::decimal(digits),
            None => self,
        }
    }
}

/// Whether a type, such as `struct<a:array<variant>>`, is or has one that has no order.
fn is_ungroupable(text: &str) -> bool {
    // A name in a `STRUCT` can have any characters between backticks. It is no type.
    let unquoted: String = text.split('`').step_by(2).collect();
    let parts = unquoted.split_inclusive(['<', '>', ',', ':', '(', ')']);
    let mut types = parts.filter(|it| !it.ends_with(':')).filter_map(|it| {
        it.split(|it: char| !it.is_ascii_alphanumeric() && it != '_')
            .find(|it| !it.is_empty())
    });
    types.any(|it| ["variant", "geography", "geometry"].contains(&it))
}

impl Kind for Type {
    const BOOLEAN: Self = Self::Boolean;
    const NULL: Self = Self::Null;

    fn digits(self) -> Option<Digits> {
        let (precision, scale) = match self {
            Self::Decimal { precision, scale } => (precision, scale),
            Self::TinyInt => (3, 0),
            Self::SmallInt => (5, 0),
            Self::Int => (10, 0),
            Self::BigInt => (19, 0),
            _ => return None,
        };
        Digits::of_type(precision, scale, MAX_SCALE)
    }

    fn describe(self) -> String {
        match self {
            Self::Decimal { precision, scale } => {
                return format!("`DECIMAL({precision}, {scale})`");
            }
            Self::TinyInt => "`TINYINT`",
            Self::SmallInt => "`SMALLINT`",
            Self::Int => "`INT`",
            Self::BigInt => "`BIGINT`",
            Self::Float => "`FLOAT`",
            Self::Double => "`DOUBLE`",
            Self::Text | Self::Char => "text",
            Self::Boolean => "a boolean",
            Self::Date => "a date",
            Self::Time => "a time",
            Self::Timestamp => "a timestamp",
            Self::LocalTimestamp => "a timestamp with a time zone",
            Self::Null => "null",
            Self::Ungroupable => "of a type that cannot be grouped by",
            Self::Other => "of a type that is not supported",
        }
        .to_owned()
    }
}
