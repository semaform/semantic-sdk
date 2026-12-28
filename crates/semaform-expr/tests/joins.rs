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
fn a_name_that_cannot_be_shown_is_pointed_at() {
    let name = "n".repeat(81);
    let (field, column) = (
        format!("'\"{name}\"'"),
        format!("'\"{}\"'", name.to_uppercase()),
    );
    for text in in_each_place(&[&field], &column) {
        let report = resolve(load(&text)).expect_err("it is rejected").report;
        let problem = &report.diagnostics[0];
        let hint = "write the name of the field exactly as it is declared";
        assert_eq!(problem.hint.as_deref(), Some(hint));
        let span = problem.related[0].span;
        assert_eq!(&text[span.start.offset..span.end.offset], field);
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

/// The steps from a dataset, as `relationship:to:pairs:support`.
fn steps(model: &ResolvedModel, from: &str) -> Vec<String> {
    let id = find(model, from);
    let steps = model.steps_from(id).expect("its steps");
    assert!(steps.iter().all(|it| it.from == id));
    steps.iter().map(|it| show_step(model, it)).collect()
}

fn find(model: &ResolvedModel, name: &str) -> DatasetId {
    let named = |id: &DatasetId| model.dataset(*id).expect("a dataset").name().value == name;
    model.datasets().find(named).expect(name)
}

fn show_step(model: &ResolvedModel, step: &Step) -> String {
    let field = |id| model.field(id).expect("a field").name().value.as_str();
    let pairs = step.pairs().iter();
    let pairs: Vec<_> = pairs
        .map(|it| {
            assert_eq!((it.from.dataset(), it.to.dataset()), (step.from, step.to));
            format!("{}={}", field(it.from), field(it.to))
        })
        .collect();
    let relationship = model.relationship(step.relationship).expect("it");
    let to = &model.dataset(step.to).expect("a dataset").name().value;
    let name = &relationship.name().value;
    format!("{name}:{to}:{}:{:?}", pairs.join(","), step.unique_by)
}

/// `a` and `b` with fields `p` and `q`, and one relationship between them.
fn pair(a: &str, b: &str, columns: (&str, &str), more: &str) -> String {
    document(
        &[dataset("a", &["p", "q"], a), dataset("b", &["p", "q"], b)],
        &[relationship("r", ("a", columns.0), ("b", columns.1), more)],
    )
}

#[test]
fn cardinality_gives_the_steps() {
    let forward = |by: &str| vec![format!("r:b:p=q:{by}")];
    let back = |by: &str| vec![format!("r:a:q=p:{by}")];
    let written = "DeclaredCardinality";
    for (more, from_a, from_b) in [
        ("", forward("DefaultCardinality"), vec![]),
        (", cardinality: ManyToOne", forward(written), vec![]),
        (", cardinality: OneToMany", vec![], back(written)),
        (", cardinality: OneToOne", forward(written), back(written)),
    ] {
        let model = resolved(&pair("", "", ("p", "q"), more));
        assert_eq!(steps(&model, "a"), from_a, "{more}");
        assert_eq!(steps(&model, "b"), from_b, "{more}");
    }
}

#[test]
fn a_step_says_what_supports_it() {
    let one = ("p", "p");
    let two = ("p, q", "q, p");
    for (keys, columns, more, expected) in [
        (", primary_key: [p]", one, "", UniqueBy::DeclaredKey),
        (", primary_key: [p, q]", two, "", UniqueBy::DeclaredKey),
        (", primary_key: [q]", two, "", UniqueBy::DeclaredKey),
        (", unique_keys: [[q, p]]", two, "", UniqueBy::DeclaredKey),
        (
            ", primary_key: [q], unique_keys: [[p]]",
            one,
            "",
            UniqueBy::DeclaredKey,
        ),
        (
            ", primary_key: [p]",
            one,
            ", cardinality: ManyToOne",
            UniqueBy::DeclaredKey,
        ),
        (
            ", primary_key: [p, q]",
            one,
            "",
            UniqueBy::DefaultCardinality,
        ),
        (", primary_key: [q]", one, "", UniqueBy::DefaultCardinality),
        (
            ", primary_key: [q]",
            one,
            ", cardinality: ManyToOne",
            UniqueBy::DeclaredCardinality,
        ),
        ("", one, "", UniqueBy::DefaultCardinality),
    ] {
        let model = resolved(&pair("", keys, columns, more));
        let step = &model.steps_from(find(&model, "a")).expect("steps")[0];
        assert_eq!(step.unique_by, expected, "{keys} {columns:?} {more}");
    }
}

#[test]
fn a_key_adds_no_step() {
    let key = ", primary_key: [p]";
    let model = resolved(&pair(key, key, ("p", "p"), ""));
    assert_eq!(steps(&model, "a"), ["r:b:p=p:DeclaredKey"]);
    assert_eq!(steps(&model, "b"), Vec::<String>::new());
    let other = resolved(&pair(key, key, ("p", "p"), ""));
    assert!(other.steps_from(find(&model, "a")).is_none());
}

#[test]
fn a_dataset_related_to_itself_has_no_step() {
    let text = document(
        &[dataset("staff", &["id", "manager"], ", primary_key: [id]")],
        &[relationship("r", ("staff", "manager"), ("staff", "id"), "")],
    );
    // It needs no lookups either.
    let limits = ResolveLimits::default().with_max_key_lookups(0);
    let model = resolve_with(load(&text), &limits)
        .expect("it resolves")
        .model;
    assert_eq!(steps(&model, "staff"), Vec::<String>::new());
    let id = model.relationships().next().expect("a relationship");
    assert_eq!(model.field_pairs(id).expect("its pairs").len(), 1);
}

/// All orders of up to four things.
fn orders<T: Clone>(items: &[T]) -> Vec<Vec<T>> {
    if items.is_empty() {
        return vec![Vec::new()];
    }
    let mut all = Vec::new();
    for at in 0..items.len() {
        let mut rest = items.to_vec();
        let first = rest.remove(at);
        for mut order in orders(&rest) {
            order.insert(0, first.clone());
            all.push(order);
        }
    }
    all
}

/// Checks that a model needs exactly `count` lookups.
#[track_caller]
fn check_lookups(text: &str, count: usize) {
    let with = |max| {
        let limits = ResolveLimits::default().with_max_key_lookups(max);
        resolve_with(load(text), &limits)
    };
    if let Err(error) = with(count) {
        panic!("{count} are not enough: {error}\n{text}");
    }
    if let Some(less) = count.checked_sub(1) {
        let report = with(less).expect_err(text).report;
        let codes: Vec<_> = report.diagnostics.iter().map(|it| it.code).collect();
        assert_eq!(codes, [Code::KeysOverLimit], "{text}");
        let subject = &report.diagnostics[0].subject;
        assert!(matches!(subject, Subject::Relationship(_)), "{subject:?}");
    }
}

/// A relationship from `a`, which has no key, over all `columns` to `b`.
fn check_keys(fields: &[&str], keys: &[&[&str]], columns: &[&str], count: usize) {
    for fields in orders(fields) {
        for keys in orders(keys) {
            for reverse in [false, true] {
                let keys = keys.iter().map(|key| {
                    let mut key = key.to_vec();
                    if reverse {
                        key.reverse();
                    }
                    format!("[{}]", key.join(", "))
                });
                let keys = keys.collect::<Vec<_>>().join(", ");
                let mut columns = columns.to_vec();
                if reverse {
                    columns.reverse();
                }
                let columns = columns.join(", ");
                let mut datasets = vec![
                    dataset("a", &fields, ""),
                    dataset("b", &fields, &format!(", unique_keys: [{keys}]")),
                ];
                if reverse {
                    datasets.reverse();
                }
                let r = relationship("r", ("a", &columns), ("b", &columns), "");
                check_lookups(&document(&datasets, &[r]), count);
            }
        }
    }
}

#[test]
fn the_lookup_count_is_exact() {
    // Two keys, both looked up in full although one is enough: 2 + 2.
    check_keys(
        &["p", "q", "s", "t"],
        &[&["p", "q"], &["s", "t"]],
        &["p", "q", "s", "t"],
        4,
    );
    // Every field is in two keys, so each key is under its first field by name: `ab` and
    // `ac` under `a`, `bc` under `b`. The columns `b, c` lead only to `bc`: b, c.
    let ring: &[&[&str]] = &[&["a", "b"], &["b", "c"], &["a", "c"]];
    check_keys(&["a", "b", "c"], ring, &["b", "c"], 2);
    // The columns `a, b` lead to all three: `a, b`, then `a` and a missing `c`, then `b`
    // and a missing `c`.
    check_keys(&["a", "b", "c"], ring, &["a", "b"], 6);
    // `c` alone leads to none.
    check_keys(&["a", "b", "c"], ring, &["c"], 0);
    // `b` is the rarer field of both keys below, so the key is looked up through it: the
    // first field by name is missing at once.
    check_keys(
        &["a", "b", "c", "d"],
        &[&["a", "b"], &["a", "c"]],
        &["b", "d"],
        1,
    );
    // The last one is missing: `b`, then `z`.
    check_keys(&["b", "x", "z"], &[&["b", "z"], &["x", "z"]], &["b"], 2);
}

#[test]
fn the_limit_is_for_all_relationships_together() {
    let datasets = [
        dataset("a", &["p", "q"], ""),
        dataset("b", &["p", "q"], ", primary_key: [p, q]"),
    ];
    let over = |name, columns| relationship(name, ("a", columns), ("b", columns), "");
    // Both fields, both fields, then `p` and a missing `q`.
    let all = [over("r", "p, q"), over("s", "q, p"), over("t", "p")];
    for all in orders(&all) {
        check_lookups(&document(&datasets, &all), 6);
    }
    // Both sides are looked up, whatever the cardinality.
    let key = ", primary_key: [p]";
    for more in ["", ", cardinality: OneToMany", ", cardinality: OneToOne"] {
        check_lookups(&pair(key, key, ("p", "p"), more), 2);
    }
    // Without a candidate, a limit of 0 is enough.
    check_lookups(&pair("", "", ("p", "p"), ""), 0);
    check_lookups(&pair("", ", primary_key: [q]", ("p", "p"), ""), 0);
}

#[test]
fn other_relationships_change_no_evidence() {
    let keys = ", primary_key: [p]";
    let datasets = [
        dataset("a", &["p"], ""),
        dataset("b", &["p"], keys),
        dataset("c", &["p"], keys),
    ];
    let mut all: Vec<_> = (0..2_000)
        .map(|at| relationship(&format!("x{at}"), ("c", "p"), ("b", "p"), ""))
        .collect();
    all.push(relationship("r", ("a", "p"), ("b", "p"), ""));
    let model = resolved(&document(&datasets, &all));
    assert_eq!(steps(&model, "a"), ["r:b:p=p:DeclaredKey"]);
}
