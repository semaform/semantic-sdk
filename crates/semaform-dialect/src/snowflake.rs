//! SQL for Snowflake Semantic Views.

#[allow(dead_code, reason = "for rounding, which is not here yet")]
mod arithmetic;
mod call;
mod convert;
#[allow(dead_code, reason = "for rounding, which is not here yet")]
mod number;
mod types;
mod value;
mod walk;

use semaform_expr::{CheckedModel, DatasetId, DatasetMetricId, FieldId, Ident, Owner};

use crate::name::{Name, NameError};
pub use crate::refusal::Refused;
pub use number::{Bound, Error};
pub use types::{CatalogError, Type};

/// SQL for one field or metric.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Rendered {
    pub sql: String,
    /// The type of its values.
    pub result: Type,
    /// How far a number can be from the exact result.
    pub error: Error,
}

/// What only the caller knows: the names in the view, and the columns of the warehouse.
/// `None` means that there is none, and refuses the expression.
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
    match walk::owner(model, owner, source) {
        Ok(value) => Ok(Rendered {
            sql: value.sql,
            result: value.value_type,
            error: value.error,
        }),
        Err(refusals) => Err(refusals.into_refused()),
    }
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
