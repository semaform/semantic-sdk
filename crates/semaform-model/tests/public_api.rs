//! Reads one value of every kind through public items only.

use std::num::NonZeroUsize;

use semaform_model::{
    AiContext, Cardinality, Code, DataType, DefaultAggregation, DesiredDirection, Format,
    LoadError, LoadLimits, LoadOptions, Loaded, PathSegment, ScalarStyle, Severity, Source, Span,
    TimeGranularity, ValueKind, load_str, load_str_with,
};

const DOCUMENT: &str = "\
version: 0.3.0.dev0
name: shop
description: A shop
ai_context: Ask about orders
datasets:
  - name: orders
    source: {kind: table, identifier: [db, orders]}
    primary_key: [id]
    unique_keys: [[id, day]]
    description: Orders
    ai_context: {instructions: Be brief, synonyms: [sales], examples: [How many?], tone: 010}
    fields:
      - name: id
        expression:
          nonportable_dialects: [{dialect: X, expression: id}]
        datatype: Integer
      - name: day
        expression: {sql: 'CAST(ts AS DATE)'}
        dimension: {is_time: true}
        label: Day
        display_name: Order day
        description: When
        datatype: Date
        extended_metadata:
          hidden: false
          group_labels: [time]
          default_aggregation: max
          default_time_granularity: month
    metrics:
      - {name: count, expression: {sql: COUNT(*)}}
relationships:
  - name: self
    from: orders
    to: orders
    from_columns: [id]
    to_columns: [id]
    cardinality: OneToOne
metrics:
  - name: total
    expression: {sql: COUNT(orders.id)}
    datatype: Integer
    extended_metadata: {hidden: true, group_labels: [], desired_direction: higher_is_better}
nonportable_extensions:
  - vendor_name: acme
    data: {a: null, b: true, c: 1.5, d: text, e: [1], f: {g: 2}}
";

fn written(span: Span) -> &'static str {
    &DOCUMENT[span.start.offset..span.end.offset]
}

#[test]
fn every_part_of_a_model_can_be_read() {
    let Loaded { model, report, .. } =
        load_str("shop.yaml", DOCUMENT, Format::Yaml).expect("it loads");
    let [warning] = report.diagnostics.as_slice() else {
        panic!("expected one warning");
    };
    assert_eq!(warning.code, Code::AmbiguousScalar);
    assert_eq!(warning.severity, Severity::Warning);
    let path = warning.path.as_ref().expect("a path");
    assert_eq!(path.segments()[1], PathSegment::Index(0));
    assert_eq!(path.to_string(), "datasets[0].ai_context.tone");

    assert_eq!(written(model.name().span), "shop");
    assert_eq!(model.description().unwrap().value, "A shop");
    assert!(matches!(model.ai_context(), Some(AiContext::Text(text)) if text.span.start.line == 4));
    assert_eq!(model.metrics()[0].datatype(), Some(DataType::Integer));
    let metadata = model.metrics()[0].extended_metadata();
    assert_eq!(
        (metadata.hidden(), metadata.desired_direction()),
        (Some(true), Some(DesiredDirection::HigherIsBetter))
    );

    let orders = &model.datasets()[0];
    assert!(written(orders.span()).starts_with("name: orders"));
    let Source::Table(table) = orders.source() else {
        panic!("expected a table");
    };
    assert_eq!(table.identifier()[1].value, "orders");
    assert_eq!(orders.primary_key().unwrap().fields()[0].value, "id");
    assert_eq!(written(orders.unique_keys()[0].span()), "[id, day]");
    let Some(AiContext::Structured(context)) = orders.ai_context() else {
        panic!("expected structured context");
    };
    assert_eq!(context.instructions().unwrap().value, "Be brief");
    assert_eq!(context.synonyms()[0].value, "sales");
    assert_eq!(context.examples()[0].value, "How many?");
    assert!(context.extra().get("tone").unwrap().ambiguous());
    assert!(context.contains_ambiguity());
    assert_eq!(orders.metrics()[0].name().value, "count");

    let id = &orders.fields()[0];
    assert!(id.expression().sql().is_none());
    let dialect = &id.expression().nonportable_dialects()[0];
    assert_eq!(dialect.dialect().value, "X");
    assert_eq!(dialect.expression().as_str(), "id");
    let day = &orders.fields()[1];
    let sql = day.expression().sql().unwrap();
    assert_eq!(sql.style(), ScalarStyle::SingleQuoted);
    assert!(sql.has_exact_source_map());
    assert_eq!(written(sql.source_span(5..7).unwrap()), "ts");
    assert_eq!(written(sql.span()), "'CAST(ts AS DATE)'");
    assert!(day.is_time());
    assert_eq!(day.dimension_is_time(), Some(true));
    assert_eq!(day.label().unwrap().value, "Day");
    assert_eq!(day.display_name().unwrap().value, "Order day");
    let metadata = day.extended_metadata();
    assert_eq!(metadata.group_labels()[0].value, "time");
    assert_eq!(
        metadata.default_aggregation(),
        Some(DefaultAggregation::Max)
    );
    assert_eq!(
        metadata.default_time_granularity(),
        Some(TimeGranularity::Month)
    );

    let join = &model.relationships()[0];
    assert_eq!(
        (&*join.from().value, &*join.to().value),
        ("orders", "orders")
    );
    assert_eq!(join.from_columns()[0].value, join.to_columns()[0].value);
    assert_eq!(join.cardinality(), Cardinality::OneToOne);
    assert_eq!(
        join.declared_cardinality().map(Cardinality::as_str),
        Some("OneToOne")
    );

    let extension = &model.nonportable_extensions()[0];
    assert_eq!(extension.vendor_name().value, "acme");
    let kinds: Vec<_> = extension
        .data()
        .iter()
        .map(|(_, value)| match value.kind() {
            ValueKind::Null => "null".to_owned(),
            ValueKind::Bool(value) => value.to_string(),
            ValueKind::Number(number) => format!("{:?}", number.to_f64_lossy()),
            ValueKind::String(text) => text.clone(),
            ValueKind::Array(items) => format!("{} item", items.len()),
            ValueKind::Object(object) => {
                format!("{:?}", object.get("g").map(|v| written(v.span())))
            }
        })
        .collect();
    assert_eq!(
        kinds,
        ["null", "true", "Some(1.5)", "text", "1 item", "Some(\"2\")"]
    );
}

#[test]
fn errors_can_be_read_and_limited() {
    let limits = LoadLimits::default().with_max_errors(NonZeroUsize::MIN);
    let options = LoadOptions::with_limits(limits);
    let text = "version: 0.3.0.dev0\nname: a\ndatasets: 1\nmetrics: 2\n";
    let result = load_str_with("bad.yaml", text, Format::Yaml, &options);
    let error: Box<dyn std::error::Error + Send + Sync> = result.expect_err("it fails").into();
    assert!(
        error
            .to_string()
            .starts_with("bad.yaml:3:11: error[OSS030]")
    );
    let error = error.downcast::<LoadError>().expect("a load error");
    assert_eq!(error.report.omitted_errors, 1);
    assert_eq!(error.report.diagnostics[0].code.as_str(), "OSS030");
}
