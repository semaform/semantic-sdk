//! Functions that every dialect writes alike.

use semaform_expr::{DatePart, Expr, Target};

use super::dialect::{Dialect, Use};
use super::value::Value;
use super::walk::{At, Made, Operand, Walk};

impl<D: Dialect> Walk<'_, D> {
    pub(crate) fn null_if(&mut self, operands: Vec<Operand<'_, D>>) -> Made<Value<D>> {
        let result = operands.first().map(|it| it.0.clone());
        let values = self.comparable(operands)?;
        let (Some(result), [first, second]) = (result, values.as_slice()) else {
            return Ok(Value::null());
        };
        let (sql, kept) = if result.value_type == first.value_type {
            (format!("NULLIF({}, {})", first.sql, second.sql), first)
        } else {
            // It gives the first one as it is, and not as it is compared.
            let (a, b) = (first.operand(), second.operand());
            let sql = format!("CASE WHEN {a} = {b} THEN NULL ELSE {} END", result.sql);
            (sql, &result)
        };
        Ok(Value {
            is_type_certain: false,
            is_never_null: false,
            ..Value::of(sql, kept.value_type, &[kept]).chosen_by(&values)
        })
    }

    pub(crate) fn coalesce(&mut self, operands: Vec<Operand<'_, D>>) -> Made<Value<D>> {
        let (mut values, value_type) = D::one_type(self, operands, Use::Result)?;
        if values.len() == 1
            && let Some(value) = values.pop()
        {
            return Ok(value);
        }
        let sql: Vec<_> = values.iter().map(|it| it.sql.as_str()).collect();
        let sql = format!("COALESCE({})", sql.join(", "));
        Ok(Value {
            is_type_certain: false,
            is_never_null: values.iter().any(|it| it.is_never_null),
            ..Value::of(sql, value_type, &values.iter().collect::<Vec<_>>())
        })
    }

    /// Refuses a call, and reports what is wrong inside too.
    pub(crate) fn not_portable(
        &mut self,
        items: &[Expr],
        at: At<'_>,
        message: &str,
    ) -> Made<Value<D>> {
        let _ = self.values(items);
        Err(self.no_equivalent(at, message))
    }

    pub(crate) fn unit(&mut self, item: &Expr, at: At<'_>) -> Made<&'static str> {
        let unit = match self.names.target(item) {
            Some(Target::DatePart(it)) => match it {
                DatePart::Year => Some("year"),
                DatePart::Quarter => Some("quarter"),
                DatePart::Month => Some("month"),
                DatePart::Week => Some("week"),
                DatePart::Day => Some("day"),
                DatePart::Hour => Some("hour"),
                DatePart::Minute => Some("minute"),
                DatePart::Second => Some("second"),
                _ => None,
            },
            _ => None,
        };
        unit.ok_or_else(|| self.no_equivalent(at, "a unit of time that is not known here"))
    }
}

/// One of two results.
pub(crate) fn chosen<D: Dialect>(
    sql: String,
    value_type: D::Type,
    results: &[Value<D>],
    test: Value<D>,
) -> Value<D> {
    Value {
        is_type_certain: false,
        ..Value::of(sql, value_type, &results.iter().collect::<Vec<_>>()).chosen_by(&[test])
    }
}
