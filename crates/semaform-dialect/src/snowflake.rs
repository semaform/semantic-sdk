//! SQL for Snowflake Semantic Views.
//!
//! [`render`] writes the expression of one field or metric. It does not write the
//! `CREATE SEMANTIC VIEW` around it. No Snowflake account has run this SQL: see
//! `docs/snowflake.md` in this crate.
//!
//! # Numbers
//!
//! [`Rendered::error`] says how far a number can be from the exact one. [`Error::None`] is
//! exact. [`Error::AtMost`] is for quotients and long products, which Snowflake rounds, and is
//! never over 0.000001. Such a number cannot be compared, summed or divided by. A quotient can,
//! if the expression first rounds it with `ROUND`, `TRUNC`, `FLOOR` or `CEIL`. That is
//! calculated exactly, and not from the rounded number, or refused if there are too few digits
//! for it. A long product cannot be rounded so, because Snowflake does not say whether it
//! rounds or cuts the last digits.
//!
//! A number out of range ends the query with an error, and never gives another value. The casts
//! that this crate adds leave room for at least 15 digits before the point, or for all that the
//! operand can have. A cast in the expression has just the digits that its author wrote.
//!
//! # What the caller has to do
//!
//! - Take the types from the catalog, with [`Type::from_catalog`]. A `datatype` in the
//!   document is only a claim. The data type does not show the collation of a text column: give
//!   [`Type::Other`] for one that has its own.
//! - Give a field another name than any column that an expression of the view uses, or refuse
//!   the model. In a Semantic View, a name that is both means the field, except in the
//!   definition of that field.
//! - Create and query the view with `QUOTED_IDENTIFIERS_IGNORE_CASE` off. All names are quoted,
//!   and `"amount"` would become `AMOUNT`.
//! - Do not group by a field, or use it as a key, if its error is not [`Error::None`]. Equal
//!   numbers could then differ.
//! - Check what `semaform-expr` lists as requirements about values, keys and joins. This
//!   covers only those that columns exist and that their types fit where they are used. Also
//!   compare a declared `datatype` with [`Rendered::result`].
//!
//! # Where Ossie leaves it open
//!
//! The SQL then does what Snowflake documents, if that is an ordinary reading:
//!
//! - Dividing by zero is an error.
//! - The remainder has the sign of the dividend.
//! - `CONCAT` is null if an argument is.
//! - `TRIM` removes the six whitespace characters of ASCII.
//! - Text is compared by its Unicode codes.

mod aggregates;
mod arithmetic;
mod call;
mod cast;
mod convert;
mod functions;
mod number;
mod quotient;
mod types;
mod value;
mod walk;

use semaform_expr::{CheckedModel, DatasetId, DatasetMetricId, FieldId, Ident, Owner};

use crate::name::{Name, NameError};
pub use crate::refusal::Refused;
use crate::shared::dialect::Dialect;
pub use crate::shared::error::{Bound, Error};
pub use types::{CatalogError, Type};

/// SQL for one field or metric.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Rendered {
    pub sql: String,
    /// The type of its values.
    pub result: Type,
    /// How far a number can be from the exact result. Only group by this field, or use it as a
    /// key, if this is [`Error::None`].
    pub error: Error,
}

/// What only the caller knows: the names in the view, and the columns of the warehouse.
/// `None` means that there is none, and refuses the expression.
///
/// In a Semantic View, a name that is both a field and a column means the field, except in the
/// definition of that field. This crate cannot see the view, so the caller has to give one of
/// the two another name, or refuse the model.
pub trait Source {
    /// A column of a dataset's source, by its name in the expression.
    fn column(&self, dataset: DatasetId, column: &Ident) -> Option<Column>;
    fn field(&self, field: FieldId) -> Option<Name>;
    fn metric(&self, metric: DatasetMetricId) -> Option<Name>;
}

/// A column's name, and its type in the catalog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Column {
    pub name: Name,
    pub column_type: Type,
}

/// Writes the expression of a field or metric for a Semantic View.
///
/// # Errors
///
/// Returns every reason found why it cannot be written with the same meaning.
pub fn render(
    model: &CheckedModel,
    owner: Owner,
    source: &dyn Source,
) -> Result<Rendered, Refused> {
    match walk::owner(model, owner, source, &mut 0) {
        Ok(value) => Ok(Rendered {
            sql: value.sql,
            result: value.value_type,
            error: value.error,
        }),
        Err(refusals) => Err(refusals.into_refused()),
    }
}

/// Marks what belongs to this dialect.
#[derive(Clone, Debug)]
pub(crate) struct Snowflake;

impl Dialect for Snowflake {
    type Type = Type;
}

const MAX_NAME_CHARACTERS: usize = 255;

/// The name that Snowflake stores for a name written in an expression: in upper case if it
/// has no quotes, and otherwise just what is between them.
///
/// # Errors
///
/// Fails for a name without quotes that has letters outside ASCII.
pub fn part(ident: &Ident) -> Result<String, NameError> {
    if ident.quoted {
        return Ok(ident.value.clone());
    }
    if !ident.value.is_ascii() {
        return Err(NameError::NotAscii);
    }
    Ok(ident.value.to_ascii_uppercase())
}

/// Writes a name with quotes, as `"ORDERS"."AMOUNT"`.
///
/// # Errors
///
/// Fails if a part has over 255 characters, a line break or a NUL character.
pub fn write_name(name: &Name) -> Result<String, NameError> {
    let mut sql = String::new();
    for part in name.parts() {
        if part.chars().nth(MAX_NAME_CHARACTERS).is_some() {
            return Err(NameError::TooLong);
        }
        if part.contains(['\0', '\r', '\n']) {
            return Err(NameError::Control);
        }
        if !sql.is_empty() {
            sql.push('.');
        }
        sql.push('"');
        sql.push_str(&part.replace('"', "\"\""));
        sql.push('"');
    }
    Ok(sql)
}
