//! Goes through a checked expression and writes each of its parts.

use std::collections::HashMap;

use semaform_expr::{
    ArithmeticOp, Between, Case, Chain, CheckedModel, Comparison, ComparisonOp, DatetimeKind, Expr,
    ExprId, ExprKind, InList, IsDistinctFrom, IsNull, Like, Literal, LiteralType, Logic, LogicOp,
    MetricId, Not, Owner, Queryable, ResolvedExpression, ResolvedSql, Sign, Target, TypedLiteral,
    excerpt,
};

use super::arithmetic::{self, DOUBLE_DIGITS, Problem, Side, calculate};
use super::number::{self, MAX_SCALE};
use super::types::Type;
use super::value::{self, Value};
use super::{Column, Source, convert, write_name};
use crate::name::Name;
use crate::part;
use crate::refusal::{Code, Refusal, Refusals};
use crate::shared::dialect::Kind;
use crate::shared::error::Error;
use crate::shared::exact::{Digits, Number};

/// The most bytes of SQL for one expression.
const MAX_SQL: usize = 1 << 20;
/// The bytes that are written for all parts together. Every operator copies its operands, so a
/// long chain could take very long to end over the limit above.
const MAX_WRITTEN: usize = 1 << 26;

/// This part cannot be written. The reason is in the list already.
#[derive(Clone, Copy, Debug)]
pub(super) struct Stop;

/// What was made of a part.
pub(super) type Made<T = Value> = Result<T, Stop>;

/// A part of the expression, for messages.
#[derive(Clone, Copy, Debug)]
pub(super) enum At<'e> {
    Part(&'e Expr),
    /// The beginning of a chain, up to and with this step.
    Step(&'e Expr, usize),
}

impl<'e> From<&'e Expr> for At<'e> {
    fn from(part: &'e Expr) -> Self {
        Self::Part(part)
    }
}

/// An operand, and where it is.
pub(super) type Operand<'e> = (Value, At<'e>);

/// Why the expression of a name is refused.
#[derive(Clone, Debug)]
struct NameRefused {
    code: Code,
    message: String,
}

pub(super) struct Walk<'a> {
    pub(super) model: &'a CheckedModel,
    pub(super) source: &'a dyn Source,
    owner: Owner,
    pub(super) names: &'a ResolvedSql,
    refusals: Refusals,
    /// How many bytes were written for all parts so far.
    written: usize,
    /// The expressions of the names used so far.
    known: HashMap<Owner, Result<Value, NameRefused>>,
}

/// Writes the whole expression of a field or metric. `written` counts the bytes written for
/// it and everything that it uses.
pub(super) fn owner(
    model: &CheckedModel,
    owner: Owner,
    source: &dyn Source,
    written: &mut usize,
) -> Result<Value, Refusals> {
    let refuse = |code, message: String| {
        let place = match owner {
            Owner::Field(id) => model.resolved().field(id).map(|it| it.name().span),
            Owner::Metric(id) => model.resolved().metric(id).map(|it| it.name().span),
        };
        let mut refusals = Refusals::default();
        refusals.push(Refusal {
            code,
            owner,
            part: None,
            place,
            message,
            hint: None,
        });
        refusals
    };
    let Some(expression) = part::expression(model, owner) else {
        let message = "the field or metric is not from this model".to_owned();
        return Err(refuse(Code::UnknownOwner, message));
    };
    let ResolvedExpression::Portable(names) = expression else {
        let name = part::describe(model, owner);
        let message = format!("{name} has only text for single dialects");
        return Err(refuse(Code::DialectOnly, message));
    };
    if let Owner::Metric(id) = owner
        && let Some(Queryable::No(_)) = model.metric(id).map(|it| it.queryable())
    {
        let name = part::describe(model, owner);
        let message = format!("no query can use {name}");
        return Err(refuse(Code::BlockedMetric, message));
    }
    let mut walk = Walk {
        model,
        source,
        owner,
        names,
        refusals: Refusals::default(),
        written: *written,
        known: HashMap::new(),
    };
    let made = walk.value(names.expr());
    *written = walk.written;
    made.map_err(|Stop| walk.refusals)
}

impl<'a> Walk<'a> {
    fn id(&self, at: At<'_>) -> Option<ExprId> {
        match at {
            At::Part(part) => self.model.expr_id(self.owner, part),
            At::Step(chain, step) => {
                let chain = self.model.expr_id(self.owner, chain)?;
                self.model.chain_step(chain, step)
            }
        }
    }

    /// The text of a part, as the author wrote it.
    pub(super) fn text(&self, at: At<'_>) -> String {
        match at {
            At::Part(part) => part::text(self.model, self.owner, part).to_owned(),
            At::Step(part, last) => {
                let ExprKind::Chain(chain) = part.kind() else {
                    return String::new();
                };
                let mut text = self.operand_text((&chain.first).into());
                for step in chain.rest.iter().take(last.saturating_add(1)) {
                    let operand = self.operand_text((&step.operand).into());
                    text.push_str(&format!(" {} {operand}", symbol(step.op)));
                }
                text
            }
        }
    }

    /// The text of a part, with parentheses if another operator needs them.
    pub(super) fn operand_text(&self, at: At<'_>) -> String {
        let text = self.text(at);
        let is_single = match at {
            At::Part(part) => matches!(
                part.kind(),
                ExprKind::Name(_)
                    | ExprKind::Literal(_)
                    | ExprKind::TypedLiteral(_)
                    | ExprKind::Case(_)
                    | ExprKind::Cast(_)
                    | ExprKind::Extract(_)
                    | ExprKind::Position(_)
                    | ExprKind::Call(_)
            ),
            At::Step(..) => false,
        };
        if is_single { text } else { format!("({text})") }
    }

    /// The text of a part, short enough for a message.
    pub(super) fn short(&self, at: At<'_>) -> String {
        excerpt(&self.text(at)).to_string()
    }

    pub(super) fn refuse(
        &mut self,
        at: At<'_>,
        code: Code,
        message: impl Into<String>,
        hint: Option<String>,
    ) -> Stop {
        let part = self.id(at);
        self.refusals.push(Refusal {
            code,
            owner: self.owner,
            part,
            place: part.and_then(|it| self.model.place(it)),
            message: message.into(),
            hint,
        });
        Stop
    }

    pub(super) fn no_equivalent(&mut self, at: At<'_>, message: impl Into<String>) -> Stop {
        self.refuse(at, Code::NoEquivalent, message, None)
    }

    pub(super) fn wrong_type(&mut self, at: At<'_>, found: Type, needed: &str) -> Stop {
        let text = self.short(at);
        let message = format!(
            "`{text}` is {}, and {needed} is needed here",
            found.describe()
        );
        self.refuse(at, Code::WrongType, message, None)
    }

    /// Writes a part.
    pub(super) fn value(&mut self, part: &Expr) -> Made {
        if self.is_exhausted() {
            // This was reported.
            return Err(Stop);
        }
        let at = At::Part(part);
        let value = self.kind(part, at)?;
        self.within_limit(&value, at)?;
        if value.has_lost_aggregate {
            let text = self.short(at);
            let message = format!("`{text}` is always null, whatever it aggregates");
            return Err(self.no_equivalent(at, message));
        }
        Ok(value)
    }

    fn kind(&mut self, part: &Expr, at: At<'_>) -> Made {
        match part.kind() {
            ExprKind::Name(_) => self.name(part),
            ExprKind::Literal(it) => self.literal(it, at),
            ExprKind::TypedLiteral(it) => self.typed_literal(it, at),
            ExprKind::CurrentDatetime(kind) => Err(self.current(*kind, at)),
            ExprKind::Sign(it) => self.sign(it),
            ExprKind::Chain(it) => self.chain(it, part),
            ExprKind::Not(it) => self.not(it),
            ExprKind::Logic(it) => self.logic(it),
            ExprKind::Comparison(it) => self.comparison(it),
            ExprKind::Between(it) => self.between(it),
            ExprKind::InList(it) => self.in_list(it),
            ExprKind::Like(it) => self.like(it),
            ExprKind::IsNull(it) => self.is_null(it),
            ExprKind::IsDistinctFrom(it) => self.is_distinct(it),
            ExprKind::Case(it) => self.case(it),
            ExprKind::Call(it) => self.call(it, part),
            ExprKind::Cast(it) => self.cast(it, part),
            ExprKind::Extract(it) => self.extract(it, at),
            ExprKind::Position(it) => self.position(&it.needle, &it.haystack),
            _ => {
                let text = self.short(at);
                Err(self.no_equivalent(at, format!("`{text}` cannot be written for Snowflake")))
            }
        }
    }

    pub(super) fn within_limit(&mut self, value: &Value, at: At<'_>) -> Made<()> {
        self.written = self.written.saturating_add(value.length());
        let message = if value.sql.len() > MAX_SQL {
            format!("the SQL would be over {MAX_SQL} bytes long")
        } else if self.is_exhausted() {
            "this takes too long to write".to_owned()
        } else {
            return Ok(());
        };
        Err(self.refuse(at, Code::TooLong, message, None))
    }

    fn is_exhausted(&self) -> bool {
        self.written > MAX_WRITTEN
    }

    /// Writes several parts, all of them even if one is refused.
    pub(super) fn values<'e>(
        &mut self,
        parts: impl IntoIterator<Item = &'e Expr>,
    ) -> Made<Vec<Operand<'e>>> {
        // A plain loop, so that nested ones need less of the stack.
        let mut values = Vec::new();
        let mut is_refused = false;
        for part in parts {
            match self.value(part) {
                Ok(value) => values.push((value, At::Part(part))),
                Err(Stop) => is_refused = true,
            }
        }
        if is_refused { Err(Stop) } else { Ok(values) }
    }

    fn name(&mut self, part: &Expr) -> Made {
        let at = At::Part(part);
        match self.names.target(part) {
            Some(Target::SourceColumn(column)) => {
                let dataset = match self.owner {
                    Owner::Field(id) => Some(id.dataset()),
                    Owner::Metric(MetricId::Dataset(id)) => Some(id.dataset()),
                    Owner::Metric(MetricId::Model(_)) => None,
                };
                let found = dataset.and_then(|it| self.source.column(it, column));
                let Some(Column { name, column_type }) = found else {
                    let text = self.short(at);
                    let message = format!("the source has no column `{text}`");
                    return Err(self.refuse(at, Code::UnknownName, message, None));
                };
                let sql = self.write_name(&name, at)?;
                if column_type == Type::Null || column_type.checked().is_err() {
                    let text = self.short(at);
                    let message = format!("the column `{text}` has an impossible type");
                    return Err(self.refuse(at, Code::UnknownName, message, None));
                }
                let error = match column_type {
                    Type::Float => Error::Floating,
                    _ => Error::None,
                };
                Ok(Value {
                    error,
                    ..Value::new(sql, column_type)
                })
            }
            Some(Target::Field(id)) => {
                let name = self.source.field(*id);
                self.declared(Owner::Field(*id), name, at)
            }
            _ => {
                let text = self.short(at);
                Err(self.no_equivalent(at, format!("`{text}` cannot be used here")))
            }
        }
    }

    fn write_name(&mut self, name: &Name, at: At<'_>) -> Made<String> {
        write_name(name).map_err(|error| {
            let text = self.short(at);
            let message = format!("the name for `{text}` cannot be written: {error}");
            self.refuse(at, Code::UnknownName, message, None)
        })
    }

    /// The name of a field or metric, with what is known from its own expression.
    pub(super) fn declared(&mut self, owner: Owner, name: Option<Name>, at: At<'_>) -> Made {
        let Some(name) = name else {
            let message = format!(
                "the source has no name for {}",
                part::describe(self.model, owner)
            );
            return Err(self.refuse(at, Code::UnknownName, message, None));
        };
        let sql = self.write_name(&name, at)?;
        let (model, source) = (self.model, self.source);
        let known = self.known.entry(owner).or_insert_with(|| {
            let made = self::owner(model, owner, source, &mut self.written);
            // Only its name is written, so its SQL is not kept.
            let made = made.map(|value| Value {
                sql: String::new(),
                literal: None,
                quotient: None,
                ..value
            });
            made.map_err(|refusals| {
                let refused = refusals.into_refused();
                let first = refused.refusals.into_iter().next();
                NameRefused {
                    code: first.as_ref().map_or(Code::NoEquivalent, |it| it.code),
                    message: first.map_or_else(String::new, |it| it.message),
                }
            })
        });
        match known.clone() {
            // Joined to rows that have no match, everything can be null.
            Ok(value) => Ok(Value {
                sql,
                is_operator: false,
                is_never_null: false,
                ..value
            }),
            Err(NameRefused { code, message }) => {
                let name = part::describe(model, owner);
                let message = format!("{name} is refused: {message}");
                Err(self.refuse(at, code, message, None))
            }
        }
    }

    fn literal(&mut self, literal: &Literal, at: At<'_>) -> Made {
        let bad =
            |walk: &mut Self, message: &str| Err(walk.refuse(at, Code::BadLiteral, message, None));
        match literal {
            Literal::Number(text) => match Number::parse(text, MAX_SCALE) {
                Some(number) => Ok(Value::number(number, false)),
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

    fn typed_literal(&mut self, literal: &TypedLiteral, at: At<'_>) -> Made {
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

    fn current(&mut self, kind: DatetimeKind, at: At<'_>) -> Stop {
        let message = match kind {
            DatetimeKind::Date => {
                "the current date depends on the time zone of whoever runs the query"
            }
            DatetimeKind::Time => {
                "the current time depends on the time zone of whoever runs the query"
            }
            _ => "the current timestamp has the time zone of whoever runs the query",
        };
        let hint = "filter by the current time in the query".to_owned();
        self.refuse(at, Code::NoEquivalent, message, Some(hint))
    }

    fn sign(&mut self, sign: &Sign) -> Made {
        let operand = self.value(&sign.operand)?;
        if operand.value_type != Type::Null && !operand.value_type.is_number() {
            return Err(self.wrong_type((&sign.operand).into(), operand.value_type, "a number"));
        }
        Ok(arithmetic::signed(operand, sign.negative))
    }

    fn chain(&mut self, chain: &Chain, part: &Expr) -> Made {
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

    /// Reports why something cannot be calculated.
    pub(super) fn not_calculated(
        &mut self,
        problem: Problem,
        at: At<'_>,
        left: At<'_>,
        right: At<'_>,
        hint: Option<String>,
    ) -> Stop {
        let operand = |side| match side {
            Side::Left => left,
            Side::Right => right,
        };
        let text = self.short(at);
        match problem {
            Problem::WrongType(side) => {
                let text = self.short(operand(side));
                let message = format!("`{text}` is no number that can be used here");
                self.refuse(operand(side), Code::WrongType, message, hint)
            }
            Problem::TooPrecise(side) => self.too_precise(operand(side)),
            Problem::Inexact(side) => {
                let text = self.short(operand(side));
                let message = format!("`{text}` is not exact, and has to be here");
                self.refuse(operand(side), Code::TooInexact, message, hint)
            }
            Problem::TooInexact => {
                let message = format!("`{text}` could be off by more than 0.000001");
                self.refuse(at, Code::TooInexact, message, hint)
            }
            Problem::TooWide => self.too_wide(at, hint),
            Problem::Unknown => {
                self.no_equivalent(at, format!("`{text}` cannot be written for Snowflake"))
            }
        }
    }

    /// Writes a part that has to be true or false.
    pub(super) fn condition(&mut self, part: &Expr) -> Made {
        let value = self.value(part)?;
        match value.value_type {
            Type::Boolean | Type::Null => {
                self.exact(&value, part.into())?;
                Ok(value)
            }
            other => Err(self.wrong_type(part.into(), other, "a condition")),
        }
    }

    fn not(&mut self, it: &Not) -> Made {
        let operand = self.condition(&it.operand)?;
        let sql = format!("NOT {}", operand.operand());
        Ok(Value::condition(sql, &[&operand]))
    }

    fn logic(&mut self, logic: &Logic) -> Made {
        let operands: Vec<_> = logic.operands.iter().map(|it| self.condition(it)).collect();
        let operands: Vec<_> = operands.into_iter().collect::<Made<_>>()?;
        let op = match logic.op {
            LogicOp::And => " AND ",
            LogicOp::Or => " OR ",
        };
        let sql: Vec<_> = operands.iter().map(Value::operand).collect();
        let operands: Vec<_> = operands.iter().collect();
        Ok(Value::condition(sql.join(op), &operands))
    }

    /// Refuses a number that is not exact, where a small error could change everything.
    pub(super) fn exact(&mut self, value: &Value, at: At<'_>) -> Made<()> {
        let text = self.short(at);
        let mut hint = None;
        let message = match value.error {
            Error::Floating if value.is_float_by_function => {
                let full = self.text(at);
                hint = Some(format!("accept that with `CAST({full} AS DOUBLE)`"));
                format!("`{text}` is calculated in floating point, and an exact number is needed")
            }
            Error::None | Error::Floating => return Ok(()),
            Error::AtMost(bound) => {
                format!("`{text}` can be off by {bound}, and an exact number is needed here")
            }
            Error::Estimate => {
                hint = Some(self.exact_instead(at));
                format!("`{text}` is an estimate, and an exact number is needed here")
            }
        };
        Err(self.refuse(at, Code::TooInexact, message, hint))
    }

    /// Operands that are compared, with one type.
    pub(super) fn compared<const N: usize>(&mut self, parts: [&Expr; N]) -> Made<Vec<Value>> {
        let operands = self.values(parts)?;
        self.comparable(operands)
    }

    /// Gives operands that are compared one type.
    pub(super) fn comparable(&mut self, operands: Vec<Operand<'_>>) -> Made<Vec<Value>> {
        let checked: Vec<_> = operands.iter().map(|it| self.exact(&it.0, it.1)).collect();
        checked.into_iter().collect::<Made<()>>()?;
        Ok(self.one_type(operands, true)?.0)
    }

    fn comparison(&mut self, it: &Comparison) -> Made {
        let operands = self.compared([&it.left, &it.right])?;
        let op = match it.op {
            ComparisonOp::Equal => " = ",
            ComparisonOp::NotEqual => " <> ",
            ComparisonOp::Less => " < ",
            ComparisonOp::LessOrEqual => " <= ",
            ComparisonOp::Greater => " > ",
            ComparisonOp::GreaterOrEqual => " >= ",
        };
        Ok(joined(&operands, op))
    }

    fn is_distinct(&mut self, it: &IsDistinctFrom) -> Made {
        let operands = self.compared([&it.left, &it.right])?;
        let op = if it.negated {
            " IS NOT DISTINCT FROM "
        } else {
            " IS DISTINCT FROM "
        };
        Ok(Value {
            is_never_null: true,
            ..joined(&operands, op)
        })
    }

    fn between(&mut self, it: &Between) -> Made {
        let operands = self.compared([&it.operand, &it.low, &it.high])?;
        let sql: Vec<_> = operands.iter().map(Value::operand).collect();
        let [operand, low, high] = &sql[..] else {
            return Err(Stop);
        };
        let not = if it.negated { "NOT " } else { "" };
        let sql = format!("{operand} {not}BETWEEN {low} AND {high}");
        Ok(Value::condition(sql, &operands.iter().collect::<Vec<_>>()))
    }

    fn in_list(&mut self, it: &InList) -> Made {
        let operands = self.values(std::iter::once(&it.operand).chain(&it.items))?;
        let operands = self.comparable(operands)?;
        let Some((operand, items)) = operands.split_first() else {
            return Err(Stop);
        };
        let items: Vec<_> = items.iter().map(|it| it.sql.as_str()).collect();
        let not = if it.negated { "NOT " } else { "" };
        let sql = format!("{} {not}IN ({})", operand.operand(), items.join(", "));
        Ok(Value::condition(sql, &operands.iter().collect::<Vec<_>>()))
    }

    fn like(&mut self, it: &Like) -> Made {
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

    fn is_null(&mut self, it: &IsNull) -> Made {
        let operand = self.value(&it.operand)?;
        let not = if it.negated { "NOT " } else { "" };
        let sql = format!("{} IS {not}NULL", operand.operand());
        Ok(Value {
            is_never_null: true,
            ..Value::condition(sql, &[&operand])
        })
    }

    fn case(&mut self, case: &Case) -> Made {
        let tests = case.branches.iter().map(|it| &it.condition);
        let tests = if let Some(operand) = &case.operand {
            let operands = self.values(std::iter::once(operand).chain(tests));
            operands.and_then(|it| self.comparable(it))
        } else {
            let tests: Vec<_> = tests.map(|it| self.condition(it)).collect();
            tests.into_iter().collect()
        };
        let results = case.branches.iter().map(|it| &it.result);
        let results = self.values(results.chain(&case.otherwise));
        let (tests, results) = (tests?, results?);
        let (results, value_type) = self.one_type(results, false)?;

        let mut sql = "CASE".to_owned();
        let mut whens = tests.iter();
        if case.operand.is_some()
            && let Some(operand) = whens.next()
        {
            sql.push(' ');
            sql.push_str(&operand.operand());
        }
        let mut thens = results.iter();
        for (when, then) in whens.zip(thens.by_ref()) {
            sql.push_str(&format!(" WHEN {} THEN {}", when.sql, then.sql));
        }
        if let Some(otherwise) = thens.next() {
            sql.push_str(&format!(" ELSE {}", otherwise.sql));
        }
        sql.push_str(" END");
        let made = Value::of(sql, value_type, &results.iter().collect::<Vec<_>>());
        Ok(Value {
            // Snowflake does not say which type the branches give together.
            is_type_certain: false,
            is_never_null: made.is_never_null && case.otherwise.is_some(),
            ..made.chosen_by(&tests)
        })
    }

    /// Gives all operands one explicit type, so that the warehouse has nothing to convert.
    /// If they are `compared`, they can also have an offset from UTC.
    pub(super) fn one_type(
        &mut self,
        operands: Vec<Operand<'_>>,
        compared: bool,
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
            Type::OffsetTimestamp if !compared => {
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

    /// There is no type with enough digits for an operation.
    pub(super) fn too_wide(&mut self, at: At<'_>, hint: Option<String>) -> Stop {
        let text = self.short(at);
        let message = format!(
            "`{text}` can have too many digits for this, because Snowflake has at most \
             {} for a number",
            number::MAX_DIGITS
        );
        self.refuse(at, Code::WrongType, message, hint)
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

    /// A rounded number that would become a floating-point number.
    pub(super) fn inexact_double(&mut self, at: At<'_>) -> Stop {
        let text = self.short(at);
        let message =
            format!("`{text}` was rounded, and a small number can lose all of its digits by that");
        let hint = "calculate it in floating point from the start: cast what is divided or \
                    multiplied to `DOUBLE`";
        self.refuse(at, Code::TooInexact, message, Some(hint.to_owned()))
    }

    fn too_precise(&mut self, at: At<'_>) -> Stop {
        let text = self.short(at);
        let message = format!(
            "`{text}` can have more digits than the {DOUBLE_DIGITS} that floating point keeps"
        );
        let hint = format!("accept that with `CAST({} AS DOUBLE)`", self.text(at));
        self.refuse(at, Code::WrongType, message, Some(hint))
    }
}

/// How an operator is written in the portable language.
fn symbol(op: ArithmeticOp) -> &'static str {
    match op {
        ArithmeticOp::Add => "+",
        ArithmeticOp::Subtract => "-",
        ArithmeticOp::Concat => "||",
        ArithmeticOp::Multiply => "*",
        ArithmeticOp::Divide => "/",
        ArithmeticOp::Remainder => "%",
        _ => "?",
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

/// A condition with an operator between its operands.
fn joined(operands: &[Value], op: &str) -> Value {
    let sql: Vec<_> = operands.iter().map(Value::operand).collect();
    Value::condition(sql.join(op), &operands.iter().collect::<Vec<_>>())
}
