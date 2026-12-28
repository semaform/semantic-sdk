//! What is known about the values of an expression.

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
