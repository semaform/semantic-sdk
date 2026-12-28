//! Calls with their clauses, and the forms with their own syntax.

use super::{Failure, MAX_NESTING, Parsed, Parser};
use crate::token::{Keyword, Symbol, TokenKind};
use crate::tree::{
    Arguments, Call, Case, CaseBranch, Cast, CastTarget, Direction, Expr, ExprKind, Extract,
    Filter, Frame, FrameBound, FrameBoundKind, FrameUnit, NullPlacement, NumberText, OrderBy,
    PartitionBy, Position, Ranged, SortItem, Window,
};

/// An `IN` that may be the one of `POSITION(needle IN haystack)`.
#[derive(Clone, Copy)]
pub(super) struct Note {
    pub(super) at: usize,
    /// Whether a list of several items follows. Such a list is no expression, so this
    /// `IN` cannot be the one.
    pub(super) several: bool,
}

/// What is in the parentheses of a `POSITION`.
#[derive(Clone)]
enum Reading {
    /// The special form, complete.
    Special(Expr),
    /// The arguments of an ordinary call, which goes on with its closing parenthesis.
    Ordinary(Vec<Expr>),
}

/// What a `POSITION` gave the first time it was read.
#[derive(Clone)]
pub(super) struct Remembered {
    result: Parsed<Reading>,
    /// The token after it.
    end: usize,
    /// How many levels it nests.
    levels: usize,
}

impl Parser<'_> {
    pub(super) fn call(&mut self) -> Parsed<Expr> {
        let start = self.at;
        self.enter(start)?;
        let mut call = self.new_call()?;
        self.expect(Symbol::Open)?;
        self.arguments(&mut call.arguments)?;
        self.finish_call(start, call)
    }

    /// A call of the next name, still without anything else.
    fn new_call(&mut self) -> Parsed<Box<Call>> {
        Ok(Box::new(Call {
            name: self.ident()?,
            arguments: Arguments::Ordinary(Vec::new()),
            within_group: None,
            filter: None,
            over: None,
        }))
    }

    // From here to `frame`, each method fills in its part of the call. Returning the
    // parts would need several times the stack in a debug build.

    /// What is between the parentheses.
    fn arguments(&mut self, arguments: &mut Arguments) -> Parsed<()> {
        match self.peek() {
            TokenKind::Symbol(Symbol::Close) => {}
            TokenKind::Symbol(Symbol::Star) => *arguments = Arguments::Star(self.advance()),
            TokenKind::Word(Some(Keyword::Distinct)) => {
                let keyword = self.advance();
                let items = self.list(Self::expression)?;
                *arguments = Arguments::Distinct { keyword, items };
            }
            _ => *arguments = Arguments::Ordinary(self.list(Self::expression)?),
        }
        Ok(())
    }

    /// From the closing parenthesis on. Leaves the level of the call.
    fn finish_call(&mut self, start: usize, mut call: Box<Call>) -> Parsed<Expr> {
        self.expect(Symbol::Close)?;
        self.within_group(&mut call)?;
        self.filter(&mut call)?;
        self.over(&mut call)?;
        self.leave(1);
        Ok(self.close(start, ExprKind::Call(call)))
    }

    fn within_group(&mut self, call: &mut Call) -> Parsed<()> {
        let start = self.at;
        if !self.eat_word(Keyword::Within) {
            return Ok(());
        }
        self.expect_word(Keyword::Group)?;
        self.expect(Symbol::Open)?;
        self.expect_word(Keyword::Order)?;
        self.expect_word(Keyword::By)?;
        let items = self.list(Self::sort_item)?;
        self.expect(Symbol::Close)?;
        let range = self.range_from(start);
        call.within_group = Some(OrderBy { items, range });
        Ok(())
    }

    fn filter(&mut self, call: &mut Call) -> Parsed<()> {
        let start = self.at;
        if !self.eat_word(Keyword::Filter) {
            return Ok(());
        }
        self.expect(Symbol::Open)?;
        self.expect_word(Keyword::Where)?;
        let predicate = self.expression()?;
        self.expect(Symbol::Close)?;
        let range = self.range_from(start);
        call.filter = Some(Filter { predicate, range });
        Ok(())
    }

    fn over(&mut self, call: &mut Call) -> Parsed<()> {
        let start = self.at;
        if !self.eat_word(Keyword::Over) {
            return Ok(());
        }
        self.expect(Symbol::Open)?;
        let window = call.over.get_or_insert(Window {
            partition_by: None,
            order_by: None,
            frame: None,
            range: 0..0,
        });
        self.partition_by(window)?;
        self.order_by(window)?;
        self.frame(window)?;
        self.expect(Symbol::Close)?;
        window.range = self.range_from(start);
        Ok(())
    }

    fn partition_by(&mut self, window: &mut Window) -> Parsed<()> {
        let start = self.at;
        if !self.eat_word(Keyword::Partition) {
            return Ok(());
        }
        self.expect_word(Keyword::By)?;
        let items = self.list(Self::expression)?;
        let range = self.range_from(start);
        window.partition_by = Some(PartitionBy { items, range });
        Ok(())
    }

    fn order_by(&mut self, window: &mut Window) -> Parsed<()> {
        let start = self.at;
        if !self.eat_word(Keyword::Order) {
            return Ok(());
        }
        self.expect_word(Keyword::By)?;
        let items = self.list(Self::sort_item)?;
        let range = self.range_from(start);
        window.order_by = Some(OrderBy { items, range });
        Ok(())
    }

    fn sort_item(&mut self) -> Parsed<SortItem> {
        let start = self.at;
        let expr = self.expression()?;
        self.sort_suffix(start, expr)
    }

    /// Apart from `sort_item`, so that it takes no stack while the expression is read.
    #[inline(never)]
    fn sort_suffix(&mut self, start: usize, expr: Expr) -> Parsed<SortItem> {
        let first = self.at;
        let direction = if self.eat_word(Keyword::Asc) {
            Some(Direction::Ascending)
        } else if self.eat_word(Keyword::Desc) {
            Some(Direction::Descending)
        } else {
            None
        };
        let direction = direction.map(|value| self.ranged(value, first));
        let first = self.at;
        let nulls = if !self.eat_word(Keyword::Nulls) {
            None
        } else if self.eat_word(Keyword::First) {
            Some(NullPlacement::First)
        } else {
            self.expect_word(Keyword::Last)?;
            Some(NullPlacement::Last)
        };
        let nulls = nulls.map(|value| self.ranged(value, first));
        Ok(SortItem {
            expr,
            direction,
            nulls,
            range: self.range_from(start),
        })
    }

    /// `value`, written from token `first` to the last token passed.
    fn ranged<T>(&self, value: T, first: usize) -> Ranged<T> {
        Ranged {
            value,
            range: self.range_from(first),
        }
    }

    fn frame(&mut self, window: &mut Window) -> Parsed<()> {
        let first = self.at;
        let unit = if self.eat_word(Keyword::Rows) {
            FrameUnit::Rows
        } else if self.eat_word(Keyword::Range) {
            FrameUnit::Range
        } else {
            return Ok(());
        };
        let between = self.eat_word(Keyword::Between);
        let start = self.frame_bound()?;
        let end = if between {
            self.expect_word(Keyword::And)?;
            Some(self.frame_bound()?)
        } else {
            None
        };
        self.close_frame(first, unit, start, end, window);
        Ok(())
    }

    /// Apart from `frame`, for the same reason as `close_between`.
    fn close_frame(
        &self,
        first: usize,
        unit: FrameUnit,
        start: FrameBound,
        end: Option<FrameBound>,
        window: &mut Window,
    ) {
        window.frame = Some(Frame {
            unit,
            start,
            end,
            range: self.range_from(first),
        });
    }

    fn frame_bound(&mut self) -> Parsed<FrameBound> {
        let start = self.at;
        let second = self.peek_after(1);
        let fixed = match (self.peek(), second) {
            (
                TokenKind::Word(Some(Keyword::Unbounded)),
                TokenKind::Word(Some(Keyword::Preceding)),
            ) => Some(FrameBoundKind::UnboundedPreceding),
            (
                TokenKind::Word(Some(Keyword::Unbounded)),
                TokenKind::Word(Some(Keyword::Following)),
            ) => Some(FrameBoundKind::UnboundedFollowing),
            (TokenKind::Word(Some(Keyword::Current)), TokenKind::Word(Some(Keyword::Row))) => {
                Some(FrameBoundKind::CurrentRow)
            }
            _ => None,
        };
        let kind = if let Some(kind) = fixed {
            self.at += 2;
            kind
        } else {
            let offset = self.expression()?;
            if self.eat_word(Keyword::Preceding) {
                FrameBoundKind::Preceding(offset)
            } else {
                self.expect_word(Keyword::Following)?;
                FrameBoundKind::Following(offset)
            }
        };
        let range = self.range_from(start);
        Ok(FrameBound { kind, range })
    }

    pub(super) fn case(&mut self) -> Parsed<Expr> {
        let start = self.at;
        self.enter(start)?;
        self.expect_word(Keyword::Case)?;
        let when = TokenKind::Word(Some(Keyword::When));
        let operand = if self.peek() == when {
            None
        } else {
            Some(self.expression()?)
        };
        let mut branches = vec![self.case_branch()?];
        while self.peek() == when {
            branches.push(self.case_branch()?);
        }
        let otherwise = if self.eat_word(Keyword::Else) {
            Some(self.expression()?)
        } else {
            None
        };
        self.expect_word(Keyword::End)?;
        self.leave(1);
        let case = Case {
            operand,
            branches,
            otherwise,
        };
        Ok(self.close(start, ExprKind::Case(case)))
    }

    fn case_branch(&mut self) -> Parsed<CaseBranch> {
        let start = self.at;
        self.expect_word(Keyword::When)?;
        let condition = self.expression()?;
        self.expect_word(Keyword::Then)?;
        let result = self.expression()?;
        Ok(CaseBranch {
            condition,
            result,
            range: self.range_from(start),
        })
    }

    pub(super) fn cast(&mut self) -> Parsed<Expr> {
        let start = self.at;
        self.enter(start)?;
        let null_on_failure = self.eat_word(Keyword::TryCast);
        if !null_on_failure {
            self.expect_word(Keyword::Cast)?;
        }
        self.expect(Symbol::Open)?;
        let operand = self.expression()?;
        self.expect_word(Keyword::As)?;
        let target = self.cast_target()?;
        self.expect(Symbol::Close)?;
        self.leave(1);
        let cast = Cast {
            null_on_failure,
            operand,
            target,
        };
        Ok(self.close(start, ExprKind::Cast(cast)))
    }

    fn cast_target(&mut self) -> Parsed<CastTarget> {
        let start = self.at;
        let name = self.ident()?;
        let mut arguments = Vec::new();
        if self.eat(TokenKind::Symbol(Symbol::Open)) {
            arguments.push(self.number()?);
            if self.eat(TokenKind::Symbol(Symbol::Comma)) {
                arguments.push(self.number()?);
            }
            self.expect(Symbol::Close)?;
        }
        Ok(CastTarget {
            name,
            arguments,
            range: self.range_from(start),
        })
    }

    fn number(&mut self) -> Parsed<NumberText> {
        if self.peek() != TokenKind::Number {
            return Err(self.unexpected());
        }
        let range = self.advance();
        let text = self.slice(range.clone()).to_owned();
        Ok(NumberText { text, range })
    }

    pub(super) fn extract(&mut self) -> Parsed<Expr> {
        let start = self.at;
        self.enter(start)?;
        self.expect_word(Keyword::Extract)?;
        self.expect(Symbol::Open)?;
        let field = self.ident()?;
        self.expect_word(Keyword::From)?;
        let operand = self.expression()?;
        self.expect(Symbol::Close)?;
        self.leave(1);
        let extract = Extract { field, operand };
        Ok(self.close(start, ExprKind::Extract(extract)))
    }

    /// `POSITION(needle IN haystack)`, or an ordinary call of that name.
    pub(super) fn position(&mut self) -> Parsed<Expr> {
        if matches!(
            self.peek_after(2),
            TokenKind::Symbol(Symbol::Close | Symbol::Star)
                | TokenKind::Word(Some(Keyword::Distinct))
        ) {
            return self.call();
        }
        let start = self.at;
        match self.position_arguments()? {
            Reading::Special(position) => Ok(position),
            // Its clauses can nest too. By now, the methods that chose between the two
            // forms have returned their stack.
            Reading::Ordinary(items) => {
                self.enter(start)?;
                let end = std::mem::replace(&mut self.at, start);
                let mut call = self.new_call()?;
                self.at = end;
                call.arguments = Arguments::Ordinary(items);
                self.finish_call(start, call)
            }
        }
    }

    /// Reading a `POSITION` can take several attempts, and each reads what is nested in it.
    /// The result is remembered, so that the attempts do not multiply.
    fn position_arguments(&mut self) -> Parsed<Reading> {
        let start = self.at;
        let depth = self.depth;
        // Past the limit, reading it again finds the token that is too deep.
        let known = self.positions.get(&start);
        if let Some(known) = known.filter(|known| depth + known.levels <= MAX_NESTING) {
            let known = known.clone();
            self.deepest = self.deepest.max(depth + known.levels);
            self.at = known.end;
            return known.result;
        }
        let deepest = std::mem::replace(&mut self.deepest, depth);
        let result = self.read_position();
        if matches!(result, Err(Failure::TooDeep(_))) {
            return result;
        }
        let remembered = Remembered {
            result: result.clone(),
            end: self.at,
            levels: self.deepest - depth,
        };
        self.positions.insert(start, remembered);
        self.deepest = self.deepest.max(deepest);
        self.depth = depth;
        result
    }

    /// Both readings give at most one tree each. The special form is preferred.
    fn read_position(&mut self) -> Parsed<Reading> {
        let start = self.at;
        self.enter(start)?;
        let depth = self.depth;
        self.at += 2;
        let first = self.at;
        let mut notes = Vec::new();
        let ordinary = self.expression_noting(Some(&mut notes));
        if let Err(limit @ Failure::TooDeep(_)) = ordinary {
            return Err(limit);
        }
        let after = self.at;
        if ordinary.is_err() || !self.at_call_end() {
            if ordinary.is_ok() {
                // Remembers what was seen, in case this is the error to report.
                self.unexpected();
                if self.peek() == TokenKind::Word(Some(Keyword::In)) {
                    notes.push(self.note()?);
                }
            }
            // What follows this `IN` reads the same after any earlier one, so no other
            // needs to be tried.
            let split = notes.iter().rfind(|note| !note.several).map(|note| note.at);
            if let Some(split) = split {
                self.depth = depth;
                let special = self.special_position(start, first, split);
                match (special, ordinary) {
                    (Err(Failure::Unexpected(special)), Err(Failure::Unexpected(ordinary))) => {
                        return Err(Failure::Unexpected(special.max(ordinary)));
                    }
                    (Err(Failure::Unexpected(at)), Ok(first)) => {
                        self.depth = depth;
                        self.at = after;
                        if self.peek() == TokenKind::Symbol(Symbol::Close) {
                            return Ok(Reading::Ordinary(vec![first]));
                        }
                        return Err(Failure::Unexpected(at.max(after)));
                    }
                    (special, _) => return special.map(Reading::Special),
                }
            }
        }
        let mut items = vec![ordinary?];
        while self.eat(TokenKind::Symbol(Symbol::Comma)) {
            items.push(self.expression()?);
        }
        if self.peek() != TokenKind::Symbol(Symbol::Close) {
            return Err(self.unexpected());
        }
        Ok(Reading::Ordinary(items))
    }

    /// Whether only an ordinary call can go on like this after its first argument.
    fn at_call_end(&self) -> bool {
        match self.peek() {
            TokenKind::Symbol(Symbol::Comma) => true,
            TokenKind::Symbol(Symbol::Close) => matches!(
                self.peek_after(1),
                TokenKind::Word(Some(Keyword::Within | Keyword::Filter | Keyword::Over))
            ),
            _ => false,
        }
    }

    /// The `IN` that comes next, after an expression that cannot go on with it.
    fn note(&mut self) -> Parsed<Note> {
        let (at, depth) = (self.at, self.depth);
        self.at += 1;
        let several = if self.eat(TokenKind::Symbol(Symbol::Open)) {
            match self.list(Self::value) {
                Ok(items) => items.len() > 1 && self.peek() == TokenKind::Symbol(Symbol::Close),
                Err(Failure::Unexpected(_)) => false,
                Err(limit) => return Err(limit),
            }
        } else {
            false
        };
        (self.at, self.depth) = (at, depth);
        Ok(Note { at, several })
    }

    /// The special form with the `IN` at `split`. The needle starts at `first`.
    fn special_position(&mut self, start: usize, first: usize, split: usize) -> Parsed<Expr> {
        self.at = split + 1;
        let haystack = self.expression()?;
        self.expect(Symbol::Close)?;
        let end = self.at;
        self.at = first;
        // The needle was read before as the start of a longer expression.
        let stop = std::mem::replace(&mut self.stop, split);
        let needle = self.expression();
        self.stop = stop;
        let needle = needle?;
        if self.at != split {
            return Err(self.unexpected());
        }
        self.at = end;
        self.leave(1);
        let position = Position { needle, haystack };
        Ok(self.close(start, ExprKind::Position(position)))
    }
}
