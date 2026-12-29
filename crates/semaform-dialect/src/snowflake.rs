//! SQL for Snowflake Semantic Views.

#[allow(dead_code, reason = "for `render`, which is not here yet")]
mod number;

use semaform_expr::Ident;

use crate::name::{Name, NameError};

pub use number::{Bound, Error};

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
