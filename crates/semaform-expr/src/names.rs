//! Compares names as SQL does, and writes them.

use icu_properties::props::{DefaultIgnorableCodePoint, GeneralCategory};
use icu_properties::{CodePointMapData, CodePointSetData};

use crate::token::{TokenKind, lex};
use crate::tree::Ident;

const MAX_CHARACTERS: usize = 128;
const EXCERPT_CHARACTERS: usize = 80;

/// The form of a name that SQL compares: in upper case if it was not quoted, and
/// otherwise as it is between the quotes.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct SqlName(String);

impl SqlName {
    /// A part of a name in an expression.
    pub(crate) fn written(ident: &Ident) -> Self {
        if ident.quoted {
            Self(ident.value.clone())
        } else {
            Self(ident.value.to_uppercase())
        }
    }

    /// A name declared in a document.
    pub(crate) fn declared(text: &str) -> Self {
        match Declared::read(text) {
            Declared::Word { .. } => Self(text.to_uppercase()),
            Declared::Quoted(value) => Self(value),
            Declared::Exact => Self(text.to_owned()),
        }
    }

    /// The name without regard to case or quotes, to find what may have been meant.
    pub(crate) fn loose(&self) -> Self {
        Self(self.0.to_uppercase())
    }

    /// The qualifier of source columns.
    pub(crate) fn source() -> Self {
        Self("SOURCE".to_owned())
    }

    pub(crate) fn is(&self, name: &str) -> bool {
        self.0 == name
    }
}

/// How a document declares a name.
enum Declared {
    /// One word. A reserved word has to be quoted in an expression.
    Word { is_reserved: bool },
    /// A quoted name, and what is between its quotes.
    Quoted(String),
    /// Anything else. It can only be written quoted.
    Exact,
}

impl Declared {
    fn read(text: &str) -> Self {
        let tokens = lex(text).unwrap_or_default();
        let [name, _end] = tokens.as_slice() else {
            return Self::Exact;
        };
        if name.range != (0..text.len()) {
            return Self::Exact;
        }
        match name.kind {
            TokenKind::Word(_) => Self::Word {
                is_reserved: !name.kind.is_name(),
            },
            TokenKind::QuotedName => Self::Quoted(unquoted(text, '"')),
            _ => Self::Exact,
        }
    }
}

/// The text inside `quote`s, where two stand for one.
pub(crate) fn unquoted(written: &str, quote: char) -> String {
    let inner = written
        .strip_prefix(quote)
        .and_then(|rest| rest.strip_suffix(quote))
        .unwrap_or(written);
    inner.replace(&format!("{quote}{quote}"), &quote.to_string())
}

fn quoted(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}

/// A part of a name as an expression has it.
pub(crate) fn as_written(ident: &Ident) -> String {
    if ident.quoted {
        quoted(&ident.value)
    } else {
        ident.value.clone()
    }
}

/// How to write a declared name in an expression. `None` if it cannot be shown whole.
pub(crate) fn reference_to(declared: &str) -> Option<String> {
    // Not even read then, since this may be asked for each use of a name.
    if declared.len() > EXCERPT_CHARACTERS * 4 {
        return None;
    }
    let written = match Declared::read(declared) {
        Declared::Word { is_reserved: false } | Declared::Quoted(_) => declared.to_owned(),
        Declared::Word { is_reserved: true } => quoted(&declared.to_uppercase()),
        Declared::Exact => quoted(declared),
    };
    (excerpt(&written) == written).then_some(written)
}

/// Whether a name in an expression is over the limit of the specification.
pub(crate) fn is_too_long(value: &str) -> bool {
    value.chars().nth(MAX_CHARACTERS).is_some()
}

pub(crate) fn is_declared_too_long(text: &str) -> bool {
    match Declared::read(text) {
        Declared::Quoted(value) => is_too_long(&value),
        Declared::Word { .. } | Declared::Exact => is_too_long(text),
    }
}

/// The start of a name, for a [`Subject`](crate::Subject).
pub(crate) fn shortened(name: &str) -> String {
    name.chars().take(MAX_CHARACTERS).collect()
}

/// Text made safe and short enough to quote in a message.
///
/// Characters that cannot be seen are escaped, such as line breaks, direction marks and
/// spaces that only look like ordinary ones. At most 80 characters are kept. If some were
/// left out, it ends with `…`.
#[must_use]
pub fn excerpt(text: &str) -> String {
    excerpt_of(text, EXCERPT_CHARACTERS)
}

/// An [`excerpt`] with at most `longest` characters.
pub(crate) fn excerpt_of(text: &str, longest: usize) -> String {
    let mut short = String::new();
    let mut length = 0;
    for c in text.chars() {
        let escaped = if c.is_control() {
            Some(c.escape_debug().to_string())
        } else {
            is_invisible(c).then(|| c.escape_unicode().to_string())
        };
        length += escaped.as_ref().map_or(1, String::len);
        if length > longest {
            short.push('\u{2026}');
            break;
        }
        match escaped {
            Some(escaped) => short += &escaped,
            None => short.push(c),
        }
    }
    short
}

/// Whether a character shows nothing, changes how others are shown, or looks like an
/// ordinary space. Marks that belong to the character before them do not count.
pub(crate) fn is_invisible(c: char) -> bool {
    if c.is_ascii() {
        return c.is_control();
    }
    match CodePointMapData::<GeneralCategory>::new().get(c) {
        GeneralCategory::Control
        | GeneralCategory::Format
        | GeneralCategory::LineSeparator
        | GeneralCategory::ParagraphSeparator
        | GeneralCategory::SpaceSeparator => true,
        // Such as the Hangul filler.
        GeneralCategory::OtherLetter => {
            CodePointSetData::new::<DefaultIgnorableCodePoint>().contains(c)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ExprKind, parse_text};

    fn written(text: &str) -> SqlName {
        let expr = parse_text(text).expect(text);
        let ExprKind::Name(name) = expr.kind() else {
            panic!("{expr:?}");
        };
        assert_eq!(as_written(&name.parts[0]), text);
        SqlName::written(&name.parts[0])
    }

    #[test]
    fn excerpts_are_short_and_safe() {
        assert_eq!(excerpt("a\u{7}b\n"), "a\\u{7}b\\n");
        assert_eq!(excerpt(&"é".repeat(80)), "é".repeat(80));
        assert_eq!(
            excerpt(&"é".repeat(200)),
            format!("{}\u{2026}", "é".repeat(80))
        );
    }

    #[test]
    fn excerpts_show_what_is_invisible() {
        for (text, shown) in [
            ("a\u{202e}b", "a\\u{202e}b"),
            ("a\u{2028}b", "a\\u{2028}b"),
            ("\u{ad}", "\\u{ad}"),
            ("a\u{a0}b", "a\\u{a0}b"),
            ("\u{3164}", "\\u{3164}"),
            ("\u{e0041}", "\\u{e0041}"),
            // These can be seen, or belong to what is before them.
            ("a b", "a b"),
            ("e\u{301}", "e\u{301}"),
            ("\u{2764}\u{fe0f}", "\u{2764}\u{fe0f}"),
        ] {
            assert_eq!(excerpt(text), shown);
        }
        // An escape is not cut in two.
        let long = format!("{}\u{202e}", "a".repeat(75));
        assert_eq!(excerpt(&long), format!("{}\u{2026}", "a".repeat(75)));
        assert_eq!(reference_to("a\u{202e}b"), None);
    }

    #[test]
    fn written_and_declared_names_match() {
        for (declared, matching, different) in [
            ("id", &["id", "ID", "\"ID\""][..], &["\"id\""][..]),
            ("\"id\"", &["\"id\""], &["id", "\"ID\""]),
            ("\"a\"\"b\"", &["\"a\"\"b\""], &["\"a\""]),
            ("order", &["\"ORDER\""], &["\"order\""]),
            ("Order Count", &["\"Order Count\""], &["\"ORDER COUNT\""]),
            ("amount /* old */", &[], &["amount"]),
            (" amount", &["\" amount\""], &["amount"]),
            (
                "stra\u{df}e",
                &["STRASSE", "\"STRASSE\""],
                &["\"stra\u{df}e\""],
            ),
            ("\"\"", &["\"\"\"\"\"\""], &["id"]),
        ] {
            let name = SqlName::declared(declared);
            for text in matching {
                assert_eq!(written(text), name, "{declared} {text}");
            }
            for text in different {
                assert_ne!(written(text), name, "{declared} {text}");
            }
            let reference = reference_to(declared).expect("a short name");
            assert_eq!(written(&reference), name, "{declared} {reference}");
        }
        assert_eq!(reference_to(&"a".repeat(200)), None);
        assert_eq!(reference_to("a\nb"), None);
    }

    #[test]
    fn length_is_counted_in_characters() {
        assert!(!is_too_long(&"\u{e9}".repeat(128)));
        assert!(is_too_long(&"\u{e9}".repeat(129)));
        let quoted = |length| format!("\"{}\"", "a".repeat(length));
        assert!(!is_declared_too_long(&quoted(128)));
        assert!(is_declared_too_long(&quoted(129)));
        assert!(is_declared_too_long(&"a".repeat(129)));
    }

    #[test]
    fn excerpts_are_short_and_printable() {
        assert_eq!(excerpt("\u{e9}\n"), "\u{e9}\\n");
        assert_eq!(excerpt(&"a".repeat(500)).chars().count(), 81);
    }
}
