//! Aggregates.

use semaform_expr::{Arguments, ArithmeticOp, Call, Direction, Expr, ExprKind, Function, Literal};

use super::arithmetic::{Problem, Side, calculate, signed};
use super::cast::typed_null;
use super::number::MAX_SCALE;
use super::quotient::{Rounding, round};
use super::types::Type;
use super::value::Value;
use super::walk::{At, Made, Walk};
use crate::shared::dialect::Kind;
use crate::shared::error::Error;
use crate::shared::exact::{Digits, MAX_DIGITS, Number};

/// How the deviation is taken.
#[derive(Clone, Copy)]
enum Deviation {
    Sample,
    Population,
}

impl Walk<'_> {
    /// Writes an aggregate, or gives `None` if the function is none.
    pub(super) fn aggregate(
        &mut self,
        function: Function,
        call: &Call,
        at: At<'_>,
    ) -> Option<Made> {
        Some(match function {
            Function::Sum => self.sum(call, at),
            Function::Count => self.count(call, at),
            Function::Avg => self.average(call, at),
            Function::Min => self.extreme_of_rows("MIN", call, at),
            Function::Max => self.extreme_of_rows("MAX", call, at),
            Function::Stddev => self.deviation(Deviation::Sample, call, at),
            Function::StddevPop => self.deviation(Deviation::Population, call, at),
            Function::Variance => self.variance(Deviation::Sample, call, at),
            Function::VarPop => self.variance(Deviation::Population, call, at),
            Function::Median => self.median(call, at),
            Function::PercentileDisc => self.percentile(call, at),
            Function::PercentileCont => {
                // Reports what is wrong inside too.
                let _ = self.sorted(call, at);
                let message = "Snowflake does not document how many digits the result has";
                Err(self.no_equivalent(at, message))
            }
            Function::ApproxCountDistinct => self.approximate_count(call, at),
            Function::ApproxPercentile => self.approximate_percentile(call, at),
            _ => return None,
        })
    }

    /// The arguments, and whether they are `DISTINCT`.
    fn arguments<'c>(&mut self, call: &'c Call, at: At<'_>) -> Made<(&'c [Expr], bool)> {
        match &call.arguments {
            Arguments::Ordinary(items) => Ok((items.as_slice(), false)),
            Arguments::Distinct { items, .. } => Ok((items.as_slice(), true)),
            _ => Err(self.not_written(call, at)),
        }
    }

    /// The only argument, which is not `DISTINCT`, for the rows of the filter.
    fn argument<'c>(&mut self, call: &'c Call, at: At<'_>) -> Made<(Value, &'c Expr)> {
        match self.arguments(call, at)? {
            ([item], false) => Ok((self.filtered(call, item)?, item)),
            _ => Err(self.not_written(call, at)),
        }
    }

    /// The only argument, which is a number, and also the literal that it is.
    fn numbers<'c>(
        &mut self,
        call: &'c Call,
        at: At<'_>,
    ) -> Made<(Value, &'c Expr, Option<Number>)> {
        let ([item], false) = self.arguments(call, at)? else {
            return Err(self.not_written(call, at));
        };
        let (value, literal) = self.of_rows_kept(call, item)?;
        self.need_number(&value, item)?;
        Ok((value, item, literal))
    }

    fn need_number(&mut self, value: &Value, item: &Expr) -> Made<()> {
        if value.value_type.is_number() {
            return Ok(());
        }
        Err(self.wrong_type(item.into(), value.value_type, "a number"))
    }

    /// A value for each row that the filter lets through, and null for the others. Snowflake
    /// documents no `FILTER`, and these aggregates ignore nulls.
    fn filtered(&mut self, call: &Call, item: &Expr) -> Made {
        self.of_rows_kept(call, item).map(|it| it.0)
    }

    /// The same, and also the number that is given for each row, if it is a literal.
    fn of_rows_kept(&mut self, call: &Call, item: &Expr) -> Made<(Value, Option<Number>)> {
        let value = self.value(item).and_then(|it| match it.value_type {
            Type::Null => Err(self.wrong_type(item.into(), Type::Null, "a value with a type")),
            _ => Ok(it),
        });
        let literal = value.as_ref().ok().and_then(Value::number_literal);
        let value = self.filter(call, value)?;
        Ok((value, literal.map(|it| it.0)))
    }

    fn filter(&mut self, call: &Call, value: Made) -> Made {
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

    fn sum(&mut self, call: &Call, at: At<'_>) -> Made {
        let (items, is_distinct) = self.arguments(call, at)?;
        let [item] = items else {
            return Err(self.not_written(call, at));
        };
        let value = self.filtered(call, item)?;
        self.need_number(&value, item)?;
        self.summable(&value, item)?;
        if is_distinct {
            self.exact(&value, item.into())?;
        }
        Ok(sum_of(&value, is_distinct))
    }

    /// Each row would add to the error of a sum.
    fn summable(&mut self, value: &Value, item: &Expr) -> Made<()> {
        if !matches!(value.error, Error::AtMost(_)) {
            return Ok(());
        }
        let text = self.text(item.into());
        // Sums of this have enough digits, and the error is gone.
        let hint = round(value.clone(), 10, Rounding::HalfAway).ok();
        let hint = hint.map(|_| format!("round each row, as in `ROUND({text}, 10)`"));
        let problem = Problem::Inexact(Side::Left);
        Err(self.not_calculated(problem, item.into(), item.into(), item.into(), hint))
    }

    fn count(&mut self, call: &Call, at: At<'_>) -> Made {
        if let Arguments::Star(_) = call.arguments {
            let Some(filter) = &call.filter else {
                return Ok(count_of("*", &[]));
            };
            let filter = self.condition(&filter.predicate)?;
            let sql = format!("CASE WHEN {} THEN 1 END", filter.sql);
            return Ok(count_of(&sql, &[&filter]));
        }
        let (items, is_distinct) = self.arguments(call, at)?;
        let [item] = items else {
            return Err(self.not_written(call, at));
        };
        // Nulls of any type are not counted.
        let value = self.value(item).map(|it| match it.value_type {
            Type::Null => typed_null(&it, Type::Text),
            _ => it,
        });
        let value = self.filter(call, value)?;
        if !is_distinct {
            return Ok(count_of(&value.sql, &[&value]));
        }
        let value = self.ordered(value, item)?;
        Ok(count_of(&format!("DISTINCT {}", value.sql), &[&value]))
    }

    /// A value that is compared with those of other rows.
    fn ordered(&mut self, value: Value, item: &Expr) -> Made {
        self.exact(&value, item.into())?;
        self.comparable_rows(value, item)
    }

    /// A value whose type has a documented order. Of timestamps with an offset, two can be
    /// equal and still differ.
    fn comparable_rows(&mut self, value: Value, item: &Expr) -> Made {
        self.one_type(vec![(value.clone(), item.into())], false)?;
        Ok(value)
    }

    fn extreme_of_rows(&mut self, name: &str, call: &Call, at: At<'_>) -> Made {
        let (value, item) = self.argument(call, at)?;
        let value = self.comparable_rows(value, item)?;
        Ok(of_rows(
            format!("{name}({})", value.sql),
            value.value_type,
            &value,
        ))
    }

    /// Snowflake does not document the digits of `AVG`, so this divides.
    fn average(&mut self, call: &Call, at: At<'_>) -> Made {
        let (value, item, literal) = self.numbers(call, at)?;
        self.summable(&value, item)?;
        if value.value_type == Type::Float {
            return Ok(of_rows(format!("AVG({})", value.sql), Type::Float, &value));
        }
        let count = count_of(&value.sql, &[&value]);
        let Some(digits) = count.value_type.digits() else {
            return Err(self.not_written(call, at));
        };
        let count = count.with_digits(digits);
        let zero = Value::number(Number::whole(0), false).with_digits(digits);
        let count = Value {
            is_type_certain: false,
            is_never_null: false,
            ..Value::of(
                format!("NULLIF({}, {})", count.sql, zero.sql),
                count.value_type,
                &[&count],
            )
        };
        let made = self.calculated(ArithmeticOp::Divide, sum_of(&value, false), count, item, at)?;
        self.with_room(made, literal, at)
    }

    /// The sum of both middle values, divided by 2. They are the same for an odd count.
    fn median(&mut self, call: &Call, at: At<'_>) -> Made {
        let (value, item, literal) = self.numbers(call, at)?;
        if value.value_type == Type::Float {
            return Ok(of_rows(
                format!("MEDIAN({})", value.sql),
                Type::Float,
                &value,
            ));
        }
        let value = self.ordered(value, item)?;
        // The sum of the two middle values.
        let twice = literal.map(Number::doubled);
        if let Some(None) = twice {
            return Err(self.too_wide(at, None));
        }
        let lower = percentile_of("0.5", &value);
        let upper = percentile_of("0.5", &signed(value, true));
        let sum = self.calculated(ArithmeticOp::Subtract, lower, upper, item, at)?;
        let two = Value::number(Number::whole(2), false);
        let made = self.calculated(ArithmeticOp::Divide, sum, two, item, at)?;
        self.with_room(made, twice.flatten(), at)
    }

    /// Refuses the aggregate of a literal with so many digits that it would always fail.
    fn with_room(&mut self, made: Value, number: Option<Number>, at: At<'_>) -> Made {
        let size = number.map(|it| it.digits().before);
        let room = made.value_type.digits().map(|it| it.before);
        match (size, room) {
            (Some(size), Some(room)) if size > room => Err(self.too_wide(at, None)),
            _ => Ok(made),
        }
    }

    fn calculated(
        &mut self,
        op: ArithmeticOp,
        left: Value,
        right: Value,
        item: &Expr,
        at: At<'_>,
    ) -> Made {
        calculate(op, left, right)
            .map_err(|it| self.not_calculated(it, at, item.into(), item.into(), None))
    }

    fn deviation(&mut self, which: Deviation, call: &Call, at: At<'_>) -> Made {
        let (value, item, _) = self.numbers(call, at)?;
        let value = self.double(value, item.into())?;
        let name = match which {
            Deviation::Sample => "STDDEV_SAMP",
            Deviation::Population => "STDDEV_POP",
        };
        let made = of_rows(format!("{name}({})", value.sql), Type::Float, &value);
        Ok(Value {
            is_float_by_function: true,
            ..made
        })
    }

    /// The digits of Snowflake's own variance are not documented.
    fn variance(&mut self, which: Deviation, call: &Call, at: At<'_>) -> Made {
        let deviation = self.deviation(which, call, at)?;
        let sql = format!("{0} * {0}", deviation.sql);
        Ok(Value {
            is_operator: true,
            ..Value::of(sql, Type::Float, &[&deviation])
        })
    }

    /// What `WITHIN GROUP` sorts by, for the rows of the filter, and whether it goes down.
    fn sorted<'c>(&mut self, call: &'c Call, at: At<'_>) -> Made<(Value, &'c Expr, bool)> {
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

    /// A literal from 0 to 1, as it is written.
    fn fraction(&mut self, item: &Expr) -> Made<Number> {
        let number = match item.kind() {
            ExprKind::Literal(Literal::Number(text)) => Number::parse(text, MAX_SCALE),
            _ => None,
        };
        number.ok_or_else(|| {
            let message = "Snowflake needs a literal here";
            self.no_equivalent(item.into(), message)
        })
    }

    fn percentile(&mut self, call: &Call, at: At<'_>) -> Made {
        let (value, item, is_down) = self.sorted(call, at)?;
        let ([fraction], false) = self.arguments(call, at)? else {
            return Err(self.not_written(call, at));
        };
        let fraction = self.fraction(fraction)?;
        if is_down {
            let message = "Snowflake does not document `DESC` for this";
            return Err(self.no_equivalent(at, message));
        }
        // Nulls are ignored, so it does not matter where they would be.
        let value = self.ordered(value, item)?;
        Ok(percentile_of(&fraction.to_string(), &value))
    }

    fn approximate_count(&mut self, call: &Call, at: At<'_>) -> Made {
        let (value, item) = self.argument(call, at)?;
        let value = self.ordered(value, item)?;
        self.no_filter(call, at)?;
        Ok(Value {
            error: Error::Estimate,
            ..of_rows(
                format!("APPROX_COUNT_DISTINCT({})", value.sql),
                Type::COUNT,
                &value,
            )
        })
    }

    fn approximate_percentile(&mut self, call: &Call, at: At<'_>) -> Made {
        let ([item, fraction], false) = self.arguments(call, at)? else {
            return Err(self.not_written(call, at));
        };
        let value = self.filtered(call, item)?;
        self.need_number(&value, item)?;
        let number = self.fraction(fraction)?;
        if number == Number::whole(1) {
            let message = "Snowflake takes only less than 1 here";
            return Err(self.no_equivalent(fraction.into(), message));
        }
        self.no_filter(call, at)?;
        let value = self.double(value, item.into())?;
        let sql = format!("APPROX_PERCENTILE({}, {number})", value.sql);
        Ok(Value {
            error: Error::Estimate,
            is_float_by_function: true,
            ..of_rows(sql, Type::Float, &value)
        })
    }

    fn no_filter(&mut self, call: &Call, at: At<'_>) -> Made<()> {
        if call.filter.is_none() {
            return Ok(());
        }
        let message = "Snowflake does not document that this ignores nulls, which a `FILTER` needs";
        Err(self.no_equivalent(at, message))
    }

    /// What gives the exact number instead of an estimate.
    pub(super) fn exact_instead(&self, at: At<'_>) -> String {
        if let At::Part(part) = at
            && let ExprKind::Call(call) = part.kind()
            && Function::named(&call.name.value) == Some(Function::ApproxCountDistinct)
            && let Arguments::Ordinary(items) = &call.arguments
            && let [item] = items.as_slice()
            && call.filter.is_none()
        {
            let text = self.text(item.into());
            return format!("count exactly, with `COUNT(DISTINCT {text})`");
        }
        "use `COUNT(DISTINCT …)`, or a percentile that is not an estimate".to_owned()
    }
}

/// An aggregate of these values, which is null without rows.
fn of_rows(sql: String, value_type: Type, value: &Value) -> Value {
    Value {
        is_type_certain: false,
        is_never_null: false,
        has_aggregate: true,
        ..Value::of(sql, value_type, &[value])
    }
}

fn sum_of(value: &Value, is_distinct: bool) -> Value {
    let distinct = if is_distinct { "DISTINCT " } else { "" };
    let value_type = match value.value_type.digits() {
        Some(digits) => Type::number(Digits {
            before: MAX_DIGITS.saturating_sub(digits.after),
            ..digits
        }),
        None => value.value_type,
    };
    of_rows(format!("SUM({distinct}{})", value.sql), value_type, value)
}

/// A count is exact, whatever it counts.
fn count_of(counted: &str, operands: &[&Value]) -> Value {
    Value {
        is_type_certain: false,
        is_never_null: true,
        has_aggregate: true,
        error: Error::None,
        is_float_by_function: false,
        ..Value::of(format!("COUNT({counted})"), Type::COUNT, operands)
    }
}

fn percentile_of(fraction: &str, value: &Value) -> Value {
    let sql = format!(
        "PERCENTILE_DISC({fraction}) WITHIN GROUP (ORDER BY {})",
        value.sql
    );
    of_rows(sql, value.value_type, value)
}
