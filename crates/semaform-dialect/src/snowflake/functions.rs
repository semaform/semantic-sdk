//! Functions of one row.

use semaform_expr::{Arguments, ArithmeticOp, Call, DatePart, Expr, ExprKind, Extract, Function};
use semaform_expr::{Literal, Target};

use super::arithmetic::{calculate, divide_evenly};
use super::cast::null;
use super::quotient::Rounding;
use super::types::Type;
use super::value::Value;
use super::write::{At, Made, Operand, Walk, as_timestamp};
use crate::shared::dialect::Use;
use crate::shared::error::Error;
use crate::shared::exact::Number;

/// What the portable `TRIM` removes. Snowflake removes only spaces unless it is told.
const WHITESPACE: &str = r"' \t\n\x0b\f\r'";

impl Walk<'_> {
    /// Writes a function that is no aggregate. Each one is named here, so that a new one is
    /// refused. Calls can be nested deeply, so what this keeps on the stack is small.
    pub(super) fn scalar(&mut self, function: Function, call: &Call, at: At<'_>) -> Made {
        let Arguments::Ordinary(items) = &call.arguments else {
            return Err(self.not_written(call, at));
        };
        let items = items.as_slice();
        match (function, items) {
            (Function::Year, [d]) => self.date_part("year", d, at),
            (Function::Quarter, [d]) => self.date_part("quarter", d, at),
            (Function::Month, [d]) => self.date_part("month", d, at),
            (Function::Day, [d]) => self.date_part("day", d, at),
            (Function::DayOfYear, [d]) => self.date_part("dayofyear", d, at),
            (Function::Hour, [d]) => self.date_part("hour", d, at),
            (Function::Minute, [d]) => self.date_part("minute", d, at),
            (Function::Second, [d]) => self.date_part("second", d, at),
            (Function::DatePart, [part, d]) => match text_of(part) {
                Some(name) => self.date_part(name, d, at),
                None => Err(self.not_written(call, at)),
            },
            (Function::DateTrunc, [part, d]) => match text_of(part) {
                Some(name) => self.date_trunc(name, d, at),
                None => Err(self.not_written(call, at)),
            },
            (Function::DateAdd, [part, count, d]) => self.date_add(part, count, d, at),
            (Function::DateDiff, [part, from, to]) => self.date_diff(part, from, to, at),
            (Function::ToDate, [text]) => self.read(text, Type::Date),
            (Function::ToTimestamp, [text]) => self.read(text, Type::Timestamp),
            (Function::Concat, items) => self.concat_all(items),
            (Function::Length, [_]) => self.of_text("LENGTH", Type::COUNT, items),
            (Function::Lower, [_]) => self.of_text("LOWER", Type::Text, items),
            (Function::Upper, [_]) => self.of_text("UPPER", Type::Text, items),
            (Function::Trim, [_]) => self.trim("TRIM", items),
            (Function::Ltrim, [_]) => self.trim("LTRIM", items),
            (Function::Rtrim, [_]) => self.trim("RTRIM", items),
            (Function::Left, [text, count]) => self.side("LEFT", text, count),
            (Function::Right, [text, count]) => self.side("RIGHT", text, count),
            (Function::Substring, [text, start, count]) => self.substring(text, start, count),
            (Function::Replace, [text, searched, new]) => self.replace(text, searched, new),
            (Function::SplitPart, [text, delimiter, index]) => {
                self.split_part(text, delimiter, index)
            }
            (Function::Position, [needle, haystack]) => self.position(needle, haystack),
            (Function::Contains, [text, searched]) => self.search("CONTAINS", text, searched),
            (Function::StartsWith, [text, searched]) => self.search("STARTSWITH", text, searched),
            (Function::EndsWith, [text, searched]) => self.search("ENDSWITH", text, searched),
            (Function::Abs, [x]) => self.size(x),
            (Function::Round, items) => self.rounding(items, Rounding::HalfAway, at),
            (Function::Trunc, items) => self.rounding(items, Rounding::Truncate, at),
            (Function::Floor, items) => self.rounding(items, Rounding::Floor, at),
            (Function::Ceil, items) => self.rounding(items, Rounding::Ceiling, at),
            (Function::Mod, [x, y]) => self.remainder(x, y, at),
            (Function::Sign, [x]) => self.sign_of(x),
            (Function::Power, [_, _]) => self.floating("POWER", items),
            (Function::Sqrt, [_]) => self.floating("SQRT", items),
            (Function::Exp, [_]) => self.floating("EXP", items),
            (Function::Ln, [_]) => self.floating("LN", items),
            (Function::Log, [_, _]) => self.floating("LOG", items),
            (Function::Log10, [x]) => self.log10(x),
            (Function::Sin, [_]) => self.floating("SIN", items),
            (Function::Cos, [_]) => self.floating("COS", items),
            (Function::Tan, [_]) => self.floating("TAN", items),
            (Function::Asin, [_]) => self.floating("ASIN", items),
            (Function::Acos, [_]) => self.floating("ACOS", items),
            (Function::Atan, [_]) => self.floating("ATAN", items),
            (Function::Atan2, [_, _]) => self.atan2(items),
            (Function::Radians, [_]) => self.floating("RADIANS", items),
            (Function::Degrees, [_]) => self.floating("DEGREES", items),
            (Function::Pi, []) => Ok(by_function("PI", &[], false)),
            (Function::Greatest, items) => self.extreme("GREATEST", items),
            (Function::Least, items) => self.extreme("LEAST", items),
            (Function::If, [condition, yes, no]) => self.either(condition, yes, no),
            (Function::Nullif, [x, y]) => self.null_if_same(x, y),
            (Function::Coalesce, items) => self.first_known(items),
            (Function::Nvl2, [x, yes, no]) => self.if_not_null(x, yes, no),
            (Function::ZeroIfNull, [x]) => self.zero_if_null(x),
            (Function::NullIfZero, [x]) => self.null_if_zero(x),
            (
                Function::RegexpLike
                | Function::RegexpExtract
                | Function::RegexpReplace
                | Function::RegexpCount,
                _,
            ) => self.not_portable(
                items,
                at,
                "the portable language does not say how a pattern is written, and \
                               warehouses differ",
            ),
            (Function::ToDate | Function::ToTimestamp | Function::ToChar, _) => {
                self.not_portable(items, at, "the words of a format differ between warehouses")
            }
            _ => {
                // Reports what is wrong inside too.
                let _ = self.values(items);
                Err(self.not_written(call, at))
            }
        }
    }

    /// A function of one text, whose page does not mention null.
    fn of_text(&mut self, name: &str, value_type: Type, items: &[Expr]) -> Made {
        let values = self.text_arguments(items)?;
        Ok(strict(name, value_type, &values, true))
    }

    fn substring(&mut self, text: &Expr, start: &Expr, count: &Expr) -> Made {
        let text = self.text_argument(text);
        let start = self.place(start);
        let count = self.length(count);
        let values = [text?, start?, count?];
        Ok(strict("SUBSTR", Type::Text, &values, false))
    }

    fn replace(&mut self, text: &Expr, searched: &Expr, new: &Expr) -> Made {
        let text = self.text_argument(text);
        let searched = self.literal_text(searched);
        let new = self.text_argument(new);
        let values = [text?, searched?, new?];
        Ok(strict("REPLACE", Type::Text, &values, false))
    }

    fn split_part(&mut self, text: &Expr, delimiter: &Expr, index: &Expr) -> Made {
        let text = self.text_argument(text);
        let delimiter = self.literal_text(delimiter);
        let index = self.place(index);
        let values = [text?, delimiter?, index?];
        Ok(strict("SPLIT_PART", Type::Text, &values, false))
    }

    fn size(&mut self, x: &Expr) -> Made {
        let value = self.number(x)?;
        let value_type = value.value_type;
        Ok(strict("ABS", value_type, &[value], true))
    }

    fn remainder(&mut self, x: &Expr, y: &Expr, at: At<'_>) -> Made {
        let (left, right) = (self.value(x), self.value(y));
        calculate(ArithmeticOp::Remainder, left?, right?)
            .map_err(|it| self.not_calculated(it, at, x.into(), y.into(), None))
    }

    fn sign_of(&mut self, x: &Expr) -> Made {
        let value = self.number(x)?;
        self.exact(&value, x.into())?;
        let one = Type::number(Number::whole(1).digits());
        // -1, 0 or 1 are exact, also for a floating-point number.
        Ok(Value {
            error: Error::None,
            is_float_by_function: false,
            ..strict("SIGN", one, &[value], true)
        })
    }

    fn log10(&mut self, x: &Expr) -> Made {
        let value = self.double_argument(x)?;
        let ten = Value::number(Number::whole(10), false).into_double();
        Ok(by_function("LOG", &[ten, value], true))
    }

    fn atan2(&mut self, items: &[Expr]) -> Made {
        let values = self.double_arguments(items)?;
        Ok(by_function("ATAN2", &values, false))
    }

    fn null_if_same(&mut self, x: &Expr, y: &Expr) -> Made {
        let operands = self.values([x, y])?;
        self.null_if(operands)
    }

    fn first_known(&mut self, items: &[Expr]) -> Made {
        let operands = self.values(items)?;
        self.coalesce(operands)
    }

    fn zero_if_null(&mut self, x: &Expr) -> Made {
        let value = self.number(x)?;
        self.coalesce(vec![(value, x.into()), (zero(), x.into())])
    }

    fn null_if_zero(&mut self, x: &Expr) -> Made {
        let value = self.number(x)?;
        self.null_if(vec![(value, x.into()), (zero(), x.into())])
    }

    /// Refuses a call, and reports what is wrong inside too.
    fn not_portable(&mut self, items: &[Expr], at: At<'_>, message: &str) -> Made {
        let _ = self.values(items);
        Err(self.no_equivalent(at, message))
    }

    // Arguments.

    fn text_argument(&mut self, item: &Expr) -> Made {
        let value = self.value(item)?;
        match value.value_type {
            Type::Text | Type::Null => Ok(value),
            other => Err(self.wrong_type(item.into(), other, "text")),
        }
    }

    fn text_arguments(&mut self, items: &[Expr]) -> Made<Vec<Value>> {
        let values: Vec<_> = items.iter().map(|it| self.text_argument(it)).collect();
        values.into_iter().collect()
    }

    /// A literal that is not empty, or null.
    fn literal_text(&mut self, item: &Expr) -> Made {
        let value = self.text_argument(item)?;
        let is_known = value.text_literal().is_some_and(|it| !it.is_empty());
        if is_known || value.value_type == Type::Null {
            return Ok(value);
        }
        let message = "this has to be a literal that is not empty, because warehouses differ in \
                       what an empty text gives";
        Err(self.no_equivalent(item.into(), message))
    }

    fn number(&mut self, item: &Expr) -> Made {
        let value = self.value(item)?;
        if value.value_type == Type::Null || value.value_type.is_number() {
            Ok(value)
        } else {
            Err(self.wrong_type(item.into(), value.value_type, "a number"))
        }
    }

    /// A count of characters or days, which has no fraction.
    fn whole(&mut self, item: &Expr) -> Made {
        let value = self.value(item)?;
        self.exact(&value, item.into())?;
        match value.value_type {
            Type::Null | Type::Number { scale: 0, .. } => Ok(value),
            other => Err(self.wrong_type(item.into(), other, "a whole number")),
        }
    }

    /// A count of characters.
    fn length(&mut self, item: &Expr) -> Made {
        let value = self.whole(item)?;
        match value.number_literal() {
            Some((number, true)) if !number.is_zero() => {
                let message = "a count of characters cannot be negative";
                Err(self.no_equivalent(item.into(), message))
            }
            _ => Ok(value),
        }
    }

    /// A place, as a literal from 1.
    fn place(&mut self, item: &Expr) -> Made {
        let value = self.whole(item)?;
        match value.number_literal() {
            Some((number, false)) if !number.is_zero() => Ok(value),
            _ => {
                let message = "this has to be a literal from 1, because warehouses count \
                               differently from 0 or from the end";
                Err(self.no_equivalent(item.into(), message))
            }
        }
    }

    fn double_argument(&mut self, item: &Expr) -> Made {
        let value = self.number(item)?;
        if value.value_type == Type::Null {
            return Ok(value);
        }
        self.double(value, item.into())
    }

    fn double_arguments(&mut self, items: &[Expr]) -> Made<Vec<Value>> {
        let values: Vec<_> = items.iter().map(|it| self.double_argument(it)).collect();
        values.into_iter().collect()
    }

    /// A function that calculates in floating point, and whose page does not mention null.
    fn floating(&mut self, name: &str, items: &[Expr]) -> Made {
        let values = self.double_arguments(items)?;
        Ok(by_function(name, &values, true))
    }

    /// Something with a day, or with a time of day if `with_time`.
    fn moment(&mut self, item: &Expr, with_time: bool) -> Made {
        let value = self.value(item)?;
        match value.value_type {
            Type::Null | Type::Date | Type::Timestamp => Ok(value),
            Type::Time if with_time => Ok(value),
            other => {
                Err(self.wrong_type(item.into(), other, "a date or a timestamp without a zone"))
            }
        }
    }

    // Dates.

    fn date_part(&mut self, name: &str, item: &Expr, at: At<'_>) -> Made {
        let name = name.to_ascii_lowercase();
        let has_time = matches!(name.as_str(), "hour" | "minute" | "second");
        let message = match name.as_str() {
            "year" | "quarter" | "month" | "day" | "dayofyear" | "hour" | "minute" | "second"
            | "dayofweek" => None,
            "week" => Some("the portable language does not say which week a year starts with"),
            _ => Some("Snowflake documents no such part of a date"),
        };
        if let Some(message) = message {
            return Err(self.no_equivalent(at, message));
        }
        let mut value = self.moment(item, has_time)?;
        if has_time && value.value_type == Type::Date {
            // The page does not say what a date gives.
            value = as_timestamp(&value);
        }
        if name == "dayofweek" {
            return Ok(strict("DAYOFWEEKISO", Type::COUNT, &[value], true));
        }
        let sql = format!("DATE_PART({name}, {})", value.sql);
        Ok(of_arguments(sql, Type::COUNT, &[value], true))
    }

    fn date_trunc(&mut self, name: &str, item: &Expr, at: At<'_>) -> Made {
        let name = name.to_ascii_lowercase();
        let value = self.moment(item, false)?;
        let value_type = value.value_type;
        let sql = match name.as_str() {
            "week" => match monday(&value) {
                Some(sql) => sql,
                None => return Err(self.no_equivalent(at, "a week cannot be calculated")),
            },
            // A date has no time to cut.
            "hour" | "minute" | "second" if value_type == Type::Date => return Ok(value),
            "year" | "quarter" | "month" | "day" | "hour" | "minute" | "second" => {
                format!("DATE_TRUNC('{name}', {})", value.sql)
            }
            _ => return Err(self.no_equivalent(at, "a part of a date that is not known here")),
        };
        Ok(of_arguments(sql, value_type, &[value], true))
    }

    fn unit(&mut self, item: &Expr, at: At<'_>) -> Made<&'static str> {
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

    fn date_add(&mut self, unit: &Expr, count: &Expr, item: &Expr, at: At<'_>) -> Made {
        let unit = self.unit(unit, at);
        let count = self.whole(count);
        let value = self.moment(item, false);
        Ok(added(unit?, count?, value?))
    }

    fn date_diff(&mut self, unit: &Expr, from: &Expr, to: &Expr, at: At<'_>) -> Made {
        let unit = self.unit(unit, at);
        let (from_value, to_value) = (self.moment(from, false), self.moment(to, false));
        let (unit, from_value, to_value) = (unit?, from_value?, to_value?);
        let operands = vec![(from_value, from.into()), (to_value, to.into())];
        self.difference(unit, operands, at)
    }

    /// Not in `date_diff`, so that nested ones need less of the stack.
    fn difference(&mut self, unit: &str, operands: Vec<Operand<'_>>, at: At<'_>) -> Made {
        let (mut values, value_type) = self.one_type(operands, Use::Result)?;
        if values.iter().any(|it| it.value_type == Type::Null) {
            return Ok(null(Type::COUNT).instead_of(&values));
        }
        if is_time(unit) && value_type == Type::Date {
            values = values.iter().map(as_timestamp).collect();
        }
        if unit != "week" {
            let sql: Vec<_> = values.iter().map(|it| it.sql.as_str()).collect();
            let sql = format!("DATEDIFF({unit}, {})", sql.join(", "));
            return Ok(of_arguments(sql, Type::COUNT, &values, false));
        }
        // The days between both Mondays.
        let mondays: Option<Vec<_>> = values.iter().map(monday).collect();
        let weeks = mondays.and_then(|it| {
            let days = Value {
                is_type_certain: false,
                ..Value::new(format!("DATEDIFF(day, {})", it.join(", ")), Type::COUNT)
            };
            divide_evenly(days, Value::number(Number::whole(7), false)).ok()
        });
        match weeks {
            Some(weeks) => Ok(of_arguments(weeks.sql, Type::COUNT, &values, true)),
            None => Err(self.no_equivalent(at, "a week cannot be calculated")),
        }
    }

    /// `TO_DATE` and `TO_TIMESTAMP` without a format, of a literal.
    fn read(&mut self, item: &Expr, target: Type) -> Made {
        let value = self.text_argument(item)?;
        self.convert_to(value, target, false, item)
    }

    // Text.

    fn trim(&mut self, name: &str, items: &[Expr]) -> Made {
        let values = self.text_arguments(items)?;
        let sql: Vec<_> = values.iter().map(|it| it.sql.as_str()).collect();
        let sql = format!("{name}({}, {WHITESPACE})", sql.join(", "));
        Ok(of_arguments(sql, Type::Text, &values, false))
    }

    fn side(&mut self, name: &str, text: &Expr, count: &Expr) -> Made {
        let (text, count) = (self.text_argument(text), self.length(count));
        Ok(strict(name, Type::Text, &[text?, count?], false))
    }

    pub(super) fn position(&mut self, needle: &Expr, haystack: &Expr) -> Made {
        let (needle, haystack) = (self.text_argument(needle), self.text_argument(haystack));
        Ok(strict(
            "POSITION",
            Type::COUNT,
            &[needle?, haystack?],
            false,
        ))
    }

    fn search(&mut self, name: &str, text: &Expr, searched: &Expr) -> Made {
        let text = self.text_argument(text);
        let searched = self.literal_text(searched);
        Ok(strict(name, Type::Boolean, &[text?, searched?], false))
    }

    // Choices.

    fn extreme(&mut self, name: &str, items: &[Expr]) -> Made {
        let operands = self.values(items)?;
        let (values, value_type) = self.one_type(operands, Use::Result)?;
        Ok(strict(name, value_type, &values, false))
    }

    fn either(&mut self, condition: &Expr, yes: &Expr, no: &Expr) -> Made {
        let condition = self.condition(condition);
        let results = self.values([yes, no]);
        let (condition, results) = (condition?, results?);
        let (results, value_type) = self.one_type(results, Use::Result)?;
        let sql: Vec<_> = results.iter().map(|it| it.sql.as_str()).collect();
        let sql = format!("IFF({}, {})", condition.sql, sql.join(", "));
        Ok(chosen(sql, value_type, &results, condition))
    }

    fn if_not_null(&mut self, tested: &Expr, yes: &Expr, no: &Expr) -> Made {
        let tested = self.value(tested);
        let results = self.values([yes, no]);
        let (tested, results) = (tested?, results?);
        let (results, value_type) = self.one_type(results, Use::Result)?;
        let mut sql = format!("CASE WHEN {} IS NOT NULL", tested.operand());
        for (word, it) in ["THEN", "ELSE"].into_iter().zip(&results) {
            sql.push_str(&format!(" {word} {}", it.sql));
        }
        sql.push_str(" END");
        Ok(chosen(sql, value_type, &results, tested))
    }

    fn null_if(&mut self, operands: Vec<Operand<'_>>) -> Made {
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

    pub(super) fn coalesce(&mut self, operands: Vec<Operand<'_>>) -> Made {
        let (mut values, value_type) = self.one_type(operands, Use::Result)?;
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

    pub(super) fn extract(&mut self, it: &Extract, at: At<'_>) -> Made {
        self.date_part(&it.field.value, &it.operand, at)
    }
}

fn zero() -> Value {
    Value::number(Number::whole(0), false)
}

/// The text of a literal.
fn text_of(item: &Expr) -> Option<&str> {
    match item.kind() {
        ExprKind::Literal(Literal::String(it)) => Some(it),
        _ => None,
    }
}

/// `DATEADD`. Not in `Walk::date_add`, so that nested ones need less of the stack.
fn added(unit: &str, count: Value, mut value: Value) -> Value {
    if is_time(unit) && value.value_type == Type::Date {
        value = as_timestamp(&value);
    }
    let sql = format!("DATEADD({unit}, {}, {})", count.sql, value.sql);
    let value_type = value.value_type;
    of_arguments(sql, value_type, &[count, value], true)
}

fn is_time(unit: &str) -> bool {
    matches!(unit, "hour" | "minute" | "second")
}

/// The start of the first day of its week. Snowflake's own weeks depend on the session.
fn monday(value: &Value) -> Option<String> {
    let day = Value {
        is_type_certain: false,
        ..Value::new(format!("DAYOFWEEKISO({})", value.sql), Type::COUNT)
    };
    let one = Value::number(Number::whole(1), false);
    let days = calculate(ArithmeticOp::Subtract, one, day).ok()?;
    Some(format!(
        "DATEADD(day, {}, DATE_TRUNC('day', {}))",
        days.sql, value.sql
    ))
}

/// One of two results.
fn chosen(sql: String, value_type: Type, results: &[Value], test: Value) -> Value {
    Value {
        is_type_certain: false,
        ..Value::of(sql, value_type, &results.iter().collect::<Vec<_>>()).chosen_by(&[test])
    }
}

/// `name(values)`, which is null if one of them is. If that is not documented, `is_guarded`
/// writes it.
fn strict(name: &str, value_type: Type, values: &[Value], is_guarded: bool) -> Value {
    let sql: Vec<_> = values.iter().map(|it| it.sql.as_str()).collect();
    let sql = format!("{name}({})", sql.join(", "));
    of_arguments(sql, value_type, values, is_guarded)
}

/// SQL that is null if one of these values is.
fn of_arguments(sql: String, value_type: Type, values: &[Value], is_guarded: bool) -> Value {
    if values.iter().any(|it| it.value_type == Type::Null) {
        let made = match value_type {
            Type::Null => Value::null(),
            _ => null(value_type),
        };
        return made.instead_of(values);
    }
    let mut tests = Vec::new();
    for it in values {
        let test = format!("{} IS NOT NULL", it.operand());
        if is_guarded && !it.is_never_null && !tests.contains(&test) {
            tests.push(test);
        }
    }
    let sql = if tests.is_empty() {
        sql
    } else {
        format!("CASE WHEN {} THEN {sql} END", tests.join(" AND "))
    };
    Value {
        is_type_certain: false,
        ..Value::of(sql, value_type, &values.iter().collect::<Vec<_>>())
    }
}

/// A function that gives a floating-point number.
fn by_function(name: &str, values: &[Value], is_guarded: bool) -> Value {
    let made = strict(name, Type::Float, values, is_guarded);
    Value {
        is_never_null: values.is_empty(),
        error: made.error.max(Error::Floating),
        is_float_by_function: true,
        ..made
    }
}
