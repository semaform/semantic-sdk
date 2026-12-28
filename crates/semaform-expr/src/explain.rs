//! Explains why the grammar rejected an expression.
//!
//! This runs after the rejection and cannot change it. It looks at the words around the
//! token at fault for something better to say than that the token is unexpected.

use std::ops::Range;

use crate::error::{Code, ParseError};
use crate::token::{Bad, Keyword, Symbol, Token, TokenKind};

/// The longest text that a message quotes, in characters.
const LONGEST_QUOTE: usize = 40;

/// Stands for text that is left out.
const LEFT_OUT: &str = "\u{2026}";

pub(crate) struct Rejection<'a> {
    pub(crate) text: &'a str,
    pub(crate) tokens: &'a [Token],
    /// The first token that cannot continue the expression.
    pub(crate) at: usize,
    /// The token after the last value read before that.
    pub(crate) value_end: Option<usize>,
    /// The tokens of the last comparison or test read before that.
    pub(crate) test: Option<Range<usize>>,
}

impl Rejection<'_> {
    pub(crate) fn explain(&self) -> ParseError {
        let range = self.range(self.at..self.at + 1);
        let unsupported = self.query().or_else(|| self.unsupported());
        if let Some((range, what, hint)) = unsupported {
            let message = format!("{what} not part of the portable language");
            return with_hint(ParseError::new(Code::Unsupported, range, message), hint);
        }
        if let Some((message, hint)) = self.parentheses() {
            let error = ParseError::new(Code::NeedsParentheses, range, message);
            return with_hint(error, hint);
        }
        match self.kind(0) {
            TokenKind::End if self.at == 0 => {
                let message = "there is no expression, only spaces or comments";
                ParseError::new(Code::Empty, 0..self.text.len(), message)
            }
            TokenKind::End => {
                ParseError::new(Code::Unexpected, range, "the expression ends too early")
            }
            TokenKind::Bad(bad) => self.bad(bad, range),
            TokenKind::String => ParseError::new(Code::Unexpected, range, "unexpected string"),
            _ => {
                let message = format!("unexpected `{}`", shorten(self.token(0)));
                ParseError::new(Code::Unexpected, range, message)
            }
        }
    }

    /// The kind of the token `offset` from the one at fault.
    fn kind(&self, offset: isize) -> TokenKind {
        let token = self.at.checked_add_signed(offset);
        token
            .and_then(|at| self.tokens.get(at))
            .map_or(TokenKind::End, |token| token.kind)
    }

    /// The text of the token `offset` from the one at fault.
    fn token(&self, offset: isize) -> &str {
        match self.at.checked_add_signed(offset) {
            Some(at) => self.slice(at..at + 1),
            None => "",
        }
    }

    fn is_word(&self, offset: isize, word: &str) -> bool {
        self.token(offset).eq_ignore_ascii_case(word)
    }

    fn is_symbol(&self, offset: isize, symbol: Symbol) -> bool {
        self.kind(offset) == TokenKind::Symbol(symbol)
    }

    fn is_keyword(&self, offset: isize, keyword: Keyword) -> bool {
        self.kind(offset) == TokenKind::Word(Some(keyword))
    }

    /// The bytes from the first to the last of these tokens.
    fn range(&self, tokens: Range<usize>) -> Range<usize> {
        let end = self.text.len();
        let range_of = |at| {
            self.tokens
                .get(at)
                .map_or(end..end, |it: &Token| it.range.clone())
        };
        range_of(tokens.start).start..range_of(tokens.end.saturating_sub(1)).end
    }

    fn slice(&self, tokens: Range<usize>) -> &str {
        self.text.get(self.range(tokens)).unwrap_or_default()
    }

    /// The text of these tokens for a hint, if it is short and holds no data.
    fn example(&self, tokens: Range<usize>) -> &str {
        let text = self.slice(tokens.clone());
        let all = self.tokens.get(tokens).unwrap_or_default();
        let is_plain = |token: &Token| {
            matches!(
                token.kind,
                TokenKind::Word(_)
                    | TokenKind::QuotedName
                    | TokenKind::Number
                    | TokenKind::Symbol(_)
            )
        };
        // Between tokens there can also be comments.
        let is_spaced = |pair: &[Token]| {
            let gap = pair
                .first()
                .zip(pair.last())
                .map(|(a, b)| a.range.end..b.range.start);
            let gap = gap.and_then(|gap| self.text.get(gap));
            gap.is_some_and(|gap| gap.chars().all(char::is_whitespace))
        };
        let fits = text.chars().count() <= LONGEST_QUOTE && !text.contains(char::is_control);
        if fits && !all.is_empty() && all.iter().all(is_plain) && all.windows(2).all(is_spaced) {
            text
        } else {
            LEFT_OUT
        }
    }

    /// The first token of the name that ends before token `end`.
    fn name_start(&self, end: usize) -> usize {
        let mut start = end.saturating_sub(1);
        let kind = |at: usize| self.tokens.get(at).map(|token| token.kind);
        while start >= 2 && kind(start - 1) == Some(TokenKind::Symbol(Symbol::Dot)) {
            start -= 2;
        }
        start
    }

    /// The innermost open parenthesis around the token at fault.
    fn opener(&self) -> Option<usize> {
        let mut depth = 0_usize;
        for at in (0..self.at).rev() {
            match self.tokens.get(at).map(|token| token.kind) {
                Some(TokenKind::Symbol(Symbol::Close)) => depth += 1,
                Some(TokenKind::Symbol(Symbol::Open)) if depth == 0 => return Some(at),
                Some(TokenKind::Symbol(Symbol::Open)) => depth -= 1,
                _ => {}
            }
        }
        None
    }

    /// Whether the token at fault is directly in the parentheses after `keyword`.
    fn is_directly_in(&self, keyword: Keyword) -> bool {
        let before = self
            .opener()
            .and_then(|at| self.tokens.get(at.checked_sub(1)?));
        before.is_some_and(|token| token.kind == TokenKind::Word(Some(keyword)))
    }

    /// `SELECT` or `WITH` at the start of the innermost open parentheses.
    fn query(&self) -> Option<Unsupported> {
        let start = self.opener().map_or(0, |at| at + 1);
        let first = self.slice(start..start + 1);
        let starts_item = matches!(
            self.kind(0),
            TokenKind::Word(_) | TokenKind::QuotedName | TokenKind::Number | TokenKind::String
        );
        // Otherwise it is a column of that name.
        let is_query = first.eq_ignore_ascii_case("SELECT")
            && (self.at == start + 1 && starts_item || self.is_keyword(0, Keyword::From))
            || first.eq_ignore_ascii_case("WITH")
                && self.at == start + 1
                && self.is_keyword(1, Keyword::As);
        let hint = "define a dataset or a field for the query and use its name";
        is_query.then(|| (self.range(start..start + 1), "a query is", hint.to_owned()))
    }

    fn unsupported(&self) -> Option<Unsupported> {
        let at = self.at;
        let one = self.range(at..at + 1);
        let found = |what, hint: &str| Some((one.clone(), what, hint.to_owned()));
        let after_value = self.value_end == Some(at);
        let is_name = self.kind(0).is_name();
        let window = "write the window out, as in `OVER (\u{2026})`";
        match self.kind(0) {
            TokenKind::Bad(Bad::Character) => self.unsupported_character(),
            TokenKind::Number | TokenKind::String if self.is_word(-1, "INTERVAL") => {
                let range = self.range(at - 1..at + 1);
                let hint = "use `DATEADD(part, amount, date)`".to_owned();
                Some((range, "`INTERVAL` is", hint))
            }
            TokenKind::Symbol(Symbol::Star)
                if at == 0
                    || self.is_symbol(-1, Symbol::Open)
                    || self.is_symbol(-1, Symbol::Comma)
                    || self.is_symbol(-1, Symbol::Dot)
                    || self.is_keyword(-1, Keyword::Distinct) =>
            {
                let hint = "name the columns, or use `COUNT(*)` to count rows";
                found("`*` for all columns is", hint)
            }
            TokenKind::Symbol(Symbol::Open) if after_value && self.is_symbol(-2, Symbol::Dot) => {
                let hint = format!("write `{}(\u{2026})`", self.example(at - 1..at));
                let range = self.range(self.name_start(at)..at);
                Some((range, "a function name with a qualifier is", hint))
            }
            _ if is_name
                && self.is_keyword(-1, Keyword::Over)
                && self.is_symbol(-2, Symbol::Close) =>
            {
                found("a named window is", window)
            }
            TokenKind::Word(None) if self.is_word(0, "ESCAPE") && self.test_end() == Some(at) => {
                found("`ESCAPE` is", "use a pattern without an escape character")
            }
            TokenKind::Word(None) if self.is_word(0, "COLLATE") && after_value => {
                found("`COLLATE` is", "use `LOWER(\u{2026})` to ignore case")
            }
            TokenKind::Word(None)
                if self.is_word(0, "AT") && self.is_word(1, "TIME") && self.is_word(2, "ZONE") =>
            {
                let hint = "convert the time zone in the dataset's source".to_owned();
                Some((self.range(at..at + 3), "`AT TIME ZONE` is", hint))
            }
            TokenKind::Word(None)
                if self.is_word(0, "GROUPS") && self.is_directly_in(Keyword::Over) =>
            {
                found("a `GROUPS` frame is", "use `ROWS` or `RANGE`")
            }
            TokenKind::Word(None)
                if self.is_word(0, "EXCLUDE")
                    && self.is_directly_in(Keyword::Over)
                    && matches!(
                        self.kind(-1),
                        TokenKind::Word(Some(
                            Keyword::Preceding | Keyword::Following | Keyword::Row
                        ))
                    ) =>
            {
                found("`EXCLUDE` in a frame is", "end the frame at its last bound")
            }
            _ if is_name
                && self.is_symbol(-1, Symbol::Open)
                && self.is_directly_in(Keyword::Over) =>
            {
                found("a named window is", window)
            }
            _ => None,
        }
    }

    /// Forms that start with a character the language does not have at all.
    fn unsupported_character(&self) -> Option<Unsupported> {
        let at = self.at;
        let one = self.range(at..at + 1);
        let next = self.range(at + 1..at + 2);
        let touches = |kind: fn(TokenKind) -> bool| next.start == one.end && kind(self.kind(1));
        let is_word = |kind| matches!(kind, TokenKind::Word(_));
        match self.token(0) {
            ":" if touches(|kind| matches!(kind, TokenKind::Bad(_))) && self.token(1) == ":" => {
                let value = match self.kind(-1) {
                    TokenKind::QuotedName | TokenKind::Number | TokenKind::Word(None) => {
                        self.example(self.name_start(at)..at)
                    }
                    TokenKind::Word(Some(word)) if word.is_name() => {
                        self.example(self.name_start(at)..at)
                    }
                    _ => LEFT_OUT,
                };
                let hint = format!("use `CAST({value} AS {})`", self.cast_target(at + 2));
                Some((one.start..next.end, "`::` is", hint))
            }
            ":" | "@" if touches(is_word) => Some(parameter(one)),
            "?" => Some(parameter(one)),
            "[" => {
                let hint = "use a field that already holds the single value".to_owned();
                Some((one, "an array or subscript is", hint))
            }
            "{" => {
                let hint = "use a field that already holds the single value".to_owned();
                Some((one, "a map or template is", hint))
            }
            _ => None,
        }
    }

    /// The type that starts at token `start`, for a hint.
    fn cast_target(&self, start: usize) -> &str {
        let is = |at: usize, kind| self.tokens.get(at).is_some_and(|token| token.kind == kind);
        let is_name = self
            .tokens
            .get(start)
            .is_some_and(|token| token.kind.is_name());
        if !is_name {
            return LEFT_OUT;
        }
        if !is(start + 1, TokenKind::Symbol(Symbol::Open)) {
            return self.example(start..start + 1);
        }
        let mut last = start + 2;
        if is(last + 1, TokenKind::Symbol(Symbol::Comma)) {
            last += 2;
            if !is(last, TokenKind::Number) {
                return LEFT_OUT;
            }
        }
        if is(start + 2, TokenKind::Number) && is(last + 1, TokenKind::Symbol(Symbol::Close)) {
            self.example(start..last + 2)
        } else {
            LEFT_OUT
        }
    }

    fn test_end(&self) -> Option<usize> {
        self.test.as_ref().map(|test| test.end)
    }

    /// What to say if parentheses would help.
    fn parentheses(&self) -> Option<(&'static str, String)> {
        // `NOT` with no test after it is a mistake that parentheses do not fix.
        let is_stray_not = self.is_keyword(0, Keyword::Not)
            && !matches!(
                self.kind(1),
                TokenKind::Word(Some(
                    Keyword::Between | Keyword::In | Keyword::Like | Keyword::Ilike
                ))
            );
        let is_test = match self.kind(0) {
            TokenKind::Symbol(symbol) => matches!(
                symbol,
                Symbol::Equal
                    | Symbol::NotEqual
                    | Symbol::Less
                    | Symbol::LessOrEqual
                    | Symbol::Greater
                    | Symbol::GreaterOrEqual
            ),
            TokenKind::Word(Some(keyword)) => matches!(
                keyword,
                Keyword::Is
                    | Keyword::Not
                    | Keyword::Between
                    | Keyword::In
                    | Keyword::Like
                    | Keyword::Ilike
            ),
            _ => false,
        };
        if let Some(test) = self
            .test
            .clone()
            .filter(|test| is_test && test.end == self.at && !is_stray_not)
        {
            let (left, op) = (self.example(test), self.token(0));
            let hint = format!("write `({left}) {op} {LEFT_OUT}`");
            return Some(("comparisons and tests do not chain", hint));
        }
        // An `OR` in `BETWEEN` more likely stands for the `AND`.
        let is_logic = (self.is_keyword(0, Keyword::And) || self.is_keyword(0, Keyword::Or))
            && self.is_directly_in(Keyword::In)
            && !self.wants_between_and();
        if (is_test && !is_stray_not || is_logic) && self.value_end == Some(self.at) {
            let hint = "write it in parentheses, as in `x IN ((a = b))`".to_owned();
            return Some(("a condition needs parentheses here", hint));
        }
        let goes_on = starts_operand(self.kind(1));
        if self.is_keyword(0, Keyword::Not) && self.at > 0 && goes_on && self.wants_value() {
            let hint = format!("write `(NOT {LEFT_OUT})`");
            return Some(("`NOT` needs parentheses here", hint));
        }
        None
    }

    /// Whether the token at fault is after `BETWEEN` and a value, where `AND` belongs.
    fn wants_between_and(&self) -> bool {
        let mut depth = 0_usize;
        for token in self.tokens.iter().take(self.at).rev() {
            match token.kind {
                TokenKind::Symbol(Symbol::Close) | TokenKind::Word(Some(Keyword::End)) => {
                    depth += 1;
                }
                TokenKind::Symbol(Symbol::Open) | TokenKind::Word(Some(Keyword::Case)) => {
                    if depth == 0 {
                        return false;
                    }
                    depth -= 1;
                }
                TokenKind::Word(Some(Keyword::Between)) if depth == 0 => return true,
                TokenKind::Symbol(Symbol::Comma) | TokenKind::Word(Some(Keyword::And))
                    if depth == 0 =>
                {
                    return false;
                }
                _ => {}
            }
        }
        false
    }

    /// Whether the token before the one at fault has a value after it.
    fn wants_value(&self) -> bool {
        match self.kind(-1) {
            TokenKind::Symbol(Symbol::Close | Symbol::Dot) => false,
            // As in `COUNT(*)`.
            TokenKind::Symbol(Symbol::Star) => !self.is_symbol(-2, Symbol::Open),
            TokenKind::Symbol(Symbol::Open) => self.is_keyword(-2, Keyword::In),
            TokenKind::Symbol(_) => true,
            TokenKind::Word(Some(Keyword::From)) => self.is_keyword(-2, Keyword::Distinct),
            TokenKind::Word(Some(
                Keyword::And | Keyword::Between | Keyword::Like | Keyword::Ilike,
            )) => true,
            _ => false,
        }
    }

    fn bad(&self, bad: Bad, range: Range<usize>) -> ParseError {
        let text = self.token(0);
        match bad {
            Bad::EmptyName => {
                ParseError::new(Code::Unexpected, range, "a quoted name cannot be empty")
            }
            Bad::Unterminated => {
                let (length, what) = match text.chars().next() {
                    Some('\'') => (1, "the string is not closed"),
                    Some('"') => (1, "the quoted name is not closed"),
                    _ => (2, "the comment is not closed"),
                };
                let range = range.start..range.start + length;
                ParseError::new(Code::Unterminated, range, what)
            }
            Bad::Character => {
                let c = text.chars().next().unwrap_or_default();
                let point = u32::from(c);
                let (name, hint) = match c {
                    '\u{a0}' => ("no-break space".to_owned(), "type an ordinary space"),
                    '\u{200b}' => ("zero-width space".to_owned(), "delete it"),
                    '\u{feff}' => ("byte order mark".to_owned(), "delete it"),
                    '\u{2018}' | '\u{2019}' => (format!("`{c}`"), "use the straight quote `'`"),
                    '\u{201c}' | '\u{201d}' => (format!("`{c}`"), "use the straight quote `\"`"),
                    _ if c.is_control() || c.is_whitespace() => ("character".to_owned(), ""),
                    _ => (format!("`{c}`"), ""),
                };
                let message = if c.is_ascii_graphic() {
                    format!("the language does not use {name}")
                } else {
                    format!("the language does not use {name} (U+{point:04X})")
                };
                let error = ParseError::new(Code::UnknownCharacter, range, message);
                with_hint(error, hint.to_owned())
            }
        }
    }
}

/// Whether `NOT` can stand before this token.
fn starts_operand(kind: TokenKind) -> bool {
    match kind {
        TokenKind::Number | TokenKind::String => true,
        TokenKind::Symbol(symbol) => {
            matches!(symbol, Symbol::Open | Symbol::Plus | Symbol::Minus)
        }
        TokenKind::Word(Some(
            Keyword::Not
            | Keyword::Case
            | Keyword::Cast
            | Keyword::TryCast
            | Keyword::Extract
            | Keyword::True
            | Keyword::False
            | Keyword::Null
            | Keyword::CurrentDate
            | Keyword::CurrentTime
            | Keyword::CurrentTimestamp,
        )) => true,
        _ => kind.is_name(),
    }
}

/// Where it is, what it is, and what to do.
type Unsupported = (Range<usize>, &'static str, String);

fn parameter(range: Range<usize>) -> Unsupported {
    let hint = "write the value, because a model has no parameters".to_owned();
    (range, "a query parameter is", hint)
}

fn with_hint(error: ParseError, hint: String) -> ParseError {
    let hint = Some(hint).filter(|hint| !hint.is_empty());
    ParseError { hint, ..error }
}

/// The start of `text`, on one line.
fn shorten(text: &str) -> String {
    let clean = |c: char| if c.is_control() { ' ' } else { c };
    let mut short: String = text.chars().take(LONGEST_QUOTE).map(clean).collect();
    if text.chars().nth(LONGEST_QUOTE).is_some() {
        short += LEFT_OUT;
    }
    short
}
