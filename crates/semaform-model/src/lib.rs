//! Loads Apache Ossie semantic models.
//!
//! Expressions are kept as text. The loader does not parse or check them, so a model
//! that loads is not proven to be deployable.

mod decode;
mod diagnostic;
mod limits;
mod loader;
mod model;
mod names;
mod reader;
mod span;
mod validate;

pub use diagnostic::{Code, Diagnostic, ModelPath, PathSegment, Related, Report, Severity};
pub use limits::{LoadLimits, LoadOptions};
pub use loader::{LoadError, Loaded, load_path, load_path_with, load_str, load_str_with};
pub use model::{
    AiContext, Cardinality, DataType, Dataset, DefaultAggregation, DesiredDirection,
    DialectExpression, Expression, ExpressionText, Extension, Field, FieldMetadata, Key, Metric,
    MetricMetadata, Number, Object, Relationship, SemanticModel, Source, StructuredContext,
    TableSource, TimeGranularity, Value, ValueKind,
};
pub use reader::Format;
pub use reader::tree::ScalarStyle;
pub use span::{Position, Span, Spanned};

/// The one document version this crate reads.
pub const SUPPORTED_VERSION: &str = "0.3.0.dev0";

/// The Apache Ossie commit this crate follows. The version alone does not name a
/// revision, because the specification changes under the same version.
pub const SPEC_COMMIT: &str = "f04ba81e3ba6ada74d7f19208af8709bedb10252";
