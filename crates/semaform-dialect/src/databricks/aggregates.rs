//! Aggregates.

use semaform_expr::{Arguments, ArithmeticOp, Call, Direction, Expr, ExprKind, Function, Literal};

use super::arithmetic::{calculate, double, with_plan};
use super::cast::typed_null;
use super::number::{self, MAX_SCALE, Plan};
use super::rounding::{Rounding, round};
use super::types::Type;
use super::value::{Value, cast};
use super::write::{At, Made, Walk};
use crate::refusal::Code;
use crate::shared::dialect::{Kind, Use};
use crate::shared::error::Error;
use crate::shared::exact::{Digits, KEPT, Number, ROOM};
use crate::shared::problems::{DOUBLE_DIGITS, Problem, Side};

/// The most digits that a sum has by the page of Databricks and by Spark.
const SUM_DIGITS: u8 = 31;
/// A sum has this many digits more than what it adds.
const MORE_DIGITS: u8 = 10;
/// So that a sum has 15 digits before the point.
const LEAST_BEFORE: u8 = 5;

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
            Function::Stddev => self.deviation("STDDEV_SAMP", 1, call, at),
            Function::StddevPop => self.deviation("STDDEV_POP", 0, call, at),
            Function::Variance => self.deviation("VAR_SAMP", 1, call, at),
            Function::VarPop => self.deviation("VAR_POP", 0, call, at),
            Function::Median => self.median(call, at),
            Function::PercentileDisc => self.percentile(call, at),
            Function::PercentileCont => self.interpolated(call, at),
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

    /// A value for each row that the filter lets through, and null for the others. Databricks has
    /// no `FILTER` for `PERCENTILE_DISC`, and all aggregates here ignore nulls.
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
        let (value, literal) = self.of_rows_kept(call, item)?;
        self.need_number(&value, item)?;
        self.summable(&value, item)?;
        if is_distinct {
            self.exact(&value, item.into())?;
        }
        self.with_room(sum_of(value, is_distinct), literal, at)
    }

    /// Each row would add to the error of a sum, and its digits need room.
    fn summable(&mut self, value: &Value, item: &Expr) -> Made<()> {
        let at = At::Part(item);
        let text = self.text(at);
        let rounded = |digits: i8| {
            let made = round(value.clone(), digits, Rounding::HalfAway).ok()?;
            let made = made.value_type.digits()?;
            has_room_for_sum(made)
                .then(|| format!("round each row, as in `ROUND({text}, {digits})`"))
        };
        if matches!(value.error, Error::AtMost(_)) {
            // Sums of this have enough digits, and the error is gone.
            let hint = rounded(10);
            return Err(self.not_calculated(Problem::Inexact(Side::Left), at, at, at, hint));
        }
        match value.value_type.digits() {
            Some(digits) if !has_room_for_sum(digits) => {
                let hint = (2..=10).rev().find_map(rounded);
                let hint = hint.or_else(|| {
                    let is_double = value.error == Error::None;
                    is_double
                        .then(|| format!("accept floating point with `CAST({text} AS DOUBLE)`"))
                });
                let message = format!(
                    "`{}` has {} digits after the point, and a sum in Databricks can have 16",
                    self.short(at),
                    digits.after
                );
                Err(self.refuse(at, Code::WrongType, message, hint))
            }
            _ => Ok(()),
        }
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
        self.one_type(vec![(value.clone(), item.into())], Use::Result)?;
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

    /// No page says how many digits the `AVG` of a `DECIMAL` has, so this divides.
    fn average(&mut self, call: &Call, at: At<'_>) -> Made {
        let (value, item, literal) = self.numbers(call, at)?;
        self.summable(&value, item)?;
        if value.value_type.is_floating() {
            return Ok(of_doubles("AVG", value));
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
        let made = self.calculated(ArithmeticOp::Divide, sum_of(value, false), count, item, at)?;
        let mut made = self.with_room(made, literal, at)?;
        if literal.is_some_and(|it| it.digits().before > ROOM) {
            // Rounding it by its operands would not know how many digits they need.
            made.quotient = None;
        }
        Ok(made)
    }

    /// The sum of both middle values, divided by 2. They are the same for an odd count.
    fn median(&mut self, call: &Call, at: At<'_>) -> Made {
        let (value, item, _) = self.numbers(call, at)?;
        if value.value_type.is_floating() {
            return Ok(of_doubles("MEDIAN", value));
        }
        let value = self.ordered(value, item)?;
        let digits = self.kept_by_double(&value, item)?;
        let made = half_of_both(&value, digits);
        made.map_err(|it| self.not_calculated(it, at, item.into(), item.into(), None))
    }

    /// The digits of a number that comes back from `PERCENTILE_DISC` unchanged, which gives a
    /// `DOUBLE`.
    fn kept_by_double(&mut self, value: &Value, item: &Expr) -> Made<Digits> {
        match value.value_type.digits() {
            Some(digits) if digits.precision() <= DOUBLE_DIGITS => Ok(digits),
            Some(_) => Err(self.too_precise(item.into())),
            None => Err(self.wrong_type(item.into(), value.value_type, "a number")),
        }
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

    /// No page says what these give for no rows, or for one row if they are of a sample.
    fn deviation(&mut self, name: &str, more_than: u8, call: &Call, at: At<'_>) -> Made {
        let (value, item, _) = self.numbers(call, at)?;
        let value = self.double(value, item.into())?;
        let sql = format!("{name}({})", value.sql);
        let made = of_rows(guarded(&sql, &value, more_than), Type::Double, &value);
        Ok(Value {
            is_float_by_function: true,
            ..made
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
        let number = number.filter(|it| it.is_at_most_one());
        number.ok_or_else(|| {
            let message = "Databricks needs a literal from 0 to 1 here";
            self.no_equivalent(item.into(), message)
        })
    }

    fn percentile(&mut self, call: &Call, at: At<'_>) -> Made {
        let (value, item, is_down) = self.sorted(call, at)?;
        let ([fraction], false) = self.arguments(call, at)? else {
            return Err(self.not_written(call, at));
        };
        let number = self.fraction(fraction)?;
        if !is_safe_fraction(number) {
            let message = format!("Databricks could take the next row for {number}");
            let is_possible = value.value_type.is_number() && double(value, Side::Left).is_ok();
            let hint =
                is_possible.then(|| "use `PERCENTILE_CONT`, which is between two rows".to_owned());
            return Err(self.refuse(fraction.into(), Code::NoEquivalent, message, hint));
        }
        self.need_number(&value, item)?;
        let value = self.ordered(value, item)?;
        if value.value_type.is_floating() {
            let value = value.into_double();
            let sql = percentile_of("PERCENTILE_DISC", number, &value, is_down);
            return Ok(of_rows(guarded(&sql, &value, 0), Type::Double, &value));
        }
        let digits = self.kept_by_double(&value, item)?;
        let sql = percentile_of("PERCENTILE_DISC", number, &value, is_down);
        let sql = guarded(&cast(&sql, digits), &value, 0);
        Ok(of_rows(sql, Type::decimal(digits), &value))
    }

    fn interpolated(&mut self, call: &Call, at: At<'_>) -> Made {
        let (value, item, is_down) = self.sorted(call, at)?;
        let ([fraction], false) = self.arguments(call, at)? else {
            return Err(self.not_written(call, at));
        };
        let number = self.fraction(fraction)?;
        self.need_number(&value, item)?;
        let value = self.double(value, item.into())?;
        let sql = percentile_of("PERCENTILE_CONT", number, &value, is_down);
        Ok(Value {
            is_float_by_function: true,
            ..of_rows(guarded(&sql, &value, 0), Type::Double, &value)
        })
    }

    fn approximate_count(&mut self, call: &Call, at: At<'_>) -> Made {
        let (value, item) = self.argument(call, at)?;
        let value = self.ordered(value, item)?;
        let sql = format!(
            "CASE WHEN COUNT({0}) > 0 THEN APPROX_COUNT_DISTINCT({0}) ELSE 0 END",
            value.sql
        );
        Ok(Value {
            error: Error::Estimate,
            is_never_null: true,
            ..of_rows(sql, Type::COUNT, &value)
        })
    }

    fn approximate_percentile(&mut self, call: &Call, at: At<'_>) -> Made {
        let ([item, fraction], false) = self.arguments(call, at)? else {
            return Err(self.not_written(call, at));
        };
        let value = self.filtered(call, item)?;
        self.need_number(&value, item)?;
        let number = self.fraction(fraction)?;
        let value = self.double(value, item.into())?;
        // Its page does not give the type.
        let sql = format!("CAST(APPROX_PERCENTILE({}, {number}) AS DOUBLE)", value.sql);
        Ok(Value {
            error: Error::Estimate,
            is_float_by_function: true,
            ..of_rows(guarded(&sql, &value, 0), Type::Double, &value)
        })
    }
}

/// An aggregate of these values, which is null without rows.
fn of_rows(sql: String, value_type: Type, value: &Value) -> Value {
    Value {
        is_type_certain: value_type.digits().is_none(),
        is_never_null: false,
        has_aggregate: true,
        ..Value::of(sql, value_type, &[value])
    }
}

/// An aggregate whose page says that it is null without rows.
fn of_doubles(name: &str, value: Value) -> Value {
    let value = value.into_double();
    of_rows(format!("{name}({})", value.sql), Type::Double, &value)
}

/// Null unless there are more values than this.
fn guarded(sql: &str, value: &Value, more_than: u8) -> String {
    format!(
        "CASE WHEN COUNT({}) > {more_than} THEN {sql} END",
        value.sql
    )
}

fn digits_to_sum(digits: Digits) -> Digits {
    Digits {
        before: digits.before.max(LEAST_BEFORE),
        ..digits
    }
}

fn has_room_for_sum(digits: Digits) -> bool {
    digits.after <= SUM_DIGITS.saturating_sub(MORE_DIGITS + LEAST_BEFORE)
}

fn sum_of(value: Value, is_distinct: bool) -> Value {
    let distinct = if is_distinct { "DISTINCT " } else { "" };
    let Some(digits) = value.value_type.digits() else {
        let value = value.into_double();
        let sql = format!("SUM({distinct}{})", value.sql);
        return of_rows(sql, Type::Double, &value);
    };
    let enough = digits_to_sum(digits);
    let value = if enough == digits && !value.value_type.is_integer() {
        value
    } else {
        value.with_digits(enough)
    };
    let precision = enough
        .precision()
        .saturating_add(MORE_DIGITS)
        .min(SUM_DIGITS);
    let result = Digits {
        before: precision.saturating_sub(enough.after),
        ..enough
    };
    of_rows(
        format!("SUM({distinct}{})", value.sql),
        Type::decimal(result),
        &value,
    )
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

fn percentile_of(name: &str, fraction: Number, value: &Value, is_down: bool) -> String {
    let direction = if is_down { " DESC" } else { "" };
    format!(
        "{name}({fraction}) WITHIN GROUP (ORDER BY {}{direction})",
        value.sql
    )
}

fn half_of_both(value: &Value, digits: Digits) -> Result<Value, Problem> {
    let half = Number {
        digits: 5,
        scale: 1,
    };
    let middle = |is_down| {
        let sql = percentile_of("PERCENTILE_DISC", half, value, is_down);
        let made = of_rows(cast(&sql, digits), Type::decimal(digits), value);
        Value {
            is_type_certain: true,
            ..made
        }
    };
    let sum = calculate(ArithmeticOp::Add, middle(false), middle(true))?;
    let before = digits.before.saturating_add(1);
    // Half of a number has one digit more after the point.
    let after = digits.after.saturating_add(1).max(KEPT);
    let kept = number::digits_of(before, after).ok_or(Problem::TooWide)?;
    let two = Value::number(Number::whole(2), false);
    let plan = Plan {
        left: kept,
        right: two.value_type.digits().ok_or(Problem::Unknown)?,
        result: kept,
        is_rounded: true,
    };
    let made = with_plan(ArithmeticOp::Divide, sum, two, plan)?;
    Ok(of_rows(
        guarded(&made.sql, value, 0),
        made.value_type,
        &made,
    ))
}

/// Whether the row for this fraction is the same when the count is multiplied in floating
/// point, as Spark does, for up to 10^12 rows.
///
/// It is if the `DOUBLE` is off by at most the fraction 2^-54 of itself, and has at most three
/// digits after the point: then a product that should be whole is rounded to that, and any
/// other is too far from a whole number.
pub(super) fn is_safe_fraction(fraction: Number) -> bool {
    const LONGEST: u8 = 3;
    /// Those of an `f64`.
    const FRACTION_BITS: u32 = 52;
    const BIAS: u32 = 1075;
    if fraction.scale > LONGEST || !fraction.is_at_most_one() {
        return false;
    }
    if fraction.is_zero() {
        return true;
    }
    let Ok(nearest) = fraction.to_string().parse::<f64>() else {
        return false;
    };
    // It is `mantissa / 2^shift`, and from 0.001 to 1.
    let bits = nearest.to_bits();
    let mantissa = u128::from(bits & ((1 << FRACTION_BITS) - 1) | 1 << FRACTION_BITS);
    let exponent = u32::try_from(bits >> FRACTION_BITS).unwrap_or(BIAS);
    let shift = BIAS.saturating_sub(exponent);
    let one = 10_u128.pow(fraction.scale.into());
    let (found, wanted) = (mantissa * one, fraction.digits << shift);
    found.abs_diff(wanted) << (FRACTION_BITS + 2) <= wanted
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn is_safe(text: &str) -> bool {
        is_safe_fraction(Number::parse(text, MAX_SCALE).expect("a number"))
    }

    #[test]
    fn fractions_are_safe_or_refused() {
        for it in [
            "0", "0.01", "0.05", "0.1", "0.25", "0.5", "0.75", "0.9", "0.95", "0.99", "0.999", "1",
        ] {
            assert!(is_safe(it), "{it}");
        }
        for it in ["0.07", "0.14", "0.55", "0.7", "0.9999", "1.5"] {
            assert!(!is_safe(it), "{it}");
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(200_000))]

        #[test]
        fn a_safe_fraction_gives_the_exact_row(
            thousandths in 1..=1000_u128,
            count in prop_oneof![1..=1_000_u128, 1..=1_000_000_000_000_u128],
            is_multiple in any::<bool>(),
        ) {
            // Where the product is whole, being off by a little is another row.
            let count = if is_multiple { (count / 1000 + 1) * 1000 } else { count };
            let count = count.min(1_000_000_000_000);
            let text = format!("{}.{:03}", thousandths / 1000, thousandths % 1000);
            if is_safe(&text) {
                let fraction: f64 = text.parse().expect("a number");
                let row = (count as f64 * fraction).ceil();
                prop_assert_eq!(row as u128, (count * thousandths).div_ceil(1000), "{}", text);
            }
        }
    }
}
