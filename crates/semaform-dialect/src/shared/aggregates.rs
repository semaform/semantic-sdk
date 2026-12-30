//! What aggregates are given: their arguments, `FILTER` and `WITHIN GROUP`.

use semaform_expr::{Arguments, Call, Direction, Expr};

use super::dialect::{Dialect, Kind, Use};
use super::exact::Number;
use super::value::Value;
use super::walk::{At, Made, Stop, Walk};

impl<D: Dialect> Walk<'_, D> {
    /// The arguments, and whether they are `DISTINCT`.
    pub(crate) fn arguments<'c>(&mut self, call: &'c Call, at: At<'_>) -> Made<(&'c [Expr], bool)> {
        match &call.arguments {
            Arguments::Ordinary(items) => Ok((items.as_slice(), false)),
            Arguments::Distinct { items, .. } => Ok((items.as_slice(), true)),
            _ => Err(self.not_written(call, at)),
        }
    }

    /// The only argument, which is not `DISTINCT`, for the rows of the filter.
    pub(crate) fn argument<'c>(
        &mut self,
        call: &'c Call,
        at: At<'_>,
    ) -> Made<(Value<D>, &'c Expr)> {
        match self.arguments(call, at)? {
            ([item], false) => Ok((self.filtered(call, item)?, item)),
            _ => Err(self.not_written(call, at)),
        }
    }

    /// A value for each row that the filter lets through, and null for the others. No dialect here
    /// has a `FILTER` for all aggregates, and all of them ignore nulls.
    pub(crate) fn filtered(&mut self, call: &Call, item: &Expr) -> Made<Value<D>> {
        self.of_rows_kept(call, item).map(|it| it.0)
    }

    /// The same, and also the number that is given for each row, if it is a literal.
    pub(crate) fn of_rows_kept(
        &mut self,
        call: &Call,
        item: &Expr,
    ) -> Made<(Value<D>, Option<Number>)> {
        let value = self.value(item).and_then(|it| {
            if it.value_type == D::Type::NULL {
                return Err(self.wrong_type(item.into(), it.value_type, "a value with a type"));
            }
            Ok(it)
        });
        let literal = value.as_ref().ok().and_then(Value::number_literal);
        let value = self.filter(call, value)?;
        Ok((value, literal.map(|it| it.0)))
    }

    pub(crate) fn filter(&mut self, call: &Call, value: Made<Value<D>>) -> Made<Value<D>> {
        let filter = call.filter.as_ref();
        let filter = filter.map(|it| self.condition(&it.predicate)).transpose();
        let (value, filter) = (value?, filter?);
        let Some(filter) = filter else {
            return Ok(value);
        };
        let sql = format!("CASE WHEN {} THEN {} END", filter.sql, value.sql);
        Ok(Value {
            // The only branch gives the type.
            is_type_certain: value.is_type_certain,
            is_never_null: false,
            ..Value::of(sql, value.value_type, &[&value]).chosen_by(&[filter])
        })
    }

    /// A value that is compared with those of other rows.
    pub(crate) fn ordered(&mut self, value: Value<D>, item: &Expr) -> Made<Value<D>> {
        self.exact(&value, item.into())?;
        self.comparable_rows(value, item)
    }

    /// A value whose type has a documented order. Of timestamps with an offset, two can be
    /// equal and still differ.
    pub(crate) fn comparable_rows(&mut self, value: Value<D>, item: &Expr) -> Made<Value<D>> {
        D::one_type(self, vec![(value.clone(), item.into())], Use::Result)?;
        Ok(value)
    }

    /// Refuses the aggregate of a literal with so many digits that it would always fail.
    pub(crate) fn with_room(
        &mut self,
        made: Value<D>,
        number: Option<Number>,
        at: At<'_>,
    ) -> Made<Value<D>> {
        let size = number.map(|it| it.digits().before);
        let room = made.value_type.digits().map(|it| it.before);
        match (size, room) {
            (Some(size), Some(room)) if size > room => Err(self.too_wide(at, None)),
            _ => Ok(made),
        }
    }

    /// What `WITHIN GROUP` sorts by, for the rows of the filter, and whether it goes down.
    pub(crate) fn sorted<'c>(
        &mut self,
        call: &'c Call,
        at: At<'_>,
    ) -> Made<(Value<D>, &'c Expr, bool)> {
        let items = call.within_group.as_ref().map(|it| it.items.as_slice());
        let Some([item]) = items else {
            return Err(self.not_written(call, at));
        };
        let is_down = match item.direction.as_ref().map(|it| it.value) {
            None | Some(Direction::Ascending) => false,
            Some(Direction::Descending) => true,
        };
        Ok((self.filtered(call, &item.expr)?, &item.expr, is_down))
    }

    pub(crate) fn not_written(&mut self, call: &Call, at: At<'_>) -> Stop {
        let name = semaform_expr::excerpt(&call.name.value).to_string();
        self.no_equivalent(at, format!("`{name}` cannot be written for {}", D::NAME))
    }
}
