//! Works out the facts about each part of an expression, and what does not fit.

use std::ops::Range;

use semaform_model::{Related, Span};

use super::call;
use super::function::{Function, PartsOf, ValueRule, is_zero_number};
use super::model::{Checking, ExprFacts, Stage};
use super::parts::{Part, Role, parts};
use super::types::{Family, Nullability, Typed, ValueType};
use crate::error::Code;
use crate::names::excerpt;
use crate::resolve::resolved::ResolvedSql;
use crate::resolve::scope::Problem;
use crate::tree::{
    ArithmeticOp, Case, Cast, Chain, ComparisonOp, DatetimeKind, Expr, ExprKind, Extract, Literal,
    LiteralType, LogicOp,
};

/// Something wrong, and another place that shows why.
#[derive(Debug)]
pub(super) struct Fault {
    pub(super) problem: Problem,
    pub(super) related: Option<(Range<usize>, String)>,
}

impl Fault {
    /// With its related place in the document, if that is known exactly.
    pub(super) fn into_problem(self, place: impl Fn(Range<usize>) -> Span) -> Problem {
        let mut problem = self.problem;
        if let Some((range, message)) = self.related {
            problem.related.push(Related {
                message,
                span: place(range),
            });
        }
        problem
    }
}

/// A part or the beginning of a chain, as an operand of what is around it.
#[derive(Clone, Debug)]
pub(super) struct Operand {
    pub(super) range: Range<usize>,
    pub(super) facts: ExprFacts,
}

impl Operand {
    pub(super) fn typed(&self) -> Typed {
        Typed {
            value_type: self.facts.value_type,
            basis: self.facts.basis,
        }
    }

    pub(super) fn family(&self) -> Option<Family> {
        self.facts.value_type.family()
    }
}

/// How the values of a group have to fit together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Fit {
    /// All are in one family.
    Same,
    /// The same, but a string can stand beside any other, since warehouses convert one.
    Comparable,
}

pub(super) struct Walk<'a> {
    pub(super) text: &'a str,
    pub(super) parts: Vec<Part<'a>>,
    /// For each part. Those not reached yet are unknown.
    facts: Vec<ExprFacts>,
    steps: Vec<ExprFacts>,
    chains: Vec<(usize, usize)>,
    pub(super) faults: Vec<Fault>,
}

/// Checks an expression. The faults are in the order written.
pub(super) fn walk(sql: &ResolvedSql, text: &str) -> (Checking, Vec<Fault>) {
    let parts = parts(sql.expr());
    let mut walk = Walk {
        text,
        facts: vec![facts(Typed::UNKNOWN, Nullability::Unknown, Stage::Constant); parts.len()],
        parts,
        steps: Vec::new(),
        chains: Vec::new(),
        faults: Vec::new(),
    };
    // What a part contains comes after it, so this goes from the inside out.
    for index in (0..walk.parts.len()).rev() {
        let found = walk.part(index);
        if let Some(facts) = walk.facts.get_mut(index) {
            *facts = found;
        }
    }
    walk.finish()
}

pub(super) fn facts(typed: Typed, nullability: Nullability, stage: Stage) -> ExprFacts {
    ExprFacts {
        value_type: typed.value_type,
        basis: typed.basis,
        nullability,
        stage,
        function: None,
    }
}

impl<'a> Walk<'a> {
    fn finish(self) -> (Checking, Vec<Fault>) {
        let mut faults = self.faults;
        faults.sort_by_key(|it| it.problem.range.start);
        let count = self.parts.len();
        let mut facts = self.facts;
        facts.extend(self.steps);
        let chains = self.chains.into_iter().rev();
        let checking = Checking {
            parts: self.parts.iter().map(|it| it.expr.clone()).collect(),
            facts,
            chains: chains
                .map(|(chain, first)| (chain, count + first))
                .collect(),
        };
        (checking, faults)
    }

    /// What is directly inside a part, in the order written.
    pub(super) fn children(&self, index: usize) -> Vec<(Role, Operand)> {
        let mut found = Vec::new();
        let Some(end) = self.parts.get(index).map(|it| it.end) else {
            return found;
        };
        let mut next = index + 1;
        while let (Some(part), Some(facts)) = (self.parts.get(next), self.facts.get(next))
            && next < end
        {
            let operand = Operand {
                range: part.expr.range(),
                facts: *facts,
            };
            found.push((part.role, operand));
            next = part.end;
        }
        found
    }

    pub(super) fn fault(
        &mut self,
        code: Code,
        range: Range<usize>,
        message: impl Into<String>,
        hint: Option<String>,
    ) {
        let mut problem = Problem::new(code, range, message);
        problem.hint = hint;
        self.faults.push(Fault {
            problem,
            related: None,
        });
    }

    /// Whether the value can be in the family. If it is known to be in another, that is
    /// reported.
    pub(super) fn need(&mut self, what: &str, family: Family, it: &Operand) -> bool {
        let Some(found) = it.family() else {
            return true;
        };
        if family.contains(found) {
            return true;
        }
        let hint = match (family, found) {
            (Family::Number, Family::String) => {
                Some("convert it, as in `CAST(… AS DECIMAL)`".to_owned())
            }
            (Family::Number, Family::Date) => {
                Some("use `DATEADD` to move a date and `DATEDIFF` to compare two".to_owned())
            }
            (Family::Date | Family::DateOrTime, Family::String) => {
                Some("write `DATE '…'`, or convert it, as in `CAST(… AS DATE)`".to_owned())
            }
            _ => None,
        };
        let message = format!("{what} needs {}, but this is {}", family.a(), found.a());
        self.fault(Code::WrongType, it.range.clone(), message, hint);
        false
    }

    /// Whether the values can fit together. Each that is known not to is reported.
    pub(super) fn fit(&mut self, what: &str, fit: Fit, items: &[Operand]) -> bool {
        let families = items.iter().map(|it| (it, it.family()));
        let first = families
            .filter_map(|(it, family)| Some((it, family?)))
            .find(|(_, family)| fit == Fit::Same || *family != Family::String);
        let Some((first, expected)) = first else {
            return true;
        };
        let mut do_fit = true;
        for it in items {
            let Some(found) = it.family().filter(|found| *found != expected) else {
                continue;
            };
            if fit == Fit::Comparable && found == Family::String {
                continue;
            }
            do_fit = false;
            let message = match fit {
                Fit::Same => format!(
                    "{what} needs values of one kind, but this is {}, and another is {}",
                    found.a(),
                    expected.a()
                ),
                Fit::Comparable => {
                    format!("{what} cannot compare {} with {}", found.a(), expected.a())
                }
            };
            self.faults.push(Fault {
                problem: Problem::new(Code::WrongType, it.range.clone(), message),
                related: Some((first.range.clone(), format!("this is {}", expected.a()))),
            });
        }
        do_fit
    }

    /// Checks a number that has to be of a certain kind. `part` is the tree of the value.
    pub(super) fn keep(&mut self, what: &str, rule: ValueRule, it: &Operand, part: &Expr) {
        let Some((Literal::Number(number), negative)) = literal(part) else {
            return;
        };
        if !rule.holds(number, negative) {
            let message = format!("{what} needs {} here", rule.a());
            self.fault(Code::WrongConstant, it.range.clone(), message, None);
        }
    }

    fn part(&mut self, index: usize) -> ExprFacts {
        let Some(expr) = self.parts.get(index).map(|it| it.expr) else {
            return facts(Typed::UNKNOWN, Nullability::Unknown, Stage::Constant);
        };
        if let ExprKind::Call(call) = expr.kind() {
            return call::call(self, index, expr, call);
        }
        if let ExprKind::Position(_) = expr.kind() {
            return call::position(self, index);
        }
        let operands: Vec<_> = self.children(index).into_iter().map(|it| it.1).collect();
        let stage = operands
            .iter()
            .fold(Stage::Constant, |stage, it| stage.with(it.facts.stage));
        let (typed, nullability) = match expr.kind() {
            ExprKind::Name(_) => {
                return facts(Typed::UNKNOWN, Nullability::Unknown, Stage::Row);
            }
            ExprKind::Literal(it) => of_literal(it),
            ExprKind::TypedLiteral(it) => {
                let value_type = match it.literal_type {
                    LiteralType::Date => ValueType::Date,
                    LiteralType::Time => ValueType::Time,
                    LiteralType::Timestamp => ValueType::Timestamp,
                    LiteralType::TimestampNtz => ValueType::DateTime,
                };
                (Typed::proven(value_type), Nullability::NonNull)
            }
            ExprKind::CurrentDatetime(it) => {
                let value_type = match it {
                    DatetimeKind::Date => ValueType::Date,
                    DatetimeKind::Time => ValueType::Time,
                    DatetimeKind::Timestamp => ValueType::Timestamp,
                };
                (Typed::proven(value_type), Nullability::NonNull)
            }
            ExprKind::Chain(it) => return self.chain(index, it, &operands),
            ExprKind::Case(it) => self.case(it, &operands),
            ExprKind::Cast(it) => self.cast(it, &operands),
            ExprKind::Extract(it) => {
                let result = self.extract(it, &operands);
                return ExprFacts {
                    function: Some(Function::DatePart),
                    ..facts(result, either(&operands), stage)
                };
            }
            ExprKind::Sign(it) => {
                let what = if it.negative { "`-`" } else { "`+`" };
                let typed = match operands.first() {
                    Some(it) if self.need(what, Family::Number, it) => it.typed().as_number(),
                    _ => Typed::UNKNOWN,
                };
                (typed, either(&operands))
            }
            ExprKind::IsNull(_) => (BOOLEAN, Nullability::NonNull),
            ExprKind::IsDistinctFrom(_) => {
                let typed = self.condition("`IS DISTINCT FROM`", Fit::Comparable, &operands);
                (typed, Nullability::NonNull)
            }
            ExprKind::Comparison(it) => {
                let what = format!("`{}`", symbol(it.op));
                let typed = self.condition(&what, Fit::Comparable, &operands);
                (typed, either(&operands))
            }
            ExprKind::Between(_) => {
                let typed = self.condition("`BETWEEN`", Fit::Comparable, &operands);
                (typed, either(&operands))
            }
            ExprKind::InList(_) => {
                let typed = self.condition("`IN`", Fit::Comparable, &operands);
                (typed, either(&operands))
            }
            ExprKind::Not(_) => (
                self.all("`NOT`", Family::Boolean, &operands),
                either(&operands),
            ),
            ExprKind::Logic(it) => {
                let what = match it.op {
                    LogicOp::And => "`AND`",
                    LogicOp::Or => "`OR`",
                };
                (
                    self.all(what, Family::Boolean, &operands),
                    either(&operands),
                )
            }
            ExprKind::Like(it) => {
                let what = if it.ignores_case { "`ILIKE`" } else { "`LIKE`" };
                (self.all(what, Family::String, &operands), either(&operands))
            }
            // Handled above.
            ExprKind::Call(_) | ExprKind::Position(_) => (Typed::UNKNOWN, Nullability::Unknown),
        };
        facts(typed, nullability, stage)
    }

    /// A condition whose operands all have to be in the family.
    fn all(&mut self, what: &str, family: Family, operands: &[Operand]) -> Typed {
        let mut do_fit = true;
        for it in operands {
            do_fit &= self.need(what, family, it);
        }
        if do_fit { BOOLEAN } else { Typed::UNKNOWN }
    }

    fn condition(&mut self, what: &str, fit: Fit, operands: &[Operand]) -> Typed {
        if self.fit(what, fit, operands) {
            BOOLEAN
        } else {
            Typed::UNKNOWN
        }
    }

    fn chain(&mut self, index: usize, chain: &Chain, operands: &[Operand]) -> ExprFacts {
        let [first, rest @ ..] = operands else {
            return facts(Typed::UNKNOWN, Nullability::Unknown, Stage::Constant);
        };
        if rest.len() > 1 {
            self.chains.push((index, self.steps.len()));
        }
        let mut left = first.clone();
        for (at, (step, right)) in chain.rest.iter().zip(rest).enumerate() {
            let found = self.step(step.op, &left, right, &step.operand);
            if at + 1 < rest.len() {
                self.steps.push(found);
            }
            left = Operand {
                range: left.range.start..right.range.end,
                facts: found,
            };
        }
        left.facts
    }

    fn step(
        &mut self,
        op: ArithmeticOp,
        left: &Operand,
        right: &Operand,
        divisor: &Expr,
    ) -> ExprFacts {
        let nullability = left.facts.nullability.either(right.facts.nullability);
        let stage = Stage::Constant
            .with(left.facts.stage)
            .with(right.facts.stage);
        let what = match op {
            ArithmeticOp::Add => "`+`",
            ArithmeticOp::Subtract => "`-`",
            ArithmeticOp::Multiply => "`*`",
            ArithmeticOp::Divide => "`/`",
            ArithmeticOp::Remainder => "`%`",
            ArithmeticOp::Concat => {
                return facts(Typed::proven(ValueType::String), nullability, stage);
            }
        };
        let left_fits = self.need(what, Family::Number, left);
        if !self.need(what, Family::Number, right) || !left_fits {
            return facts(Typed::UNKNOWN, nullability, stage);
        }
        match op {
            ArithmeticOp::Divide => {
                let typed = left.typed().quotient(right.typed());
                facts(typed, divided(nullability, divisor), stage)
            }
            ArithmeticOp::Remainder => {
                let typed = left.typed().arithmetic(right.typed());
                facts(typed, divided(nullability, divisor), stage)
            }
            _ => facts(left.typed().arithmetic(right.typed()), nullability, stage),
        }
    }

    fn case(&mut self, case: &Case, operands: &[Operand]) -> (Typed, Nullability) {
        let has_operand = case.operand.is_some();
        let (operand, rest) = operands.split_at(usize::from(has_operand).min(operands.len()));
        let (branches, otherwise) = rest.split_at((case.branches.len() * 2).min(rest.len()));
        let mut conditions = operand.to_vec();
        let mut results = Vec::new();
        for branch in branches.chunks(2) {
            conditions.extend(branch.first().cloned());
            results.extend(branch.get(1).cloned());
        }
        results.extend_from_slice(otherwise);
        if has_operand {
            self.fit("`CASE`", Fit::Comparable, &conditions);
        } else {
            self.all("`WHEN`", Family::Boolean, &conditions);
        }
        let typed = if self.fit("`CASE`", Fit::Same, &results) {
            holding(&results)
        } else {
            Typed::UNKNOWN
        };
        let nullability = match case.otherwise {
            Some(_) => either(&results),
            None => Nullability::Nullable,
        };
        (typed, nullability)
    }

    fn cast(&mut self, cast: &Cast, operands: &[Operand]) -> (Typed, Nullability) {
        let nullability = if cast.null_on_failure {
            Nullability::Nullable
        } else {
            either(operands)
        };
        let name = &cast.target.name;
        let types = [
            ("VARCHAR", ValueType::String),
            ("STRING", ValueType::String),
            ("INTEGER", ValueType::Integer),
            ("INT", ValueType::Integer),
            ("BIGINT", ValueType::Integer),
            ("DECIMAL", ValueType::Decimal),
            ("NUMERIC", ValueType::Decimal),
            ("FLOAT", ValueType::Float),
            ("DOUBLE", ValueType::Float),
            ("BOOLEAN", ValueType::Boolean),
            ("DATE", ValueType::Date),
            ("TIMESTAMP", ValueType::Timestamp),
            ("TIMESTAMP_NTZ", ValueType::DateTime),
            ("TIME", ValueType::Time),
        ];
        let known = types
            .iter()
            .find(|it| !name.quoted && it.0.eq_ignore_ascii_case(&name.value));
        let range = cast.target.range.clone();
        let written = excerpt(self.text.get(range.clone()).unwrap_or_default());
        let message = match known {
            Some((_, value_type))
                if cast.target.arguments.is_empty() || *value_type == ValueType::Decimal =>
            {
                return (Typed::proven(*value_type), nullability);
            }
            Some((name, _)) => format!("`{name}` takes no numbers in `CAST`"),
            None => format!("`{written}` is not a type that `CAST` can give"),
        };
        let names: Vec<_> = types.iter().map(|it| it.0).collect();
        let hint = match known {
            Some((name, _)) => format!("write `{name}`"),
            None => format!("the types are {}", names.join(", ")),
        };
        self.fault(Code::UnknownCastType, range, message, Some(hint));
        (Typed::UNKNOWN, nullability)
    }

    fn extract(&mut self, extract: &Extract, operands: &[Operand]) -> Typed {
        let field = &extract.field;
        let part = Some(field.value.as_str()).filter(|_| !field.quoted);
        let family = match part.and_then(|it| of_part(it, PartsOf::Extract)) {
            Some(family) => family,
            None => {
                self.unknown_part("`EXTRACT`", PartsOf::Extract, field.range.clone());
                Family::DateOrTime
            }
        };
        match operands.first() {
            Some(it) if !self.need("`EXTRACT`", family, it) => Typed::UNKNOWN,
            _ => Typed::proven(ValueType::Integer),
        }
    }

    pub(super) fn unknown_part(&mut self, what: &str, parts: PartsOf, range: Range<usize>) {
        let names: Vec<_> = names_of(parts).map(str::to_lowercase).collect();
        let written = match parts {
            PartsOf::Extract if what == "`EXTRACT`" => names.join(", "),
            _ => format!("'{}'", names.join("', '")),
        };
        let message = format!("this is not a part of a date that {what} knows");
        let hint = format!("write one of {written}");
        self.fault(Code::UnknownDatePart, range, message, Some(hint));
    }
}

pub(super) const BOOLEAN: Typed = Typed::proven(ValueType::Boolean);

/// Of a value that is null if and only if one of these is.
pub(super) fn either(operands: &[Operand]) -> Nullability {
    let all = operands.iter().map(|it| it.facts.nullability);
    all.fold(Nullability::NonNull, Nullability::either)
}

/// The smallest type that holds all, of which there is at least one.
pub(super) fn holding(operands: &[Operand]) -> Typed {
    let null = Typed::proven(ValueType::Null);
    operands
        .iter()
        .fold(null, |typed, it| typed.holding(it.typed()))
}

/// Of a quotient or remainder, since some warehouses give null for dividing by zero.
pub(super) fn divided(of_operands: Nullability, divisor: &Expr) -> Nullability {
    match literal(divisor) {
        Some((Literal::Number(number), _)) if !is_zero_number(number) => of_operands,
        _ => of_operands.at_most_unknown(),
    }
}

/// A literal with any number of signs before it, and whether they make it negative.
pub(super) fn literal(expr: &Expr) -> Option<(&Literal, bool)> {
    let (mut expr, mut negative) = (expr, false);
    loop {
        match expr.kind() {
            ExprKind::Sign(it) => {
                negative ^= it.negative;
                expr = &it.operand;
            }
            ExprKind::Literal(it) => return Some((it, negative)),
            _ => return None,
        }
    }
}

fn of_literal(literal: &Literal) -> (Typed, Nullability) {
    let value_type = match literal {
        Literal::Number(text) if text.contains(['e', 'E']) => ValueType::Float,
        Literal::Number(text) if text.contains('.') => ValueType::Decimal,
        Literal::Number(_) => ValueType::Integer,
        Literal::String(_) => ValueType::String,
        Literal::Boolean(_) => ValueType::Boolean,
        Literal::Null => {
            return (Typed::proven(ValueType::Null), Nullability::Nullable);
        }
    };
    (Typed::proven(value_type), Nullability::NonNull)
}

const DATE_PARTS: [&str; 7] = [
    "YEAR",
    "QUARTER",
    "MONTH",
    "WEEK",
    "DAY",
    "DAYOFWEEK",
    "DAYOFYEAR",
];
const TIME_PARTS: [&str; 4] = ["HOUR", "MINUTE", "SECOND", "MILLISECOND"];

fn names_of(parts: PartsOf) -> impl Iterator<Item = &'static str> {
    let only_extracted = ["DAYOFWEEK", "DAYOFYEAR", "MILLISECOND"];
    let names = DATE_PARTS.into_iter().chain(TIME_PARTS);
    names.filter(move |it| parts == PartsOf::Extract || !only_extracted.contains(it))
}

/// What has the part, if the functions know it.
pub(super) fn of_part(name: &str, parts: PartsOf) -> Option<Family> {
    let name = names_of(parts).find(|it| it.eq_ignore_ascii_case(name))?;
    Some(if TIME_PARTS.contains(&name) {
        Family::DateOrTime
    } else {
        Family::Date
    })
}

fn symbol(op: ComparisonOp) -> &'static str {
    match op {
        ComparisonOp::Equal => "=",
        ComparisonOp::NotEqual => "<>",
        ComparisonOp::Less => "<",
        ComparisonOp::LessOrEqual => "<=",
        ComparisonOp::Greater => ">",
        ComparisonOp::GreaterOrEqual => ">=",
    }
}
