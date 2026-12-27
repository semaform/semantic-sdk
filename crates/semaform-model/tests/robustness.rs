//! Properties that hold for any input.

use std::fmt::Debug;
use std::fs;
use std::path::Path;

use proptest::prelude::*;
use proptest::sample::{Index, select};
use semaform_model::{
    AiContext, Expression, ExpressionText, Extension, Format, Loaded, Metric, Object, Report,
    SemanticModel, Source, Span, Spanned, Value, ValueKind, load_str,
};
use serde_json::{Map, json};

// Any input.

fn examples() -> Vec<String> {
    let folder =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ossie-f04ba81/examples");
    let mut paths: Vec<_> = fs::read_dir(folder)
        .expect("the examples")
        .map(|entry| entry.expect("an entry").path())
        .filter(|path| path.extension().is_some_and(|e| e == "yaml" || e == "json"))
        .collect();
    paths.sort();
    let texts = paths.iter().map(fs::read_to_string);
    texts.collect::<Result<_, _>>().expect("readable examples")
}

/// Pieces that mean something to one of the readers.
const PIECES: [&str; 40] = [
    "\n",
    "\r\n",
    "  ",
    "\t",
    ":",
    ": ",
    "- ",
    "? ",
    ",",
    "[",
    "]",
    "{",
    "}",
    "&a ",
    "*a",
    "<<: ",
    "!!int ",
    "!x ",
    "|\n",
    ">-\n",
    "'",
    "\"",
    "\\",
    "\\u00e9",
    "\\ud83d",
    "#",
    " #",
    "---\n",
    "...\n",
    "%YAML 1.1\n",
    "010",
    "yes",
    "null",
    "~",
    "1e999",
    "2024-01-01",
    "é",
    "😀",
    "\u{feff}",
    "\0",
];

#[derive(Clone, Debug)]
struct Edit {
    at: Index,
    remove: usize,
    insert: String,
}

fn edit() -> impl Strategy<Value = Edit> {
    let piece = prop_oneof![
        4 => select(&PIECES[..]).prop_map(str::to_owned),
        1 => ".{0,3}",
    ];
    (any::<Index>(), 0..12_usize, piece).prop_map(|(at, remove, insert)| Edit {
        at,
        remove,
        insert,
    })
}

fn apply(text: &str, edits: &[Edit]) -> String {
    let mut chars: Vec<char> = text.chars().collect();
    for edit in edits {
        let start = edit.at.index(chars.len() + 1);
        let end = (start + edit.remove).min(chars.len());
        chars.splice(start..end, edit.insert.chars());
    }
    chars.into_iter().collect()
}

/// A document with the line and column of every character boundary.
struct Document {
    positions: Vec<Option<(u32, u32)>>,
}

impl Document {
    fn new(text: &str) -> Self {
        let mut positions = vec![None; text.len() + 1];
        let (mut line, mut column) = (1, 1);
        let mut chars = text.char_indices().peekable();
        while let Some((offset, c)) = chars.next() {
            positions[offset] = Some((line, column));
            let next = chars.peek().map(|(_, next)| *next);
            if c == '\n' || (c == '\r' && next != Some('\n')) {
                (line, column) = (line + 1, 1);
            } else if offset > 0 || c != '\u{feff}' {
                column += 1;
            }
        }
        positions[text.len()] = Some((line, column));
        Self { positions }
    }
}

fn check_span(document: &Document, span: Span) {
    assert!(span.start.offset <= span.end.offset, "{span:?}");
    for position in [span.start, span.end] {
        let expected = document.positions.get(position.offset).copied().flatten();
        let expected = expected.unwrap_or_else(|| panic!("{span:?} is not in the text"));
        assert_eq!((position.line, position.column), expected);
    }
}

fn check_report(text: &Document, report: &Report) {
    for diagnostic in &report.diagnostics {
        check_span(text, diagnostic.span.expect("a span"));
        for related in &diagnostic.related {
            check_span(text, related.span);
        }
    }
}

fn check(text: &str) {
    let document = &Document::new(text);
    for format in [Format::Yaml, Format::Json] {
        let load = || load_str("test", text, format);
        match (load(), load()) {
            (Ok(first), Ok(second)) => {
                assert_eq!(first.report, second.report);
                check_report(document, &first.report);
                check_model(document, &first.model);
            }
            (Err(first), Err(second)) => {
                assert_eq!(first.report, second.report);
                assert!(!first.report.diagnostics.is_empty());
                check_report(document, &first.report);
                assert!(!first.to_string().is_empty());
            }
            _ => panic!("loading twice gave different results"),
        }
    }
}

fn check_model(text: &Document, model: &SemanticModel) {
    check_span(text, model.name().span);
    for dataset in model.datasets() {
        check_span(text, dataset.span());
        if let Source::Text(source) = dataset.source() {
            check_expression_text(text, source);
        }
        for field in dataset.fields() {
            check_span(text, field.span());
            check_expression(text, field.expression());
        }
    }
    for metric in model.metrics() {
        check_expression(text, metric.expression());
    }
}

fn check_expression(text: &Document, expression: &Expression) {
    let dialects = expression.nonportable_dialects().iter();
    let dialects = dialects.map(|dialect| dialect.expression());
    for expression in expression.sql().into_iter().chain(dialects) {
        check_expression_text(text, expression);
    }
}

fn check_expression_text(text: &Document, expression: &ExpressionText) {
    check_span(text, expression.span());
    let decoded = expression.as_str();
    for (start, c) in decoded.char_indices() {
        let span = expression.source_span(start..start + c.len_utf8());
        check_span(text, span.expect("a character of the text"));
    }
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::with_cases(1_000) })]

    #[test]
    fn any_text_can_be_read(text in any::<String>()) {
        check(&text);
    }

    #[test]
    fn any_mix_of_syntax_can_be_read(pieces in prop::collection::vec(select(&PIECES[..]), 0..40)) {
        check(&pieces.concat());
    }

    #[test]
    fn edited_examples_can_be_read(
        example in select(examples()),
        edits in prop::collection::vec(edit(), 1..4),
    ) {
        check(&apply(&example, &edits));
    }

    #[test]
    fn equivalent_yaml_and_json(document in document()) {
        let json = document.to_string();
        let yaml = to_yaml(&document);
        let from_json = load_str("a.json", &json, Format::Json);
        let from_yaml = load_str("a.yaml", &yaml, Format::Yaml);
        let from_json = from_json.unwrap_or_else(|e| panic!("{e}\n{json}"));
        let from_yaml = from_yaml.unwrap_or_else(|e| panic!("{e}\n{yaml}"));
        assert_semantically_equivalent(&from_json, &from_yaml);
    }
}

#[test]
fn the_deepest_documents_fit_a_small_stack() {
    let run = || {
        for (open, close) in [("[", "]"), ("{\"a\": ", "}")] {
            for levels in 120..135 {
                let value = format!("{}1{}", open.repeat(levels), close.repeat(levels));
                check(&format!(
                    "{{\"version\": \"0.3.0.dev0\", \"name\": \"a\", \
                     \"datasets\": [{{\"name\": \"a\", \"source\": \"b\"}}], \
                     \"ai_context\": {{\"a\": {value}}}}}"
                ));
            }
        }
    };
    let thread = std::thread::Builder::new().stack_size(1 << 20).spawn(run);
    thread.expect("a thread").join().expect("no panic");
}

// Equal meaning in both formats.

/// Compares everything except positions, scalar styles, source maps, the order of
/// object keys and the spelling of numbers.
fn assert_semantically_equivalent(a: &Loaded, b: &Loaded) {
    let (a, b) = (&a.model, &b.model);
    same_text(a.name(), b.name());
    same_optional_text(a.description(), b.description());
    same_context(a.ai_context(), b.ai_context());
    pairs(a.datasets(), b.datasets(), |a, b| {
        same_text(a.name(), b.name());
        match (a.source(), b.source()) {
            (Source::Text(a), Source::Text(b)) => assert_eq!(a.as_str(), b.as_str()),
            (Source::Table(a), Source::Table(b)) => same_texts(a.identifier(), b.identifier()),
            (a, b) => panic!("{a:?} and {b:?}"),
        }
        assert_eq!(a.primary_key().is_some(), b.primary_key().is_some());
        if let (Some(a), Some(b)) = (a.primary_key(), b.primary_key()) {
            same_texts(a.fields(), b.fields());
        }
        pairs(a.unique_keys(), b.unique_keys(), |a, b| {
            same_texts(a.fields(), b.fields());
        });
        same_optional_text(a.description(), b.description());
        same_context(a.ai_context(), b.ai_context());
        pairs(a.fields(), b.fields(), |a, b| {
            same_text(a.name(), b.name());
            same_expression(a.expression(), b.expression());
            assert_eq!(a.dimension_is_time(), b.dimension_is_time());
            assert_eq!(a.is_time(), b.is_time());
            same_optional_text(a.label(), b.label());
            same_optional_text(a.display_name(), b.display_name());
            same_optional_text(a.description(), b.description());
            assert_eq!(a.datatype(), b.datatype());
            same_context(a.ai_context(), b.ai_context());
            let (left, right) = (a.extended_metadata(), b.extended_metadata());
            assert_eq!(left.hidden(), right.hidden());
            same_texts(left.group_labels(), right.group_labels());
            assert_eq!(left.default_aggregation(), right.default_aggregation());
            assert_eq!(
                left.default_time_granularity(),
                right.default_time_granularity()
            );
            same_extensions(a.nonportable_extensions(), b.nonportable_extensions());
        });
        same_metrics(a.metrics(), b.metrics());
        same_extensions(a.nonportable_extensions(), b.nonportable_extensions());
    });
    pairs(a.relationships(), b.relationships(), |a, b| {
        same_text(a.name(), b.name());
        same_text(a.from(), b.from());
        same_text(a.to(), b.to());
        same_texts(a.from_columns(), b.from_columns());
        same_texts(a.to_columns(), b.to_columns());
        assert_eq!(a.declared_cardinality(), b.declared_cardinality());
        assert_eq!(a.cardinality(), b.cardinality());
        same_context(a.ai_context(), b.ai_context());
        same_extensions(a.nonportable_extensions(), b.nonportable_extensions());
    });
    same_metrics(a.metrics(), b.metrics());
    same_extensions(a.nonportable_extensions(), b.nonportable_extensions());
}

fn pairs<T: Debug>(a: &[T], b: &[T], compare: impl Fn(&T, &T)) {
    assert_eq!(a.len(), b.len(), "{a:?} and {b:?}");
    a.iter().zip(b).for_each(|(a, b)| compare(a, b));
}

fn same_text(a: &Spanned<String>, b: &Spanned<String>) {
    assert_eq!(a.value, b.value);
}

fn same_optional_text(a: Option<&Spanned<String>>, b: Option<&Spanned<String>>) {
    assert_eq!(a.map(|a| &a.value), b.map(|b| &b.value));
}

fn same_texts(a: &[Spanned<String>], b: &[Spanned<String>]) {
    pairs(a, b, same_text);
}

fn same_expression(a: &Expression, b: &Expression) {
    let text = |text: &ExpressionText| text.as_str().to_owned();
    assert_eq!(a.sql().map(text), b.sql().map(text));
    pairs(
        a.nonportable_dialects(),
        b.nonportable_dialects(),
        |a, b| {
            same_text(a.dialect(), b.dialect());
            assert_eq!(a.expression().as_str(), b.expression().as_str());
        },
    );
}

fn same_metrics(a: &[Metric], b: &[Metric]) {
    pairs(a, b, |a, b| {
        same_text(a.name(), b.name());
        same_expression(a.expression(), b.expression());
        same_optional_text(a.display_name(), b.display_name());
        same_optional_text(a.description(), b.description());
        assert_eq!(a.datatype(), b.datatype());
        same_context(a.ai_context(), b.ai_context());
        let (left, right) = (a.extended_metadata(), b.extended_metadata());
        assert_eq!(left.hidden(), right.hidden());
        same_texts(left.group_labels(), right.group_labels());
        assert_eq!(left.desired_direction(), right.desired_direction());
        same_extensions(a.nonportable_extensions(), b.nonportable_extensions());
    });
}

fn same_context(a: Option<&AiContext>, b: Option<&AiContext>) {
    match (a, b) {
        (None, None) => {}
        (Some(AiContext::Text(a)), Some(AiContext::Text(b))) => same_text(a, b),
        (Some(AiContext::Structured(a)), Some(AiContext::Structured(b))) => {
            same_optional_text(a.instructions(), b.instructions());
            same_texts(a.synonyms(), b.synonyms());
            same_texts(a.examples(), b.examples());
            same_object(a.extra(), b.extra());
        }
        (a, b) => panic!("{a:?} and {b:?}"),
    }
}

fn same_extensions(a: &[Extension], b: &[Extension]) {
    pairs(a, b, |a, b| {
        same_text(a.vendor_name(), b.vendor_name());
        same_object(a.data(), b.data());
        assert_eq!(a.contains_ambiguity(), b.contains_ambiguity());
    });
}

fn same_object(a: &Object, b: &Object) {
    assert_eq!(a.iter().count(), b.iter().count());
    for (key, value) in a.iter() {
        let other = b.get(&key.value);
        same_value(value, other.unwrap_or_else(|| panic!("no {}", key.value)));
    }
}

fn same_value(a: &Value, b: &Value) {
    assert_eq!(a.ambiguous(), b.ambiguous());
    match (a.kind(), b.kind()) {
        (ValueKind::Null, ValueKind::Null) => {}
        (ValueKind::Bool(a), ValueKind::Bool(b)) => assert_eq!(a, b),
        (ValueKind::Number(a), ValueKind::Number(b)) => {
            assert_eq!(a.is_integer(), b.is_integer());
            assert_eq!(a.as_i64(), b.as_i64());
            assert_eq!(a.to_f64_lossy(), b.to_f64_lossy());
        }
        (ValueKind::String(a), ValueKind::String(b)) => assert_eq!(a, b),
        (ValueKind::Array(a), ValueKind::Array(b)) => pairs(a, b, same_value),
        (ValueKind::Object(a), ValueKind::Object(b)) => same_object(a, b),
        (a, b) => panic!("{a:?} and {b:?}"),
    }
}

/// Block-style YAML with every string in double quotes.
fn to_yaml(document: &serde_json::Value) -> String {
    let mut out = String::new();
    write_yaml(document, 0, &mut out);
    out
}

fn write_yaml(value: &serde_json::Value, indent: usize, out: &mut String) {
    let pad = "  ".repeat(indent);
    match value {
        serde_json::Value::Object(members) if !members.is_empty() => {
            for (key, member) in members {
                out.push_str(&format!("\n{pad}{}: ", json!(key)));
                write_yaml(member, indent + 1, out);
            }
        }
        serde_json::Value::Array(items) if !items.is_empty() => {
            for item in items {
                out.push_str(&format!("\n{pad}- "));
                write_yaml(item, indent + 1, out);
            }
        }
        scalar => out.push_str(&scalar.to_string()),
    }
}

// The strategies are boxed because their types would otherwise fill the stack.

/// Text that JSON and double-quoted YAML write the same way.
fn text() -> impl Strategy<Value = String> {
    prop_oneof!["[ -~]{1,12}", "[a-zéß😀\n\t\"\\\\ ]{1,12}"]
}

/// Numbers that both YAML versions read alike.
fn number() -> impl Strategy<Value = serde_json::Value> {
    prop_oneof![
        any::<i64>().prop_map(|n| json!(n)),
        (-1.0e6..1.0e6).prop_map(|n: f64| json!((n * 1000.0).round() / 1000.0)),
    ]
}

fn free_form() -> BoxedStrategy<serde_json::Value> {
    let leaf = prop_oneof![
        Just(json!(null)),
        any::<bool>().prop_map(|b| json!(b)),
        number(),
        text().prop_map(|t| json!(t)),
    ];
    leaf.prop_recursive(3, 16, 4, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..4).prop_map(|items| json!(items)),
            prop::collection::btree_map(text(), inner, 0..4).prop_map(|members| json!(members)),
        ]
    })
    .boxed()
}

fn object() -> impl Strategy<Value = serde_json::Value> {
    prop::collection::btree_map(text(), free_form(), 0..4).prop_map(|members| json!(members))
}

fn context() -> BoxedStrategy<serde_json::Value> {
    let structured = (
        prop::option::of(text()),
        prop::collection::vec(text(), 0..3),
        prop::collection::vec(text(), 0..3),
        free_form(),
    );
    prop_oneof![
        text().prop_map(|t| json!(t)),
        structured.prop_map(|(instructions, synonyms, examples, extra)| {
            let mut context = json!({"synonyms": synonyms, "examples": examples, "extra": extra});
            if let Some(instructions) = instructions {
                context["instructions"] = json!(instructions);
            }
            context
        }),
    ]
    .boxed()
}

fn expression() -> BoxedStrategy<serde_json::Value> {
    prop_oneof![
        text().prop_map(|sql| json!({ "sql": sql })),
        (text(), text()).prop_map(|(sql, other)| json!({
            "sql": sql,
            "nonportable_dialects": [{"dialect": "X", "expression": other}],
        })),
        text().prop_map(
            |other| json!({"nonportable_dialects": [{"dialect": "X", "expression": other}]})
        ),
    ]
    .boxed()
}

/// Adds some of the optional properties.
fn with(
    base: serde_json::Value,
    optional: Vec<(&'static str, bool, serde_json::Value)>,
) -> serde_json::Value {
    let serde_json::Value::Object(mut members) = base else {
        panic!("not an object");
    };
    let chosen = optional.into_iter().filter(|(_, present, _)| *present);
    members.extend(chosen.map(|(key, _, value)| (key.to_owned(), value)));
    serde_json::Value::Object(members)
}

type Common = (String, serde_json::Value, serde_json::Value, [bool; 8]);

/// A text, an AI context, extension data, and which optional properties to write.
fn common() -> BoxedStrategy<Common> {
    (text(), context(), object(), any::<[bool; 8]>()).boxed()
}

fn field(name: &'static str) -> BoxedStrategy<serde_json::Value> {
    let types = select(vec!["Integer", "Date", "DateTimeTz", "Opaque"]);
    let metadata = json!({
        "hidden": true,
        "group_labels": ["a", "b"],
        "default_aggregation": "sum",
        "default_time_granularity": "month",
    });
    (expression(), types, common())
        .prop_map(move |(expression, datatype, common)| {
            let (text, context, data, on) = common;
            with(
                json!({"name": name, "expression": expression}),
                vec![
                    ("dimension", on[0], json!({"is_time": on[1]})),
                    ("label", on[2], json!(text)),
                    ("display_name", on[3], json!(text)),
                    ("description", on[4], json!(text)),
                    ("datatype", on[5], json!(datatype)),
                    ("ai_context", on[6], context),
                    ("extended_metadata", on[7], metadata.clone()),
                    (
                        "nonportable_extensions",
                        on[1],
                        json!([{"vendor_name": "v", "data": data}]),
                    ),
                ],
            )
        })
        .boxed()
}

fn metric(name: &'static str) -> BoxedStrategy<serde_json::Value> {
    let metadata = json!({"group_labels": ["a"], "desired_direction": "lower_is_better"});
    (expression(), common())
        .prop_map(move |(expression, (text, context, data, on))| {
            with(
                json!({"name": name, "expression": expression}),
                vec![
                    ("display_name", on[0], json!(text)),
                    ("description", on[1], json!(text)),
                    ("datatype", on[2], json!("Decimal")),
                    ("ai_context", on[3], context),
                    ("extended_metadata", on[4], metadata.clone()),
                    (
                        "nonportable_extensions",
                        on[5],
                        json!([{"vendor_name": "v", "data": data}]),
                    ),
                ],
            )
        })
        .boxed()
}

fn dataset(name: &'static str) -> BoxedStrategy<serde_json::Value> {
    let source = prop_oneof![
        text().prop_map(|t| json!(t)),
        prop::collection::vec(text(), 1..4)
            .prop_map(|parts| json!({"kind": "table", "identifier": parts})),
    ];
    let members = (field("id"), field("day"), metric("count"));
    (source, members, common())
        .prop_map(move |(source, (id, day, count), common)| {
            let (text, context, data, on) = common;
            with(
                json!({"name": name, "source": source, "fields": [id, day]}),
                vec![
                    ("primary_key", on[0], json!(["id"])),
                    ("unique_keys", on[1], json!([["id", "day"], ["day"]])),
                    ("description", on[2], json!(text)),
                    ("ai_context", on[3], context),
                    ("metrics", on[4], json!([count])),
                    (
                        "nonportable_extensions",
                        on[5],
                        json!([{"vendor_name": "v", "data": data}]),
                    ),
                ],
            )
        })
        .boxed()
}

fn relationship() -> BoxedStrategy<serde_json::Value> {
    let cardinality = select(vec!["ManyToOne", "OneToMany", "OneToOne"]);
    (cardinality, common())
        .prop_map(|(cardinality, (_, context, data, on))| {
            with(
                json!({"name": "r", "from": "orders", "to": "people",
                   "from_columns": ["id", "day"], "to_columns": ["day", "id"]}),
                vec![
                    ("cardinality", on[0], json!(cardinality)),
                    ("ai_context", on[1], context),
                    (
                        "nonportable_extensions",
                        on[2],
                        json!([{"vendor_name": "v", "data": data}]),
                    ),
                ],
            )
        })
        .boxed()
}

fn document() -> impl Strategy<Value = serde_json::Value> {
    let parts = (
        dataset("orders"),
        dataset("people"),
        relationship(),
        metric("total"),
    );
    (text(), parts, common()).prop_map(|(name, (orders, people, join, total), common)| {
        let (text, context, data, on) = common;
        let base: Map<_, _> = [
            ("version".to_owned(), json!("0.3.0.dev0")),
            ("name".to_owned(), json!(name)),
            ("datasets".to_owned(), json!([orders, people])),
        ]
        .into_iter()
        .collect();
        with(
            serde_json::Value::Object(base),
            vec![
                ("description", on[0], json!(text)),
                ("ai_context", on[1], context),
                ("relationships", on[2], json!([join])),
                ("metrics", on[3], json!([total])),
                (
                    "nonportable_extensions",
                    on[4],
                    json!([{"vendor_name": "v", "data": data}]),
                ),
            ],
        )
    })
}
