//! Turns the positioned tree into a model.

mod free_form;
#[cfg(test)]
mod schema_parity;
mod shape;

use std::collections::HashMap;

use crate::diagnostic::{Code, Diagnostic, ModelPath, Sink, excerpt};
use crate::model::{
    Cardinality, Dataset, DialectExpression, Expression, ExpressionText, Extension, Field,
    FieldMetadata, Key, Metric, MetricMetadata, Relationship, SemanticModel, Source, TableSource,
};
use crate::reader::scalar::Agreement;
use crate::reader::tree::{Node, NodeKind};
use crate::span::Spanned;
use crate::validate::outline::{
    Named, Names, Outline, OutlineDataset, OutlineKey, OutlineRelationship,
};
use shape::{At, Decoder, Fields, QUOTE, Shape};

const EXTENSIONS: (&str, &str) = ("custom_extensions", "nonportable_extensions");

const MODEL: Shape = Shape {
    what: "a semantic model",
    required: &["version", "name", "datasets"],
    optional: &[
        "description",
        "ai_context",
        "relationships",
        "metrics",
        "nonportable_extensions",
    ],
    renamed: &[EXTENSIONS],
};

const DATASET: Shape = Shape {
    what: "a dataset",
    required: &["name", "source"],
    optional: &[
        "primary_key",
        "unique_keys",
        "description",
        "ai_context",
        "fields",
        "metrics",
        "nonportable_extensions",
    ],
    renamed: &[EXTENSIONS],
};

const TABLE: Shape = Shape {
    what: "a table source",
    required: &["kind", "identifier"],
    optional: &[],
    renamed: &[],
};

const FIELD: Shape = Shape {
    what: "a field",
    required: &["name", "expression"],
    optional: &[
        "dimension",
        "label",
        "display_name",
        "description",
        "datatype",
        "ai_context",
        "extended_metadata",
        "nonportable_extensions",
    ],
    renamed: &[EXTENSIONS],
};

const METRIC: Shape = Shape {
    what: "a metric",
    required: &["name", "expression"],
    optional: &[
        "display_name",
        "description",
        "datatype",
        "ai_context",
        "extended_metadata",
        "nonportable_extensions",
    ],
    renamed: &[EXTENSIONS],
};

const RELATIONSHIP: Shape = Shape {
    what: "a relationship",
    required: &["name", "from", "to", "from_columns", "to_columns"],
    optional: &["cardinality", "ai_context", "nonportable_extensions"],
    renamed: &[EXTENSIONS],
};

const EXPRESSION: Shape = Shape {
    what: "an expression",
    required: &[],
    optional: &["sql", "nonportable_dialects"],
    renamed: &[("dialects", "nonportable_dialects")],
};

const DIALECT: Shape = Shape {
    what: "a dialect entry",
    required: &["dialect", "expression"],
    optional: &[],
    renamed: &[],
};

const DIMENSION: Shape = Shape {
    what: "a dimension",
    required: &[],
    optional: &["is_time"],
    renamed: &[],
};

const FIELD_METADATA: Shape = Shape {
    what: "a field's metadata",
    required: &[],
    optional: &[
        "default_aggregation",
        "default_time_granularity",
        "hidden",
        "group_labels",
    ],
    renamed: &[],
};

const METRIC_METADATA: Shape = Shape {
    what: "a metric's metadata",
    required: &[],
    optional: &["desired_direction", "hidden", "group_labels"],
    renamed: &[],
};

/// Decodes a document whose version is supported. The model is only `None` if a
/// problem was reported, but it can also be present after one. The outline covers
/// whatever could be read.
pub(crate) fn decode(root: &Node, sink: &mut Sink) -> (Option<SemanticModel>, Outline) {
    let mut outline = Outline::default();
    let at = At {
        node: root,
        path: ModelPath::default(),
        optional: false,
    };
    let model = Decoder { sink }.model(&at, &mut outline);
    (model, outline)
}

/// A name to check, unless the document gives several.
fn named(name: Option<&Spanned<String>>, fields: &Fields<'_>, key: &str) -> Option<Named> {
    if fields.is_repeated(key) {
        return None;
    }
    Some(Named {
        name: name?.clone(),
        path: fields.get(key)?.path,
    })
}

// Required parts end a method with `?` only after every other part has been read,
// so that all problems are reported.
impl Decoder<'_> {
    fn model(&mut self, at: &At<'_>, outline: &mut Outline) -> Option<SemanticModel> {
        let fields = self.fields(at, &MODEL)?;
        let name = self.get(&fields, "name", Self::some_string);
        let description = self.get(&fields, "description", Self::string);
        let ai_context = self.get(&fields, "ai_context", Self::ai_context);

        let mut datasets = Vec::new();
        let found = fields.get("datasets");
        let items = found.and_then(|at| self.some_items(&at));
        outline.datasets.complete = items.is_some() && !fields.is_repeated("datasets");
        for at in items.unwrap_or_default() {
            let (dataset, declared) = self.dataset(&at);
            datasets.extend(dataset);
            let has_name = declared.as_ref().is_some_and(|d| d.named.is_some());
            outline.datasets.complete &= has_name;
            outline.datasets.items.extend(declared);
        }

        let mut relationships = Vec::new();
        for at in self.list(&fields, "relationships") {
            let (relationship, declared) = self.relationship(&at);
            relationships.extend(relationship);
            outline.relationships.extend(declared);
        }
        if fields.is_repeated("datasets") {
            // It is unclear which datasets these mean.
            for relationship in &mut outline.relationships {
                (relationship.from, relationship.to) = (None, None);
            }
        }
        let metrics = self.metrics(&fields, &mut outline.metrics);
        let nonportable_extensions = self.extensions(&fields);
        Some(SemanticModel {
            name: name?,
            description,
            ai_context,
            datasets,
            relationships,
            metrics,
            nonportable_extensions,
        })
    }

    fn dataset(&mut self, at: &At<'_>) -> (Option<Dataset>, Option<OutlineDataset>) {
        let Some(fields) = self.fields(at, &DATASET) else {
            return (None, None);
        };
        let name = self.get(&fields, "name", Self::some_string);
        let source = self.get(&fields, "source", Self::source);
        let mut outline = OutlineDataset {
            named: named(name.as_ref(), &fields, "name"),
            fields: Names::default(),
            metrics: Vec::new(),
            metrics_first: fields.is_before("metrics", "fields"),
            primary_key: None,
            unique_keys: Vec::new(),
            keys_complete: fields.is_complete("primary_key") && fields.is_complete("unique_keys"),
        };

        let primary_key = self.get(&fields, "primary_key", |decoder, at| {
            let (key, declared) = decoder.key(at, true)?;
            outline.primary_key = Some(declared);
            Some(key)
        });
        outline.keys_complete &= primary_key.is_some() || fields.get("primary_key").is_none();
        let mut unique_keys = Vec::new();
        if let Some(at) = fields.get("unique_keys") {
            let items = self.some_items(&at);
            outline.keys_complete &= items.is_some();
            for at in items.unwrap_or_default() {
                let key = self.key(&at, true);
                outline.keys_complete &= key.is_some();
                let (key, declared) = key.unzip();
                unique_keys.extend(key);
                outline.unique_keys.extend(declared);
            }
        }

        let description = self.get(&fields, "description", Self::string);
        let ai_context = self.get(&fields, "ai_context", Self::ai_context);
        let mut members = Vec::new();
        outline.fields.complete = fields.is_complete("fields");
        if let Some(at) = fields.get("fields") {
            let items = self.items(&at);
            outline.fields.complete &= items.is_some();
            for at in items.unwrap_or_default() {
                let (field, declared) = self.field(&at);
                members.extend(field);
                outline.fields.complete &= declared.is_some();
                outline.fields.items.extend(declared);
            }
        }
        let metrics = self.metrics(&fields, &mut outline.metrics);
        let nonportable_extensions = self.extensions(&fields);

        let dataset = name.zip(source).map(|(name, source)| Dataset {
            name,
            source,
            primary_key,
            unique_keys,
            description,
            ai_context,
            fields: members,
            metrics,
            nonportable_extensions,
            span: at.node.span,
        });
        (dataset, Some(outline))
    }

    fn source(&mut self, at: &At<'_>) -> Option<Source> {
        if self.is_ambiguous(at, QUOTE) {
            return None;
        }
        let NodeKind::Map { entries, .. } = &at.node.kind else {
            if let NodeKind::Str(_) = at.node.kind {
                return self.expression_text(at).map(Source::Text);
            }
            self.wrong_type(at, "a string or a mapping");
            return None;
        };
        let kind = entries.iter().find(|entry| &*entry.key.value == "kind");
        if let Some(kind) = kind
            && let NodeKind::Str(text) = &kind.value.kind
            && text.agreement == Agreement::Same
            && &*text.value != "table"
        {
            let at = At {
                node: &kind.value,
                path: at.path.key(kind.key.value.clone()),
                optional: false,
            };
            let message = format!(
                "`{}` sources are not supported, only `table`",
                excerpt(&text.value)
            );
            self.error(&at, Code::UnsupportedSourceKind, message);
            return None;
        }
        let fields = self.fields(at, &TABLE)?;
        let kind = self.get(&fields, "kind", Self::string);
        let identifier = fields.get("identifier");
        let parts = identifier.and_then(|at| self.some_items(&at));
        let identifier =
            parts.map(|parts| parts.iter().filter_map(|at| self.some_string(at)).collect());
        kind?;
        Some(Source::Table(TableSource {
            identifier: identifier?,
            span: at.node.span,
        }))
    }

    /// A list of field names. Repeats that differ in spelling are found later,
    /// but exact ones break the schema.
    fn key(&mut self, at: &At<'_>, unique: bool) -> Option<(Key, OutlineKey)> {
        let mut seen = HashMap::new();
        let mut names = Vec::new();
        for at in self.some_items(at)? {
            let name = self.string(&at);
            if let Some(name) = name.as_ref().filter(|_| unique) {
                if let Some(first) = seen.get(&name.value) {
                    self.sink.push(repeated_field(name, &at.path, *first));
                } else {
                    seen.insert(name.value.clone(), name.span);
                }
            }
            names.push(name.map(|name| Named {
                name,
                path: at.path,
            }));
        }
        let key = Key {
            fields: names.iter().flatten().map(|n| n.name.clone()).collect(),
            span: at.node.span,
        };
        let outline = OutlineKey {
            fields: names,
            span: at.node.span,
            path: at.path.clone(),
        };
        Some((key, outline))
    }

    fn field(&mut self, at: &At<'_>) -> (Option<Field>, Option<Named>) {
        let Some(fields) = self.fields(at, &FIELD) else {
            return (None, None);
        };
        let name = self.get(&fields, "name", Self::some_string);
        let declared = named(name.as_ref(), &fields, "name");
        let expression = self.get(&fields, "expression", Self::expression);
        let dimension_is_time = self.get(&fields, "dimension", |decoder, at| {
            let fields = decoder.fields(at, &DIMENSION)?;
            decoder.get(&fields, "is_time", Self::bool)
        });
        let label = self.get(&fields, "label", Self::string);
        let display_name = self.get(&fields, "display_name", Self::string);
        let description = self.get(&fields, "description", Self::string);
        let datatype = self.get(&fields, "datatype", Self::member);
        let ai_context = self.get(&fields, "ai_context", Self::ai_context);
        let extended_metadata = self.get(&fields, "extended_metadata", |decoder, at| {
            let fields = decoder.fields(at, &FIELD_METADATA)?;
            Some(FieldMetadata {
                hidden: decoder.get(&fields, "hidden", Self::bool),
                group_labels: decoder.group_labels(&fields),
                default_aggregation: decoder.get(&fields, "default_aggregation", Self::member),
                default_time_granularity: decoder.get(
                    &fields,
                    "default_time_granularity",
                    Self::member,
                ),
            })
        });
        let nonportable_extensions = self.extensions(&fields);
        let field = name.zip(expression).map(|(name, expression)| Field {
            name,
            expression,
            dimension_is_time,
            label,
            display_name,
            description,
            datatype,
            ai_context,
            extended_metadata: extended_metadata.unwrap_or_default(),
            nonportable_extensions,
            span: at.node.span,
        });
        (field, declared)
    }

    fn metrics(&mut self, parent: &Fields<'_>, outline: &mut Vec<Named>) -> Vec<Metric> {
        let mut metrics = Vec::new();
        for at in self.list(parent, "metrics") {
            metrics.extend(self.metric(&at, outline));
        }
        metrics
    }

    fn metric(&mut self, at: &At<'_>, outline: &mut Vec<Named>) -> Option<Metric> {
        let fields = self.fields(at, &METRIC)?;
        let name = self.get(&fields, "name", Self::some_string);
        outline.extend(named(name.as_ref(), &fields, "name"));
        let expression = self.get(&fields, "expression", Self::expression);
        let display_name = self.get(&fields, "display_name", Self::string);
        let description = self.get(&fields, "description", Self::string);
        let datatype = self.get(&fields, "datatype", Self::member);
        let ai_context = self.get(&fields, "ai_context", Self::ai_context);
        let extended_metadata = self.get(&fields, "extended_metadata", |decoder, at| {
            let fields = decoder.fields(at, &METRIC_METADATA)?;
            Some(MetricMetadata {
                hidden: decoder.get(&fields, "hidden", Self::bool),
                group_labels: decoder.group_labels(&fields),
                desired_direction: decoder.get(&fields, "desired_direction", Self::member),
            })
        });
        let nonportable_extensions = self.extensions(&fields);
        Some(Metric {
            name: name?,
            expression: expression?,
            display_name,
            description,
            datatype,
            ai_context,
            extended_metadata: extended_metadata.unwrap_or_default(),
            nonportable_extensions,
            span: at.node.span,
        })
    }

    fn relationship(&mut self, at: &At<'_>) -> (Option<Relationship>, Option<OutlineRelationship>) {
        let Some(fields) = self.fields(at, &RELATIONSHIP) else {
            return (None, None);
        };
        let name = self.get(&fields, "name", Self::some_string);
        let from = self.get(&fields, "from", Self::some_string);
        let to = self.get(&fields, "to", Self::some_string);
        let columns = |decoder: &mut Self, at: &At<'_>| decoder.key(at, false);
        let (from_key, from_columns) = self.get(&fields, "from_columns", columns).unzip();
        let (to_key, to_columns) = self.get(&fields, "to_columns", columns).unzip();
        let written = fields.get("cardinality").is_some() || !fields.is_complete("cardinality");
        let cardinality = self.get(&fields, "cardinality", Self::member);
        let ai_context = self.get(&fields, "ai_context", Self::ai_context);
        let nonportable_extensions = self.extensions(&fields);
        let outline = OutlineRelationship {
            name: named(name.as_ref(), &fields, "name"),
            from: named(from.as_ref(), &fields, "from"),
            to: named(to.as_ref(), &fields, "to"),
            from_columns: from_columns.filter(|_| !fields.is_repeated("from_columns")),
            to_columns: to_columns.filter(|_| !fields.is_repeated("to_columns")),
            cardinality: cardinality
                .filter(|_| !fields.is_repeated("cardinality"))
                .or((!written).then_some(Cardinality::ManyToOne)),
        };
        let build = || {
            Some(Relationship {
                name: name?,
                from: from?,
                to: to?,
                from_columns: from_key?.fields,
                to_columns: to_key?.fields,
                declared_cardinality: cardinality,
                ai_context,
                nonportable_extensions,
                span: at.node.span,
            })
        };
        (build(), Some(outline))
    }

    fn expression(&mut self, at: &At<'_>) -> Option<Expression> {
        let fields = self.fields(at, &EXPRESSION)?;
        let has = |key| fields.get(key).is_some() || !fields.is_complete(key);
        if !has("sql") && !has("nonportable_dialects") {
            let message = "an expression needs `sql` or `nonportable_dialects`";
            self.error(at, Code::EmptyExpression, message);
            return None;
        }
        let sql = self.get(&fields, "sql", Self::expression_text);
        let dialects = fields.get("nonportable_dialects");
        let mut nonportable_dialects = Vec::new();
        for at in dialects
            .and_then(|at| self.some_items(&at))
            .unwrap_or_default()
        {
            nonportable_dialects.extend(self.dialect(&at));
        }
        Some(Expression {
            sql,
            nonportable_dialects,
        })
    }

    fn dialect(&mut self, at: &At<'_>) -> Option<DialectExpression> {
        let fields = self.fields(at, &DIALECT)?;
        let dialect = self.get(&fields, "dialect", Self::some_string);
        let expression = self.get(&fields, "expression", Self::expression_text);
        Some(DialectExpression {
            dialect: dialect?,
            expression: expression?,
        })
    }

    fn expression_text(&mut self, at: &At<'_>) -> Option<ExpressionText> {
        let text = self.some_text(at)?;
        Some(ExpressionText::new(text, at.node.span))
    }

    fn extensions(&mut self, parent: &Fields<'_>) -> Vec<Extension> {
        let items = self.list(parent, "nonportable_extensions");
        items.iter().filter_map(|at| self.extension(at)).collect()
    }

    /// Reads the value of a key, if the key is there.
    fn get<'n, T>(
        &mut self,
        fields: &Fields<'n>,
        key: &str,
        read: impl FnOnce(&mut Self, &At<'n>) -> Option<T>,
    ) -> Option<T> {
        read(self, &fields.get(key)?)
    }

    /// The items of an optional list.
    fn list<'n>(&mut self, fields: &Fields<'n>, key: &str) -> Vec<At<'n>> {
        self.get(fields, key, Self::items).unwrap_or_default()
    }

    fn strings(&mut self, at: &At<'_>) -> Vec<Spanned<String>> {
        let items = self.items(at).unwrap_or_default();
        items.iter().filter_map(|at| self.string(at)).collect()
    }

    fn group_labels(&mut self, fields: &Fields<'_>) -> Vec<Spanned<String>> {
        let at = fields.get("group_labels");
        at.map(|at| self.strings(&at)).unwrap_or_default()
    }
}

/// The error for a key that names a field twice.
pub(crate) fn repeated_field(
    name: &Spanned<String>,
    path: &ModelPath,
    first: crate::span::Span,
) -> Diagnostic {
    let message = format!(
        "this key already names the field `{}`",
        excerpt(&name.value)
    );
    Diagnostic::error(Code::KeyRepeatsField, name.span, message)
        .at(path)
        .related(first, "first named here")
}
