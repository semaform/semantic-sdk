//! How the datasets of a model join.

use std::sync::Arc;

use semaform_expr::*;
use semaform_model::{Format, SemanticModel, Span, load_str};

fn load(text: &str) -> Arc<SemanticModel> {
    let loaded = load_str("m", text, Format::Yaml);
    Arc::new(
        loaded
            .unwrap_or_else(|error| panic!("{error}\n{text}"))
            .model,
    )
}

fn resolved(text: &str) -> ResolvedModel {
    let resolved = resolve(load(text)).unwrap_or_else(|error| panic!("{error}\n{text}"));
    resolved.model
}

/// A document from datasets and relationships, both in YAML's flow style.
fn document(datasets: &[String], relationships: &[String]) -> String {
    let list =
        |items: &[String]| -> String { items.iter().map(|item| format!("  - {item}\n")).collect() };
    let mut text = format!(
        "version: \"0.3.0.dev0\"\nname: m\ndatasets:\n{}",
        list(datasets)
    );
    if !relationships.is_empty() {
        text += &format!("relationships:\n{}", list(relationships));
    }
    text
}

/// A dataset with these fields and more YAML, such as its keys.
fn dataset(name: &str, fields: &[&str], more: &str) -> String {
    let fields: Vec<_> = fields
        .iter()
        .map(|field| format!("{{name: {field}, expression: {{sql: x}}}}"))
        .collect();
    let fields = fields.join(", ");
    format!("{{name: {name}, source: s.t, fields: [{fields}]{more}}}")
}

/// A relationship over these columns, such as `a, b`.
fn relationship(name: &str, from: (&str, &str), to: (&str, &str), more: &str) -> String {
    format!(
        "{{name: {name}, from: {}, to: {}, from_columns: [{}], to_columns: [{}]{more}}}",
        from.0, to.0, from.1, to.1
    )
}

/// The code, the text at fault and the hint of each diagnostic.
fn problems(text: &str) -> Vec<(Code, &str, Option<String>)> {
    let Err(error) = resolve(load(text)) else {
        return Vec::new();
    };
    let slice = |span: Span| &text[span.start.offset..span.end.offset];
    let all = error.report.diagnostics.iter();
    all.map(|it| (it.code, slice(it.span), it.hint.clone()))
        .collect()
}

fn codes(text: &str) -> Vec<Code> {
    problems(text).into_iter().map(|it| it.0).collect()
}

#[test]
fn pairs_keep_their_order() {
    let text = document(
        &[
            dataset("lines", &["product", "variant"], ""),
            dataset("products", &["p", "v"], ""),
        ],
        &[relationship(
            "r",
            ("lines", "variant, product"),
            ("products", "v, p"),
            "",
        )],
    );
    let model = resolved(&text);
    let id = model.relationships().next().expect("a relationship");
    let name = |id| model.field(id).expect("a field").name().value.as_str();
    let pairs = model.field_pairs(id).expect("its pairs");
    let pairs: Vec<_> = pairs
        .iter()
        .map(|it| (name(it.from), name(it.to)))
        .collect();
    assert_eq!(pairs, [("variant", "v"), ("product", "p")]);
    let found = model.relationship(id).expect("a relationship");
    assert_eq!(found.name().value, "r");
}

/// Puts a column into each place that names fields.
fn in_each_place(fields: &[&str], column: &str) -> [String; 4] {
    let with = |a: String, relationships: &[String]| {
        document(&[a, dataset("b", &["other"], "")], relationships)
    };
    let a = dataset("a", fields, "");
    [
        with(
            dataset("a", fields, &format!(", primary_key: [{column}]")),
            &[],
        ),
        with(
            dataset("a", fields, &format!(", unique_keys: [[{column}]]")),
            &[],
        ),
        with(
            a.clone(),
            &[relationship("r", ("a", column), ("b", "other"), "")],
        ),
        with(a, &[relationship("r", ("b", "other"), ("a", column), "")]),
    ]
}

#[test]
fn columns_compare_as_in_sql() {
    let quoted = "'\"id\"'";
    for text in in_each_place(&[quoted, "\u{131}d", "name"], quoted) {
        assert_eq!(codes(&text), []);
    }
    for text in in_each_place(&["name"], "NAME") {
        assert_eq!(codes(&text), []);
    }
    for (fields, column, declared) in [
        (&[quoted][..], "'\"ID\"'", "\"id\""),
        // In SQL, `"ID"` is the second field.
        (&[quoted, "\u{131}d"], "'\"ID\"'", "\"id\""),
        (&["\u{df}"], "\u{1e9e}", "\u{df}"),
    ] {
        for text in in_each_place(fields, column) {
            let hint = Some(format!("write `{declared}`"));
            assert_eq!(
                problems(&text),
                [(Code::ColumnMismatch, column, hint)],
                "{text}"
            );
            let fixed = if declared.starts_with('"') {
                format!("'{declared}'")
            } else {
                declared.to_owned()
            };
            let at = text.rfind(column).expect("the column");
            let mut fixed_text = text.clone();
            fixed_text.replace_range(at..at + column.len(), &fixed);
            assert_eq!(codes(&fixed_text), [], "{fixed_text}");
        }
    }
}

#[test]
fn a_reported_field_is_not_reported_again() {
    for column in ["i", "I", "\u{131}"] {
        for text in in_each_place(&["i", "\u{131}"], column) {
            assert_eq!(codes(&text), [Code::NamesCollide], "{text}");
        }
    }
    let long = "n".repeat(129);
    let (quoted, upper) = (
        format!("'\"{long}\"'"),
        format!("'\"{}\"'", long.to_uppercase()),
    );
    for (field, column) in [(&long, &long), (&quoted, &quoted), (&quoted, &upper)] {
        for text in in_each_place(&[field], column) {
            assert_eq!(codes(&text), [Code::NameTooLong], "{text}");
        }
    }
}

#[test]
fn columns_of_a_dataset_with_a_reported_name_are_checked() {
    let long = "n".repeat(129);
    let with = |column: &str| {
        document(
            &[
                dataset(&long, &["'\"id\"'"], ""),
                dataset("b", &["other"], ""),
            ],
            &[relationship("r", ("b", "other"), (&long, column), "")],
        )
    };
    assert_eq!(codes(&with("'\"id\"'")), [Code::NameTooLong]);
    let both = [Code::NameTooLong, Code::ColumnMismatch];
    assert_eq!(codes(&with("'\"ID\"'")), both);
}

#[test]
fn a_column_problem_says_whose_it_is() {
    let [key, _, joined, _] = in_each_place(&["'\"id\"'"], "'\"ID\"'");
    let subject = |text: &str| {
        let error = resolve(load(text)).expect_err("it is rejected");
        error.report.diagnostics[0].subject.clone()
    };
    assert_eq!(subject(&key), Subject::Dataset("a".to_owned()));
    assert_eq!(subject(&joined), Subject::Relationship("r".to_owned()));
}

#[test]
fn relationship_ids_know_their_model() {
    let [_, _, text, _] = in_each_place(&["id"], "id");
    let (first, second) = (resolved(&text), resolved(&text));
    let id = first.relationships().next().expect("a relationship");
    assert!(first.clone().relationship(id).is_some() && first.field_pairs(id).is_some());
    assert!(second.relationship(id).is_none() && second.field_pairs(id).is_none());
}
