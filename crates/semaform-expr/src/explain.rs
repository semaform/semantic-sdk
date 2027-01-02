//! Explains why the grammar rejected an expression.
//!
//! This runs after the rejection and cannot change it. It looks at the words around the
//! token at fault for something better to say than that the token is unexpected.

use std::ops::Range;

use crate::error::{Code, ParseError};
use crate::names::{excerpt_of, is_invisible};
use crate::parser::with_name;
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
            _ => self.unexpected(),
        }
    }

    fn unexpected(&self) -> ParseError {
        let meant = self.meant_as_name();
        let token = self.token(meant.unwrap_or(0));
        let hint = meant.map(|_| {
            // Names without quotes are compared in upper case.
            let name = token.to_ascii_uppercase();
            format!("to use it as a name, write `\"{name}\"`")
        });
        let at = self.at.saturating_add_signed(meant.unwrap_or(0));
        let message = format!("unexpected `{}`", excerpt_of(token, LONGEST_QUOTE));
        let error = ParseError::new(Code::Unexpected, self.range(at..at + 1), message);
        with_hint(error, hint.unwrap_or_default())
    }

    /// The reserved word that was probably meant as a name, from the one at fault.
    fn meant_as_name(&self) -> Option<isize> {
        // `case.sales` was read as the start of a `CASE`.
        if self.is_symbol(0, Symbol::Dot) {
            let helps = !self.is_unit_or_type(-1) && self.goes_on_with_name(-1);
            return helps.then_some(-1);
        }
        // So was the one in `SUM(case)`. In `COUNT(DISTINCT)` the value is missing, and
        // `TRUE(1)` is no name.
        let is_operator =
            self.is_keyword(-1, Keyword::Not) || self.is_keyword(-1, Keyword::Distinct);
        let is_before = !is_operator
            && !self.is_symbol(0, Symbol::Open)
            && !self.is_unit_or_type(-1)
            && self.is_right_with_name(-1);
        if is_before {
            return Some(-1);
        }
        let is_part = self.is_symbol(-1, Symbol::Dot) || self.is_symbol(1, Symbol::Dot);
        let is_alone = || {
            !self.is_keyword(0, Keyword::Not)
                && self.ends_name(1)
                // In `CASE WHEN a THEN END` the value is missing.
                && (!self.may_end_case() || self.is_right_with_name(0))
        };
        let helps =
            (is_part || is_alone()) && !self.is_unit_or_type(0) && self.goes_on_with_name(0);
        helps.then_some(0)
    }

    /// Whether the token at fault is an `END` with a `CASE` before it.
    fn may_end_case(&self) -> bool {
        let case = TokenKind::Word(Some(Keyword::Case));
        let before = self.tokens.iter().take(self.at);
        self.is_keyword(0, Keyword::End) && before.into_iter().any(|token| token.kind == case)
    }

    /// Whether a name can end before the token `offset` from the one at fault. Before a
    /// value, such as in `a + AND b`, it is as likely that one was forgotten.
    fn ends_name(&self, offset: isize) -> bool {
        match self.kind(offset) {
            TokenKind::End => true,
            TokenKind::Symbol(symbol) => symbol != Symbol::Open,
            TokenKind::Word(Some(Keyword::Not)) => matches!(
                self.kind(offset + 1),
                TokenKind::Word(Some(
                    Keyword::In | Keyword::Between | Keyword::Like | Keyword::Ilike
                ))
            ),
            TokenKind::Word(Some(keyword)) => {
                !keyword.is_name() && keyword != Keyword::By && !starts_operand(self.kind(offset))
            }
            _ => false,
        }
    }

    /// What the grammar would do if this was a name in quotes. `None` if it is no reserved
    /// word.
    fn with_name(&self, offset: isize) -> Option<Result<(), usize>> {
        let is_reserved = matches!(self.kind(offset), TokenKind::Word(_));
        let at = self.at.checked_add_signed(offset)?;
        (is_reserved && !self.kind(offset).is_name()).then(|| with_name(self.text, self.tokens, at))
    }

    /// Whether the grammar would then go on after the token at fault.
    fn goes_on_with_name(&self, offset: isize) -> bool {
        let result = self.with_name(offset);
        result.is_some_and(|it| it.map_or_else(|at| at > self.at, |()| true))
    }

    /// Whether the grammar would then accept the whole expression.
    fn is_right_with_name(&self, offset: isize) -> bool {
        self.with_name(offset) == Some(Ok(()))
    }

    /// Whether this token is where a unit of time or a type belongs. Neither has quotes.
    fn is_unit_or_type(&self, offset: isize) -> bool {
        if self.is_keyword(offset - 1, Keyword::As) {
            return true;
        }
        let Some(at) = self.at.checked_add_signed(offset) else {
            return false;
        };
        // The unit can have a qualifier and parentheses, though neither is allowed.
        let mut start = self.name_start(at + 1);
        let kind = |at: usize| self.tokens.get(at).map(|token| token.kind);
        let is_open = |at: usize| kind(at) == Some(TokenKind::Symbol(Symbol::Open));
        while start >= 2 && is_open(start - 1) && is_open(start - 2) {
            start -= 1;
        }
        let with_unit = ["EXTRACT", "DATEADD", "DATEDIFF", "DATE_TRUNC", "DATE_PART"];
        start >= 2 && is_open(start - 1) && {
            let function = self.slice(start - 2..start - 1);
            with_unit.iter().any(|it| function.eq_ignore_ascii_case(it))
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
        let fits = text.chars().count() <= LONGEST_QUOTE && !text.contains(is_invisible);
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

    /// Whether token `at` is the `FROM` of a query that starts at token `start`, and not that
    /// of `IS DISTINCT FROM` or a part of a name.
    fn is_from_clause(&self, start: usize, at: usize) -> bool {
        let kind = |at: Option<usize>| at.and_then(|at| self.tokens.get(at)).map(|it| it.kind);
        let (before, after) = (kind(at.checked_sub(1)), kind(at.checked_add(1)));
        // After any other symbol or reserved word there would be a value.
        let can_follow = match before {
            Some(TokenKind::Symbol(Symbol::Close)) => true,
            // After a value it multiplies.
            Some(TokenKind::Symbol(Symbol::Star)) => {
                let item = kind(at.checked_sub(2));
                let is_distinct = item == Some(TokenKind::Word(Some(Keyword::Distinct)));
                at == start + 2
                    || at == start + 3 && is_distinct
                    || matches!(item, Some(TokenKind::Symbol(Symbol::Comma | Symbol::Dot)))
            }
            Some(TokenKind::Symbol(_)) => false,
            Some(TokenKind::Word(Some(keyword))) => {
                let ends_value = matches!(
                    keyword,
                    Keyword::End
                        | Keyword::Null
                        | Keyword::True
                        | Keyword::False
                        | Keyword::CurrentDate
                        | Keyword::CurrentTime
                        | Keyword::CurrentTimestamp
                );
                keyword.is_name() || ends_value
            }
            _ => true,
        };
        kind(Some(at)) == Some(TokenKind::Word(Some(Keyword::From)))
            && can_follow
            && after != Some(TokenKind::Symbol(Symbol::Dot))
    }

    /// Whether the parentheses that token `start` is in have a `FROM` clause after it.
    fn has_from_clause(&self, start: usize) -> bool {
        let mut depth = 0_usize;
        for (at, token) in self.tokens.iter().enumerate().skip(start) {
            match token.kind {
                TokenKind::Symbol(Symbol::Open) => depth += 1,
                TokenKind::Symbol(Symbol::Close) if depth == 0 => return false,
                TokenKind::Symbol(Symbol::Close) => depth -= 1,
                _ if depth == 0 && self.is_from_clause(start, at) => return true,
                _ => {}
            }
        }
        false
    }

    /// The token after the parentheses that open at token `open`.
    fn after_parentheses(&self, open: usize) -> Option<TokenKind> {
        let mut depth = 0_usize;
        for (at, token) in self.tokens.iter().enumerate().skip(open) {
            match token.kind {
                TokenKind::Symbol(Symbol::Open) => depth += 1,
                TokenKind::Symbol(Symbol::Close) => depth = depth.saturating_sub(1),
                _ => {}
            }
            if depth == 0 {
                return self.tokens.get(at + 1).map(|token| token.kind);
            }
        }
        None
    }

    /// `SELECT` or `WITH` at the start of the innermost open parentheses.
    fn query(&self) -> Option<Unsupported> {
        let start = self.opener().map_or(0, |at| at + 1);
        let first = self.slice(start..start + 1);
        let starts_item = matches!(
            self.kind(0),
            TokenKind::Word(_) | TokenKind::QuotedName | TokenKind::Number | TokenKind::String
        );
        let is_select = || {
            self.at == start + 1 && starts_item
                || self.is_from_clause(start, self.at)
                // `EXTRACT(select FROM x)` has a column of that name.
                || !self.is_directly_in(Keyword::Extract) && self.has_from_clause(start)
        };
        let is_with = || {
            let as_word = TokenKind::Word(Some(Keyword::As));
            let names_columns = self.is_symbol(1, Symbol::Open);
            self.at == start + 1
                && (self.is_keyword(1, Keyword::As)
                    || names_columns && self.after_parentheses(self.at + 1) == Some(as_word))
        };
        // Otherwise it is a column of that name.
        let is_query = first.eq_ignore_ascii_case("SELECT") && is_select()
            || first.eq_ignore_ascii_case("WITH") && is_with();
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
            TokenKind::Number | TokenKind::String
                if self.is_word(-1, "INTERVAL") && !self.is_symbol(-2, Symbol::Dot) =>
            {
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
                    '\u{2018}' | '\u{2019}' => (format!("`{c}`"), "use the straight quote `'`"),
                    '\u{201c}' | '\u{201d}' => (format!("`{c}`"), "use the straight quote `\"`"),
                    _ if c.is_control() => ("character".to_owned(), ""),
                    _ if is_invisible(c) => {
                        let (name, hint) = invisible(c);
                        (name.to_owned(), hint)
                    }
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

/// How to call a character that cannot be seen, and what to do. Most are pasted by mistake.
fn invisible(c: char) -> (&'static str, &'static str) {
    let (space, line, delete) = (
        "type an ordinary space",
        "type an ordinary line break",
        "delete it",
    );
    match c {
        '\u{a0}' => ("no-break space", space),
        '\u{202f}' => ("narrow no-break space", space),
        '\u{2028}' => ("line separator", line),
        '\u{2029}' => ("paragraph separator", line),
        _ if c.is_whitespace() => ("this kind of space", space),
        '\u{ad}' => ("soft hyphen", delete),
        '\u{200b}' => ("zero-width space", delete),
        '\u{200c}' => ("zero-width non-joiner", delete),
        '\u{200d}' => ("zero-width joiner", delete),
        '\u{2060}' => ("word joiner", delete),
        '\u{feff}' => ("byte order mark", delete),
        '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => {
            ("text direction mark", delete)
        }
        _ => ("invisible character", delete),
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
