//! The typed semantic model.

mod expression;
#[macro_use]
mod macros;
mod value;

pub use expression::{DialectExpression, Expression, ExpressionText};
pub use value::{AiContext, Extension, Number, Object, StructuredContext, Value, ValueKind};

use crate::span::{Span, Spanned};

/// A fixed set of names a document can choose from.
pub(crate) trait Member: Copy + 'static {
    const MEMBERS: &[Self];

    fn name(self) -> &'static str;
}

record! {
    /// A complete semantic model.
    SemanticModel {
        [ref] name: Spanned<String>,
        [opt] description: Spanned<String>,
        [opt] ai_context: AiContext,
        [list] datasets: Dataset,
        [list] relationships: Relationship,
        /// Metrics of the whole model. Datasets can have their own.
        [list] metrics: Metric,
        [list] nonportable_extensions: Extension,
    }
}

record! {
    /// A logical dataset.
    Dataset {
        [ref] name: Spanned<String>,
        [ref] source: Source,
        [opt] primary_key: Key,
        [list] unique_keys: Key,
        [opt] description: Spanned<String>,
        [opt] ai_context: AiContext,
        [list] fields: Field,
        [list] metrics: Metric,
        [list] nonportable_extensions: Extension,
        [copy] span: Span,
    }
}

record! {
    /// Dataset fields that together identify a row.
    Key {
        /// Field names, which are not source column names.
        [list] fields: Spanned<String>,
        [copy] span: Span,
    }
}

/// Where a dataset's rows come from.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum Source {
    /// A table reference or a query. The specification leaves its meaning to the
    /// consumer, so it is not split or classified here.
    Text(ExpressionText),
    Table(TableSource),
}

record! {
    /// A table named by its parts.
    TableSource {
        /// Identifier parts, outermost first. A part can contain a dot.
        [list] identifier: Spanned<String>,
        [copy] span: Span,
    }
}

record! {
    /// A row-level attribute of a dataset.
    Field {
        [ref] name: Spanned<String>,
        [ref] expression: Expression,
        /// `dimension.is_time` as written. See [`is_time`](Self::is_time).
        [copy] dimension_is_time: Option<bool>,
        [opt] label: Spanned<String>,
        [opt] display_name: Spanned<String>,
        [opt] description: Spanned<String>,
        [copy] datatype: Option<DataType>,
        [opt] ai_context: AiContext,
        [ref] extended_metadata: FieldMetadata,
        [list] nonportable_extensions: Extension,
        [copy] span: Span,
    }
}

impl Field {
    /// Whether this is a time dimension: as written, or else by its data type.
    #[must_use]
    pub fn is_time(&self) -> bool {
        self.dimension_is_time.unwrap_or(matches!(
            self.datatype,
            Some(DataType::Date | DataType::Time | DataType::DateTime | DataType::DateTimeTz)
        ))
    }
}

record! {
    /// An aggregate measure.
    Metric {
        [ref] name: Spanned<String>,
        [ref] expression: Expression,
        [opt] display_name: Spanned<String>,
        [opt] description: Spanned<String>,
        [copy] datatype: Option<DataType>,
        [opt] ai_context: AiContext,
        [ref] extended_metadata: MetricMetadata,
        [list] nonportable_extensions: Extension,
        [copy] span: Span,
    }
}

record! {
    /// A join between two datasets.
    Relationship {
        [ref] name: Spanned<String>,
        [ref] from: Spanned<String>,
        [ref] to: Spanned<String>,
        /// Field names in the `from` dataset, paired with `to_columns` by position.
        [list] from_columns: Spanned<String>,
        [list] to_columns: Spanned<String>,
        /// The cardinality as written. See [`cardinality`](Self::cardinality).
        [copy] declared_cardinality: Option<Cardinality>,
        [opt] ai_context: AiContext,
        [list] nonportable_extensions: Extension,
        [copy] span: Span,
    }
}

impl Relationship {
    /// The cardinality, which is many-to-one unless written otherwise.
    #[must_use]
    pub fn cardinality(&self) -> Cardinality {
        self.declared_cardinality.unwrap_or(Cardinality::ManyToOne)
    }
}

record! {
    /// Presentation hints for a field.
    #[derive(Default)]
    FieldMetadata {
        /// Whether to leave the field out of listings. This is about presentation
        /// only. It does not restrict access.
        [copy] hidden: Option<bool>,
        [list] group_labels: Spanned<String>,
        [copy] default_aggregation: Option<DefaultAggregation>,
        [copy] default_time_granularity: Option<TimeGranularity>,
    }
}

record! {
    /// Presentation hints for a metric.
    #[derive(Default)]
    MetricMetadata {
        /// Whether to leave the metric out of listings. This is about presentation
        /// only. It does not restrict access.
        [copy] hidden: Option<bool>,
        [list] group_labels: Spanned<String>,
        [copy] desired_direction: Option<DesiredDirection>,
    }
}

members! {
    /// A logical data type.
    DataType {
        String = "String",
        Integer = "Integer",
        Decimal = "Decimal",
        Float = "Float",
        Boolean = "Boolean",
        Date = "Date",
        Time = "Time",
        /// A date and time without a time zone.
        DateTime = "DateTime",
        /// A date and time with a time zone.
        DateTimeTz = "DateTimeTz",
        /// A type the specification does not describe.
        Opaque = "Opaque",
    }
}

members! {
    /// How many rows of each side of a relationship can match.
    Cardinality {
        ManyToOne = "ManyToOne",
        OneToOne = "OneToOne",
        OneToMany = "OneToMany",
    }
}

members! {
    /// The aggregation a tool should offer first for a field.
    DefaultAggregation {
        Sum = "sum",
        Avg = "avg",
        Min = "min",
        Max = "max",
        Count = "count",
        CountDistinct = "count_distinct",
        Median = "median",
        Stddev = "stddev",
        Variance = "variance",
        /// The field should not be aggregated.
        None = "none",
    }
}

members! {
    /// The period a tool should group a time field by first.
    TimeGranularity {
        Day = "day",
        Week = "week",
        Month = "month",
        Quarter = "quarter",
        Year = "year",
        Auto = "auto",
    }
}

members! {
    /// Which way a metric should move.
    DesiredDirection {
        HigherIsBetter = "higher_is_better",
        LowerIsBetter = "lower_is_better",
        Neutral = "neutral",
    }
}
