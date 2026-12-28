//! Loads Apache Ossie semantic models.
//!
//! [`load_path`] and [`load_str`] read a YAML or JSON document into a typed
//! [`SemanticModel`]. They return either a complete model, possibly with warnings, or a
//! [`Report`] of the errors, with positions wherever an error has one. Past a limit,
//! further errors are only counted, in [`Report::omitted_errors`].
//!
//! ```
//! use semaform_model::{Format, load_str};
//!
//! let text = "
//! version: 0.3.0.dev0
//! name: shop
//! datasets:
//!   - name: orders
//!     source: sales.orders
//!     fields:
//!       - name: id
//!         expression: {sql: order_id}
//!     primary_key: [ID]
//! ";
//! let loaded = load_str("shop.yaml", text, Format::Yaml)?;
//! let orders = &loaded.model.datasets()[0];
//! assert_eq!(orders.name().value, "orders");
//! assert_eq!(orders.name().span.start.line, 5);
//!
//! let error = load_str("shop.yaml", &text.replace("[ID]", "[key]"), Format::Yaml);
//! let message = error.unwrap_err().to_string();
//! assert!(message.starts_with("shop.yaml:10:19: error[OSS043]"));
//! # Ok::<(), semaform_model::LoadError>(())
//! ```
//!
//! Only version [`SUPPORTED_VERSION`] is read, as the specification stood at
//! [`SPEC_COMMIT`]. Documents of other versions are rejected, not converted.
//!
//! # What a loaded model does not promise
//!
//! - Expressions and sources are kept as text. They are not parsed or checked, so a
//!   model that loads is not proven to be deployable.
//! - `hidden` is about presentation. It is not access control.
//! - YAML versions disagree on some unquoted values, such as `010` and `yes`. In
//!   extension data and extra AI context they load with a warning. A deployment tool
//!   must refuse an extension it uses while [`Extension::contains_ambiguity`] is true.
//! - [`SourceText::source_span`] finds where part of an expression is written. It
//!   can fall back to the whole text, so check
//!   [`SourceText::has_exact_source_map`] before editing a file.
//!
//! # Names
//!
//! Upper and lower case are folded with Unicode's full case folding, so `straße` and
//! `STRASSE` match.
//!
//! - Two declarations collide if they differ only in case or in one pair of
//!   surrounding double quotes, because some warehouses cannot keep them apart.
//! - Keys and relationship columns find fields regardless of case. Quotes count.
//! - Relationships must name datasets exactly.
//!
//! # Limits
//!
//! [`LoadLimits`] bounds the work done for one document. Aliases count each time they
//! are used.
//!
//! | Limit | Default |
//! |---|---|
//! | Document size | 16 MiB |
//! | Nesting | 128 levels, which is also the most allowed |
//! | Values and keys | 1,000,000 |
//! | Scalar text | 64 MiB |
//! | Errors kept, and warnings kept | 1,000 each; the rest are counted |
//!
//! # Diagnostic codes
//!
//! A code keeps its meaning across releases. OSS015, OSS047 and OSS048 can be
//! warnings, which do not stop a model from loading.
//!
//! | Code | Meaning |
//! |---|---|
//! | OSS001 | The file is missing, unreadable or not a regular file |
//! | OSS002 | The input is not UTF-8 |
//! | OSS003 | YAML or JSON syntax error |
//! | OSS004 | The input is empty or holds more than one document |
//! | OSS005 | A mapping key is repeated |
//! | OSS006 | A mapping key is not a string, or is one in only one YAML version |
//! | OSS007 | An alias appears inside its own anchor |
//! | OSS008 | A YAML merge key (`<<`), which is not supported |
//! | OSS009 | A YAML tag outside the core schema, or one its text does not fit |
//! | OSS010 | The input is over the size limit |
//! | OSS011 | Nesting is over the depth limit |
//! | OSS012 | The expanded document is over the node limit |
//! | OSS013 | The expanded document is over the scalar text limit |
//! | OSS014 | A number overflows or is not finite, or an integer has over 4,300 digits |
//! | OSS015 | YAML versions disagree on an unquoted value |
//! | OSS020 | `version` is missing or not supported |
//! | OSS030 | A value has the wrong type, including `null` |
//! | OSS031 | A required key is absent |
//! | OSS032 | A key is not part of the format |
//! | OSS033 | A value is not one of the allowed ones |
//! | OSS034 | A string or array is empty where that is not allowed |
//! | OSS035 | An expression has neither `sql` nor `nonportable_dialects` |
//! | OSS036 | A source has a `kind` other than `table` |
//! | OSS037 | An unquoted date, timestamp, `=` or `<<` in a free-form value |
//! | OSS040 | A dataset, relationship or model metric name is repeated |
//! | OSS041 | A name is repeated among a dataset's fields and metrics |
//! | OSS042 | One key names a field twice |
//! | OSS043 | A key names a field its dataset does not declare |
//! | OSS044 | A relationship names a dataset that is not declared |
//! | OSS045 | A relationship column names an undeclared field |
//! | OSS046 | `from_columns` and `to_columns` differ in length |
//! | OSS047 | Two unique keys name the same fields |
//! | OSS048 | A relationship's "one" side covers no declared key |

mod decode;
mod diagnostic;
#[cfg(test)]
mod growth;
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
    DialectExpression, Expression, Extension, Field, FieldMetadata, Key, Metric, MetricMetadata,
    Number, Object, Relationship, SemanticModel, Source, SourceText, StructuredContext,
    TableSource, TimeGranularity, Value, ValueKind,
};
pub use names::folded_name;
pub use reader::Format;
pub use reader::tree::ScalarStyle;
pub use span::{Position, Span, Spanned};

/// The one document version this crate reads.
pub const SUPPORTED_VERSION: &str = "0.3.0.dev0";

/// The Apache Ossie commit this crate follows. The version alone does not name a
/// revision, because the specification changes under the same version.
pub const SPEC_COMMIT: &str = "f04ba81e3ba6ada74d7f19208af8709bedb10252";
