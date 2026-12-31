//! What the shared walk asks of this dialect.

use semaform_expr::{
    Call, Cast, Chain, DatasetId, DatasetMetricId, Expr, Extract, FieldId, Ident, Like, Literal,
    Sign, TypedLiteral,
};

use super::Source;
use super::guard;
use super::text;
use super::types::Type;
use super::value::Value;
use super::write::{At, Made, Operand, Walk};
use crate::name::{Name, NameError};
use crate::shared::dialect::{Dialect, Use};
use crate::shared::error::Error;

/// Marks what belongs to this dialect.
#[derive(Clone, Debug)]
pub(crate) struct Databricks;

impl Dialect for Databricks {
    type Type = Type;
    type Source<'a> = dyn Source + 'a;
    const NAME: &'static str = "Databricks";
    const AROUND: usize = guard::LENGTH;

    fn column(
        source: &Self::Source<'_>,
        dataset: DatasetId,
        column: &Ident,
    ) -> Option<(Name, Type)> {
        let it = source.column(dataset, column)?;
        Some((it.name, it.column_type))
    }

    fn field(source: &Self::Source<'_>, field: FieldId) -> Option<Name> {
        source.field(field)
    }

    fn metric(source: &Self::Source<'_>, metric: DatasetMetricId) -> Option<Name> {
        source.metric(metric)
    }

    /// No page gives the type of `MEASURE`, so it is not relied on.
    fn metric_value(value: Value) -> Value {
        Value {
            sql: format!("MEASURE({})", value.sql),
            is_type_certain: false,
            ..value
        }
    }

    fn write_name(name: &Name) -> Result<String, NameError> {
        super::write_name(name)
    }

    fn column_value(sql: String, column_type: Type) -> Option<Value> {
        if column_type == Type::Null || column_type.checked().is_err() {
            return None;
        }
        if column_type == Type::Char {
            return Some(text::without_padding(&Value::new(sql, Type::Text)));
        }
        let error = if column_type.is_floating() {
            Error::Floating
        } else {
            Error::None
        };
        Some(Value {
            error,
            ..Value::new(sql, column_type)
        })
    }

    fn literal(walk: &mut Walk<'_>, it: &Literal, at: At<'_>) -> Made {
        walk.literal(it, at)
    }

    fn typed_literal(walk: &mut Walk<'_>, it: &TypedLiteral, at: At<'_>) -> Made {
        walk.typed_literal(it, at)
    }

    fn sign(walk: &mut Walk<'_>, it: &Sign) -> Made {
        walk.sign(it)
    }

    fn chain(walk: &mut Walk<'_>, it: &Chain, part: &Expr) -> Made {
        walk.chain(it, part)
    }

    fn like(walk: &mut Walk<'_>, it: &Like) -> Made {
        walk.like(it)
    }

    fn call(walk: &mut Walk<'_>, it: &Call, part: &Expr) -> Made {
        walk.call(it, part)
    }

    fn cast(walk: &mut Walk<'_>, it: &Cast, part: &Expr) -> Made {
        walk.cast(it, part)
    }

    fn extract(walk: &mut Walk<'_>, it: &Extract, at: At<'_>) -> Made {
        walk.extract(it, at)
    }

    fn position(walk: &mut Walk<'_>, needle: &Expr, haystack: &Expr) -> Made {
        walk.position(needle, haystack)
    }

    fn not_a_field(value_type: Type) -> Option<&'static str> {
        (value_type == Type::Ungroupable)
            .then_some("a field of a Metric View cannot have a type that cannot be grouped by")
    }

    fn one_type(
        walk: &mut Walk<'_>,
        operands: Vec<Operand<'_>>,
        used: Use,
    ) -> Made<(Vec<Value>, Type)> {
        walk.one_type(operands, used)
    }
}
