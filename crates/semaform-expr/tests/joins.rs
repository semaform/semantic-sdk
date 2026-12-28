//! How the datasets of a model join.

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::documents::*;
use common::{assert_near_linear, on_a_small_stack};
use semaform_expr::*;
use semaform_model::{Format, LoadLimits, LoadOptions, Span, load_path, load_str_with};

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

#[test]
fn each_direction_has_its_own_support() {
    let key = ", primary_key: [p]";
    let model = resolved(&pair(key, "", ("p", "p"), ", cardinality: OneToOne"));
    assert_eq!(steps(&model, "a"), ["r:b:p=p:DeclaredCardinality"]);
    assert_eq!(steps(&model, "b"), ["r:a:p=p:DeclaredKey"]);
    for (a, b, expected) in [(key, "", "DeclaredKey"), ("", key, "DeclaredCardinality")] {
        let model = resolved(&pair(a, b, ("p", "p"), ", cardinality: OneToMany"));
        assert_eq!(steps(&model, "b"), [format!("r:a:p=p:{expected}")]);
    }
}

/// A document from names of datasets, where `*` marks one with a key, and relationships
/// such as `r:a>b`. Those have no cardinality, or with `<`, `=` and `>>` instead of `>`
/// they are `OneToMany`, `OneToOne` and `ManyToOne`. All use the one field `k`.
fn graph(datasets: &str, relationships: &str) -> String {
    let datasets = datasets.split_whitespace().map(|it| {
        let name = it.trim_end_matches('*');
        let key = if it == name { "" } else { ", primary_key: [k]" };
        dataset(name, &["k"], key)
    });
    let relationships = relationships.split_whitespace().map(|it| {
        let (name, ends) = it.split_once(':').expect("a name");
        let kinds = [
            (">>", ", cardinality: ManyToOne"),
            ("<", ", cardinality: OneToMany"),
            ("=", ", cardinality: OneToOne"),
            (">", ""),
        ];
        let split = |(sign, more)| ends.split_once(sign).map(|(from, to)| (from, to, more));
        let (from, to, more) = kinds.into_iter().find_map(split).expect("a sign");
        relationship(name, (from, "k"), (to, "k"), more)
    });
    document(
        &datasets.collect::<Vec<_>>(),
        &relationships.collect::<Vec<_>>(),
    )
}

fn dataset_name(model: &ResolvedModel, id: DatasetId) -> &str {
    &model.dataset(id).expect("a dataset").name().value
}

fn relationship_name(model: &ResolvedModel, id: RelationshipId) -> &str {
    &model.relationship(id).expect("a relationship").name().value
}

/// The names of a path's relationships, after checking that its steps are connected.
fn show_path(model: &ResolvedModel, path: &JoinPath) -> String {
    let mut at = path.from();
    for step in path.steps() {
        assert_eq!(step.from, at);
        assert!(model.steps_from(at).expect("steps").contains(step));
        at = step.to;
    }
    assert_eq!(at, path.to());
    let names = path.steps().iter();
    let names: Vec<_> = names
        .map(|step| relationship_name(model, step.relationship))
        .collect();
    names.join(" ")
}

/// The path as its relationships; or both paths and where they part and meet; or what is
/// wrong instead.
fn ask(model: &ResolvedModel, from: &str, to: &str) -> String {
    let (from, to) = (find(model, from), find(model, to));
    match model.path(from, to) {
        Ok(path) => {
            assert_eq!((path.from(), path.to()), (from, to));
            show_path(model, &path)
        }
        Err(PathError::Ambiguous(found)) => {
            for path in [&found.first, &found.second] {
                assert_eq!((path.from(), path.to()), (from, to));
            }
            format!(
                "{} | {} | {}..{}",
                show_path(model, &found.first),
                show_path(model, &found.second),
                dataset_name(model, found.parts_at),
                dataset_name(model, found.meets_at)
            )
        }
        Err(PathError::Unconnected { from: a, to: b, .. }) => {
            assert_eq!((a, b), (from, to));
            "unconnected".to_owned()
        }
        Err(PathError::WrongDirection { route, .. }) => {
            assert_eq!(route.first().map(|it| it.from), Some(from));
            assert_eq!(route.last().map(|it| it.to), Some(to));
            assert!(route.windows(2).all(|it| it[0].to == it[1].from));
            let shown = route.iter().map(|it| {
                let name = relationship_name(model, it.relationship);
                match it.kind {
                    CrossingKind::Step => name.to_owned(),
                    CrossingKind::OneByKey { opposite, .. } => format!("{name}(one, {opposite:?})"),
                    CrossingKind::MayMatchSeveral => format!("{name}(several)"),
                    other => panic!("no text for {other:?}"),
                }
            });
            format!("wrong way: {}", shown.collect::<Vec<_>>().join(" "))
        }
        Err(other) => format!("{other:?}"),
    }
}

#[track_caller]
fn check_paths(datasets: &str, relationships: &str, expected: &[(&str, &str, &str)]) {
    let model = resolved(&graph(datasets, relationships));
    for (from, to, path) in expected {
        assert_eq!(ask(&model, from, to), *path, "{from} to {to}");
    }
}

#[test]
fn a_path_follows_the_steps() {
    check_paths(
        "a b c d",
        "s:b>c r:a>b t:d<c",
        &[
            ("a", "c", "r s"),
            ("a", "d", "r s t"),
            ("a", "a", ""),
            ("d", "d", ""),
        ],
    );
    check_paths(
        "a b c",
        "r:a=b s:b=c",
        &[("a", "c", "r s"), ("c", "a", "s r")],
    );
    let text = graph("a b", "r:a>b");
    let (model, other) = (resolved(&text), resolved(&text));
    let (own, foreign) = (find(&model, "a"), find(&other, "a"));
    for (from, to) in [(own, foreign), (foreign, own), (foreign, foreign)] {
        assert_eq!(model.path(from, to), Err(PathError::UnknownId));
    }
}

#[test]
fn a_path_keeps_the_pairs_of_a_composite_key() {
    let text = document(
        &[
            dataset("a", &["p", "q"], ""),
            dataset("b", &["x", "y"], ", primary_key: [y, x]"),
        ],
        &[relationship(
            "r",
            ("b", "x, y"),
            ("a", "q, p"),
            ", cardinality: OneToMany",
        )],
    );
    let model = resolved(&text);
    let path = model
        .path(find(&model, "a"), find(&model, "b"))
        .expect("a path");
    let steps: Vec<_> = path
        .steps()
        .iter()
        .map(|it| show_step(&model, it))
        .collect();
    assert_eq!(steps, ["r:b:q=x,p=y:DeclaredKey"]);
}

#[test]
fn two_paths_are_ambiguous() {
    check_paths("a b", "r:a>b s:a>b", &[("a", "b", "r | s | a..b")]);
    check_paths(
        "a b c d",
        "r:a>b s:a>c t:b>d u:c>d",
        &[
            ("a", "d", "r t | s u | a..d"),
            ("a", "b", "r"),
            ("a", "c", "s"),
        ],
    );
    // The direct one is first, though the order of the document is the other.
    for relationships in ["d:a>c r:a>b s:b>c", "r:a>b s:b>c d:a>c"] {
        check_paths("a b c", relationships, &[("a", "c", "d | r s | a..c")]);
    }
    // Among equally short ones, the first in the document.
    check_paths(
        "a b c d",
        "u:c>d s:a>c r:a>b t:b>d",
        &[("a", "d", "s u | r t | a..d")],
    );
    // A ring of relationships that go both ways.
    check_paths(
        "a b c",
        "r:a=b s:b=c t:c=a",
        &[("a", "b", "r | t s | a..b")],
    );
}

#[test]
fn a_difference_is_found_between_long_shared_parts() {
    let mut datasets = String::new();
    let mut relationships = String::new();
    for at in 0..62 {
        datasets += &format!("d{at} ");
    }
    for at in 0..61 {
        relationships += &format!("r{at}:d{at}>d{} ", at + 1);
    }
    let model = resolved(&graph(&datasets, &format!("{relationships} other:d30>d31")));
    let list = |middle: &str| {
        let names = (0..61).map(|at| {
            if at == 30 {
                middle.into()
            } else {
                format!("r{at}")
            }
        });
        names.collect::<Vec<_>>().join(" ")
    };
    let expected = format!("{} | {} | d30..d31", list("r30"), list("other"));
    assert_eq!(ask(&model, "d0", "d61"), expected);
}

#[test]
fn the_shortest_detour_is_shown() {
    check_paths(
        "a b c x y z",
        "r:a>b s:a>x t:x>y u:y>b v:a>z w:z>b",
        &[("a", "b", "r | v w | a..b")],
    );
    // The earliest place to leave the path counts before the length.
    check_paths(
        "a b c x y",
        "r:a>b s:b>c o:b>c t:a>x u:x>y v:y>c",
        &[("a", "c", "r s | t u v | a..c")],
    );
}

#[test]
fn a_way_back_is_no_second_path() {
    // From `c`, the only way on leads back to `a`.
    check_paths("a b c d", "r:a>b s:b>c t:b>d u:d>a", &[("a", "c", "r s")]);
    check_paths("a b c", "r:a=b s:b=c", &[("a", "b", "r"), ("b", "a", "r")]);
    // A detour found from an earlier dataset still counts from a later one.
    check_paths(
        "a b c d x",
        "r:a>b s:b>c t:a>x u:b>x v:x>a",
        &[("a", "c", "r s"), ("a", "x", "t | r u | a..x")],
    );
}

#[test]
fn the_specification_example() {
    let datasets = "store_sales store_returns item* date_dim* store*";
    let relationships = "sales_item:store_sales>item sales_date:store_sales>date_dim \
        returns_item:store_returns>item returns_date:store_returns>date_dim \
        sales_store:store_sales>store";
    check_paths(
        datasets,
        relationships,
        &[
            ("store_sales", "item", "sales_item"),
            ("store_returns", "item", "returns_item"),
            ("store_sales", "date_dim", "sales_date"),
            ("store_returns", "date_dim", "returns_date"),
        ],
    );
    check_paths(
        datasets,
        &format!("{relationships} closing:store>date_dim"),
        &[
            (
                "store_sales",
                "date_dim",
                "sales_date | sales_store closing | store_sales..date_dim",
            ),
            ("store_returns", "date_dim", "returns_date"),
            ("store", "date_dim", "closing"),
        ],
    );
}

#[test]
fn models_with_only_dialect_text_have_paths() {
    let text = graph("a b", "r:a>b").replace(
        "{sql: x}",
        "{nonportable_dialects: [{dialect: SNOWFLAKE, expression: x}]}",
    );
    let model = resolved(&text);
    assert_eq!(ask(&model, "a", "b"), "r");
}

#[test]
fn a_connection_against_the_steps_is_shown() {
    check_paths(
        "customers* orders* returns*",
        "o:orders>customers r:returns>customers",
        &[
            ("customers", "orders", "wrong way: o(one, DeclaredKey)"),
            ("orders", "returns", "wrong way: o r(one, DeclaredKey)"),
        ],
    );
    check_paths(
        "customers* orders returns",
        "o:orders>customers r:returns>customers",
        &[
            ("customers", "orders", "wrong way: o(several)"),
            ("orders", "returns", "wrong way: o r(several)"),
            ("returns", "orders", "wrong way: r o(several)"),
        ],
    );
    check_paths(
        "a b",
        "r:a<b",
        &[("a", "b", "wrong way: r(several)"), ("b", "a", "r")],
    );
}

#[test]
fn a_crossing_says_what_supports_the_other_direction() {
    for (datasets, relationship, support) in [
        ("a* b*", "r:a>b", "DeclaredKey"),
        ("a* b", "r:a>b", "DefaultCardinality"),
        ("a* b", "r:a>>b", "DeclaredCardinality"),
    ] {
        let expected = format!("wrong way: r(one, {support})");
        check_paths(datasets, relationship, &[("b", "a", &expected)]);
    }
    check_paths(
        "a b*",
        "r:a<b",
        &[("a", "b", "wrong way: r(one, DeclaredCardinality)")],
    );
}

#[test]
fn the_best_route_is_shown() {
    // The direct way is as good as any.
    check_paths(
        "t s x* y* t2*",
        "r:t2>s a:x>s b:y>x c:t2>y",
        &[("s", "t2", "wrong way: r(one, DefaultCardinality)")],
    );
    // A long way that matches one row at each step, rather than a short one that may not.
    let long = "wrong way: b(one, DefaultCardinality) c(one, DeclaredKey) d";
    check_paths("s x* y* t", "a:t>s b:x>s c:y>x d:y>t", &[("s", "t", long)]);
    // Fewer crossings of a kind come before fewer relationships.
    check_paths(
        "s x y t*",
        "b:s>x c:x>y d:t>y a:t>s",
        &[("s", "t", "wrong way: a(one, DefaultCardinality)")],
    );
    check_paths(
        "s x* t* y",
        "a:x>s b:t>x c:s>y d:t>y",
        &[("s", "t", "wrong way: c d(one, DefaultCardinality)")],
    );
    // Equally good ones go by the order of the document, from the start.
    check_paths(
        "s x y t",
        "a:t>y b:x>s c:y>s d:t>x",
        &[("s", "t", "wrong way: b(several) d(several)")],
    );
    check_paths("s t", "a:t>s b:t>s", &[("s", "t", "wrong way: a(several)")]);
}

#[test]
fn a_route_counts_crossings_in_its_own_direction() {
    check_paths(
        "s x* t y t2",
        "a:s>x b:t>x c:s>y d:t2>y",
        &[
            ("s", "t", "wrong way: a b(several)"),
            ("t", "s", "wrong way: b a(several)"),
        ],
    );
    // Through `x` there are only steps from `t` to `s`, but not from `s` to `t`.
    check_paths(
        "s* x t* y",
        "a:x>s b:t>x c:y>s d:y>t",
        &[("s", "t", "wrong way: c(several) d"), ("t", "s", "b a")],
    );
}

#[test]
fn datasets_without_a_connection_are_unconnected() {
    check_paths(
        "a b c d",
        "r:a>b s:c>c",
        &[
            ("a", "c", "unconnected"),
            ("c", "a", "unconnected"),
            ("c", "d", "unconnected"),
            ("c", "c", ""),
        ],
    );
}

fn explain(text: &str, from: &str, to: &str) -> (Code, String, Vec<(String, String)>) {
    let model = resolved(text);
    let path = model.path(find(&model, from), find(&model, to));
    let error = path.expect_err("there is not one path");
    let related = error.related(&model).into_iter().map(|it| {
        let at = &text[it.span.start.offset..it.span.end.offset];
        (at.to_owned(), it.message)
    });
    let code = error.code().expect("a code");
    assert!(
        error.to_string().starts_with(&format!("{code}: ")),
        "{error}"
    );
    (code, error.message(&model), related.collect())
}

fn strings(all: &[(&str, &str)]) -> Vec<(String, String)> {
    let all = all.iter();
    all.map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
        .collect()
}

#[test]
fn several_paths_are_explained() {
    let text = graph("z a b c d", "y:z>a r:a>b s:a>c t:b>d u:c>d");
    let (code, message, related) = explain(&text, "z", "d");
    assert_eq!(code, Code::AmbiguousPath);
    assert_eq!(
        message,
        "several paths lead from `z` to `d`: from `a` to `d`, one goes over `r`, `t`, and \
         another over `s`, `u`"
    );
    let expected = [
        ("r", "one path leaves `a` here"),
        ("s", "another path leaves `a` here"),
        ("t", "one path reaches `d` here"),
        ("u", "another path reaches `d` here"),
        ("y", "on both paths"),
    ];
    assert_eq!(related, strings(&expected));

    let (_, message, related) = explain(&graph("a b", "r:a>b s:a>b"), "a", "b");
    assert_eq!(
        message,
        "several paths lead from `a` to `b`: from `a` to `b`, one goes over `r`, and another \
         over `s`"
    );
    let expected = [
        ("r", "one path goes from `a` to `b` here"),
        ("s", "another path goes from `a` to `b` here"),
    ];
    assert_eq!(related, strings(&expected));
}

#[test]
fn missing_paths_are_explained() {
    let (code, message, related) = explain(&graph("a b", ""), "a", "b");
    assert_eq!(code, Code::UnconnectedDatasets);
    assert_eq!(message, "no relationships connect `a` and `b`");
    assert_eq!(related, []);

    let text = graph(
        "customers* orders returns",
        "o:orders>customers r:returns>customers",
    );
    let (code, message, related) = explain(&text, "orders", "returns");
    assert_eq!(code, Code::WrongDirection);
    assert_eq!(
        message,
        "no path leads from `orders` to `returns`: `r` goes only from `returns` to \
         `customers`, and the other way a row can match several"
    );
    let expected = [
        (
            "r",
            "from `customers` to `returns`, a row can match several",
        ),
        ("o", "from `orders` to `customers`, this is allowed"),
    ];
    assert_eq!(related, strings(&expected));
}

/// A chain of datasets from `d{from}` to `d{to}`, over relationships with this prefix.
fn chain(prefix: &str, datasets: &[String]) -> String {
    let links = datasets.windows(2).enumerate();
    links
        .map(|(at, ends)| format!("{prefix}{at}:{}>{} ", ends[0], ends[1]))
        .collect()
}

fn numbered(prefix: &str, count: usize) -> Vec<String> {
    (0..count).map(|at| format!("{prefix}{at}")).collect()
}

#[test]
fn long_ambiguities_show_where_they_differ() {
    // 30 relationships together, 30 apart on each side, and 30 together again.
    let (main, side) = (numbered("d", 91), numbered("x", 29));
    let mut detour = vec!["d30".to_owned()];
    detour.extend(side.clone());
    detour.push("d60".to_owned());
    let datasets = format!("{} {}", main.join(" "), side.join(" "));
    let text = graph(&datasets, &(chain("r", &main) + &chain("s", &detour)));
    let (_, message, related) = explain(&text, "d0", "d90");
    assert_eq!(
        message,
        "several paths lead from `d0` to `d90`: from `d30` to `d60`, one goes over `r30`, \
         `r31`, `r32` and 27 more, and another over `s0`, `s1`, `s2` and 27 more"
    );
    let names: Vec<_> = related.iter().map(|it| it.0.as_str()).collect();
    assert_eq!(
        names,
        [
            "r30", "s0", "r59", "s29", "r31", "s1", "r32", "s2", "r33", "s3", "r34", "s4", "r35",
            "s5", "r36", "s6"
        ]
    );
}

#[test]
fn equal_short_names_get_their_place() {
    let long = "n".repeat(90);
    let shown = format!("{}\u{2026}", "n".repeat(80));
    let text = format!(
        r#"{{"version": "0.3.0.dev0", "name": "m", "datasets": [
{{"name": "a", "source": "s.t", "fields": [{{"name": "k", "expression": {{"sql": "x"}}}}]}},
{{"name": "b", "source": "s.t", "fields": [{{"name": "k", "expression": {{"sql": "x"}}}}]}}],
"relationships": [{0}1", {1}}}, {0}2", {1}}}]}}"#,
        format_args!("{{\"name\": \"{long}"),
        r#""from": "a", "to": "b", "from_columns": ["k"], "to_columns": ["k"]"#
    );
    let (_, message, _) = explain(&text, "a", "b");
    let second = text
        .lines()
        .last()
        .expect("a line")
        .rfind(&long)
        .expect("it");
    assert_eq!(
        message,
        format!(
            "several paths lead from `a` to `b`: from `a` to `b`, one goes over `{shown}` \
             (line 4, column 28), and another over `{shown}` (line 4, column {second})"
        )
    );
    // Datasets as well.
    let text = graph(&format!("{long}1 {long}2"), "");
    let (_, message, _) = explain(&text, &format!("{long}1"), &format!("{long}2"));
    assert_eq!(
        message,
        format!(
            "no relationships connect `{shown}` (line 4, column 12) and `{shown}` (line 5, \
             column 12)"
        )
    );
}

#[test]
fn one_to_one_is_suggested_only_with_two_keys() {
    let suggestion = "`cardinality: OneToOne` would allow this crossing";
    let explained =
        |datasets, relationships, from, to| explain(&graph(datasets, relationships), from, to).1;
    let message = explained("a* b*", "r:a>b", "b", "a");
    assert_eq!(
        message,
        format!(
            "no path leads from `b` to `a`: `r` goes only from `a` to `b`, but {suggestion}, \
             since both ends have a declared key"
        )
    );
    check_paths("a* b*", "r:a=b", &[("b", "a", "r")]);

    // Two such crossings: allowing one is not enough.
    let message = explained("a* b* c*", "r:a>b s:b>c", "c", "a");
    assert_eq!(message.matches(suggestion).count(), 2, "{message}");
    let fixed = "wrong way: s r(one, DeclaredKey)";
    check_paths("a* b* c*", "r:a>b s:b=c", &[("c", "a", fixed)]);
    check_paths("a* b* c*", "r:a=b s:b=c", &[("c", "a", "s r")]);

    // The other way from `a` to `b` makes no difference to what is said, and allowing the
    // crossings of both makes the pair ambiguous.
    let message = explained("a* b* c*", "r:a>b s:a>c t:c>b", "b", "a");
    assert!(
        message.starts_with("no path leads from `b` to `a`: `r` goes only"),
        "{message}"
    );
    assert_eq!(message.matches(suggestion).count(), 1, "{message}");
    check_paths(
        "a* b* c*",
        "r:a=b s:a=c t:c=b",
        &[("b", "a", "r | t s | b..a")],
    );
}

#[test]
fn a_relationship_written_backwards_is_explained() {
    // Only `customers` has a key, so an order has one customer, but not the reverse.
    for (written, fixed, cardinality) in [
        ("r:customers>orders", "r:customers<orders", "OneToMany"),
        ("r:customers>>orders", "r:customers<orders", "OneToMany"),
        ("r:orders<customers", "r:orders>>customers", "ManyToOne"),
    ] {
        let datasets = "customers* orders";
        let (_, message, _) = explain(&graph(datasets, written), "orders", "customers");
        assert_eq!(
            message,
            format!(
                "no path leads from `orders` to `customers`: `r` goes only from `customers` to \
                 `orders`, but its columns in `orders` include no declared key, so if a row of \
                 `customers` can match several of `orders`, the cardinality is `{cardinality}`, \
                 and only otherwise `OneToOne`"
            )
        );
        check_paths(datasets, fixed, &[("orders", "customers", "r")]);
    }
}

#[test]
fn the_worst_crossing_comes_first() {
    let main = numbered("d", 31);
    let datasets = main.join(" ");
    let more = "one:p>d30 bad:q>p far:q>w two:v>w";
    let text = graph(
        &format!("{datasets} p* q w v*"),
        &(chain("r", &main) + more),
    );
    let (_, message, related) = explain(&text, "d0", "v");
    let bad = message.find("`bad`").expect("the worst");
    let one = message.find("`one`").expect("one");
    let two = message.find("`two`").expect("two");
    assert!(bad < one && one < two, "{message}");
    assert!(!message.contains("`r"), "{message}");
    let names: Vec<_> = related.iter().map(|it| it.0.as_str()).collect();
    assert_eq!(names[..5], ["bad", "one", "two", "r0", "r1"]);
    assert_eq!(names.len(), 16);

    // Three at most, and then their number.
    let text = graph("a b c d e f", "r:b>a s:c>b t:d>c u:e>d v:f>e");
    let (_, message, _) = explain(&text, "a", "f");
    assert!(
        message.contains("`t` goes only") && !message.contains("`u`"),
        "{message}"
    );
    assert!(message.ends_with("; and 2 more"), "{message}");
}

#[test]
fn repeated_rows_are_mentioned_only_if_possible() {
    for (datasets, is_possible) in [
        ("a* b*", false),
        ("a* b", false),
        ("a b*", true),
        ("a b", true),
    ] {
        let (_, message, related) = explain(&graph(datasets, "r:a>b"), "b", "a");
        assert_eq!(
            message.contains("a row can match several"),
            is_possible,
            "{message}"
        );
        let related = &related[0].1;
        assert_eq!(
            related.contains("a row can match several"),
            is_possible,
            "{related}"
        );
    }
}

#[test]
fn an_error_does_not_name_another_model() {
    let model = resolved(&graph("a b c d", "r:a>b s:a>b t:c>b"));
    let other = resolved(&graph("w x y z", "one:w>x two:w>x three:y>x"));
    for (from, to) in [("a", "b"), ("b", "a"), ("a", "d")] {
        let path = model.path(find(&model, from), find(&model, to));
        let error = path.expect_err("there is not one path");
        assert_eq!(
            error.message(&other),
            "the datasets are from another resolved model"
        );
        assert_eq!(error.related(&other), []);
        assert!(!error.to_string().contains('`'), "{error}");
    }
    let error = PathError::UnknownId;
    assert_eq!(error.code(), None);
    assert_eq!(
        error.message(&model),
        "the datasets are from another resolved model"
    );
    assert_eq!(error.related(&model), []);
}

/// Datasets and relationships as [`graph`] takes them, and the ends of a question.
type Question = (String, String, String, String);

fn question(datasets: &[String], relationships: String, from: &str, to: &str) -> Question {
    (datasets.join(" "), relationships, from.into(), to.into())
}

/// Checks the time of `path` alone, by the number of relationships.
#[track_caller]
fn assert_path_is_near_linear(expected: &str, ask_about: impl Fn(usize) -> Question) {
    assert_near_linear(4_000, |count| {
        let (datasets, relationships, from, to) = ask_about(count);
        let model = resolved(&graph(&datasets, &relationships));
        let (from, to) = (find(&model, &from), find(&model, &to));
        let mut best = Duration::MAX;
        for _ in 0..5 {
            let start = Instant::now();
            let result = model.path(from, to);
            best = best.min(start.elapsed());
            let kind = match result {
                Ok(_) => "path",
                Err(PathError::Ambiguous(_)) => "ambiguous",
                Err(PathError::WrongDirection { .. }) => "wrong way",
                Err(PathError::Unconnected { .. }) => "unconnected",
                Err(other) => panic!("{other}"),
            };
            assert_eq!(kind, expected);
        }
        best
    });
}

#[test]
fn long_chains_take_linear_time() {
    for (expected, is_reversed) in [("path", false), ("wrong way", true)] {
        assert_path_is_near_linear(expected, |count| {
            let datasets = numbered("d", count + 1);
            let last = format!("d{count}");
            let ends = if is_reversed {
                (&*last, "d0")
            } else {
                ("d0", &*last)
            };
            question(&datasets, chain("r", &datasets), ends.0, ends.1)
        });
    }
}

#[test]
fn wide_stars_take_linear_time() {
    for (sign, from, to, expected) in [
        (">", "hub", "d1", "path"),
        (">", "d0", "d1", "wrong way"),
        ("<", "d0", "hub", "path"),
        ("<", "d0", "d1", "wrong way"),
        (">", "hub", "alone", "unconnected"),
    ] {
        assert_path_is_near_linear(expected, |count| {
            let mut datasets = numbered("d", count);
            let links = datasets.iter().enumerate();
            let links = links
                .map(|(at, name)| format!("r{at}:hub{sign}{name} "))
                .collect();
            datasets.extend(["hub".to_owned(), "alone".to_owned()]);
            question(&datasets, links, from, to)
        });
    }
}

#[test]
fn dense_graphs_take_linear_time() {
    // Every dataset of the cluster has a step to every other, and none leads out.
    for (from, to, expected) in [
        ("a", "b", "path"),
        ("d0", "d1", "ambiguous"),
        ("d0", "b", "wrong way"),
        ("a", "alone", "unconnected"),
    ] {
        assert_path_is_near_linear(expected, |count| {
            let mut datasets = numbered("d", count.isqrt());
            let mut links = "into:a>d0 own:a>b ".to_owned();
            for (at, start) in datasets.iter().enumerate() {
                for end in datasets.iter().filter(|it| *it != start) {
                    links += &format!("r{at}_{end}:{start}>{end} ");
                }
            }
            datasets.extend(["a", "b", "alone"].map(str::to_owned));
            question(&datasets, links, from, to)
        });
    }
}

#[test]
fn a_shared_dead_end_is_searched_once() {
    assert_path_is_near_linear("path", |count| {
        let (main, dead) = (numbered("d", count / 3), numbered("x", count / 3));
        let into = main.iter().map(|name| format!("to_{name}:{name}>x0 "));
        let into: String = into.collect();
        let links = chain("r", &main) + &chain("s", &dead) + &into;
        let last = main.last().expect("a dataset").clone();
        question(&[main, dead].concat(), links, "d0", &last)
    });
}

#[test]
fn a_very_long_chain_needs_little_stack() {
    let datasets = numbered("d", 25_000);
    let text = graph(&datasets.join(" "), &chain("r", &datasets));
    let limits = LoadLimits::default()
        .with_max_nodes(10_000_000)
        .with_max_input_bytes(text.len());
    let loaded = load_str_with("m", &text, Format::Yaml, &LoadOptions::with_limits(limits));
    let source = Arc::new(loaded.expect("it loads").model);
    on_a_small_stack(move || {
        let model = resolve(source).expect("it resolves").model;
        let (first, last) = (find(&model, "d0"), find(&model, "d24999"));
        assert_eq!(
            model.path(first, last).expect("a path").steps().len(),
            24_999
        );
        let error = model.path(last, first).expect_err("it goes the other way");
        assert!(error.message(&model).ends_with("; and 24996 more"));
        assert_eq!(error.related(&model).len(), 16);
    });
}

#[test]
fn published_examples_have_their_paths() {
    let check = |file: &str, relationships: &[(&str, &str, &str)]| {
        let file = format!(
            "{}/tests/fixtures/ossie-f04ba81/examples/{file}",
            env!("CARGO_MANIFEST_DIR")
        );
        let source = load_path(file.as_ref()).expect("it loads").model;
        let model = resolve(Arc::new(source)).expect("it resolves").model;
        for from in model.datasets() {
            for to in model.datasets() {
                let names = (dataset_name(&model, from), dataset_name(&model, to));
                let direct = |ends: (&str, &str)| {
                    let mut all = relationships.iter();
                    all.find(|it| (it.1, it.2) == ends).map(|it| it.0)
                };
                let found = model.path(from, to);
                if from == to {
                    assert_eq!(found.expect("an empty path").steps(), []);
                } else if let Some(name) = direct(names) {
                    let path = found.expect("a path");
                    assert_eq!(show_path(&model, &path), name);
                    assert_eq!(path.steps()[0].unique_by, UniqueBy::DeclaredKey);
                } else {
                    // Every other pair is connected through the one fact table.
                    assert!(
                        matches!(found, Err(PathError::WrongDirection { .. })),
                        "{names:?}"
                    );
                }
            }
        }
    };
    check(
        "tpcds_semantic_model.yaml",
        &[
            ("store_sales_to_date", "store_sales", "date_dim"),
            ("store_sales_to_customer", "store_sales", "customer"),
            ("store_sales_to_item", "store_sales", "item"),
            ("store_sales_to_store", "store_sales", "store"),
        ],
    );
    check(
        "renamed_fields.yaml",
        &[("orders_to_customers", "orders", "customers")],
    );
}

/// The keys of a dataset, as `kind:fields`.
fn keys(model: &ResolvedModel, dataset: &str) -> Vec<String> {
    let id = find(model, dataset);
    let keys = model.keys(id).map(|key| {
        assert_eq!(key.dataset(), id);
        let fields = model.key_fields(key).expect("its fields");
        let names = fields.iter().map(|&field| {
            assert_eq!(field.dataset(), id);
            model.field(field).expect("a field").name().value.as_str()
        });
        let names: Vec<_> = names.collect();
        format!(
            "{:?}:{}",
            model.key_kind(key).expect("its kind"),
            names.join(",")
        )
    });
    keys.collect()
}

#[test]
fn keys_are_listed() {
    let text = document(
        &[
            dataset(
                "all",
                &["a", "b", "c"],
                ", primary_key: [b, a], unique_keys: [[c], [a, c]]",
            ),
            dataset("unique", &["a"], ", unique_keys: [[a]]"),
            dataset("none", &["a"], ""),
        ],
        &[],
    );
    let model = resolved(&text);
    assert_eq!(
        keys(&model, "all"),
        ["Primary:b,a", "Unique:c", "Unique:a,c"]
    );
    assert_eq!(keys(&model, "unique"), ["Unique:a"]);
    assert_eq!(keys(&model, "none"), [""; 0]);

    let other = resolved(&text);
    let id = find(&model, "all");
    assert_eq!(other.keys(id).count(), 0);
    let key = model.keys(id).next().expect("a key");
    assert!(other.key_kind(key).is_none() && other.key_fields(key).is_none());
    assert!(model.clone().key_kind(key).is_some());
}
