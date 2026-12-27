//! Expressions and the text they hold.

use std::ops::Range;
use std::sync::Arc;

use crate::reader::source_map::ScalarSourceMap;
use crate::reader::tree::{ScalarStyle, Text};
use crate::span::{Span, Spanned};

/// Expression text as the author meant it, after YAML or JSON decoding.
///
/// The loader does not parse it. Use [`source_span`](Self::source_span) to turn a
/// position in this text into a position in the document.
#[derive(Clone, Debug)]
pub struct ExpressionText {
    text: Arc<str>,
    style: ScalarStyle,
    span: Span,
    map: ScalarSourceMap,
}

impl ExpressionText {
    pub(crate) fn new(text: &Text, span: Span) -> Self {
        Self {
            text: text.value.clone(),
            style: text.style,
            span,
            map: text.map.clone(),
        }
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// The whole scalar, including any quotes or block header.
    #[must_use]
    pub fn span(&self) -> Span {
        self.span
    }

    /// How the text was written.
    #[must_use]
    pub fn style(&self) -> ScalarStyle {
        self.style
    }

    /// The smallest part of the document that produced these bytes of
    /// [`as_str`](Self::as_str).
    ///
    /// Part of an escape gives the whole escape, and a space made by folding gives
    /// the line break and indentation it replaced. An empty range gives an empty
    /// span. Returns `None` if the range is out of bounds or splits a character.
    #[must_use]
    pub fn source_span(&self, decoded: Range<usize>) -> Option<Span> {
        self.map.source_span(&self.text, decoded)
    }

    /// False if [`source_span`](Self::source_span) can only point at the whole
    /// scalar. That is enough to report an error, but do not edit the document
    /// from such positions.
    #[must_use]
    pub fn has_exact_source_map(&self) -> bool {
        self.map.is_exact()
    }
}

/// An expression. It has portable SQL, dialect entries, or both.
#[derive(Clone, Debug)]
pub struct Expression {
    pub(crate) sql: Option<ExpressionText>,
    pub(crate) nonportable_dialects: Vec<DialectExpression>,
}

impl Expression {
    /// The portable SQL expression. This is the only portable form, and it has not
    /// been parsed or checked.
    #[must_use]
    pub fn sql(&self) -> Option<&ExpressionText> {
        self.sql.as_ref()
    }

    /// Dialect-specific text. None of these entries is portable, whatever its
    /// dialect is called.
    #[must_use]
    pub fn nonportable_dialects(&self) -> &[DialectExpression] {
        &self.nonportable_dialects
    }
}

/// Opaque expression text for one dialect.
#[derive(Clone, Debug)]
pub struct DialectExpression {
    pub(crate) dialect: Spanned<String>,
    pub(crate) expression: ExpressionText,
}

impl DialectExpression {
    #[must_use]
    pub fn dialect(&self) -> &Spanned<String> {
        &self.dialect
    }

    #[must_use]
    pub fn expression(&self) -> &ExpressionText {
        &self.expression
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::scalar::Agreement;
    use crate::reader::source_map::map_yaml;
    use crate::span::LineIndex;

    #[test]
    fn an_approximate_map_is_visible() {
        let index = LineIndex::new("a b");
        let map = |decoded| {
            let text = Text {
                value: "a b".into(),
                style: ScalarStyle::Plain,
                agreement: Agreement::Same,
                map: map_yaml("a b", ScalarStyle::Plain, decoded, 0, 0, &index, &mut 9),
            };
            ExpressionText::new(&text, index.span(0, 3)).has_exact_source_map()
        };
        assert!(map("a b"));
        assert!(!map("other"));
    }
}
