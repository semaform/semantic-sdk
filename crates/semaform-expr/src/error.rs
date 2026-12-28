//! What is reported about expressions.

use std::fmt;
use std::ops::Range;

use semaform_model::{Dataset, Field, Metric, Related, Relationship, Severity, Span};

use crate::names::{excerpt, shortened};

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
    /// The dataset has no field with this name.
    UnknownField = "EXP020",
    /// The model has no dataset with this name.
    UnknownDataset = "EXP021",
    /// The dataset has no metric with this name.
    UnknownMetric = "EXP022",
    /// A name has the wrong number of parts, or a qualifier that is not allowed.
    WrongQualifier = "EXP023",
    /// A metric is used without `AGG`, or where metrics cannot be used.
    MisplacedMetric = "EXP024",
    /// `AGG` is not allowed here, or its call has the wrong form.
    MisplacedAgg = "EXP025",
    /// `METRIC` cannot be called.
    ReservedMetric = "EXP026",
    /// SQL does not tell two declared names apart.
    NamesCollide = "EXP027",
    /// `source` names a field here, so source columns cannot be used.
    SourceIsField = "EXP028",
    /// Not a part of a date that the function knows.
    UnknownDatePart = "EXP029",
    /// A name is over 128 characters.
    NameTooLong = "EXP030",
    /// A warning: the name is a source column, though a field has the same name.
    ShadowedField = "EXP031",
    /// The expressions of the model are too long together.
    ModelOverLimit = "EXP032",
    /// In SQL, a key or relationship column names no field, or another one.
    ColumnMismatch = "EXP033",
    /// Several paths lead from one dataset to the other.
    AmbiguousPath = "EXP034",
    /// The datasets are connected only against the direction of a relationship.
    WrongDirection = "EXP035",
    /// No relationships connect the datasets.
    UnconnectedDatasets = "EXP036",
    /// Finding which relationships have a key takes too many lookups.
    KeysOverLimit = "EXP037",
    /// Not a function of the portable language.
    UnknownFunction = "EXP040",
    /// The function does not take these arguments, this clause, or this frame.
    WrongCall = "EXP041",
    /// An aggregate is not allowed here.
    MisplacedAggregate = "EXP042",
    /// A window function is not allowed here, or needs `OVER`.
    MisplacedWindow = "EXP043",
    /// A dataset's metric uses a field or source column outside every aggregate, or has no
    /// aggregate.
    NotAggregated = "EXP044",
    /// A `FILTER` reads another dataset than its aggregate.
    FilterOnOtherDataset = "EXP045",
    /// The value has the wrong type here.
    WrongType = "EXP046",
    /// The expression cannot have the declared type.
    WrongDeclaredType = "EXP047",
    /// A constant is needed here, or this one is out of range.
    WrongConstant = "EXP048",
    /// Not a type that `CAST` knows.
    UnknownCastType = "EXP049",
    /// A source column cannot have the types that its uses need.
    ContradictingUses = "EXP050",
    /// A name of the source is used both as a column and as a measure.
    ColumnAndMeasure = "EXP051",
    /// No query can use the metric: it has a field outside every aggregate.
    UnaggregatedField = "EXP060",
    /// No query can use the metric: it has a window function.
    WindowInMetric = "EXP061",
    /// No query can use the metric: the arguments of an aggregate read no dataset.
    NoHomeDataset = "EXP062",
    /// No query can use the metric: the arguments of an aggregate read several datasets.
    SeveralHomeDatasets = "EXP063",
    /// No query can use the metric: it has no aggregate.
    NoAggregate = "EXP064",
    /// No query can use the metric: one that it uses with `AGG` is blocked.
    BlockedMetric = "EXP065",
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

/// What a diagnostic is about, by the names in the document. Names are cut at 128
/// characters.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Subject {
    Dataset(String),
    Field { dataset: String, name: String },
    DatasetMetric { dataset: String, name: String },
    ModelMetric(String),
    Relationship(String),
}

impl Subject {
    pub(crate) fn dataset(dataset: &Dataset) -> Self {
        Self::Dataset(shortened(&dataset.name().value))
    }

    pub(crate) fn field(dataset: &Dataset, field: &Field) -> Self {
        Self::Field {
            dataset: shortened(&dataset.name().value),
            name: shortened(&field.name().value),
        }
    }

    pub(crate) fn dataset_metric(dataset: &Dataset, metric: &Metric) -> Self {
        Self::DatasetMetric {
            dataset: shortened(&dataset.name().value),
            name: shortened(&metric.name().value),
        }
    }

    pub(crate) fn relationship(relationship: &Relationship) -> Self {
        Self::Relationship(shortened(&relationship.name().value))
    }

    pub(crate) fn model_metric(metric: &Metric) -> Self {
        Self::ModelMetric(shortened(&metric.name().value))
    }
}

/// One problem found while resolving or checking a model.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Diagnostic {
    pub code: Code,
    pub severity: Severity,
    pub message: String,
    pub subject: Subject,
    /// The bytes of the expression text at fault. `None` for a declared name.
    pub range: Option<Range<usize>>,
    /// The place in the document.
    pub span: Span,
    /// False if `span` is the whole expression because nothing closer is known.
    pub span_is_exact: bool,
    pub related: Vec<Related>,
    pub hint: Option<String>,
}

impl fmt::Display for Subject {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Dataset(name) => write!(f, "dataset `{}`", excerpt(name)),
            Self::Field { dataset, name } => {
                write!(f, "field `{}` of `{}`", excerpt(name), excerpt(dataset))
            }
            Self::DatasetMetric { dataset, name } => {
                write!(f, "metric `{}` of `{}`", excerpt(name), excerpt(dataset))
            }
            Self::ModelMetric(name) => write!(f, "metric `{}`", excerpt(name)),
            Self::Relationship(name) => write!(f, "relationship `{}`", excerpt(name)),
        }
    }
}

impl fmt::Display for Diagnostic {
    /// Writes one line, without the hint and related places.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let start = self.span.start;
        write!(f, "{}:{}: ", start.line, start.column)?;
        write!(f, "{}[{}]: ", self.severity, self.code)?;
        write!(f, "{}: {}", self.subject, self.message)
    }
}

/// Everything found while resolving or checking a model, by place in the document and then code.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Report {
    pub diagnostics: Vec<Diagnostic>,
    /// Errors found but left out because there were too many.
    pub omitted_errors: usize,
    /// Warnings found but left out because there were too many.
    pub omitted_warnings: usize,
}

impl Report {
    /// Writes one line for each error, followed by its hint if it has one, and a last line
    /// if some errors were left out.
    pub(crate) fn write_errors(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let all = self.diagnostics.iter();
        for (index, error) in all.filter(|it| it.severity == Severity::Error).enumerate() {
            if index > 0 {
                writeln!(f)?;
            }
            write!(f, "{error}")?;
            if let Some(hint) = &error.hint {
                write!(f, "\n  hint: {hint}")?;
            }
        }
        match self.omitted_errors {
            0 => Ok(()),
            1 => write!(f, "\n1 more error"),
            more => write!(f, "\n{more} more errors"),
        }
    }
}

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
