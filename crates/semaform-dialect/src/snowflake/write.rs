//! Literals, chains, and one type for several operands.

use semaform_expr::{ArithmeticOp, Chain, Expr, Like, Literal, LiteralType, Sign, TypedLiteral};

use super::Snowflake;
use super::arithmetic::{self, calculate};
use super::convert;
use super::number::{self, MAX_SCALE};
use super::types::Type;
use super::value::{self, Value};
use crate::refusal::Code;
use crate::shared::conditions::joined;
use crate::shared::dialect::{Kind, Use};
use crate::shared::error::Error;
use crate::shared::exact::{Digits, Number};
use crate::shared::problems::{Problem, Side};
use crate::shared::walk::{self, symbol};
pub(super) use crate::shared::walk::{At, Stop};

pub(super) type Walk<'a> = walk::Walk<'a, Snowflake>;
pub(super) type Operand<'e> = walk::Operand<'e, Snowflake>;
pub(super) type Made<T = Value> = walk::Made<T>;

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
                None => bad(
                    self,
                    "a number can have at most 38 digits, and 37 after the point",
                ),
            },
            Literal::String(text) => match convert::text_literal(text) {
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
            LiteralType::Time => Type::Time,
            LiteralType::Timestamp | LiteralType::TimestampNtz => Type::Timestamp,
            _ => return Err(self.no_equivalent(at, "a kind of literal that is not known here")),
        };
        let sql = match target {
            Type::Timestamp => convert::timestamp(&literal.value),
            _ => date_or_time(target, &literal.value),
        };
        self.temporal(sql, target, at)
    }

    /// A literal that was read as a date or time.
    pub(super) fn temporal(&mut self, sql: Option<String>, target: Type, at: At<'_>) -> Made {
        let Some(sql) = sql else {
            let form = match target {
                Type::Date => "a date is written as `2024-01-15`",
                Type::Time => "a time is written as `10:30:00`",
                _ => "a timestamp is written as `2024-01-15 10:30:00`",
            };
            let text = self.short(at);
            let message = format!("`{text}` is not {} that exists; {form}", target.describe());
            return Err(self.refuse(at, Code::BadLiteral, message, None));
        };
        Ok(Value {
            is_never_null: true,
            ..Value::new(sql, target)
        })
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
        // The operand as a cast, or as it is.
        let cast = |(value, at): &Operand<'_>| {
            let digits = value.value_type.digits()?;
            let scale = digits.after.min(SCALE);
            // Without a name, which always has quotes, it is the same number in every row, and
            // could lose its digits in all of them.
            let is_wide = digits.precision() > PRECISION
                && value.error == Error::None
                && value.sql.contains('"');
            is_wide.then(|| {
                let text = self.text(*at);
                let cast = Value::new(
                    "",
                    Type::Number {
                        precision: PRECISION,
                        scale,
                    },
                );
                (
                    cast,
                    format!("CAST({text} AS DECIMAL({PRECISION}, {scale}))"),
                )
            })
        };
        let plain = |(value, at): &Operand<'_>| Some((value.clone(), self.operand_text(*at)));
        let tries = [
            (plain(left), cast(right)),
            (cast(left), plain(right)),
            (cast(left), cast(right)),
        ];
        tries.into_iter().find_map(|(left, right)| {
            let ((left, left_text), (right, right_text)) = (left?, right?);
            calculate(op, left, right).ok()?;
            let op = symbol(op);
            Some(format!(
                "use fewer digits, as in `{left_text} {op} {right_text}`"
            ))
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
        let operands = self.texts(operands)?;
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
    /// If they are compared, they can also have an offset from UTC.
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
            Type::Other => return Err(self.wrong_type(at, lead, "another type")),
            Type::LocalTimestamp => {
                let message = "Snowflake does not document how it compares or combines \
                               timestamps in the session's time zone";
                return Err(self.no_equivalent(at, message));
            }
            Type::OffsetTimestamp if used == Use::Result => {
                let message = "timestamps with an offset can only be compared";
                return Err(self.no_equivalent(at, message));
            }
            _ => {}
        }
        let is_day = |it: Type| matches!(it, Type::Date | Type::Timestamp);
        let mismatched = operands.iter().find(|(it, _)| {
            let other = it.value_type;
            let becomes_time = it.text_literal().is_some() && (is_day(lead) || lead == Type::Time);
            let fits = other == Type::Null
                || other == lead
                || (other.is_number() && lead.is_number())
                || (is_day(other) && is_day(lead))
                || becomes_time;
            !fits
        });
        if let Some((value, at)) = mismatched {
            let (found, at) = (value.value_type, *at);
            return Err(self.wrong_type(at, found, &lead.describe()));
        }
        let has = |wanted: Type| operands.iter().any(|it| it.0.value_type == wanted);
        let target = if is_day(lead) && has(Type::Timestamp) {
            Type::Timestamp
        } else if lead.is_number() && has(Type::Float) {
            Type::Float
        } else if lead.is_number() {
            Type::number(self.common_digits(&operands)?)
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
        let all: Vec<_> = operands.iter().filter_map(digits).collect();
        match number::common(&all) {
            Some(Ok(common)) => {
                let is_cut = |it: &&Operand<'_>| {
                    let literal = it.0.number_literal();
                    literal.is_some_and(|it| !it.0.digits().fits(common))
                };
                match operands.iter().find(is_cut) {
                    Some((_, at)) => Err(self.too_wide(*at, None)),
                    None => Ok(common),
                }
            }
            Some(Err(_)) => {
                let widest = operands
                    .iter()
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
            let sql = match target {
                Type::Timestamp => convert::timestamp_or_midnight(text),
                _ => date_or_time(target, text),
            };
            return self.temporal(sql, target, at);
        }
        match (value.value_type, target) {
            (Type::Null, _) => Ok(value),
            (Type::Date, Type::Timestamp) => Ok(as_timestamp(&value)),
            (_, Type::Float) => self.double(value, at),
            (_, Type::Number { .. }) => Ok(match target.digits() {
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

/// SQL for a literal of this type, if there is such a date or time.
pub(super) fn date_or_time(target: Type, text: &str) -> Option<String> {
    match target {
        Type::Date => convert::date(text),
        Type::Time => convert::time_of_day(text),
        _ => None,
    }
}

/// A date as its midnight.
pub(super) fn as_timestamp(value: &Value) -> Value {
    let sql = format!("CAST({} AS TIMESTAMP_NTZ)", value.sql);
    Value::of(sql, Type::Timestamp, &[value])
}
