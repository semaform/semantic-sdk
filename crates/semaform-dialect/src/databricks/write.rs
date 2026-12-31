//! Literals, chains, and one type for several operands.

use semaform_expr::{
    ArithmeticOp, Chain, Expr, Like, Literal, LiteralType, Sign, TypedLiteral, parse_text,
};

use super::Databricks;
use super::arithmetic::{self, calculate};
use super::guard;
use super::literals;
use super::number::{self, MAX_SCALE};
use super::rounding::{Rounding, round};
use super::types::Type;
use super::value::{self, Value};
use crate::refusal::Code;
use crate::shared::conditions::joined;
use crate::shared::dialect::{Kind, Use};
use crate::shared::error::Error;
use crate::shared::exact::{Digits, MAX_DIGITS, Number};
use crate::shared::problems::{Problem, Side};
use crate::shared::walk::{self, MAX_SQL, symbol};
pub(super) use crate::shared::walk::{At, Stop};

pub(super) type Walk<'a> = walk::Walk<'a, Databricks>;
pub(super) type Operand<'e> = walk::Operand<'e, Databricks>;
pub(super) type Made<T = Value> = walk::Made<T>;

/// The most digits of a whole literal that is written plainly. A `BIGINT` holds them all.
const PLAIN_DIGITS: u8 = 18;

impl Walk<'_> {
    pub(super) fn literal(&mut self, literal: &Literal, at: At<'_>) -> Made {
        let bad =
            |walk: &mut Self, message: &str| Err(walk.refuse(at, Code::BadLiteral, message, None));
        match literal {
            Literal::Number(text) => match Number::parse(text, MAX_SCALE) {
                Some(number) => Ok(Value {
                    has_point: text.contains(['.', 'e', 'E']),
                    ..Value::number(number, false)
                }),
                None => bad(self, "a number can have at most 38 digits"),
            },
            Literal::String(text) => match literals::text(text) {
                Some(sql) => Ok(Value {
                    is_never_null: true,
                    literal: Some(value::Literal::Text(text.clone())),
                    ..Value::new(sql, Type::Text)
                }),
                None => bad(self, "text cannot have a NUL character"),
            },
            Literal::Boolean(it) => Ok(Value {
                is_never_null: true,
                ..Value::new(if *it { "TRUE" } else { "FALSE" }, Type::Boolean)
            }),
            Literal::Null => Ok(Value::null()),
            _ => Err(self.no_equivalent(at, "a kind of literal that is not known here")),
        }
    }

    pub(super) fn typed_literal(&mut self, literal: &TypedLiteral, at: At<'_>) -> Made {
        let target = match literal.literal_type {
            LiteralType::Date => Type::Date,
            LiteralType::Timestamp | LiteralType::TimestampNtz => Type::Timestamp,
            LiteralType::Time => return Err(self.no_time(at)),
            _ => return Err(self.no_equivalent(at, "a kind of literal that is not known here")),
        };
        self.temporal(&literal.value, target, at)
    }

    pub(super) fn sign(&mut self, sign: &Sign) -> Made {
        let operand = self.value(&sign.operand)?;
        if operand.value_type != Type::Null && !operand.value_type.is_number() {
            return Err(self.wrong_type((&sign.operand).into(), operand.value_type, "a number"));
        }
        Ok(arithmetic::signed(operand, sign.negative))
    }

    pub(super) fn chain(&mut self, chain: &Chain, part: &Expr) -> Made {
        let operands = std::iter::once(&chain.first);
        let operands = self.values(operands.chain(chain.rest.iter().map(|it| &it.operand)))?;
        self.steps(chain, part, operands)
    }

    /// Not in `chain`, so that nested ones need less of the stack.
    fn steps(&mut self, chain: &Chain, part: &Expr, operands: Vec<Operand<'_>>) -> Made {
        let mut operands = operands.into_iter();
        let Some(mut left) = operands.next() else {
            return Err(Stop);
        };
        // The operands of the last step, if it was a division that a product follows.
        let mut divided: Option<(Value, Value)> = None;
        for (index, (step, right)) in chain.rest.iter().zip(operands).enumerate() {
            let at = At::Step(part, index);
            if step.op == ArithmeticOp::Concat {
                let made = self.concat(left, right)?;
                self.within_limit(&made, at)?;
                left = (made, at);
                divided = None;
                continue;
            }
            let next = chain.rest.get(index.saturating_add(1)).map(|it| it.op);
            let keeps = step.op == ArithmeticOp::Divide && next == Some(ArithmeticOp::Multiply);
            let kept = keeps.then(|| (left.0.clone(), right.0.clone()));
            let made = match calculate(step.op, left.0.clone(), right.0.clone()) {
                Ok(made) => made,
                Err(problem) => {
                    // `a / b * c` can fail where `a * c / b` does not.
                    let hint = divided
                        .filter(|_| matches!(problem, Problem::TooInexact | Problem::TooWide))
                        .and_then(|(a, b)| {
                            let product = calculate(ArithmeticOp::Multiply, a, right.0.clone());
                            calculate(ArithmeticOp::Divide, product.ok()?, b).ok()?;
                            self.reordered(chain, index)
                        });
                    let hint = hint.or_else(|| match problem {
                        Problem::TooWide => self.narrower(step.op, &left, &right),
                        _ => None,
                    });
                    return Err(self.not_calculated(problem, at, left.1, right.1, hint));
                }
            };
            self.within_limit(&made, at)?;
            left = (made, at);
            divided = kept;
        }
        Ok(left.0)
    }

    /// How to cast the operands to fewer digits, if that is enough.
    fn narrower(
        &self,
        op: ArithmeticOp,
        left: &Operand<'_>,
        right: &Operand<'_>,
    ) -> Option<String> {
        const PRECISION: u8 = 18;
        const SCALE: u8 = 6;
        /// With fewer, the hint would lose too much.
        const LEAST_SCALE: u8 = 2;
        // The operand as the cast that is shown, just as it would be written.
        let cast = |(value, at): &Operand<'_>| {
            let digits = value.value_type.digits()?;
            // Without a name it is the same number in every row, and could lose its digits in all
            // of them.
            let is_wide = digits.precision() > PRECISION
                && value.error == Error::None
                && has_name(&value.sql);
            if !is_wide {
                return None;
            }
            // The cast has to round, which needs room for its steps.
            let scales = digits.after.min(LEAST_SCALE)..=digits.after.min(SCALE);
            let (scale, rounded) = scales.rev().find_map(|scale| {
                let places = i8::try_from(scale).unwrap_or(i8::MAX);
                let rounded = round(value.clone(), places, Rounding::HalfAway);
                Some((scale, rounded.ok()?))
            })?;
            let digits = Digits::of_type(PRECISION, scale, MAX_SCALE)?;
            let text = self.text(*at);
            let text = format!("CAST({text} AS DECIMAL({PRECISION}, {scale}))");
            let made = rounded.cast_by_author(digits);
            // What is made of it can leave it out, if that is null.
            (made.sql.len() <= MAX_SQL).then_some((made, text))
        };
        let plain = |(value, at): &Operand<'_>| Some((value.clone(), self.operand_text(*at)));
        let (narrow_left, narrow_right) = (cast(left), cast(right));
        let tries = [
            (plain(left), narrow_right.clone()),
            (narrow_left.clone(), plain(right)),
            (narrow_left, narrow_right),
        ];
        tries.into_iter().find_map(|(left, right)| {
            let ((left, left_text), (right, right_text)) = (left?, right?);
            let made = calculate(op, left, right).ok()?;
            if made.has_lost_aggregate || made.sql.len().saturating_add(guard::LENGTH) > MAX_SQL {
                return None;
            }
            let op = symbol(op);
            let shown = format!("{left_text} {op} {right_text}");
            // The casts can be one level too many.
            parse_text(&shown).ok()?;
            Some(format!("use fewer digits, as in `{shown}`"))
        })
    }

    /// The text of `a / b * c` as `a * c / b`, where `c` belongs to this step.
    fn reordered(&self, chain: &Chain, step: usize) -> Option<String> {
        let divisor = chain.rest.get(step.checked_sub(1)?)?;
        let factor = chain.rest.get(step)?;
        let mut text = self.operand_text((&chain.first).into());
        let before = chain.rest.get(..step.checked_sub(1)?)?;
        for step in before.iter().chain([factor, divisor]) {
            let operand = self.operand_text((&step.operand).into());
            text.push_str(&format!(" {} {operand}", symbol(step.op)));
        }
        Some(format!("multiply first, as in `{text}`"))
    }

    pub(super) fn like(&mut self, it: &Like) -> Made {
        let operands = self.values([&it.operand, &it.pattern])?;
        for (value, at) in &operands {
            self.exact(value, *at)?;
        }
        let mut operands = self.texts(operands)?;
        if let Some(pattern) = operands.pop() {
            operands.push(as_pattern(pattern));
        }
        let op = match (it.negated, it.ignores_case) {
            (false, false) => " LIKE ",
            (true, false) => " NOT LIKE ",
            (false, true) => " ILIKE ",
            (true, true) => " NOT ILIKE ",
        };
        Ok(joined(&operands, op))
    }

    /// Operands that have to be text.
    pub(super) fn texts(&mut self, operands: Vec<Operand<'_>>) -> Made<Vec<Value>> {
        let checked = operands
            .into_iter()
            .map(|(value, at)| match value.value_type {
                Type::Text | Type::Null => Ok(value),
                other => Err(self.wrong_type(at, other, "text")),
            });
        let checked: Vec<_> = checked.collect();
        checked.into_iter().collect()
    }

    /// Gives all operands one explicit type, so that the warehouse has nothing to convert.
    pub(super) fn one_type(
        &mut self,
        operands: Vec<Operand<'_>>,
        used: Use,
    ) -> Made<(Vec<Value>, Type)> {
        let is_open = |it: &Value| it.value_type == Type::Null || it.text_literal().is_some();
        let Some((lead, at)) = operands.iter().find(|it| !is_open(&it.0)) else {
            let has_text = operands.iter().any(|it| it.0.value_type == Type::Text);
            let value_type = if has_text { Type::Text } else { Type::Null };
            return Ok((operands.into_iter().map(|it| it.0).collect(), value_type));
        };
        let (lead, at) = (lead.value_type, *at);
        match lead {
            Type::Other | Type::Ungroupable => {
                return Err(self.wrong_type(at, lead, "another type"));
            }
            Type::Time => return Err(self.no_time(at)),
            Type::LocalTimestamp => {
                let message = "a `TIMESTAMP` of Databricks depends on the time zone of whoever \
                               runs the query";
                return Err(self.no_equivalent(at, message));
            }
            _ => {}
        }
        let is_day = |it: Type| matches!(it, Type::Date | Type::Timestamp);
        let mismatched = operands.iter().find(|(it, _)| {
            let other = it.value_type;
            // A result has to have the type already. Only a comparison reads a text.
            let is_read = used == Use::Compared && it.text_literal().is_some();
            let fits = other == Type::Null
                || other == lead
                || (other.is_number() && lead.is_number())
                || (is_day(other) && is_day(lead))
                || (is_read && is_day(lead));
            !fits
        });
        if let Some((value, at)) = mismatched {
            let (found, at) = (value.value_type, *at);
            return Err(self.wrong_type(at, found, &lead.describe()));
        }
        if used == Use::Compared
            && let Some(plain) = plain_integers(&operands)
        {
            return Ok((plain, Type::BigInt));
        }
        let has = |is: fn(Type) -> bool| operands.iter().any(|it| is(it.0.value_type));
        let target = if is_day(lead) && has(|it| it == Type::Timestamp) {
            Type::Timestamp
        } else if lead.is_number() && has(Type::is_floating) {
            Type::Double
        } else if lead.is_number() {
            Type::decimal(self.common_digits(&operands)?)
        } else {
            lead
        };
        let made: Vec<_> = operands
            .into_iter()
            .map(|(value, at)| self.convert(value, target, at))
            .collect();
        Ok((made.into_iter().collect::<Made<_>>()?, target))
    }

    /// The digits that have room for all of these numbers.
    fn common_digits(&mut self, operands: &[Operand<'_>]) -> Made<Digits> {
        let digits = |it: &Operand<'_>| it.0.value_type.digits();
        // Zero has a place in every type.
        let is_zero = |it: &Operand<'_>| it.0.number_literal().is_some_and(|it| it.0.is_zero());
        let others = operands.iter().filter(|it| !is_zero(it));
        let mut all: Vec<_> = others.filter_map(digits).collect();
        if all.is_empty() {
            let zeros = || operands.iter().filter_map(digits);
            let after = zeros().map(|it| it.after).max();
            let before = zeros().map(|it| it.before).max();
            all.extend(before.zip(after).map(|(before, after)| Digits {
                before: before.min(MAX_DIGITS.saturating_sub(after)),
                after,
            }));
        }
        match number::common(&all) {
            Some(Ok(common)) => {
                let is_cut = |it: &&Operand<'_>| {
                    let literal = it.0.number_literal();
                    literal.is_some_and(|it| !it.0.has_place_in(common))
                };
                match operands.iter().find(is_cut) {
                    Some((_, at)) => Err(self.too_wide(*at, None)),
                    None => Ok(common),
                }
            }
            Some(Err(_)) => {
                let widest = operands
                    .iter()
                    .filter(|it| !is_zero(it))
                    .max_by_key(|it| digits(it).map(|it| it.before));
                if let Some((_, at)) = widest {
                    self.too_wide(*at, None);
                }
                Err(Stop)
            }
            None => Err(Stop),
        }
    }

    /// An operand with the type that it shares with others, which it can have.
    fn convert(&mut self, value: Value, target: Type, at: At<'_>) -> Made {
        if let Some(text) = value.text_literal()
            && target != Type::Text
        {
            if target == Type::Timestamp
                && let Some(sql) = literals::timestamp_or_midnight(text)
            {
                return Ok(Value {
                    is_never_null: true,
                    ..Value::new(sql, target)
                });
            }
            return self.temporal(text, target, at);
        }
        match (value.value_type, target) {
            (Type::Null, _) => Ok(value),
            (Type::Date, Type::Timestamp) => Ok(as_timestamp(&value)),
            (_, Type::Double) => self.double(value, at),
            (_, Type::Decimal { .. }) => Ok(match target.digits() {
                Some(digits) => value.with_digits(digits),
                None => value,
            }),
            _ => Ok(value),
        }
    }

    /// A number in floating point, if that keeps all of its digits.
    pub(super) fn double(&mut self, value: Value, at: At<'_>) -> Made {
        arithmetic::double(value, Side::Left).map_err(|problem| match problem {
            Problem::Inexact(_) => self.inexact_double(at),
            _ => self.too_precise(at),
        })
    }
}

/// The operands of a comparison as they are, with plain literals, if at least one is an integer
/// in the warehouse and each other one is too, or is a whole literal or null.
fn plain_integers(operands: &[Operand<'_>]) -> Option<Vec<Value>> {
    if !operands.iter().any(|it| it.0.value_type.is_integer()) {
        return None;
    }
    let plain = |(value, _): &Operand<'_>| {
        if value.value_type.is_integer() || value.value_type == Type::Null {
            return Some(value.clone());
        }
        let (number, is_negative) = value.number_literal()?;
        let is_short = number.scale == 0 && number.digits().before <= PLAIN_DIGITS;
        let sign = if is_negative { "-" } else { "" };
        is_short.then(|| Value {
            sql: format!("{sign}{number}"),
            value_type: Type::BigInt,
            ..value.clone()
        })
    };
    operands.iter().map(plain).collect()
}

/// A text as a pattern. A backslash is an ordinary character in the portable language, and an
/// escape in Databricks.
fn as_pattern(value: Value) -> Value {
    if let Some(text) = value.text_literal() {
        let doubled = text.replace('\\', r"\\");
        // It has no NUL character, or it would not be a value.
        let sql = literals::text(&doubled).unwrap_or_default();
        return Value { sql, ..value };
    }
    if value.is_null() {
        return value;
    }
    let sql = format!(r"REPLACE({}, '\\', '\\\\')", value.sql);
    let sql = if value.is_never_null {
        sql
    } else {
        format!("CASE WHEN {} IS NOT NULL THEN {sql} END", value.operand())
    };
    Value {
        is_type_certain: false,
        ..Value::of(sql, Type::Text, &[&value])
    }
}

/// A date as its midnight.
pub(super) fn as_timestamp(value: &Value) -> Value {
    let sql = format!("CAST({} AS TIMESTAMP_NTZ)", value.sql);
    Value::of(sql, Type::Timestamp, &[value])
}

/// Whether there is a name, which always has backticks, and not only a text with one.
fn has_name(sql: &str) -> bool {
    let mut is_text = false;
    let mut characters = sql.chars();
    while let Some(it) = characters.next() {
        match it {
            '`' if !is_text => return true,
            '\'' => is_text = !is_text,
            '\\' if is_text => {
                characters.next();
            }
            _ => {}
        }
    }
    false
}
