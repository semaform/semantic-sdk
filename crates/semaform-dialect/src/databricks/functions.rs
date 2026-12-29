//! Functions of one row, and those that choose one of their arguments.

use semaform_expr::{Arguments, ArithmeticOp, Call, Expr, ExprKind, Function, Literal};

use super::arithmetic::calculate;
use super::cast::null;
use super::mathematics::by_function;
use super::rounding::Rounding;
use super::types::Type;
use super::value::{Value, guarded};
use super::write::{At, Made, Operand, Walk};
use crate::refusal::Code;
use crate::shared::dialect::Use;
use crate::shared::exact::Number;

/// How many digits every `INT` has room for.
const INT_DIGITS: u8 = 9;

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
            (Function::Length, [_]) => self.of_text("LENGTH", Type::Int, items),
            (Function::Lower, [_]) => self.of_text("LOWER", Type::Text, items),
            (Function::Upper, [_]) => self.of_text("UPPER", Type::Text, items),
            (Function::Trim, [_]) => self.trim("BOTH", items),
            (Function::Ltrim, [_]) => self.trim("LEADING", items),
            (Function::Rtrim, [_]) => self.trim("TRAILING", items),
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
            (Function::Power, [x, y]) => self.power(x, y),
            (Function::Sqrt, [_]) => self.in_range("SQRT", items),
            (Function::Exp, [_]) => self.floating("EXP", items),
            (Function::Ln, [_]) => self.in_range("LN", items),
            (Function::Log, [_, _]) => self.in_range("LOG", items),
            (Function::Log10, [_]) => self.in_range("LOG10", items),
            (Function::Sin, [_]) => self.floating("SIN", items),
            (Function::Cos, [_]) => self.floating("COS", items),
            (Function::Tan, [_]) => self.floating("TAN", items),
            (Function::Asin, [_]) => self.in_range("ASIN", items),
            (Function::Acos, [_]) => self.in_range("ACOS", items),
            (Function::Atan, [_]) => self.floating("ATAN", items),
            (Function::Atan2, [_, _]) => self.floating("ATAN2", items),
            (Function::Radians, [_]) => self.floating("RADIANS", items),
            (Function::Degrees, [_]) => self.floating("DEGREES", items),
            (Function::Pi, []) => Ok(by_function(Value::of("PI()", Type::Double, &[]))),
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

    /// Refuses a call, and reports what is wrong inside too.
    fn not_portable(&mut self, items: &[Expr], at: At<'_>, message: &str) -> Made {
        let _ = self.values(items);
        Err(self.no_equivalent(at, message))
    }

    // Arguments.

    pub(super) fn text_argument(&mut self, item: &Expr) -> Made {
        let value = self.value(item)?;
        match value.value_type {
            Type::Text | Type::Null => Ok(value),
            other => Err(self.wrong_type(item.into(), other, "text")),
        }
    }

    pub(super) fn text_arguments(&mut self, items: &[Expr]) -> Made<Vec<Value>> {
        let values: Vec<_> = items.iter().map(|it| self.text_argument(it)).collect();
        values.into_iter().collect()
    }

    /// A literal that is not empty, or null.
    pub(super) fn literal_text(&mut self, item: &Expr) -> Made {
        let value = self.text_argument(item)?;
        let is_known = value.text_literal().is_some_and(|it| !it.is_empty());
        if is_known || value.value_type == Type::Null {
            return Ok(value);
        }
        let message = "this has to be a literal that is not empty, because warehouses differ in \
                       what an empty text gives";
        Err(self.no_equivalent(item.into(), message))
    }

    pub(super) fn number(&mut self, item: &Expr) -> Made {
        let value = self.value(item)?;
        if value.value_type == Type::Null || value.value_type.is_number() {
            Ok(value)
        } else {
            Err(self.wrong_type(item.into(), value.value_type, "a number"))
        }
    }

    /// A count of characters or days, which has no fraction.
    pub(super) fn whole(&mut self, item: &Expr) -> Made {
        let value = self.value(item)?;
        // A cast to `DOUBLE`, which is the hint of `exact`, would not help.
        if !value.value_type.is_floating() {
            self.exact(&value, item.into())?;
        }
        let is_whole = match value.value_type {
            Type::Null | Type::Decimal { scale: 0, .. } => true,
            other => other.is_integer(),
        };
        if is_whole {
            return Ok(value);
        }
        Err(self.wrong_type(item.into(), value.value_type, "a whole number"))
    }

    /// `value * factor` as an `INT`, which is what functions take.
    pub(super) fn int(&mut self, value: Value, factor: u8, at: At<'_>) -> Made {
        if value.value_type == Type::Null || (value.value_type == Type::Int && factor == 1) {
            return Ok(value);
        }
        if let Some((number, is_negative)) = value.number_literal() {
            let number = number.to_string().parse::<i64>().ok();
            let sign = if is_negative { -1 } else { 1 };
            let number = number.and_then(|it| it.checked_mul(sign * i64::from(factor)));
            let number = number.and_then(|it| i32::try_from(it).ok());
            return match number {
                Some(number) => Ok(Value {
                    literal: value.literal.clone(),
                    ..Value::of(number.to_string(), Type::Int, &[&value])
                }),
                None => {
                    let message = "Databricks takes only an `INT` here, up to 2147483647";
                    Err(self.refuse(at, Code::WrongType, message, None))
                }
            };
        }
        let value = if factor == 1 {
            value
        } else {
            let factor = Value::number(Number::whole(factor.into()), false);
            calculate(ArithmeticOp::Multiply, value, factor)
                .map_err(|it| self.not_calculated(it, at, at, at, None))?
        };
        let sql = format!("CAST({} AS INT)", value.sql);
        let fits = value.room().is_some_and(|it| it.before <= INT_DIGITS);
        let made = Value::of(sql, Type::Int, &[&value]);
        Ok(Value {
            can_overflow: made.can_overflow || !fits,
            ..made
        })
    }

    // Choices.

    fn extreme(&mut self, name: &str, items: &[Expr]) -> Made {
        let operands = self.values(items)?;
        let (values, value_type) = self.one_type(operands, Use::Result)?;
        // Both skip nulls, and the portable ones do not.
        Ok(strict(name, value_type, &values))
    }

    fn either(&mut self, condition: &Expr, yes: &Expr, no: &Expr) -> Made {
        let condition = self.condition(condition);
        let results = self.values([yes, no]);
        let (condition, results) = (condition?, results?);
        let (results, value_type) = self.one_type(results, Use::Result)?;
        let mut sql = format!("CASE WHEN {}", condition.sql);
        for (word, it) in ["THEN", "ELSE"].into_iter().zip(&results) {
            sql.push_str(&format!(" {word} {}", it.sql));
        }
        sql.push_str(" END");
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

    fn null_if_same(&mut self, x: &Expr, y: &Expr) -> Made {
        let operands = self.values([x, y])?;
        self.null_if(operands)
    }

    fn null_if_zero(&mut self, x: &Expr) -> Made {
        let value = self.number(x)?;
        self.null_if(vec![(value, x.into()), (zero(), x.into())])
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

    fn first_known(&mut self, items: &[Expr]) -> Made {
        let operands = self.values(items)?;
        self.coalesce(operands)
    }

    fn zero_if_null(&mut self, x: &Expr) -> Made {
        let value = self.number(x)?;
        self.coalesce(vec![(value, x.into()), (zero(), x.into())])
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

/// One of two results.
fn chosen(sql: String, value_type: Type, results: &[Value], test: Value) -> Value {
    Value {
        is_type_certain: false,
        ..Value::of(sql, value_type, &results.iter().collect::<Vec<_>>()).chosen_by(&[test])
    }
}

/// `name(values)`, which is null if one of them is.
pub(super) fn strict(name: &str, value_type: Type, values: &[Value]) -> Value {
    let sql: Vec<_> = values.iter().map(|it| it.sql.as_str()).collect();
    let sql = format!("{name}({})", sql.join(", "));
    of_arguments(sql, value_type, values)
}

/// SQL with a guard, since hardly any page says that a function gives null for null.
pub(super) fn of_arguments(sql: String, value_type: Type, values: &[Value]) -> Value {
    if values.iter().any(|it| it.value_type == Type::Null) {
        return null_of(value_type, values);
    }
    guarded(sql, value_type, &values.iter().collect::<Vec<_>>())
}

/// Null in place of a call with these arguments.
pub(super) fn null_of(value_type: Type, values: &[Value]) -> Value {
    let made = match value_type {
        Type::Null => Value::null(),
        _ => null(value_type),
    };
    made.instead_of(values)
}
