//! Builds the tree.
//!
//! Everything that need not recurse loops, and only a nested part of the text makes a
//! method recurse. [`Parser::enter`] limits that, and so the stack. The methods on that
//! path leave rarer cases to others, because in a debug build a method takes the stack
//! for all of its cases at once.

mod call;

use std::collections::HashMap;
use std::ops::Range;

use self::call::{Note, Remembered};
use crate::error::{Code, ParseError};
use crate::explain::Rejection;
use crate::names::unquoted;
use crate::token::{Keyword, Symbol, Token, TokenKind};
use crate::tree::{
    ArithmeticOp, Between, Chain, ChainStep, Comparison, ComparisonOp, DatetimeKind, Expr,
    ExprKind, Ident, InList, IsDistinctFrom, IsNull, Like, Literal, LiteralType, Logic, LogicOp,
    Not, QualifiedName, Sign, TypedLiteral,
};

const MAX_NESTING: usize = 128;

/// Why a method stopped. Both hold the index of a token.
#[derive(Clone, Copy, Debug)]
enum Failure {
    /// The first token that cannot continue the expression.
    Unexpected(usize),
    /// The token that opens one level too many.
    TooDeep(usize),
}

type Parsed<T> = Result<T, Failure>;

/// Where to note each `IN` of an expression that may be the one of a `POSITION`.
type Notes<'a> = Option<&'a mut Vec<Note>>;

/// Parses what [`lex`] made of `text`.
pub(crate) fn parse(text: &str, tokens: Vec<Token>) -> Result<Expr, ParseError> {
    let mut parser = Parser::new(text, tokens);
    parser.whole().map_err(|failure| match failure {
        Failure::Unexpected(at) => {
            let seen = parser.failures.remove(&at).unwrap_or_default();
            Rejection {
                text,
                tokens: &parser.tokens,
                at,
                value_end: seen.value_end,
                test: seen.test,
            }
            .explain()
        }
        Failure::TooDeep(at) => ParseError::new(
            Code::OverLimit,
            parser.range_at(at),
            format!("the expression is nested over {MAX_NESTING} levels deep"),
        ),
    })
}

/// What the grammar would do if token `at` was a name in quotes: `Ok` if it accepted the
/// expression, or else the token at fault then.
pub(crate) fn with_name(text: &str, tokens: &[Token], at: usize) -> Result<(), usize> {
    let mut tokens = tokens.to_vec();
    if let Some(token) = tokens.get_mut(at) {
        token.kind = TokenKind::QuotedName;
    }
    match Parser::new(text, tokens).whole() {
        Ok(_) => Ok(()),
        Err(Failure::Unexpected(at) | Failure::TooDeep(at)) => Err(at),
    }
}

/// What was read last, for explaining errors.
#[derive(Clone, Default)]
struct Seen {
    /// The token after the last value.
    value_end: Option<usize>,
    /// The tokens of the last comparison or test.
    test: Option<Range<usize>>,
}

struct Parser<'a> {
    text: &'a str,
    /// Ends with [`TokenKind::End`], which is never passed.
    tokens: Vec<Token>,
    /// The next token.
    at: usize,
    /// The first token that must look like the end.
    stop: usize,
    /// How many levels the next token is nested.
    depth: usize,
    /// The most levels since the current `POSITION` started.
    deepest: usize,
    /// Every `POSITION` read so far, by its first token.
    positions: HashMap<usize, Remembered>,
    seen: Seen,
    /// What was seen before each unexpected token. A `POSITION` is read in several
    /// ways, so by the time one failure is chosen, `seen` may be from another. At the
    /// same token the last reading counts, which is the preferred one.
    failures: HashMap<usize, Seen>,
}

impl<'a> Parser<'a> {
    fn new(text: &'a str, tokens: Vec<Token>) -> Self {
        Self {
            text,
            stop: tokens.len(),
            tokens,
            at: 0,
            depth: 0,
            deepest: 0,
            positions: HashMap::new(),
            seen: Seen::default(),
            failures: HashMap::new(),
        }
    }

    /// The expression that all tokens are.
    fn whole(&mut self) -> Parsed<Expr> {
        let expr = self.expression()?;
        match self.peek() {
            TokenKind::End => Ok(expr),
            _ => Err(self.unexpected()),
        }
    }

    fn peek(&self) -> TokenKind {
        self.peek_after(0)
    }

    /// The kind of the token `count` after the next one.
    fn peek_after(&self, count: usize) -> TokenKind {
        let at = self.at + count;
        match self.tokens.get(at) {
            Some(token) if at < self.stop => token.kind,
            _ => TokenKind::End,
        }
    }

    fn range_at(&self, at: usize) -> Range<usize> {
        self.tokens
            .get(at)
            .map_or(self.text.len()..self.text.len(), |token| {
                token.range.clone()
            })
    }

    /// Passes the next token and returns its range.
    fn advance(&mut self) -> Range<usize> {
        let range = self.range_at(self.at);
        if self.peek() != TokenKind::End {
            self.at += 1;
        }
        range
    }

    /// From the start of token `first` to the end of the last token passed.
    fn range_from(&self, first: usize) -> Range<usize> {
        let start = self.range_at(first).start;
        let end = self.range_at(self.at.saturating_sub(1)).end;
        start..end.max(start)
    }

    fn unexpected(&mut self) -> Failure {
        self.failures.insert(self.at, self.seen.clone());
        Failure::Unexpected(self.at)
    }

    fn eat(&mut self, kind: TokenKind) -> bool {
        let found = self.peek() == kind;
        if found {
            self.at += 1;
        }
        found
    }

    fn eat_word(&mut self, keyword: Keyword) -> bool {
        self.eat(TokenKind::Word(Some(keyword)))
    }

    fn expect(&mut self, symbol: Symbol) -> Parsed<()> {
        if self.eat(TokenKind::Symbol(symbol)) {
            Ok(())
        } else {
            Err(self.unexpected())
        }
    }

    fn expect_word(&mut self, keyword: Keyword) -> Parsed<()> {
        if self.eat_word(keyword) {
            Ok(())
        } else {
            Err(self.unexpected())
        }
    }

    /// Goes one level deeper. `opener` is the token that adds the level.
    fn enter(&mut self, opener: usize) -> Parsed<()> {
        if self.depth == MAX_NESTING {
            return Err(Failure::TooDeep(opener));
        }
        self.depth += 1;
        self.deepest = self.deepest.max(self.depth);
        Ok(())
    }

    /// Leaves `levels` levels. Not needed after a failure, because whoever goes on after
    /// one restores the depth.
    fn leave(&mut self, levels: usize) {
        self.depth -= levels;
    }

    /// The grammar's `expr`: predicates with `NOT`, then `AND`, then `OR`.
    fn expression(&mut self) -> Parsed<Expr> {
        self.expression_noting(None)
    }

    fn expression_noting(&mut self, mut notes: Notes<'_>) -> Parsed<Expr> {
        let start = self.at;
        let mut any = Vec::new();
        loop {
            let group_start = self.at;
            let mut all = Vec::new();
            let last = loop {
                let operand = self.negation(notes.as_deref_mut())?;
                if self.peek() != TokenKind::Word(Some(Keyword::And)) {
                    break operand;
                }
                all.push((operand, self.advance()));
            };
            let group = logic(LogicOp::And, all, last, self.range_from(group_start));
            if self.peek() != TokenKind::Word(Some(Keyword::Or)) {
                return Ok(logic(LogicOp::Or, any, group, self.range_from(start)));
            }
            any.push((group, self.advance()));
        }
    }

    fn negation(&mut self, notes: Notes<'_>) -> Parsed<Expr> {
        if self.peek() == TokenKind::Word(Some(Keyword::Not)) {
            self.negated(notes)
        } else {
            self.predicate(notes)
        }
    }

    fn negated(&mut self, notes: Notes<'_>) -> Parsed<Expr> {
        let start = self.at;
        while self.eat_word(Keyword::Not) {
            self.enter(self.at - 1)?;
        }
        let levels = self.at - start;
        let mut expr = self.predicate(notes)?;
        for at in (start..start + levels).rev() {
            let not = Not {
                op_range: self.range_at(at),
                operand: expr,
            };
            expr = self.close(at, ExprKind::Not(not));
        }
        self.leave(levels);
        Ok(expr)
    }

    /// A value, or one comparison or test of values. These do not chain.
    fn predicate(&mut self, notes: Notes<'_>) -> Parsed<Expr> {
        let start = self.at;
        let left = self.value()?;
        match self.peek() {
            TokenKind::Symbol(symbol) => match comparison_op(symbol) {
                Some(op) => self.comparison(start, left, op),
                None => Ok(left),
            },
            TokenKind::Word(Some(Keyword::Is)) => self.is_test(start, left),
            TokenKind::Word(Some(Keyword::In)) => match notes {
                Some(notes) => self.noted_in_list(start, left, notes),
                None => self.in_list(start, left, false, self.at),
            },
            TokenKind::Word(Some(
                Keyword::Not | Keyword::Between | Keyword::Like | Keyword::Ilike,
            )) => self.negatable_test(start, left),
            _ => Ok(left),
        }
    }

    // `start` is the first token of the left operand in all of these. Its range does not
    // tell, because it leaves out parentheses.

    fn comparison(&mut self, start: usize, left: Expr, op: ComparisonOp) -> Parsed<Expr> {
        let op_range = self.advance();
        let right = self.value()?;
        let comparison = Comparison {
            op,
            op_range,
            left,
            right,
        };
        Ok(self.close_test(start, ExprKind::Comparison(comparison)))
    }

    /// `IS [NOT] NULL` or `IS [NOT] DISTINCT FROM value`.
    fn is_test(&mut self, start: usize, left: Expr) -> Parsed<Expr> {
        let op_start = self.at;
        self.expect_word(Keyword::Is)?;
        let negated = self.eat_word(Keyword::Not);
        if self.eat_word(Keyword::Null) {
            let test = IsNull {
                negated,
                op_range: self.range_from(op_start),
                operand: left,
            };
            return Ok(self.close_test(start, ExprKind::IsNull(test)));
        }
        self.expect_word(Keyword::Distinct)?;
        self.expect_word(Keyword::From)?;
        let op_range = self.range_from(op_start);
        let right = self.value()?;
        let test = IsDistinctFrom {
            negated,
            op_range,
            left,
            right,
        };
        Ok(self.close_test(start, ExprKind::IsDistinctFrom(test)))
    }

    /// `[NOT] BETWEEN`, `IN`, `LIKE` or `ILIKE`.
    fn negatable_test(&mut self, start: usize, operand: Expr) -> Parsed<Expr> {
        let op_start = self.at;
        let negated = self.eat_word(Keyword::Not);
        let TokenKind::Word(Some(test)) = self.peek() else {
            return Err(self.unexpected());
        };
        match test {
            Keyword::Between => self.between(start, operand, negated, op_start),
            Keyword::In => self.in_list(start, operand, negated, op_start),
            Keyword::Like | Keyword::Ilike => {
                self.advance();
                let op_range = self.range_from(op_start);
                let pattern = self.value()?;
                let like = Like {
                    negated,
                    ignores_case: test == Keyword::Ilike,
                    op_range,
                    operand,
                    pattern,
                };
                Ok(self.close_test(start, ExprKind::Like(like)))
            }
            _ => Err(self.unexpected()),
        }
    }

    fn between(
        &mut self,
        start: usize,
        operand: Expr,
        negated: bool,
        op_start: usize,
    ) -> Parsed<Expr> {
        self.expect_word(Keyword::Between)?;
        let op_range = self.range_from(op_start);
        let low = self.value()?;
        self.expect_word(Keyword::And)?;
        let high = self.value()?;
        Ok(self.close_between(start, negated, op_range, [operand, low, high]))
    }

    /// Apart from `between`, so that building the result takes no stack while operands
    /// are read.
    fn close_between(
        &mut self,
        start: usize,
        negated: bool,
        op_range: Range<usize>,
        [operand, low, high]: [Expr; 3],
    ) -> Expr {
        let between = Between {
            negated,
            op_range,
            operand,
            low,
            high,
        };
        self.close_test(start, ExprKind::Between(between))
    }

    fn in_list(
        &mut self,
        start: usize,
        operand: Expr,
        negated: bool,
        op_start: usize,
    ) -> Parsed<Expr> {
        self.expect_word(Keyword::In)?;
        let op_range = self.range_from(op_start);
        self.expect(Symbol::Open)?;
        let items = self.list(Self::value)?;
        self.expect(Symbol::Close)?;
        let list = InList {
            negated,
            op_range,
            operand,
            items,
        };
        Ok(self.close_test(start, ExprKind::InList(list)))
    }

    /// An `IN` that may be the one of a `POSITION`.
    fn noted_in_list(
        &mut self,
        start: usize,
        operand: Expr,
        notes: &mut Vec<Note>,
    ) -> Parsed<Expr> {
        let at = self.at;
        notes.push(Note { at, several: false });
        let list = self.in_list(start, operand, false, at)?;
        if let (ExprKind::InList(list), Some(note)) = (list.kind(), notes.last_mut()) {
            note.several = list.items.len() > 1;
        }
        Ok(list)
    }

    fn close_test(&mut self, start: usize, kind: ExprKind) -> Expr {
        self.seen.test = Some(start..self.at);
        self.close(start, kind)
    }

    /// The expression from token `start` to the last token passed.
    fn close(&self, start: usize, kind: ExprKind) -> Expr {
        Expr::new(kind, self.range_from(start))
    }

    /// One or more items with commas between them.
    fn list<T>(&mut self, item: fn(&mut Self) -> Parsed<T>) -> Parsed<Vec<T>> {
        let mut items = vec![item(self)?];
        while self.eat(TokenKind::Symbol(Symbol::Comma)) {
            items.push(item(self)?);
        }
        Ok(items)
    }

    /// The grammar's `valueExpr`: signs, then products, then sums.
    fn value(&mut self) -> Parsed<Expr> {
        let start = self.at;
        let mut terms = Vec::new();
        loop {
            let term_start = self.at;
            let mut factors = Vec::new();
            let last = loop {
                let operand = self.signed()?;
                let Some(op) = multiplicative_op(self.peek()) else {
                    break operand;
                };
                factors.push((operand, op, self.advance()));
            };
            let term = chain(factors, last, self.range_from(term_start));
            let Some(op) = additive_op(self.peek()) else {
                self.seen.value_end = Some(self.at);
                return Ok(chain(terms, term, self.range_from(start)));
            };
            terms.push((term, op, self.advance()));
        }
    }

    fn signed(&mut self) -> Parsed<Expr> {
        match self.peek() {
            TokenKind::Symbol(Symbol::Plus | Symbol::Minus) => self.signs(),
            _ => self.primary(),
        }
    }

    fn signs(&mut self) -> Parsed<Expr> {
        let start = self.at;
        while matches!(self.peek(), TokenKind::Symbol(Symbol::Plus | Symbol::Minus)) {
            self.enter(self.at)?;
            self.at += 1;
        }
        let levels = self.at - start;
        let mut expr = self.primary()?;
        for at in (start..start + levels).rev() {
            let op_range = self.range_at(at);
            let sign = Sign {
                negative: self.slice(op_range.clone()) == "-",
                op_range,
                operand: expr,
            };
            expr = self.close(at, ExprKind::Sign(sign));
        }
        self.leave(levels);
        Ok(expr)
    }

    fn primary(&mut self) -> Parsed<Expr> {
        let is_open = |kind| kind == TokenKind::Symbol(Symbol::Open);
        match self.peek() {
            TokenKind::Symbol(Symbol::Open) => self.group(),
            TokenKind::Word(Some(Keyword::Case)) => self.case(),
            TokenKind::Word(Some(Keyword::Cast | Keyword::TryCast)) => self.cast(),
            TokenKind::Word(Some(Keyword::Extract)) => self.extract(),
            TokenKind::Word(Some(Keyword::Position)) if is_open(self.peek_after(1)) => {
                self.position()
            }
            TokenKind::Word(keyword)
                if keyword.is_none_or(Keyword::is_name) && is_open(self.peek_after(1)) =>
            {
                self.call()
            }
            TokenKind::QuotedName if is_open(self.peek_after(1)) => self.call(),
            _ => self.atom(),
        }
    }

    fn group(&mut self) -> Parsed<Expr> {
        self.enter(self.at)?;
        self.advance();
        let inner = self.expression()?;
        self.expect(Symbol::Close)?;
        self.leave(1);
        Ok(inner)
    }

    fn atom(&mut self) -> Parsed<Expr> {
        let start = self.at;
        let kind = match self.peek() {
            TokenKind::Number => {
                let range = self.advance();
                ExprKind::Literal(Literal::Number(self.slice(range).to_owned()))
            }
            TokenKind::String => ExprKind::Literal(Literal::String(self.unquoted('\''))),
            TokenKind::Word(Some(keyword)) if !keyword.is_name() => self.reserved(keyword)?,
            TokenKind::Word(keyword) => match keyword.and_then(literal_type) {
                Some(literal_type) if self.peek_after(1) == TokenKind::String => {
                    ExprKind::TypedLiteral(TypedLiteral {
                        literal_type,
                        type_range: self.advance(),
                        value_range: self.range_at(self.at),
                        value: self.unquoted('\''),
                    })
                }
                _ => self.name()?,
            },
            TokenKind::QuotedName => self.name()?,
            _ => return Err(self.unexpected()),
        };
        Ok(self.close(start, kind))
    }

    /// What starts with a word that cannot be a name.
    fn reserved(&mut self, keyword: Keyword) -> Parsed<ExprKind> {
        let kind = match keyword {
            Keyword::True => ExprKind::Literal(Literal::Boolean(true)),
            Keyword::False => ExprKind::Literal(Literal::Boolean(false)),
            Keyword::Null => ExprKind::Literal(Literal::Null),
            Keyword::CurrentDate => ExprKind::CurrentDatetime(DatetimeKind::Date),
            Keyword::CurrentTime => ExprKind::CurrentDatetime(DatetimeKind::Time),
            Keyword::CurrentTimestamp => ExprKind::CurrentDatetime(DatetimeKind::Timestamp),
            _ => return Err(self.unexpected()),
        };
        self.advance();
        if matches!(kind, ExprKind::CurrentDatetime(_)) && self.eat(TokenKind::Symbol(Symbol::Open))
        {
            self.expect(Symbol::Close)?;
        }
        Ok(kind)
    }

    fn name(&mut self) -> Parsed<ExprKind> {
        let mut parts = vec![self.ident()?];
        while self.eat(TokenKind::Symbol(Symbol::Dot)) {
            parts.push(self.ident()?);
        }
        Ok(ExprKind::Name(QualifiedName { parts }))
    }

    /// The grammar's `identifier`.
    fn ident(&mut self) -> Parsed<Ident> {
        let range = self.range_at(self.at);
        let (value, quoted) = match self.peek() {
            TokenKind::QuotedName => (self.unquoted('"'), true),
            TokenKind::Word(keyword) if keyword.is_none_or(Keyword::is_name) => {
                let range = self.advance();
                (self.slice(range).to_owned(), false)
            }
            _ => return Err(self.unexpected()),
        };
        Ok(Ident {
            value,
            quoted,
            range,
        })
    }

    fn slice(&self, range: Range<usize>) -> &str {
        self.text.get(range).unwrap_or_default()
    }

    /// Passes a quoted token and returns what it stands for.
    fn unquoted(&mut self, quote: char) -> String {
        let range = self.advance();
        let written = self.slice(range);
        unquoted(written, quote)
    }
}

/// `last`, or a chain if there are operands before it, each with the operator after it.
fn chain(before: Vec<(Expr, ArithmeticOp, Range<usize>)>, last: Expr, range: Range<usize>) -> Expr {
    if before.is_empty() {
        return last;
    }
    let mut rest = Vec::with_capacity(before.len());
    let mut first = last;
    for (left, op, op_range) in before.into_iter().rev() {
        let operand = std::mem::replace(&mut first, left);
        rest.push(ChainStep {
            op,
            op_range,
            operand,
        });
    }
    rest.reverse();
    Expr::new(ExprKind::Chain(Chain { first, rest }), range)
}

/// `last`, or `op` between all operands if there are any before it, each with the range
/// of the operator after it.
fn logic(op: LogicOp, before: Vec<(Expr, Range<usize>)>, last: Expr, range: Range<usize>) -> Expr {
    if before.is_empty() {
        return last;
    }
    let (mut operands, op_ranges): (Vec<_>, Vec<_>) = before.into_iter().unzip();
    operands.push(last);
    let logic = Logic {
        op,
        operands,
        op_ranges,
    };
    Expr::new(ExprKind::Logic(logic), range)
}

fn comparison_op(symbol: Symbol) -> Option<ComparisonOp> {
    Some(match symbol {
        Symbol::Equal => ComparisonOp::Equal,
        Symbol::NotEqual => ComparisonOp::NotEqual,
        Symbol::Less => ComparisonOp::Less,
        Symbol::LessOrEqual => ComparisonOp::LessOrEqual,
        Symbol::Greater => ComparisonOp::Greater,
        Symbol::GreaterOrEqual => ComparisonOp::GreaterOrEqual,
        _ => return None,
    })
}

fn additive_op(kind: TokenKind) -> Option<ArithmeticOp> {
    Some(match kind {
        TokenKind::Symbol(Symbol::Plus) => ArithmeticOp::Add,
        TokenKind::Symbol(Symbol::Minus) => ArithmeticOp::Subtract,
        TokenKind::Symbol(Symbol::Concat) => ArithmeticOp::Concat,
        _ => return None,
    })
}

fn multiplicative_op(kind: TokenKind) -> Option<ArithmeticOp> {
    Some(match kind {
        TokenKind::Symbol(Symbol::Star) => ArithmeticOp::Multiply,
        TokenKind::Symbol(Symbol::Slash) => ArithmeticOp::Divide,
        TokenKind::Symbol(Symbol::Percent) => ArithmeticOp::Remainder,
        _ => return None,
    })
}

fn literal_type(keyword: Keyword) -> Option<LiteralType> {
    Some(match keyword {
        Keyword::Date => LiteralType::Date,
        Keyword::Time => LiteralType::Time,
        Keyword::Timestamp => LiteralType::Timestamp,
        Keyword::TimestampNtz => LiteralType::TimestampNtz,
        _ => return None,
    })
}
