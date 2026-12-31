//! Works out the facts about each part of an expression, and what does not fit.

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::ops::Range;

use semaform_model::{Related, Span};

use super::call;
use super::context::{CallKind, Context, InWindow, contexts};
use super::empty::{self, Empty, Failure};
use super::function::{Function, PartsOf, ValueRule, is_zero_number};
use super::metric::Outcome;
use super::model::{Checking, ExprFacts, ExprId, Known, Owner, Stage};
use super::parts::{Part, Role, parts};
use super::require::{Noted, RequirementKind, SourceName, Use};
use super::types::{Basis, Family, Nullability, Typed, ValueType};
use crate::error::Code;
use crate::names::{SqlName, excerpt};
use crate::resolve::ids::{DatasetId, MetricId};
use crate::resolve::resolved::{ResolvedSql, Target};
use crate::resolve::scope::{Problem, Scope};
use crate::token::lex;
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
    /// The position of the part, or of the beginning of a chain, among the facts.
    pub(super) index: usize,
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
    sql: &'a ResolvedSql,
    pub(super) text: &'a str,
    pub(super) known: &'a Known,
    pub(super) owner: Owner,
    pub(super) scope: Scope,
    pub(super) parts: Vec<Part<'a>>,
    /// For each part.
    pub(super) contexts: Vec<Context>,
    /// For each part. Those not reached yet are unknown.
    facts: Vec<ExprFacts>,
    steps: Vec<ExprFacts>,
    step_ranges: Vec<Range<usize>>,
    chains: Vec<(usize, usize)>,
    pub(super) faults: Vec<Fault>,
    noted: Vec<Noted>,
    uses: Vec<Use>,
}

/// What there is to know about an expression.
pub(super) struct Walked {
    pub(super) checking: Checking,
    /// Of a metric.
    pub(super) outcome: Option<Outcome>,
    /// Whether a constant in it can fail.
    pub(super) of_constants: Failure,
    /// The source column that it is, if it is nothing else.
    pub(super) column: Option<SqlName>,
    /// In the order written.
    pub(super) faults: Vec<Fault>,
    /// What the warehouse must confirm, in the order written.
    pub(super) noted: Vec<Noted>,
    /// In the order written.
    pub(super) uses: Vec<Use>,
}

/// Checks an expression.
pub(super) fn walk(sql: &ResolvedSql, text: &str, known: &Known, owner: Owner) -> Walked {
    let parts = parts(sql.expr());
    let mut walk = Walk {
        sql,
        text,
        known,
        owner,
        scope: owner.scope(),
        contexts: contexts(&parts),
        facts: vec![facts(Typed::UNKNOWN, Nullability::Unknown, Stage::Constant); parts.len()],
        parts,
        steps: Vec::new(),
        step_ranges: Vec::new(),
        chains: Vec::new(),
        faults: Vec::new(),
        noted: Vec::new(),
        uses: Vec::new(),
    };
    // What a part contains comes after it, so this goes from the inside out.
    for index in (0..walk.parts.len()).rev() {
        let count = walk.faults.len();
        let mut found = walk.part(index);
        // The steps of a chain say it of themselves.
        let is_chain = walk
            .parts
            .get(index)
            .is_some_and(|it| matches!(it.expr.kind(), ExprKind::Chain(_)));
        if walk.faults.len() > count && !is_chain {
            // What is around a wrong part must not find fault with it again.
            found = found.without_type();
        }
        if let Some(facts) = walk.facts.get_mut(index) {
            *facts = found;
        }
    }
    walk.has_an_aggregate();
    let empties = empty::all(&walk);
    let whole = empties.first().copied().unwrap_or(Empty::UNREAD);
    let is_metric = matches!(owner, Owner::Metric(_));
    let outcome = is_metric.then(|| Outcome::of(&walk, &empties));
    walk.finish(outcome, whole.of_constants())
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

impl ExprFacts {
    fn without_type(self) -> Self {
        Self {
            value_type: ValueType::Unknown,
            basis: Basis::Unestablished,
            ..self
        }
    }
}

impl<'a> Walk<'a> {
    fn finish(self, outcome: Option<Outcome>, of_constants: Failure) -> Walked {
        let column = self.column(0).map(|it| it.1);
        let mut faults = self.faults;
        faults.sort_by_key(|it| it.problem.range.start);
        // An outer part before those in it. What one part needs stays in order.
        let mut noted = self.noted;
        noted.sort_by_key(|it| (it.range.start, Reverse(it.range.end)));
        let mut uses = self.uses;
        uses.sort_by_key(|it| it.range.start);
        let count = self.parts.len();
        let mut facts = self.facts;
        facts.extend(self.steps);
        let chains = self.chains.into_iter().rev();
        let checking = Checking {
            parts: self.parts.iter().map(|it| it.expr.clone()).collect(),
            facts,
            step_ranges: self.step_ranges,
            chains: chains
                .map(|(chain, first)| (chain, count + first))
                .collect(),
        };
        Walked {
            checking,
            outcome,
            of_constants,
            column,
            faults,
            noted,
            uses,
        }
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
                index: next,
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
            self.require_family(family, it);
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

    fn note(&mut self, kind: RequirementKind, it: &Operand) {
        self.noted.push(Noted {
            kind,
            index: it.index,
            range: it.range.clone(),
            name: None,
        });
    }

    /// Asks for a family that is not known. `NULL` fits everywhere.
    fn require_family(&mut self, family: Family, it: &Operand) {
        if it.facts.value_type == ValueType::Null {
            return;
        }
        self.note(RequirementKind::Family(family), it);
        if let Some(column) = self.column(it.index) {
            self.uses.push(Use {
                column,
                family,
                range: it.range.clone(),
            });
        }
    }

    /// The source column that the part is, perhaps through a field that is nothing else.
    pub(super) fn column(&self, index: usize) -> Option<SourceName> {
        match self.target(self.parts.get(index)?.expr)? {
            Target::SourceColumn(name) => Some((self.scope.dataset()?, SqlName::written(name))),
            Target::Field(id) => {
                let column = self.known.field(*id)?.column.clone()?;
                Some((id.dataset(), column))
            }
            _ => None,
        }
    }

    /// Asks that values of families that are not known are in the same one. `known` is the
    /// first whose family is.
    fn note_same(&mut self, known: Option<(&Operand, Family)>, items: &[Operand]) {
        let mut open = items
            .iter()
            .filter(|it| it.family().is_none() && it.facts.value_type != ValueType::Null);
        if let Some((_, family)) = known {
            open.for_each(|it| self.require_family(family, it));
        } else if let Some(first) = open.next() {
            let first = ExprId::new(self.owner, first.index);
            open.for_each(|it| self.note(RequirementKind::SameFamily(first), it));
        }
    }

    /// Asks that values can be compared, if their families do not already say so. `index` is
    /// the part that compares them.
    fn note_comparable(&mut self, index: usize, items: &[Operand]) {
        let items: Vec<_> = items
            .iter()
            .filter(|it| it.facts.value_type != ValueType::Null)
            .collect();
        let Some((first, others)) = items.split_first() else {
            return;
        };
        let family = first.family();
        if family.is_some() && others.iter().all(|it| it.family() == family) {
            return;
        }
        match (others, self.parts.get(index)) {
            ([], _) | (_, None) => {}
            ([second], _) => {
                let first = ExprId::new(self.owner, first.index);
                self.note(RequirementKind::Comparable(first), second);
            }
            // `'1'` may be comparable with both `1` and `TRUE`, so pairs are not enough.
            (_, Some(part)) => self.noted.push(Noted {
                kind: RequirementKind::OneFamily,
                index,
                range: part.expr.range(),
                name: None,
            }),
        }
    }

    /// Asks that a value beside `||` can be a string.
    pub(super) fn text(&mut self, it: &Operand) {
        if it.family() != Some(Family::String) && it.facts.value_type != ValueType::Null {
            self.note(RequirementKind::Text, it);
        }
    }

    /// Reports each value that is known not to fit with the others. `index` is the part that
    /// they are in.
    pub(super) fn fit(&mut self, index: usize, what: &str, fit: Fit, items: &[Operand]) {
        let families = items.iter().map(|it| (it, it.family()));
        let first = families
            .filter_map(|(it, family)| Some((it, family?)))
            .find(|(_, family)| fit == Fit::Same || *family != Family::String);
        match fit {
            Fit::Same => self.note_same(first, items),
            Fit::Comparable => self.note_comparable(index, items),
        }
        let Some((first, expected)) = first else {
            return;
        };
        for it in items {
            let Some(found) = it.family().filter(|found| *found != expected) else {
                continue;
            };
            if fit == Fit::Comparable && found == Family::String {
                continue;
            }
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
    }

    /// Checks a value that must not depend on rows. `part` is the tree of the value.
    pub(super) fn constant(&mut self, what: &str, rule: ValueRule, it: &Operand, part: &Expr) {
        if it.facts.stage != Stage::Constant {
            let message = format!("{what} needs a constant here, but this depends on rows");
            self.fault(Code::WrongConstant, it.range.clone(), message, None);
        } else if it.facts.value_type == ValueType::Null
            || matches!(literal(part), Some((Literal::Null, _)))
        {
            let message = format!("{what} needs {} here, not `NULL`", rule.a());
            self.fault(Code::WrongConstant, it.range.clone(), message, None);
        } else if self.need(what, Family::Number, it) {
            self.keep(what, rule, it, part);
        }
    }

    /// Checks a number that has to be of a certain kind. `part` is the tree of the value.
    pub(super) fn keep(&mut self, what: &str, rule: ValueRule, it: &Operand, part: &Expr) {
        let (number, negative) = match literal(part) {
            Some((Literal::Number(number), negative)) => (number, negative),
            Some(_) => return,
            None => {
                let is_kept = match it.facts.value_type {
                    ValueType::Null => true,
                    ValueType::Integer => rule == ValueRule::Whole,
                    _ => false,
                };
                if !is_kept {
                    self.note(RequirementKind::Value(rule), it);
                }
                return;
            }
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
            ExprKind::Name(_) => return self.name(index, expr),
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
            ExprKind::Case(it) => self.case(index, it, &operands),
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
                self.all(what, Family::Number, &operands);
                let typed = operands.first().map_or(Typed::UNKNOWN, Operand::typed);
                (typed.as_number(), either(&operands))
            }
            ExprKind::IsNull(_) => (BOOLEAN, Nullability::NonNull),
            ExprKind::IsDistinctFrom(_) => {
                self.fit(index, "`IS DISTINCT FROM`", Fit::Comparable, &operands);
                (BOOLEAN, Nullability::NonNull)
            }
            ExprKind::Comparison(it) => {
                let what = format!("`{}`", symbol(it.op));
                self.fit(index, &what, Fit::Comparable, &operands);
                (BOOLEAN, compared(&operands))
            }
            ExprKind::Between(_) => {
                self.fit(index, "`BETWEEN`", Fit::Comparable, &operands);
                (BOOLEAN, compared(&operands))
            }
            ExprKind::InList(_) => {
                self.fit(index, "`IN`", Fit::Comparable, &operands);
                (BOOLEAN, compared(&operands))
            }
            ExprKind::Not(_) => {
                self.all("`NOT`", Family::Boolean, &operands);
                (BOOLEAN, either(&operands))
            }
            ExprKind::Logic(it) => {
                let what = match it.op {
                    LogicOp::And => "`AND`",
                    LogicOp::Or => "`OR`",
                };
                self.all(what, Family::Boolean, &operands);
                (BOOLEAN, either(&operands))
            }
            ExprKind::Like(it) => {
                let what = if it.ignores_case { "`ILIKE`" } else { "`LIKE`" };
                self.all(what, Family::String, &operands);
                (BOOLEAN, either(&operands))
            }
            // Handled above.
            ExprKind::Call(_) | ExprKind::Position(_) => (Typed::UNKNOWN, Nullability::Unknown),
        };
        facts(typed, nullability, stage)
    }

    fn name(&mut self, index: usize, name: &Expr) -> ExprFacts {
        let (typed, stage) = match self.sql.target(name) {
            Some(Target::Field(id)) => {
                let field = self.known.field(*id);
                (field.map_or(Typed::UNKNOWN, |it| it.seen), Stage::Row)
            }
            Some(Target::DatasetMetric(id)) => {
                let metric = self.known.metric(MetricId::Dataset(*id));
                let seen = metric.map_or(Typed::UNKNOWN, |it| it.seen);
                (seen, Stage::Aggregate)
            }
            Some(Target::SourceMeasure(_)) => (Typed::UNKNOWN, Stage::Aggregate),
            Some(Target::SourceColumn(_) | Target::DatePart(_)) | None => {
                (Typed::UNKNOWN, Stage::Row)
            }
        };
        let source = match self.sql.target(name) {
            Some(Target::SourceColumn(name)) => Some((RequirementKind::SourceColumn, name)),
            Some(Target::SourceMeasure(name)) => Some((RequirementKind::SourceMeasure, name)),
            _ => None,
        };
        if let Some((kind, written)) = source {
            let dataset = self.scope.dataset();
            self.noted.push(Noted {
                kind,
                index,
                range: name.range(),
                name: dataset.map(|it| (it, SqlName::written(written))),
            });
        }
        let context = self.context(index);
        if stage == Stage::Row
            && matches!(self.scope, Scope::DatasetMetric(_))
            && !context.in_aggregate
            && !context.is_excused
            && context.in_window != Some(InWindow::Placement)
        {
            let message = match context.in_window {
                None => {
                    "a dataset's metric takes each value from an aggregate, but this is one \
                     for each row"
                }
                Some(_) => {
                    "a window in a dataset's metric computes on aggregates, but this is a \
                     value for each row"
                }
            };
            self.fault(Code::NotAggregated, name.range(), message, None);
        }
        facts(typed, Nullability::Unknown, stage)
    }

    pub(super) fn context(&self, index: usize) -> Context {
        self.contexts.get(index).copied().unwrap_or_default()
    }

    /// Reports a dataset's metric that computes nothing from rows. If something else is
    /// wrong, that can be the reason.
    fn has_an_aggregate(&mut self) {
        if !matches!(self.scope, Scope::DatasetMetric(_)) || !self.faults.is_empty() {
            return;
        }
        let is_aggregate = |it: &Part<'_>| match it.expr.kind() {
            ExprKind::Call(call) => {
                matches!(CallKind::of(call), CallKind::Aggregate | CallKind::Agg)
            }
            _ => false,
        };
        if !self.parts.iter().any(is_aggregate) {
            let message = "a dataset's metric needs an aggregate, such as `SUM`";
            self.fault(Code::NotAggregated, self.sql.expr().range(), message, None);
        }
    }

    pub(super) fn stage(&self, index: usize) -> Stage {
        self.facts.get(index).map_or(Stage::Mixed, |it| it.stage)
    }

    pub(super) fn nullability(&self, index: usize) -> Nullability {
        let facts = self.facts.get(index);
        facts.map_or(Nullability::Unknown, |it| it.nullability)
    }

    pub(super) fn family(&self, index: usize) -> Option<Family> {
        self.facts.get(index)?.value_type.family()
    }

    /// Whether the part has the type of the literal `NULL`, which fits everywhere.
    pub(super) fn is_null_literal(&self, index: usize) -> bool {
        let facts = self.facts.get(index);
        facts.is_some_and(|it| it.value_type == ValueType::Null)
    }

    pub(super) fn target(&self, part: &Expr) -> Option<&'a Target> {
        self.sql.target(part)
    }

    /// The parts directly inside another, each with those inside it.
    pub(super) fn inside(&self, index: usize) -> Vec<(Role, Range<usize>)> {
        let mut found = Vec::new();
        let end = self.parts.get(index).map_or(index, |it| it.end);
        let mut next = index + 1;
        while let Some(part) = self.parts.get(next)
            && next < end
        {
            found.push((part.role, next..part.end));
            next = part.end;
        }
        found
    }

    /// The datasets that a name in these parts belongs to, each with its first name.
    pub(super) fn datasets(&self, parts: Range<usize>) -> BTreeMap<DatasetId, &'a Expr> {
        let mut found = BTreeMap::new();
        for part in self.parts.get(parts).unwrap_or_default() {
            let dataset = match self.sql.target(part.expr) {
                Some(Target::Field(id)) => id.dataset(),
                Some(Target::DatasetMetric(id)) => id.dataset(),
                _ => continue,
            };
            found.entry(dataset).or_insert(part.expr);
        }
        found
    }

    /// Checks that every operand can be in the family.
    pub(super) fn all(&mut self, what: &str, family: Family, operands: &[Operand]) {
        for it in operands {
            self.need(what, family, it);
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
        let mut steps = chain.rest.iter().zip(rest).peekable();
        while let Some((step, right)) = steps.next() {
            let found = self.step(step.op, &left, right, &step.operand);
            left.facts = found;
            if let Some((next, _)) = steps.peek() {
                self.steps.push(found);
                left.index = self.parts.len() + self.steps.len() - 1;
                let start = self.parts.get(index).map(|it| it.expr.range().start);
                let start = start.unwrap_or(left.range.start);
                left.range = start..self.closed(right.range.end, next.op_range.start);
                self.step_ranges.push(left.range.clone());
            }
        }
        left.facts
    }

    /// The end of an operand with the parentheses around it, which come before `limit`.
    fn closed(&self, end: usize, limit: usize) -> usize {
        // Comments can stand between them.
        let tokens = self.text.get(end..limit).and_then(|gap| lex(gap).ok());
        let last = tokens
            .iter()
            .flatten()
            .rev()
            .find(|it| !it.range.is_empty());
        last.map_or(end, |it| end + it.range.end)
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
                self.text(left);
                self.text(right);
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

    fn case(&mut self, index: usize, case: &Case, operands: &[Operand]) -> (Typed, Nullability) {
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
            self.fit(index, "`CASE`", Fit::Comparable, &conditions);
        } else {
            self.all("`WHEN`", Family::Boolean, &conditions);
        }
        self.fit(index, "`CASE`", Fit::Same, &results);
        let nullability = match case.otherwise {
            Some(_) => either(&results),
            None => Nullability::Nullable,
        };
        (holding(&results), nullability)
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
                let from = operands.first().map(|it| it.facts.value_type);
                let is_safe = match (from, value_type) {
                    (_, ValueType::String) | (Some(ValueType::Integer), ValueType::Float) => true,
                    // It can have too few digits.
                    (_, ValueType::Decimal) => false,
                    (from, to) => from == Some(*to),
                };
                // Some warehouses give null for what they cannot convert.
                let nullability = if is_safe {
                    nullability
                } else {
                    nullability.at_most_unknown()
                };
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
        let part = of_part(&field.value, PartsOf::Extract).filter(|_| !field.quoted);
        if part.is_none() {
            self.unknown_part("`EXTRACT`", PartsOf::Extract, field.range.clone());
        }
        self.all("`EXTRACT`", part.unwrap_or(Family::DateOrTime), operands);
        Typed::proven(ValueType::Integer)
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

/// Of a comparison of all of these. If a string has to be converted for it, some warehouses
/// give null for one that they cannot convert.
fn compared(operands: &[Operand]) -> Nullability {
    let mut families = operands
        .iter()
        .filter(|it| it.facts.value_type != ValueType::Null)
        .map(Operand::family);
    let first = families.next().flatten();
    if families.all(|it| it.is_some() && it == first) {
        either(operands)
    } else {
        either(operands).at_most_unknown()
    }
}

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
