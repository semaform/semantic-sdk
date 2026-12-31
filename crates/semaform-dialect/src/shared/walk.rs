//! Goes through a checked expression and writes each of its parts.

use std::collections::HashMap;

use semaform_expr::{
    ArithmeticOp, CheckedModel, DatetimeKind, Expr, ExprId, ExprKind, MetricId, Owner, Queryable,
    ResolvedExpression, ResolvedSql, Target, excerpt,
};

use super::dialect::{Dialect, Kind};
use super::value::Value;
use crate::name::Name;
use crate::part;
use crate::refusal::{Code, Refusal, Refusals};

/// The most bytes of SQL for one expression.
pub(crate) const MAX_SQL: usize = 1 << 20;
const TOO_LONG: &str = "the SQL would be over 1048576 bytes long";
/// The bytes that are written for all parts together. Every operator copies its operands, so a
/// long chain could take very long to end over the limit above.
const MAX_WRITTEN: usize = 1 << 26;

/// This part cannot be written. The reason is in the list already.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Stop;

/// What was made of a part.
pub(crate) type Made<T> = Result<T, Stop>;

/// A part of the expression, for messages.
#[derive(Clone, Copy, Debug)]
pub(crate) enum At<'e> {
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
pub(crate) type Operand<'e, D> = (Value<D>, At<'e>);

/// Why the expression of a name is refused.
#[derive(Clone, Debug)]
struct NameRefused {
    code: Code,
    message: String,
}

pub(crate) struct Walk<'a, D: Dialect> {
    pub(crate) model: &'a CheckedModel,
    pub(crate) source: &'a D::Source<'a>,
    owner: Owner,
    pub(crate) names: &'a ResolvedSql,
    refusals: Refusals,
    /// How many bytes were written for all parts so far.
    written: usize,
    /// The expressions of the names used so far.
    known: HashMap<Owner, Result<Value<D>, NameRefused>>,
}

/// Writes the whole expression of a field or metric. `written` counts the bytes written for
/// it and everything that it uses.
pub(crate) fn owner<'a, D: Dialect>(
    model: &'a CheckedModel,
    owner: Owner,
    source: &'a D::Source<'a>,
    written: &mut usize,
) -> Result<Value<D>, Refusals> {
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
    let mut walk = Walk::<D> {
        model,
        source,
        owner,
        names,
        refusals: Refusals::default(),
        written: *written,
        known: HashMap::new(),
    };
    let made = walk.value(names.expr());
    let made = made.and_then(|it| walk.with_room_around(it, names.expr()));
    let made = made.and_then(|it| walk.as_owner(it, names.expr()));
    *written = walk.written;
    made.map_err(|Stop| walk.refusals)
}

impl<'a, D: Dialect> Walk<'a, D> {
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
    pub(crate) fn text(&self, at: At<'_>) -> String {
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
    pub(crate) fn operand_text(&self, at: At<'_>) -> String {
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
    pub(crate) fn short(&self, at: At<'_>) -> String {
        excerpt(&self.text(at)).to_string()
    }

    pub(crate) fn refuse(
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

    pub(crate) fn no_equivalent(&mut self, at: At<'_>, message: impl Into<String>) -> Stop {
        self.refuse(at, Code::NoEquivalent, message, None)
    }

    pub(crate) fn wrong_type(&mut self, at: At<'_>, found: D::Type, needed: &str) -> Stop {
        let text = self.short(at);
        let message = format!(
            "`{text}` is {}, and {needed} is needed here",
            found.describe()
        );
        self.refuse(at, Code::WrongType, message, None)
    }

    /// A number that has no fraction, but was written with a point, is no text.
    pub(crate) fn without_point(&mut self, value: &Value<D>, at: At<'_>) -> Made<()> {
        if !value.has_point {
            return Ok(());
        }
        let text = self.short(at);
        let message = format!(
            "`{text}` has a number with a point or an exponent, and warehouses differ in the \
             zeros that its text has"
        );
        let hint = format!(
            "say that it is whole, as in `CAST({} AS INTEGER)`",
            self.text(at)
        );
        Err(self.refuse(at, Code::WrongType, message, Some(hint)))
    }

    /// Writes a part.
    pub(crate) fn value(&mut self, part: &Expr) -> Made<Value<D>> {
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

    fn kind(&mut self, part: &Expr, at: At<'_>) -> Made<Value<D>> {
        match part.kind() {
            ExprKind::Name(_) => self.name(part),
            ExprKind::Literal(it) => D::literal(self, it, at),
            ExprKind::TypedLiteral(it) => D::typed_literal(self, it, at),
            ExprKind::CurrentDatetime(kind) => Err(self.current(*kind, at)),
            ExprKind::Sign(it) => D::sign(self, it),
            ExprKind::Chain(it) => D::chain(self, it, part),
            ExprKind::Not(it) => self.not(it),
            ExprKind::Logic(it) => self.logic(it),
            ExprKind::Comparison(it) => self.comparison(it),
            ExprKind::Between(it) => self.between(it),
            ExprKind::InList(it) => self.in_list(it),
            ExprKind::Like(it) => D::like(self, it),
            ExprKind::IsNull(it) => self.is_null(it),
            ExprKind::IsDistinctFrom(it) => self.is_distinct(it),
            ExprKind::Case(it) => self.case(it),
            ExprKind::Call(it) => D::call(self, it, part),
            ExprKind::Cast(it) => D::cast(self, it, part),
            ExprKind::Extract(it) => D::extract(self, it, at),
            ExprKind::Position(it) => D::position(self, &it.needle, &it.haystack),
            _ => {
                let text = self.short(at);
                Err(self.no_equivalent(at, format!("`{text}` cannot be written for {}", D::NAME)))
            }
        }
    }

    pub(crate) fn within_limit(&mut self, value: &Value<D>, at: At<'_>) -> Made<()> {
        self.written = self.written.saturating_add(value.length());
        let message = if value.sql.len() > MAX_SQL {
            TOO_LONG.to_owned()
        } else if self.is_exhausted() {
            "this takes too long to write".to_owned()
        } else {
            return Ok(());
        };
        Err(self.refuse(at, Code::TooLong, message, None))
    }

    /// Whether there is room for what stands around the whole expression.
    fn with_room_around(&mut self, value: Value<D>, part: &Expr) -> Made<Value<D>> {
        if value.sql.len().saturating_add(D::AROUND) > MAX_SQL {
            return Err(self.refuse(At::Part(part), Code::TooLong, TOO_LONG, None));
        }
        Ok(value)
    }

    /// Whether the field or metric can have this type.
    fn as_owner(&mut self, value: Value<D>, part: &Expr) -> Made<Value<D>> {
        let (Owner::Field(_), Some(message)) = (self.owner, D::not_a_field(value.value_type))
        else {
            return Ok(value);
        };
        let at = At::Part(part);
        let hint = format!(
            "say only whether there is a value, as in `{} IS NOT NULL`",
            self.operand_text(at)
        );
        Err(self.refuse(at, Code::WrongType, message, Some(hint)))
    }

    fn is_exhausted(&self) -> bool {
        self.written > MAX_WRITTEN
    }

    /// Writes several parts, all of them even if one is refused.
    pub(crate) fn values<'e>(
        &mut self,
        parts: impl IntoIterator<Item = &'e Expr>,
    ) -> Made<Vec<Operand<'e, D>>> {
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

    fn name(&mut self, part: &Expr) -> Made<Value<D>> {
        let at = At::Part(part);
        match self.names.target(part) {
            Some(Target::SourceColumn(column)) => {
                let dataset = match self.owner {
                    Owner::Field(id) => Some(id.dataset()),
                    Owner::Metric(MetricId::Dataset(id)) => Some(id.dataset()),
                    Owner::Metric(MetricId::Model(_)) => None,
                };
                let found = dataset.and_then(|it| D::column(self.source, it, column));
                let Some((name, column_type)) = found else {
                    let text = self.short(at);
                    let message = format!("the source has no column `{text}`");
                    return Err(self.refuse(at, Code::UnknownName, message, None));
                };
                let sql = self.write_name(&name, at)?;
                D::column_value(sql, column_type).ok_or_else(|| {
                    let text = self.short(at);
                    let message = format!("the column `{text}` has an impossible type");
                    self.refuse(at, Code::UnknownName, message, None)
                })
            }
            Some(Target::Field(id)) => {
                let name = D::field(self.source, *id);
                self.declared(Owner::Field(*id), name, at)
            }
            _ => {
                let text = self.short(at);
                Err(self.no_equivalent(at, format!("`{text}` cannot be used here")))
            }
        }
    }

    fn write_name(&mut self, name: &Name, at: At<'_>) -> Made<String> {
        D::write_name(name).map_err(|error| {
            let text = self.short(at);
            let message = format!("the name for `{text}` cannot be written: {error}");
            self.refuse(at, Code::UnknownName, message, None)
        })
    }

    /// The name of a field or metric, with what is known from its own expression.
    pub(crate) fn declared(
        &mut self,
        owner: Owner,
        name: Option<Name>,
        at: At<'_>,
    ) -> Made<Value<D>> {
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
            let made = self::owner::<D>(model, owner, source, &mut self.written);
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
            Ok(value) => {
                let value = Value {
                    sql,
                    is_operator: false,
                    is_never_null: false,
                    ..value
                };
                Ok(match owner {
                    Owner::Field(_) => value,
                    Owner::Metric(_) => D::metric_value(value),
                })
            }
            Err(NameRefused { code, message }) => {
                let name = part::describe(model, owner);
                let message = format!("{name} is refused: {message}");
                Err(self.refuse(at, code, message, None))
            }
        }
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
}

/// How an operator is written in the portable language.
pub(crate) fn symbol(op: ArithmeticOp) -> &'static str {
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
