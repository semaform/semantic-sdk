//! Splits expression text into tokens.

use std::ops::Range;

use icu_properties::props::GeneralCategory;
use icu_properties::{CodePointMapData, CodePointMapDataBorrowed};

use crate::error::{Code, ParseError};

pub(crate) const MAX_BYTES: usize = 1024 * 1024;
/// Spaces and comments do not count.
pub(crate) const MAX_TOKENS: usize = 100_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Token {
    pub(crate) kind: TokenKind,
    pub(crate) range: Range<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TokenKind {
    /// An unquoted name, or a keyword, which may be a name too.
    Word(Option<Keyword>),
    QuotedName,
    Number,
    String,
    Symbol(Symbol),
    /// Text that is no token. The parser reports it if nothing before it is wrong.
    Bad(Bad),
    End,
}

impl TokenKind {
    /// Whether it can be the grammar's `identifier`.
    pub(crate) fn is_name(self) -> bool {
        match self {
            Self::QuotedName => true,
            Self::Word(keyword) => keyword.is_none_or(Keyword::is_name),
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Bad {
    /// A string, quoted name or comment that is not closed.
    Unterminated,
    /// `""`.
    EmptyName,
    Character,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Symbol {
    Equal,
    NotEqual,
    Less,
    LessOrEqual,
    Greater,
    GreaterOrEqual,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Concat,
    Open,
    Close,
    Comma,
    Dot,
}

/// Longer symbols come before their prefixes.
const SYMBOLS: &[(&str, Symbol)] = &[
    ("<>", Symbol::NotEqual),
    ("!=", Symbol::NotEqual),
    ("<=", Symbol::LessOrEqual),
    (">=", Symbol::GreaterOrEqual),
    ("||", Symbol::Concat),
    ("=", Symbol::Equal),
    ("<", Symbol::Less),
    (">", Symbol::Greater),
    ("+", Symbol::Plus),
    ("-", Symbol::Minus),
    ("*", Symbol::Star),
    ("/", Symbol::Slash),
    ("%", Symbol::Percent),
    ("(", Symbol::Open),
    (")", Symbol::Close),
    (",", Symbol::Comma),
    (".", Symbol::Dot),
];

macro_rules! keywords {
    (names { $($name:ident = $name_text:literal,)* } reserved { $($word:ident = $text:literal,)* }) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub(crate) enum Keyword {
            $($name,)*
            $($word,)*
        }

        impl Keyword {
            const ALL: &[(&str, Self)] = &[
                $(($name_text, Self::$name),)*
                $(($text, Self::$word),)*
            ];

            /// Whether the word can also be an unquoted name.
            pub(crate) fn is_name(self) -> bool {
                matches!(self, $(Self::$name)|*)
            }
        }
    };
}

keywords! {
    names {
    Asc = "ASC",
    Current = "CURRENT",
    Date = "DATE",
    Desc = "DESC",
    Filter = "FILTER",
    First = "FIRST",
    Following = "FOLLOWING",
    Group = "GROUP",
    Last = "LAST",
    Nulls = "NULLS",
    Over = "OVER",
    Partition = "PARTITION",
    Position = "POSITION",
    Preceding = "PRECEDING",
    Range = "RANGE",
    Row = "ROW",
    Rows = "ROWS",
    Time = "TIME",
    Timestamp = "TIMESTAMP",
    TimestampNtz = "TIMESTAMP_NTZ",
    Unbounded = "UNBOUNDED",
    Within = "WITHIN",
    }
    reserved {
    And = "AND",
    As = "AS",
    Between = "BETWEEN",
    By = "BY",
    Case = "CASE",
    Cast = "CAST",
    CurrentDate = "CURRENT_DATE",
    CurrentTime = "CURRENT_TIME",
    CurrentTimestamp = "CURRENT_TIMESTAMP",
    Distinct = "DISTINCT",
    Else = "ELSE",
    End = "END",
    Extract = "EXTRACT",
    False = "FALSE",
    From = "FROM",
    Ilike = "ILIKE",
    In = "IN",
    Is = "IS",
    Like = "LIKE",
    Not = "NOT",
    Null = "NULL",
    Or = "OR",
    Order = "ORDER",
    Then = "THEN",
    True = "TRUE",
    TryCast = "TRY_CAST",
    When = "WHEN",
    Where = "WHERE",
    }
}

impl Keyword {
    fn find(word: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .find(|(text, _)| text.eq_ignore_ascii_case(word))
            .map(|(_, keyword)| *keyword)
    }
}

/// The tokens of `text`, ending with [`TokenKind::End`]. Fails only if `text` is over a
/// limit.
pub(crate) fn lex(text: &str) -> Result<Vec<Token>, ParseError> {
    if text.len() > MAX_BYTES {
        let message = format!("the expression is over the limit of {MAX_BYTES} bytes");
        return Err(ParseError::new(Code::OverLimit, 0..text.len(), message));
    }
    let categories = CodePointMapData::<GeneralCategory>::new();
    let mut tokens = Vec::new();
    let mut at = 0;
    while let Some(rest) = text.get(at..).filter(|rest| !rest.is_empty()) {
        let (kind, length) = next(rest, categories);
        let range = at..at + length;
        at = range.end;
        let Some(kind) = kind else {
            continue;
        };
        if tokens.len() == MAX_TOKENS {
            let message = format!("the expression has over {MAX_TOKENS} words and symbols");
            return Err(ParseError::new(Code::OverLimit, range, message));
        }
        tokens.push(Token { kind, range });
    }
    tokens.push(Token {
        kind: TokenKind::End,
        range: text.len()..text.len(),
    });
    Ok(tokens)
}

/// The kind and length of the token that `rest` starts with. The kind is `None` for
/// spaces and comments. The length is never zero.
fn next(
    rest: &str,
    categories: CodePointMapDataBorrowed<'static, GeneralCategory>,
) -> (Option<TokenKind>, usize) {
    let run = |matches: &dyn Fn(char) -> bool| rest.find(|c| !matches(c)).unwrap_or(rest.len());
    let first = rest.chars().next().unwrap_or_default();
    if is_space(first) {
        return (None, run(&is_space));
    }
    if rest.starts_with("--") {
        return (None, rest.find(['\r', '\n']).unwrap_or(rest.len()));
    }
    if let Some(comment) = rest.strip_prefix("/*") {
        return match comment.find("*/") {
            Some(length) => (None, length + 4),
            None => (Some(TokenKind::Bad(Bad::Unterminated)), rest.len()),
        };
    }
    let (kind, length) = if first == '\'' || first == '"' {
        quoted(rest, first)
    } else if let Some(length) = number(rest) {
        (TokenKind::Number, length)
    } else if first == '_' || is_letter(categories.get(first)) {
        let length = run(&|c| {
            let category = categories.get(c);
            c == '_' || c == '$' || is_letter(category) || continues_name(category)
        });
        let keyword = rest.get(..length).and_then(Keyword::find);
        (TokenKind::Word(keyword), length)
    } else if let Some((text, symbol)) = SYMBOLS.iter().find(|(text, _)| rest.starts_with(text)) {
        (TokenKind::Symbol(*symbol), text.len())
    } else {
        (TokenKind::Bad(Bad::Character), first.len_utf8())
    };
    (Some(kind), length)
}

/// The grammar's spaces. Unicode has many more.
fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\r' | '\n')
}

fn is_letter(category: GeneralCategory) -> bool {
    matches!(
        category,
        GeneralCategory::UppercaseLetter
            | GeneralCategory::LowercaseLetter
            | GeneralCategory::TitlecaseLetter
            | GeneralCategory::ModifierLetter
            | GeneralCategory::OtherLetter
    )
}

fn continues_name(category: GeneralCategory) -> bool {
    matches!(
        category,
        GeneralCategory::NonspacingMark
            | GeneralCategory::SpacingMark
            | GeneralCategory::DecimalNumber
    )
}

/// A string or quoted name, in which two quotes stand for one.
fn quoted(rest: &str, quote: char) -> (TokenKind, usize) {
    let mut at = 1;
    while let Some(length) = rest.get(at..).and_then(|rest| rest.find(quote)) {
        at += length + 1;
        if rest.get(at..).is_some_and(|rest| rest.starts_with(quote)) {
            // `""` is an empty name, but `""""` is a name that holds one quote.
            at += 1;
            continue;
        }
        let kind = match quote {
            '\'' => TokenKind::String,
            _ if at == 2 => TokenKind::Bad(Bad::EmptyName),
            _ => TokenKind::QuotedName,
        };
        return (kind, at);
    }
    (TokenKind::Bad(Bad::Unterminated), rest.len())
}

/// The length of the number that `rest` starts with.
fn number(rest: &str) -> Option<usize> {
    let digits = |from: usize| {
        let rest = rest.as_bytes().get(from..).unwrap_or_default();
        rest.iter().take_while(|byte| byte.is_ascii_digit()).count()
    };
    let byte = |at: usize| rest.as_bytes().get(at).copied();
    let whole = digits(0);
    let mut end = whole;
    if byte(end) == Some(b'.') {
        let fraction = digits(end + 1);
        if whole == 0 && fraction == 0 {
            return None;
        }
        end += 1 + fraction;
    } else if whole == 0 {
        return None;
    }
    if matches!(byte(end), Some(b'e' | b'E')) {
        let sign = usize::from(matches!(byte(end + 1), Some(b'+' | b'-')));
        let exponent = digits(end + 1 + sign);
        if exponent > 0 {
            end += 1 + sign + exponent;
        }
    }
    Some(end)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::Code;

    /// Each token's kind and text, without the end.
    fn tokens(text: &str) -> Vec<(TokenKind, &str)> {
        let mut found = lex(text).expect("within the limits");
        let end = found.pop().expect("an end");
        assert_eq!(
            (end.kind, end.range),
            (TokenKind::End, text.len()..text.len())
        );
        let slice = |token: Token| (token.kind, &text[token.range]);
        found.into_iter().map(slice).collect()
    }

    fn kinds(text: &str) -> Vec<TokenKind> {
        tokens(text).into_iter().map(|(kind, _)| kind).collect()
    }

    const NAME: TokenKind = TokenKind::Word(None);

    #[test]
    fn keywords_match_in_any_ascii_case() {
        for text in ["LIKE", "like", "liKe"] {
            assert_eq!(kinds(text), [TokenKind::Word(Some(Keyword::Like))]);
        }
        for text in ["\u{17f}um", "ca\u{17f}t", "\u{212a}ey", "likes", "select"] {
            assert_eq!(kinds(text), [NAME], "{text}");
        }
        assert!(Keyword::Date.is_name() && Keyword::Desc.is_name());
        assert!(!Keyword::Order.is_name() && !Keyword::Extract.is_name());
    }

    #[test]
    fn numbers_follow_the_grammar() {
        for text in ["10", "10.", ".5", "1.5", "1.e5", "1.5e-3", "1E+3"] {
            assert_eq!(tokens(text), [(TokenKind::Number, text)]);
        }
        let number = |text| (TokenKind::Number, text);
        assert_eq!(tokens("1a"), [number("1"), (NAME, "a")]);
        assert_eq!(tokens("1e"), [number("1"), (NAME, "e")]);
        assert_eq!(tokens("1..2"), [number("1."), number(".2")]);
        assert_eq!(tokens("a.1"), [(NAME, "a"), number(".1")]);
    }

    #[test]
    fn quotes_are_doubled_to_escape() {
        for text in ["''", "'it''s'", "'a\nb'", "''''"] {
            assert_eq!(tokens(text), [(TokenKind::String, text)]);
        }
        for text in ["\"a\"\"b\"", "\"\"\"\"", "\"Order Date\""] {
            assert_eq!(tokens(text), [(TokenKind::QuotedName, text)]);
        }
        assert_eq!(tokens("\"\""), [(TokenKind::Bad(Bad::EmptyName), "\"\"")]);
        for text in ["'a", "'a''", "\"a", "\"\"\"", "/* a"] {
            assert_eq!(tokens(text), [(TokenKind::Bad(Bad::Unterminated), text)]);
        }
    }

    #[test]
    fn comments_do_not_nest() {
        assert_eq!(tokens("/* a /* b */ c"), [(NAME, "c")]);
        assert_eq!(tokens("a -- b\nc"), [(NAME, "a"), (NAME, "c")]);
        assert_eq!(tokens("a -- b\rc"), [(NAME, "a"), (NAME, "c")]);
        assert_eq!(tokens("-- a"), []);
        assert_eq!(tokens("a /* gr\u{f6}\u{df}e */ "), [(NAME, "a")]);
        assert_eq!(tokens("/**/"), []);
        assert_eq!(kinds("/*/"), [TokenKind::Bad(Bad::Unterminated)]);
    }

    #[test]
    fn only_four_characters_are_spaces() {
        assert_eq!(tokens(" \t\r\na"), [(NAME, "a")]);
        for space in ["\u{a0}", "\u{c}", "\u{feff}", "\u{2003}"] {
            assert_eq!(tokens(space), [(TokenKind::Bad(Bad::Character), space)]);
        }
    }

    #[test]
    fn names_use_unicode_categories() {
        for text in [
            "caf\u{e9}",
            "gr\u{f6}\u{df}e",
            "\u{10400}",
            "a\u{301}",
            "a\u{663}",
            "a$b",
            "_a",
            "\u{88f}",
        ] {
            assert_eq!(tokens(text), [(NAME, text)]);
        }
        let bad = |text| (TokenKind::Bad(Bad::Character), text);
        assert_eq!(tokens("$a"), [bad("$"), (NAME, "a")]);
        assert_eq!(tokens("a\u{20ac}"), [(NAME, "a"), bad("\u{20ac}")]);
        // Alphabetic to Rust, but a letter number and a mark to the grammar.
        assert_eq!(tokens("\u{2160}"), [bad("\u{2160}")]);
        assert_eq!(tokens("\u{345}"), [bad("\u{345}")]);
    }

    #[test]
    fn symbols_take_the_longest_match() {
        use Symbol::{Concat, Equal, Greater, Less, LessOrEqual, Minus, NotEqual};
        let symbols = |all: &[Symbol]| {
            all.iter()
                .map(|s| TokenKind::Symbol(*s))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            kinds("<><=<>!="),
            symbols(&[NotEqual, LessOrEqual, NotEqual, NotEqual])
        );
        assert_eq!(kinds("=<>"), symbols(&[Equal, NotEqual]));
        assert_eq!(kinds("< > || -"), symbols(&[Less, Greater, Concat, Minus]));
        for text in ["!", "|", "&", ":", "[", "?", "@", "#", "{", "\\"] {
            assert_eq!(kinds(text), [TokenKind::Bad(Bad::Character)], "{text}");
        }
    }

    #[test]
    fn limits_on_text_and_tokens() {
        let code = |text: &str| lex(text).map(|tokens| tokens.len()).map_err(|e| e.code);
        assert_eq!(code(&" ".repeat(MAX_BYTES)), Ok(1));
        assert_eq!(code(&" ".repeat(MAX_BYTES + 1)), Err(Code::OverLimit));
        let comment = format!("/*{}*/", "x".repeat(MAX_BYTES));
        assert_eq!(code(&comment), Err(Code::OverLimit));
        assert_eq!(code(&"a ".repeat(MAX_TOKENS)), Ok(MAX_TOKENS + 1));
        assert_eq!(code(&"a ".repeat(MAX_TOKENS + 1)), Err(Code::OverLimit));
        assert_eq!(code(&"a /**/ ".repeat(MAX_TOKENS)), Ok(MAX_TOKENS + 1));
    }
}
