//! What is known about the values of an expression.

use semaform_model::DataType;

/// The logical type of a value, as far as it is known. It says nothing about the type,
/// width or precision that a warehouse uses.
///
/// There may be more later. Treat one that you do not know as `Unknown`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ValueType {
    Unknown,
    /// The literal `NULL`, which fits everywhere.
    Null,
    /// `Integer`, `Decimal` or `Float`.
    Numeric,
    /// `Date`, `DateTime` or `DateTimeTz`.
    Temporal,
    /// `DateTime` or `DateTimeTz`.
    Timestamp,
    Integer,
    Decimal,
    Float,
    Boolean,
    String,
    Date,
    Time,
    DateTime,
    DateTimeTz,
    /// A value of a type that the specification does not describe.
    Opaque,
}

impl ValueType {
    pub(crate) fn declared(datatype: DataType) -> Self {
        match datatype {
            DataType::String => Self::String,
            DataType::Integer => Self::Integer,
            DataType::Decimal => Self::Decimal,
            DataType::Float => Self::Float,
            DataType::Boolean => Self::Boolean,
            DataType::Date => Self::Date,
            DataType::Time => Self::Time,
            DataType::DateTime => Self::DateTime,
            DataType::DateTimeTz => Self::DateTimeTz,
            // Also one added later, which this code cannot reason about.
            _ => Self::Opaque,
        }
    }

    /// The family that the type is known to be in.
    pub(crate) fn family(self) -> Option<Family> {
        match self {
            Self::Unknown | Self::Null | Self::Opaque => None,
            Self::Numeric | Self::Integer | Self::Decimal | Self::Float => Some(Family::Number),
            Self::Temporal | Self::Timestamp | Self::Date | Self::DateTime | Self::DateTimeTz => {
                Some(Family::Date)
            }
            Self::Boolean => Some(Family::Boolean),
            Self::String => Some(Family::String),
            Self::Time => Some(Family::Time),
        }
    }

    /// The smallest type that holds both.
    pub(crate) fn holding(self, other: Self) -> Self {
        match (self, other) {
            (a, b) if a == b => a,
            (Self::Null, it) | (it, Self::Null) => it,
            (a, b) if a.family().is_none() || a.family() != b.family() => Self::Unknown,
            (a, _) if a.family() == Some(Family::Number) => Self::Numeric,
            (a, b) if a.is_timestamp() && b.is_timestamp() => Self::Timestamp,
            _ => Self::Temporal,
        }
    }

    fn is_timestamp(self) -> bool {
        matches!(self, Self::Timestamp | Self::DateTime | Self::DateTimeTz)
    }
}

/// Types that can be used in place of each other.
///
/// There may be more later. Treat one that you do not know as unsupported.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Family {
    Number,
    String,
    Boolean,
    /// Dates and timestamps.
    Date,
    Time,
    /// Dates, timestamps and times, which is what `HOUR` takes.
    DateOrTime,
}

impl Family {
    pub(crate) fn contains(self, other: Self) -> bool {
        self == other || (self == Self::DateOrTime && matches!(other, Self::Date | Self::Time))
    }

    /// What a value of the family is called in a message.
    pub(crate) fn a(self) -> &'static str {
        match self {
            Self::Number => "a number",
            Self::String => "a string",
            Self::Boolean => "a boolean",
            Self::Date => "a date or timestamp",
            Self::Time => "a time",
            Self::DateOrTime => "a date, timestamp or time",
        }
    }
}

/// What a type rests on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Basis {
    /// The expression alone shows the type.
    Proven,
    /// It rests on a declared `datatype`, which nothing here confirms.
    Claimed,
    /// There is no type to support: it is `Unknown`.
    Unestablished,
}

/// Whether a value can be null, in the rows of its own dataset.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Nullability {
    /// The expression shows that it is never null.
    NonNull,
    Nullable,
    Unknown,
}

impl Nullability {
    /// Of a value that is null if and only if either is.
    pub(crate) fn either(self, other: Self) -> Self {
        match (self, other) {
            (Self::Nullable, _) | (_, Self::Nullable) => Self::Nullable,
            (Self::NonNull, Self::NonNull) => Self::NonNull,
            _ => Self::Unknown,
        }
    }

    /// The same, if something else could make it null too.
    pub(crate) fn at_most_unknown(self) -> Self {
        self.either(Self::Unknown)
    }
}

/// The type that a document declares for a field or metric, and the type that its
/// expression has. Neither replaces the other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct TypeEvidence {
    pub declared: Option<DataType>,
    /// `Unknown` if there is only text for single dialects.
    pub inferred: ValueType,
}

/// A type and what it rests on. The basis is `Unestablished` only for `Unknown`, and always
/// for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Typed {
    pub(crate) value_type: ValueType,
    pub(crate) basis: Basis,
}

impl Typed {
    pub(crate) const UNKNOWN: Self = Self {
        value_type: ValueType::Unknown,
        basis: Basis::Unestablished,
    };

    pub(crate) const fn proven(value_type: ValueType) -> Self {
        Self {
            value_type,
            basis: Basis::Proven,
        }
    }

    fn on(value_type: ValueType, basis: Basis) -> Self {
        match value_type {
            ValueType::Unknown => Self::UNKNOWN,
            _ => Self { value_type, basis },
        }
    }

    fn weakest(self, other: Self) -> Basis {
        match (self.basis, other.basis) {
            (Basis::Proven, Basis::Proven) => Basis::Proven,
            _ => Basis::Claimed,
        }
    }

    pub(crate) fn holding(self, other: Self) -> Self {
        let value_type = self.value_type.holding(other.value_type);
        Self::on(value_type, self.weakest(other))
    }

    /// The type of a number that has the type of this one. An operation that takes only
    /// numbers proves that much by itself.
    pub(crate) fn as_number(self) -> Self {
        match self.value_type {
            ValueType::Integer | ValueType::Decimal | ValueType::Float => self,
            _ => Self::proven(ValueType::Numeric),
        }
    }

    /// Of `+`, `-`, `*` and `%`.
    pub(crate) fn arithmetic(self, other: Self) -> Self {
        use ValueType::{Decimal, Float, Integer};
        let value_type = match (self.value_type, other.value_type) {
            (Integer, Integer) => Integer,
            (Decimal, Decimal | Integer) | (Integer, Decimal) => Decimal,
            (Float, Float) => Float,
            _ => return Self::proven(ValueType::Numeric),
        };
        Self::on(value_type, self.weakest(other))
    }

    /// Of `/`. Only for floats is the quotient known to have the type of its operands.
    pub(crate) fn quotient(self, other: Self) -> Self {
        match (self.value_type, other.value_type) {
            (ValueType::Float, ValueType::Float) => self.arithmetic(other),
            _ => Self::proven(ValueType::Numeric),
        }
    }

    /// Of a date after moving or truncating it, which can add or remove a time.
    pub(crate) fn moved(self) -> Self {
        if self.value_type.is_timestamp() {
            self
        } else {
            Self::proven(ValueType::Temporal)
        }
    }

    /// What a use of a declaration sees, if this is the type of its expression.
    #[expect(dead_code, reason = "metrics are next")]
    pub(crate) fn declared_as(self, declared: Option<DataType>) -> Self {
        let Some(declared) = declared.map(ValueType::declared) else {
            return self;
        };
        match self.value_type {
            it if it == declared => self,
            // Nothing is inferred, and the claim is all there is.
            ValueType::Unknown | ValueType::Null => Self::on(declared, Basis::Claimed),
            it => {
                let both = it.holding(declared);
                let is_narrower = both == it;
                Self::on(if is_narrower { declared } else { both }, Basis::Claimed)
            }
        }
    }
}
