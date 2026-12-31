//! What differs between warehouses.

use std::fmt::Debug;

use semaform_expr::{
    Call, Cast, Chain, DatasetId, DatasetMetricId, Expr, Extract, FieldId, Ident, Like, Literal,
    Sign, TypedLiteral,
};

use super::exact::Digits;
use super::value::Value;
use super::walk::{At, Made, Operand, Walk};
use crate::name::{Name, NameError};

/// What a warehouse decides. It is private, so that no caller can add one.
pub(crate) trait Dialect: Sized + Clone + Debug + 'static {
    /// The public type of a value.
    type Type: Kind;
    /// What the caller knows, as a trait object.
    type Source<'a>: ?Sized;
    /// How to call the warehouse in a message.
    const NAME: &'static str;
    /// The bytes that are written around a whole expression. They count towards its limit.
    const AROUND: usize = 0;

    /// The name of a column, and its type in the catalog.
    fn column(
        source: &Self::Source<'_>,
        dataset: DatasetId,
        column: &Ident,
    ) -> Option<(Name, Self::Type)>;
    fn field(source: &Self::Source<'_>, field: FieldId) -> Option<Name>;
    fn metric(source: &Self::Source<'_>, metric: DatasetMetricId) -> Option<Name>;
    /// How the value of a metric is asked for, whose SQL is only its name so far.
    fn metric_value(value: Value<Self>) -> Value<Self>;
    fn write_name(name: &Name) -> Result<String, NameError>;
    /// A column with this name, or `None` if no column can have the type.
    fn column_value(sql: String, column_type: Self::Type) -> Option<Value<Self>>;

    fn literal(walk: &mut Walk<'_, Self>, it: &Literal, at: At<'_>) -> Made<Value<Self>>;
    fn typed_literal(walk: &mut Walk<'_, Self>, it: &TypedLiteral, at: At<'_>)
    -> Made<Value<Self>>;
    fn sign(walk: &mut Walk<'_, Self>, it: &Sign) -> Made<Value<Self>>;
    fn chain(walk: &mut Walk<'_, Self>, it: &Chain, part: &Expr) -> Made<Value<Self>>;
    fn like(walk: &mut Walk<'_, Self>, it: &Like) -> Made<Value<Self>>;
    fn call(walk: &mut Walk<'_, Self>, it: &Call, part: &Expr) -> Made<Value<Self>>;
    fn cast(walk: &mut Walk<'_, Self>, it: &Cast, part: &Expr) -> Made<Value<Self>>;
    fn extract(walk: &mut Walk<'_, Self>, it: &Extract, at: At<'_>) -> Made<Value<Self>>;
    fn position(walk: &mut Walk<'_, Self>, needle: &Expr, haystack: &Expr) -> Made<Value<Self>>;

    /// Why no field of a view can have this type.
    fn not_a_field(_: Self::Type) -> Option<&'static str> {
        None
    }

    /// Gives all operands one type, so that the warehouse has nothing to convert.
    fn one_type(
        walk: &mut Walk<'_, Self>,
        operands: Vec<Operand<'_, Self>>,
        used: Use,
    ) -> Made<(Vec<Value<Self>>, Self::Type)>;
}

/// A type of values.
pub(crate) trait Kind: Copy + Debug + PartialEq {
    const BOOLEAN: Self;
    /// The type of `NULL` without a cast.
    const NULL: Self;

    /// `None` if it is no exact number.
    fn digits(self) -> Option<Digits>;

    /// How to call a value of this type in a message.
    fn describe(self) -> String;
}

/// What operands with one type are used for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Use {
    Compared,
    /// Each of them can be the result.
    Result,
}
