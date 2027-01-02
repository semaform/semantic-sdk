//! Diagnostics, their codes and the report that collects them.

use std::cmp::Ordering;
use std::fmt;
use std::sync::Arc;

use icu_properties::props::{DefaultIgnorableCodePoint, GeneralCategory};
use icu_properties::{CodePointMapData, CodePointSetData};

use crate::limits::LoadLimits;
use crate::span::Span;

macro_rules! codes {
    ($($(#[$doc:meta])* $name:ident = $text:literal,)*) => {
        /// A stable diagnostic code. A code is never reused for another meaning.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        #[non_exhaustive]
        pub enum Code {
            $($(#[$doc])* $name,)*
        }

        impl Code {
            /// Every code, in order.
            pub const ALL: &[Self] = &[$(Self::$name,)*];

            /// The code as printed, such as `OSS030`.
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
    /// The file is missing, unreadable or not a regular file.
    ReadFailed = "OSS001",
    /// The input is not UTF-8.
    InvalidUtf8 = "OSS002",
    /// YAML or JSON syntax error.
    Syntax = "OSS003",
    /// The input is empty or holds more than one document.
    DocumentCount = "OSS004",
    /// A mapping key is repeated.
    DuplicateKey = "OSS005",
    /// A mapping key is not a string, or is one in only one YAML version.
    InvalidKey = "OSS006",
    /// An alias appears inside its own anchor.
    RecursiveAlias = "OSS007",
    /// A YAML merge key (`<<`), which is not supported.
    MergeKey = "OSS008",
    /// A YAML tag outside the core schema, or one its text does not fit.
    UnsupportedTag = "OSS009",
    /// The input is over the size limit.
    InputTooLarge = "OSS010",
    /// Nesting is over the depth limit.
    TooDeep = "OSS011",
    /// The expanded document is over the node limit.
    TooManyNodes = "OSS012",
    /// The expanded document is over the scalar text limit.
    TooManyBytes = "OSS013",
    /// A number overflows or is not finite, or an integer has over 4,300 digits.
    NumberOutOfRange = "OSS014",
    /// YAML versions disagree on an unquoted value.
    AmbiguousScalar = "OSS015",
    /// `version` is missing or not supported.
    UnsupportedVersion = "OSS020",
    /// A value has the wrong type, including `null`.
    WrongType = "OSS030",
    /// A required key is absent.
    MissingKey = "OSS031",
    /// A key is not part of the format.
    UnknownKey = "OSS032",
    /// A value is not one of the allowed ones.
    InvalidValue = "OSS033",
    /// A string or array is empty where that is not allowed.
    Empty = "OSS034",
    /// An expression has neither `sql` nor `nonportable_dialects`.
    EmptyExpression = "OSS035",
    /// A source has a `kind` other than `table`.
    UnsupportedSourceKind = "OSS036",
    /// An unquoted date, timestamp, `=` or `<<` in a free-form value.
    NotJson = "OSS037",
    /// A dataset, relationship or model metric name is repeated.
    DuplicateName = "OSS040",
    /// A name is repeated among a dataset's fields and metrics.
    DuplicateMember = "OSS041",
    /// One key names a field twice.
    KeyRepeatsField = "OSS042",
    /// A key names a field its dataset does not declare.
    UndeclaredKeyField = "OSS043",
    /// A relationship names a dataset that is not declared.
    UnknownDataset = "OSS044",
    /// A relationship column names an undeclared field.
    UndeclaredColumnField = "OSS045",
    /// `from_columns` and `to_columns` differ in length.
    ColumnCountMismatch = "OSS046",
    /// Two unique keys name the same fields.
    RedundantUniqueKey = "OSS047",
    /// A relationship's "one" side covers no declared key. Not reported for the rest
    /// of a document that needs over a million comparisons to find out.
    UncoveredKey = "OSS048",
}

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// How serious a diagnostic is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Severity {
    /// The document is rejected.
    Error,
    /// The document loads.
    Warning,
}

impl fmt::Display for Severity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Error => "error",
            Self::Warning => "warning",
        })
    }
}

/// One step of a [`ModelPath`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PathSegment {
    Key(Arc<str>),
    Index(usize),
}

/// Where a value sits in the document, such as `datasets[2].fields[4].name`.
///
/// Paths share their parents, so many diagnostics under one long key cost little.
#[derive(Clone, Default)]
pub struct ModelPath(Option<Arc<PathNode>>);

struct PathNode {
    parent: ModelPath,
    segment: PathSegment,
}

impl ModelPath {
    /// The steps from the document root.
    #[must_use]
    pub fn segments(&self) -> Vec<PathSegment> {
        let mut segments = Vec::new();
        let mut path = self;
        while let Some(node) = &path.0 {
            segments.push(node.segment.clone());
            path = &node.parent;
        }
        segments.reverse();
        segments
    }

    pub(crate) fn key(&self, key: impl Into<Arc<str>>) -> Self {
        self.child(PathSegment::Key(key.into()))
    }

    pub(crate) fn index(&self, index: usize) -> Self {
        self.child(PathSegment::Index(index))
    }

    fn child(&self, segment: PathSegment) -> Self {
        Self(Some(Arc::new(PathNode {
            parent: self.clone(),
            segment,
        })))
    }
}

impl PartialEq for ModelPath {
    fn eq(&self, other: &Self) -> bool {
        self.segments() == other.segments()
    }
}

impl Eq for ModelPath {}

impl fmt::Debug for ModelPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ModelPath({self})")
    }
}

impl fmt::Display for ModelPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (position, segment) in self.segments().iter().enumerate() {
            match segment {
                PathSegment::Index(index) => write!(f, "[{index}]")?,
                PathSegment::Key(key) if is_simple(key) => {
                    if position > 0 {
                        f.write_str(".")?;
                    }
                    f.write_str(key)?;
                }
                PathSegment::Key(key) => write!(f, "[{key:?}]")?,
            }
        }
        Ok(())
    }
}

fn is_simple(key: &str) -> bool {
    !key.starts_with(|c: char| c.is_ascii_digit())
        && !key.is_empty()
        && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Another place that helps explain a diagnostic.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Related {
    pub message: String,
    pub span: Span,
}

/// One problem found in a document.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Diagnostic {
    pub code: Code,
    pub severity: Severity,
    pub message: String,
    /// The path or name the document was loaded from.
    pub source: String,
    /// `None` only when there is no text to point at, such as an I/O error.
    pub span: Option<Span>,
    /// Where in the model the problem is. `None` for problems found while reading the
    /// text, before its place in the model is known: OSS001 to OSS014.
    pub path: Option<ModelPath>,
    pub related: Vec<Related>,
    pub hint: Option<String>,
}

impl Diagnostic {
    pub(crate) fn error(code: Code, span: Span, message: impl Into<String>) -> Self {
        Self::new(code, Severity::Error, Some(span), message.into())
    }

    pub(crate) fn warning(code: Code, span: Span, message: impl Into<String>) -> Self {
        Self::new(code, Severity::Warning, Some(span), message.into())
    }

    pub(crate) fn without_span(code: Code, message: impl Into<String>) -> Self {
        Self::new(code, Severity::Error, None, message.into())
    }

    fn new(code: Code, severity: Severity, span: Option<Span>, message: String) -> Self {
        Self {
            code,
            severity,
            message,
            source: String::new(),
            span,
            path: None,
            related: Vec::new(),
            hint: None,
        }
    }

    pub(crate) fn at(mut self, path: &ModelPath) -> Self {
        self.path = Some(path.clone());
        self
    }

    pub(crate) fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    pub(crate) fn related(mut self, span: Span, message: impl Into<String>) -> Self {
        self.related.push(Related {
            message: message.into(),
            span,
        });
        self
    }

    fn order(&self, other: &Self) -> Ordering {
        let offset = |diagnostic: &Self| diagnostic.span.map(|span| span.start.offset);
        offset(self)
            .cmp(&offset(other))
            .then(self.code.cmp(&other.code))
    }
}

impl fmt::Display for Diagnostic {
    /// Writes one line, without the hint and related positions.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.source)?;
        if let Some(span) = self.span {
            write!(f, ":{}:{}", span.start.line, span.start.column)?;
        }
        write!(f, ": {}[{}]: {}", self.severity, self.code, self.message)
    }
}

/// Everything a load found, ordered by position and then code.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Report {
    pub diagnostics: Vec<Diagnostic>,
    /// Errors found but left out because of [`LoadLimits::max_errors`].
    pub omitted_errors: usize,
    /// Warnings found but left out because of [`LoadLimits::max_warnings`].
    pub omitted_warnings: usize,
}

/// Collects diagnostics within the limits.
pub(crate) struct Sink {
    source: String,
    max_errors: usize,
    max_warnings: usize,
    errors: usize,
    warnings: usize,
    kept: Vec<Diagnostic>,
}

impl Sink {
    pub(crate) fn new(source: &str, limits: &LoadLimits) -> Self {
        Self {
            source: source.to_owned(),
            max_errors: limits.max_errors().get(),
            max_warnings: limits.max_warnings(),
            errors: 0,
            warnings: 0,
            kept: Vec::new(),
        }
    }

    pub(crate) fn push(&mut self, mut diagnostic: Diagnostic) {
        let (count, max) = match diagnostic.severity {
            Severity::Error => (&mut self.errors, self.max_errors),
            Severity::Warning => (&mut self.warnings, self.max_warnings),
        };
        *count += 1;
        if *count <= max {
            diagnostic.source.clone_from(&self.source);
            self.kept.push(diagnostic);
        }
    }

    /// Adds the error that ended the load. It is kept even if the list is full.
    pub(crate) fn push_fatal(&mut self, diagnostic: Diagnostic) {
        if self.errors >= self.max_errors {
            let is_error = |kept: &Diagnostic| kept.severity == Severity::Error;
            if let Some(last) = self.kept.iter().rposition(is_error) {
                self.kept.remove(last);
                let found = self.errors;
                self.errors = self.max_errors - 1;
                self.push(diagnostic);
                self.errors = found + 1;
                return;
            }
        }
        self.push(diagnostic);
    }

    /// Forgets everything found so far.
    pub(crate) fn clear(&mut self) {
        self.errors = 0;
        self.warnings = 0;
        self.kept.clear();
    }

    /// Whether any error was found, including omitted ones.
    pub(crate) fn failed(&self) -> bool {
        self.errors > 0
    }

    pub(crate) fn finish(mut self) -> Report {
        self.kept.sort_by(Diagnostic::order);
        Report {
            diagnostics: self.kept,
            omitted_errors: self.errors.saturating_sub(self.max_errors),
            omitted_warnings: self.warnings.saturating_sub(self.max_warnings),
        }
    }
}

const EXCERPT_CHARACTERS: usize = 80;

/// Document text made safe and short enough to quote in a message. Characters that cannot
/// be seen are escaped.
pub(crate) fn excerpt(text: &str) -> String {
    let mut short = String::new();
    let mut length = 0;
    for c in text.chars() {
        let escaped = if c.is_control() {
            Some(c.escape_debug().to_string())
        } else {
            is_invisible(c).then(|| c.escape_unicode().to_string())
        };
        length += escaped.as_ref().map_or(1, String::len);
        if length > EXCERPT_CHARACTERS {
            short.push('…');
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
/// `semaform-expr` has the same rule in `names.rs`.
fn is_invisible(c: char) -> bool {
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
    use crate::span::Position;
    use std::collections::BTreeSet;
    use std::num::NonZeroUsize;

    fn span(offset: usize) -> Span {
        let start = Position {
            line: 1,
            column: offset as u32 + 1,
            offset,
        };
        Span { start, end: start }
    }

    fn sink(errors: usize, warnings: usize) -> Sink {
        let limits = LoadLimits::default()
            .with_max_errors(NonZeroUsize::new(errors).unwrap())
            .with_max_warnings(warnings);
        Sink::new("orders.yaml", &limits)
    }

    #[test]
    fn every_code_is_in_the_crate_documentation() {
        let docs = include_str!("lib.rs");
        let rows = docs.matches("\n//! | OSS").count();
        assert_eq!(rows, Code::ALL.len());
        for code in Code::ALL {
            assert!(docs.contains(&format!("\n//! | {code} | ")), "{code}");
        }
    }

    #[test]
    fn paths_display_like_accessors() {
        let path = ModelPath::default()
            .key("datasets")
            .index(2)
            .key("expression")
            .key("sql");
        assert_eq!(path.to_string(), "datasets[2].expression.sql");
        assert_eq!(ModelPath::default().key("a b").to_string(), "[\"a b\"]");
        assert_eq!(ModelPath::default().to_string(), "");
        assert_eq!(path.segments().len(), 4);
        assert_eq!(path.segments()[1], PathSegment::Index(2));
    }

    #[test]
    fn child_paths_share_key_text() {
        let parent = ModelPath::default().key("long");
        let (a, b) = (parent.index(0).segments(), parent.index(1).segments());
        let (PathSegment::Key(a), PathSegment::Key(b)) = (&a[0], &b[0]) else {
            panic!("expected keys");
        };
        assert!(Arc::ptr_eq(a, b));
    }

    #[test]
    fn omissions_are_counted_only_past_the_cap() {
        let mut exact = sink(1, 2);
        let mut over = sink(1, 2);
        for offset in 0..2 {
            exact.push(Diagnostic::warning(
                Code::AmbiguousScalar,
                span(offset),
                "w",
            ));
        }
        for offset in 0..3 {
            over.push(Diagnostic::warning(
                Code::AmbiguousScalar,
                span(offset),
                "w",
            ));
        }
        assert!(!exact.failed());
        let (exact, over) = (exact.finish(), over.finish());
        assert_eq!((exact.diagnostics.len(), exact.omitted_warnings), (2, 0));
        assert_eq!((over.diagnostics.len(), over.omitted_warnings), (2, 1));
    }

    #[test]
    fn warnings_cannot_hide_an_error() {
        let mut sink = sink(1, 0);
        sink.push(Diagnostic::warning(Code::AmbiguousScalar, span(0), "w"));
        sink.push(Diagnostic::warning(Code::AmbiguousScalar, span(1), "w"));
        assert!(!sink.failed());
        sink.push(Diagnostic::error(Code::Syntax, span(2), "e"));
        sink.push(Diagnostic::error(Code::Syntax, span(3), "e"));
        assert!(sink.failed());
        let report = sink.finish();
        assert_eq!(report.diagnostics.len(), 1);
        assert_eq!(report.diagnostics[0].code, Code::Syntax);
        assert_eq!((report.omitted_errors, report.omitted_warnings), (1, 2));
    }

    #[test]
    fn reports_are_sorted_by_offset_then_code() {
        let mut sink = sink(9, 9);
        sink.push(Diagnostic::error(Code::MissingKey, span(5), "c"));
        sink.push(Diagnostic::error(Code::WrongType, span(5), "b"));
        sink.push(Diagnostic::error(Code::UnknownKey, span(1), "a"));
        sink.push(Diagnostic::without_span(Code::ReadFailed, "first"));
        let codes: Vec<_> = sink.finish().diagnostics.iter().map(|d| d.code).collect();
        assert_eq!(
            codes,
            [
                Code::ReadFailed,
                Code::UnknownKey,
                Code::WrongType,
                Code::MissingKey
            ]
        );
    }

    #[test]
    fn diagnostics_display_source_position_severity_and_code() {
        let mut sink = sink(9, 9);
        let position = Position {
            line: 14,
            column: 20,
            offset: 300,
        };
        let place = Span {
            start: position,
            end: position,
        };
        sink.push(Diagnostic::error(
            Code::UndeclaredColumnField,
            place,
            "message",
        ));
        sink.push(Diagnostic::without_span(Code::ReadFailed, "gone"));
        let report = sink.finish();
        assert_eq!(
            report.diagnostics[1].to_string(),
            "orders.yaml:14:20: error[OSS045]: message"
        );
        assert_eq!(
            report.diagnostics[0].to_string(),
            "orders.yaml: error[OSS001]: gone"
        );
    }

    #[test]
    fn codes_are_distinct_and_well_formed() {
        let texts: BTreeSet<_> = Code::ALL.iter().map(|code| code.as_str()).collect();
        assert_eq!(texts.len(), Code::ALL.len());
        assert_eq!(Code::ALL.len(), 33);
        for text in texts {
            assert!(text.len() == 6 && text.starts_with("OSS"), "{text}");
            assert!(text[3..].bytes().all(|b| b.is_ascii_digit()), "{text}");
        }
    }

    #[test]
    fn a_fatal_error_is_kept_at_the_cap() {
        let limits = LoadLimits::default().with_max_errors(NonZeroUsize::MIN);
        let mut sink = Sink::new("a", &limits);
        sink.push(Diagnostic::without_span(Code::NumberOutOfRange, "first"));
        sink.push_fatal(Diagnostic::without_span(Code::TooDeep, "last"));
        let report = sink.finish();
        assert_eq!(report.diagnostics.len(), 1);
        assert_eq!(report.diagnostics[0].code, Code::TooDeep);
        assert_eq!(report.omitted_errors, 1);
    }

    #[test]
    fn excerpts_are_short_and_printable() {
        assert_eq!(excerpt("é\n\0"), "é\\n\\0");
        let long = excerpt(&"é".repeat(5000));
        assert_eq!(long.chars().count(), 81);
        assert!(long.ends_with('…'));
        assert_eq!(excerpt(&"\n".repeat(80)), format!("{}…", "\\n".repeat(40)));
        assert_eq!(excerpt(&"\n".repeat(40)), "\\n".repeat(40));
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
        assert_eq!(excerpt(&long), format!("{}…", "a".repeat(75)));
    }
}
