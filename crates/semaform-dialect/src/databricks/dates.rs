//! Dates and times.
//!
//! `DATE_TRUNC` and `DATEDIFF` with a unit are never written. The first gives a time in the
//! zone of the session, where an hour can be missing. The second counts the time that went by,
//! and the portable language counts the boundaries between both. `DATEADD` with a unit is only
//! written for a `TIMESTAMP_NTZ`, since it gives a `TIMESTAMP` for a `DATE`.

use semaform_expr::{ArithmeticOp, Expr, Extract};

use super::arithmetic::{Calculated, calculate};
use super::functions::{null_of, of_arguments};
use super::quotient::divide_evenly;
use super::types::Type;
use super::value::{Value, cast};
use super::write::{At, Made, Stop, Walk, as_timestamp};
use crate::shared::dialect::Kind;
use crate::shared::exact::Number;
use crate::shared::problems::Problem;

/// What `EXTRACT` gives for a second, without its fraction.
const SECONDS: Type = Type::Decimal {
    precision: 3,
    scale: 0,
};

impl Walk<'_> {
    pub(super) fn extract(&mut self, it: &Extract, at: At<'_>) -> Made {
        self.date_part(&it.field.value, &it.operand, at)
    }

    /// Something with a day, or with a time of day if `with_time`.
    fn moment(&mut self, item: &Expr, with_time: bool) -> Made {
        let value = self.value(item)?;
        match value.value_type {
            Type::Null | Type::Date | Type::Timestamp => Ok(value),
            Type::Time if with_time => Err(self.no_time(item.into())),
            other => {
                Err(self.wrong_type(item.into(), other, "a date or a timestamp without a zone"))
            }
        }
    }

    pub(super) fn date_part(&mut self, name: &str, item: &Expr, at: At<'_>) -> Made {
        let name = name.to_ascii_lowercase();
        let field = match name.as_str() {
            "year" => "YEAR",
            "quarter" => "QUARTER",
            "month" => "MONTH",
            "day" => "DAY",
            "dayofyear" => "DOY",
            "dayofweek" => "DAYOFWEEK_ISO",
            "hour" => "HOUR",
            "minute" => "MINUTE",
            "second" => "SECOND",
            "week" => {
                let message = "the portable language does not say which week a year starts with";
                return Err(self.no_equivalent(at, message));
            }
            _ => {
                let message = "Databricks has no such part of a date as a whole number";
                return Err(self.no_equivalent(at, message));
            }
        };
        let value = self.moment(item, is_time(&name))?;
        // In the zone of a session, midnight can be missing.
        let value = match value.value_type {
            Type::Date if is_time(&name) => as_timestamp(&value),
            _ => value,
        };
        let made = part_of(field, &value);
        Ok(of_arguments(made.sql, made.value_type, &[value]))
    }

    pub(super) fn date_trunc(&mut self, name: &str, item: &Expr, at: At<'_>) -> Made {
        let name = name.to_ascii_lowercase();
        let value = self.moment(item, false)?;
        let is_date = value.value_type != Type::Timestamp;
        let unit = match name.as_str() {
            "year" => "YEAR",
            "quarter" => "QUARTER",
            "month" => "MONTH",
            "week" => "WEEK",
            // A date has no time to cut.
            "day" | "hour" | "minute" | "second" if is_date => return Ok(value),
            "day" => return Ok(as_timestamp(&as_date(&value))),
            "hour" | "minute" | "second" => return self.start_of_time(&name, value, at),
            _ => return Err(self.no_equivalent(at, "a part of a date that is not known here")),
        };
        let mut sql = first_day(&value, unit);
        if !is_date {
            sql = format!("CAST({sql} AS TIMESTAMP_NTZ)");
        }
        let value_type = value.value_type;
        Ok(of_arguments(sql, value_type, &[value]))
    }

    /// The start of an hour, minute or second: midnight and the whole units since then.
    fn start_of_time(&mut self, unit: &str, value: Value, at: At<'_>) -> Made {
        let count = match unit {
            "hour" => part_of("HOUR", &value),
            _ => {
                let count = time_of_day(unit, &value).map_err(|it| self.no_difference(it, at))?;
                Value {
                    // A day has few of them.
                    can_overflow: value.can_overflow,
                    ..self.int(count, 1, at)?
                }
            }
        };
        let midnight = as_timestamp(&as_date(&value));
        let sql = add_units(unit, &count, &midnight);
        Ok(of_arguments(sql, Type::Timestamp, &[value]))
    }

    pub(super) fn date_add(&mut self, unit: &Expr, count: &Expr, item: &Expr, at: At<'_>) -> Made {
        let counted = At::Part(count);
        let unit = self.unit(unit, at);
        let count = self.whole(count);
        let value = self.moment(item, false);
        let (unit, count, value) = (unit?, count?, value?);
        self.added(unit, count, value, counted)
    }

    /// Not in `date_add`, so that nested ones need less of the stack.
    fn added(&mut self, unit: &str, count: Value, value: Value, counted: At<'_>) -> Made {
        let value = match value.value_type {
            Type::Date if is_time(unit) => as_timestamp(&value),
            _ => value,
        };
        if value.value_type == Type::Timestamp {
            let count = self.int(count, 1, counted)?;
            let sql = add_units(unit, &count, &value);
            return Ok(of_arguments(sql, Type::Timestamp, &[value, count]));
        }
        let (name, factor) = match unit {
            "day" => ("DATE_ADD", 1),
            "week" => ("DATE_ADD", 7),
            "month" => ("ADD_MONTHS", 1),
            "quarter" => ("ADD_MONTHS", 3),
            _ => ("ADD_MONTHS", 12),
        };
        let count = self.int(count, factor, counted)?;
        let sql = format!("{name}({}, {})", value.sql, count.sql);
        Ok(of_arguments(sql, value.value_type, &[value, count]))
    }

    pub(super) fn date_diff(&mut self, unit: &Expr, from: &Expr, to: &Expr, at: At<'_>) -> Made {
        let unit = self.unit(unit, at);
        let (from, to) = (self.moment(from, false), self.moment(to, false));
        let (unit, from, to) = (unit?, from?, to?);
        self.difference(unit, [from, to], at)
    }

    /// Not in `date_diff`, so that nested ones need less of the stack.
    fn difference(&mut self, unit: &str, values: [Value; 2], at: At<'_>) -> Made {
        if values.iter().any(|it| it.value_type == Type::Null) {
            return Ok(null_of(Type::COUNT, &values));
        }
        let [from, to] = &values;
        let made = between(unit, from, to);
        let made = made.map_err(|it| self.no_difference(it, at))?;
        Ok(of_arguments(made.sql, Type::COUNT, &values))
    }

    fn no_difference(&mut self, problem: Problem, at: At<'_>) -> Stop {
        self.not_calculated(problem, at, at, at, None)
    }
}

fn is_time(unit: &str) -> bool {
    matches!(unit, "hour" | "minute" | "second")
}

/// `DATEADD` with a unit, to a timestamp, without a guard.
fn add_units(unit: &str, count: &Value, value: &Value) -> String {
    let unit = unit.to_ascii_uppercase();
    format!("DATEADD({unit}, {}, {})", count.sql, value.sql)
}

/// `EXTRACT`, without a guard.
fn part_of(field: &str, value: &Value) -> Value {
    let sql = format!("EXTRACT({field} FROM {})", value.sql);
    if field == "SECOND" {
        return Value::of(format!("FLOOR({sql})"), SECONDS, &[value]);
    }
    Value::of(sql, Type::Int, &[value])
}

/// The day of a date or a timestamp.
fn as_date(value: &Value) -> Value {
    if value.value_type == Type::Date {
        return value.clone();
    }
    Value::of(format!("CAST({} AS DATE)", value.sql), Type::Date, &[value])
}

/// The first day of its year, quarter, month or week, which starts on Monday.
fn first_day(value: &Value, unit: &str) -> String {
    format!("TRUNC({}, '{unit}')", as_date(value).sql)
}

fn times(value: Value, factor: u32) -> Calculated {
    let factor = Value::number(Number::whole(factor), false);
    calculate(ArithmeticOp::Multiply, value, factor)
}

fn plus(left: Value, right: Value) -> Calculated {
    calculate(ArithmeticOp::Add, left, right)
}

/// The boundaries of the unit between two values.
fn between(unit: &str, from: &Value, to: &Value) -> Calculated {
    let count = |sql: String| Value::new(sql, Type::Int);
    let as_count = |it: Value| match Type::COUNT.digits() {
        Some(digits) => it.with_digits(digits),
        None => it,
    };
    // The end comes first.
    let days = |from: &str, to: &str| count(format!("DATEDIFF({to}, {from})"));
    let calendar = |value: &Value| {
        let year = part_of("YEAR", value);
        match unit {
            "quarter" => plus(times(year, 4)?, part_of("QUARTER", value)),
            "month" => plus(times(year, 12)?, part_of("MONTH", value)),
            _ => Ok(year),
        }
    };
    let made = match unit {
        "day" => return Ok(days(&as_date(from).sql, &as_date(to).sql)),
        "week" => {
            let mondays = days(&first_day(from, "WEEK"), &first_day(to, "WEEK"));
            return divide_evenly(as_count(mondays), Value::number(Number::whole(7), false));
        }
        "hour" | "minute" | "second" => {
            let of_day = match unit {
                "hour" => 24,
                "minute" => 1440,
                _ => 86400,
            };
            let days = days(&as_date(from).sql, &as_date(to).sql);
            let mut made = times(as_count(days), of_day)?;
            if to.value_type == Type::Timestamp {
                made = plus(made, time_of_day(unit, to)?)?;
            }
            if from.value_type == Type::Timestamp {
                made = calculate(ArithmeticOp::Subtract, made, time_of_day(unit, from)?)?;
            }
            made
        }
        _ => calculate(ArithmeticOp::Subtract, calendar(to)?, calendar(from)?)?,
    };
    // Cast in any case, so that what is given is no operator.
    let sql = Type::COUNT.digits().map(|it| cast(&made.sql, it));
    Ok(Value::of(sql.unwrap_or_default(), Type::COUNT, &[&made]))
}

/// The whole units since midnight.
fn time_of_day(unit: &str, value: &Value) -> Calculated {
    let hours = part_of("HOUR", value);
    if unit == "hour" {
        return Ok(hours.into_decimal());
    }
    let minutes = plus(times(hours, 60)?, part_of("MINUTE", value))?;
    if unit == "minute" {
        return Ok(minutes);
    }
    plus(times(minutes, 60)?, part_of("SECOND", value))
}
