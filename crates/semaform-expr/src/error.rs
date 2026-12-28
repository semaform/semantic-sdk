//! What a rejected expression reports.

use std::fmt;
use std::ops::Range;

use semaform_model::Span;

macro_rules! codes {
    ($($(#[$doc:meta])* $name:ident = $text:literal,)*) => {
        /// A stable error code. A code is never reused for another meaning.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        #[non_exhaustive]
        pub enum Code {
            $($(#[$doc])* $name,)*
        }

        impl Code {
            /// Every code, in order.
            pub const ALL: &[Self] = &[$(Self::$name,)*];

            /// The code as printed, such as `EXP001`.
            #[must_use]
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$name => $text,)*
                }
            }
        }
    };
}

codes! {
    /// An unexpected word or symbol, or the text ends too early.
    Unexpected = "EXP001",
    /// A string, quoted name or comment is not closed.
    Unterminated = "EXP002",
    /// A character the language does not use.
    UnknownCharacter = "EXP003",
    /// SQL that the portable language leaves out.
    Unsupported = "EXP004",
    /// Parentheses are needed.
    NeedsParentheses = "EXP005",
    /// The expression is too long or too deeply nested.
    OverLimit = "EXP006",
    /// There is no expression, only spaces or comments.
    Empty = "EXP007",
}

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Why an expression was rejected.
///
/// Only the first problem is reported, because later ones are often caused by it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ParseError {
    pub code: Code,
    pub message: String,
    /// The bytes of the expression text at fault. Empty, at the end, if the text ends
    /// too early.
    pub range: Range<usize>,
    /// The place in the document. `None` for text that did not come from one.
    pub span: Option<Span>,
    /// False if `span` is the whole expression because nothing closer is known.
    pub span_is_exact: bool,
    pub hint: Option<String>,
}

impl ParseError {
    pub(crate) fn new(code: Code, range: Range<usize>, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            range,
            span: None,
            span_is_exact: false,
            hint: None,
        }
    }
}

impl fmt::Display for ParseError {
    /// Writes one line, with the position if the text came from a document, and then
    /// a line for the hint.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(span) = self.span {
            write!(f, "{}:{}: ", span.start.line, span.start.column)?;
        }
        write!(f, "{}: {}", self.code, self.message)?;
        if let Some(hint) = &self.hint {
            write!(f, "\n  hint: {hint}")?;
        }
        Ok(())
    }
}

impl std::error::Error for ParseError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_code_is_in_the_crate_documentation() {
        let docs = include_str!("lib.rs");
        assert_eq!(docs.matches("\n//! | EXP").count(), Code::ALL.len());
        for code in Code::ALL {
            assert!(docs.contains(&format!("\n//! | {code} | ")), "{code}");
        }
    }
}
