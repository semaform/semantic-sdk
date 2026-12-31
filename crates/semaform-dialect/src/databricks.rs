//! SQL for Databricks Metric Views.
//!
//! [`render`] writes the expression of one field or metric. It does not write the YAML of the
//! view around it. `docs/databricks.md` in this crate says what the SQL rests on, and what a
//! Databricks workspace has run.
//!
//! # Numbers
//!
//! [`Rendered::error`] says how far a number can be from the exact one. [`Error::None`] is
//! exact. [`Error::AtMost`] is for quotients, and is never over 0.000001. Such a number cannot
//! be compared, summed or divided by. A quotient can, if the expression first rounds it with
//! `ROUND`, `TRUNC`, `FLOOR` or `CEIL`. That is calculated exactly, and not from the rounded
//! number, or refused if there are too few digits for it.
//!
//! A number out of range ends the query with an error, and never gives another value. The casts
//! that this crate adds leave room for at least 15 digits before the point, or for all that the
//! operand can have. A cast in the expression has just the digits that its author wrote.
//!
//! # What the caller has to do
//!
//! - Use Databricks Runtime 16.4 or later, and a schema whose default collation is
//!   `UTF8_BINARY`.
//! - **Create and query the view with ANSI mode on.** Without it, a number out of range, or a
//!   division by zero, is null, and an aggregate leaves it out silently. Fields and measures
//!   follow the session that reads them, so the SQL of each ends the query with an error if the
//!   mode is off. The `source` and `filter` of a view keep the mode that it was made with. This
//!   crate does not write those.
//! - Leave `spark.sql.decimalOperations.allowPrecisionLoss` on, and
//!   `spark.sql.parser.escapedStringLiterals` and `spark.sql.legacy.percentileDiscCalculation`
//!   off, as they are by default. A percentile needs at most 10^12 rows in a group.
//! - Take the types from the catalog, with [`Type::from_catalog`]. A `datatype` in the document
//!   is only a claim. If the catalog does not show the collation of a text column, look for it
//!   in another way: give [`Type::Other`] for one that is not `UTF8_BINARY`.
//! - Look up a column without regard to case, and refuse names that differ only in that.
//! - Give a field another name than any column of the source, or refuse the model. Databricks
//!   does not say which of the two such a name means.
//! - Define a field or measure before those that use it.
//! - Do not group by a field, or use it as a key, if its error is not [`Error::None`]. In a
//!   Metric View every field can be grouped by, so such a field cannot be in one.
//! - Check what `semaform-expr` lists as requirements about values, keys and joins. This
//!   covers only those that columns exist and that their types fit where they are used. Also
//!   compare a declared `datatype` with [`Rendered::result`].
//! - Escape the SQL for the YAML of the view. Texts and names are written as they are, also if
//!   they have `${…}` or `{{…}}`, which a tool for templates would replace.
//!
//! # What is not guarded
//!
//! - A result that is too large for a `DOUBLE`, as `EXP(1000)`, is infinity, and `NaN` or
//!   infinity in a column stays what it is.
//! - An aggregate is calculated also in a branch that is not chosen. So
//!   `CASE WHEN MIN(x) > 0 THEN SUM(LN(x)) END` can end the query with an error, and never
//!   gives another number.
//!
//! # Where Ossie leaves it open
//!
//! The SQL then does what Databricks documents, if that is an ordinary reading:
//!
//! - Dividing by zero is an error, and so is `LN` or `SQRT` of a number outside its range.
//! - The remainder has the sign of the dividend.
//! - `CONCAT` is null if an argument is.
//! - `TRIM` removes the six whitespace characters of ASCII.
//! - Text is compared by its bytes in UTF-8.

mod aggregates;
mod arithmetic;
mod call;
mod cast;
mod dates;
mod dialect;
mod functions;
mod guard;
mod literals;
mod mathematics;
mod number;
mod quotient;
mod rounding;
mod text;
mod types;
mod value;
mod write;

use semaform_expr::{CheckedModel, DatasetId, DatasetMetricId, FieldId, Ident, Owner};

use crate::name::{Name, NameError};
pub use crate::refusal::Refused;
pub use crate::shared::error::{Bound, Error};
use crate::shared::walk;
use dialect::Databricks;
pub use types::{CatalogError, Type};

/// SQL for one field or metric.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Rendered {
    /// It ends the query with an error if the session that reads it has no ANSI mode.
    pub sql: String,
    /// A type that has room for its values. The type of the SQL itself can be another one:
    /// an integer for whole numbers, or a `DECIMAL` with more digits for `SUM` and for a rounded
    /// number. To declare a column with this type, cast to it.
    pub result: Type,
    /// How far a number can be from the exact result. Only group by this field, or use it as a
    /// key, if this is [`Error::None`].
    pub error: Error,
}

/// What only the caller knows: the names in the view, and the columns of the warehouse.
/// `None` means that there is none, and refuses the expression.
///
/// Databricks does not say what a name means that is both a field and a column. This crate
/// cannot see the view, so the caller has to give one of the two another name, or refuse the
/// model.
pub trait Source {
    /// A column of a dataset's source, by its name in the expression. Databricks ignores case
    /// when it looks a name up, so this has to do the same.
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

/// Writes the expression of a field or metric for a Metric View.
///
/// # Errors
///
/// Returns every reason found why it cannot be written with the same meaning.
pub fn render(
    model: &CheckedModel,
    owner: Owner,
    source: &dyn Source,
) -> Result<Rendered, Refused> {
    match walk::owner::<Databricks>(model, owner, source, &mut 0) {
        Ok(value) => Ok(Rendered {
            sql: guard::guarded(&value.sql),
            result: value.value_type.of_result(),
            error: value.error,
        }),
        Err(refusals) => Err(refusals.into_refused()),
    }
}

const MAX_NAME_CHARACTERS: usize = 255;

/// The name that Databricks has for a name written in an expression: just as it is written,
/// with quotes or without. Databricks keeps the case, and ignores it when it looks a name up.
///
/// # Errors
///
/// None so far. Another warehouse can have some.
pub fn part(ident: &Ident) -> Result<String, NameError> {
    Ok(ident.value.clone())
}

/// Writes a name with backticks, as `` `customer`.`c_name` ``.
///
/// # Errors
///
/// Fails if a part has over 255 characters or a control character.
pub fn write_name(name: &Name) -> Result<String, NameError> {
    let mut sql = String::new();
    for part in name.parts() {
        if part.chars().nth(MAX_NAME_CHARACTERS).is_some() {
            return Err(NameError::TooLong);
        }
        if part.contains(char::is_control) {
            return Err(NameError::Control);
        }
        if !sql.is_empty() {
            sql.push('.');
        }
        sql.push('`');
        sql.push_str(&part.replace('`', "``"));
        sql.push('`');
    }
    Ok(sql)
}
