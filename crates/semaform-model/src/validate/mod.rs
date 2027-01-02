//! Checks across the elements of a model.
//!
//! These work on the outline, so they also run when part of the document could not
//! be read. A check that depends on an unreadable part is skipped.

pub(crate) mod outline;

use std::collections::hash_map::Entry;
use std::collections::{BTreeSet, HashMap};

use crate::decode::repeated_field;
use crate::diagnostic::{Code, Diagnostic, Sink, excerpt};
use crate::model::Cardinality;
use crate::names::{collision_key, reference_key};
use outline::{Named, Outline, OutlineDataset, OutlineKey, OutlineRelationship};

/// Most keys compared with relationship columns. Ordinary models need a few per
/// relationship. Past this, uncovered keys are no longer reported.
const MAX_KEY_COMPARISONS: usize = 1_000_000;

/// Folded field names, sorted.
type FieldSet = BTreeSet<String>;

pub(crate) fn check(outline: &Outline, sink: &mut Sink) {
    let datasets = &outline.datasets;
    let names = datasets.items.iter().filter_map(|d| d.named.as_ref());
    report_repeats(names, Code::DuplicateName, "a dataset", sink);
    let names = outline.relationships.iter().filter_map(|r| r.name.as_ref());
    report_repeats(names, Code::DuplicateName, "a relationship", sink);
    report_repeats(&outline.metrics, Code::DuplicateName, "a metric", sink);

    let checked: Vec<_> = datasets
        .items
        .iter()
        .map(|dataset| Dataset::check(dataset, sink))
        .collect();
    let mut by_name = HashMap::new();
    let mut by_folded_name = HashMap::new();
    for (declared, dataset) in datasets.items.iter().zip(&checked) {
        if let Some(named) = &declared.named {
            by_name
                .entry(&*named.name.value)
                .and_modify(|dataset| *dataset = None)
                .or_insert(Some(dataset));
            by_folded_name
                .entry(collision_key(&named.name.value))
                .or_insert(&*named.name.value);
        }
    }
    let mut relationships = Relationships {
        by_name,
        by_folded_name,
        complete: datasets.complete,
        comparisons_left: MAX_KEY_COMPARISONS,
        sink,
    };
    for relationship in &outline.relationships {
        relationships.check(relationship);
    }
}

fn report_repeats<'o>(
    names: impl IntoIterator<Item = &'o Named>,
    code: Code,
    what: &str,
    sink: &mut Sink,
) {
    let mut seen = HashMap::new();
    for Named { name, path } in names {
        let first = match seen.entry(collision_key(&name.value)) {
            Entry::Vacant(entry) => {
                entry.insert(name.span);
                continue;
            }
            Entry::Occupied(entry) => *entry.get(),
        };
        let message = format!(
            "{what} named `{}` is already declared",
            excerpt(&name.value)
        );
        sink.push(
            Diagnostic::error(code, name.span, message)
                .at(path)
                .related(first, "first declared here")
                .hint("names must differ by more than case and quotes"),
        );
    }
}

/// What relationships need to know about a dataset.
struct Dataset {
    fields: FieldSet,
    fields_complete: bool,
    /// `None` if one of the dataset's keys is in doubt.
    keys: Option<KeyIndex>,
}

impl Dataset {
    fn check(dataset: &OutlineDataset, sink: &mut Sink) -> Self {
        // In the order written. Spans do not show it, because an aliased name has the
        // position of its anchor.
        let (mut first, mut second) = (&dataset.fields.items, &dataset.metrics);
        if dataset.metrics_first {
            (first, second) = (second, first);
        }
        let members = first.iter().chain(second);
        report_repeats(members, Code::DuplicateMember, "a field or metric", sink);

        let names = dataset.fields.items.iter();
        let mut checked = Self {
            fields: names
                .map(|field| reference_key(&field.name.value))
                .collect(),
            fields_complete: dataset.fields.complete,
            keys: None,
        };
        let mut keys = Vec::new();
        let mut sound = dataset.keys_complete;
        if let Some(key) = &dataset.primary_key {
            let fields = checked.key(key, sink);
            sound &= fields.is_some();
            keys.extend(fields);
        }
        let mut unique = HashMap::new();
        for key in &dataset.unique_keys {
            let Some(fields) = checked.key(key, sink) else {
                sound = false;
                continue;
            };
            if let Some(first) = unique.get(&fields) {
                let message = "another unique key already names these fields";
                sink.push(
                    Diagnostic::warning(Code::RedundantUniqueKey, key.span, message)
                        .at(&key.path)
                        .related(*first, "first named here"),
                );
            } else {
                unique.insert(fields, key.span);
            }
        }
        keys.extend(unique.into_keys());
        checked.keys = sound.then(|| KeyIndex::new(keys));
        checked
    }

    /// The fields of a key, if every entry names a declared field.
    fn key(&self, key: &OutlineKey, sink: &mut Sink) -> Option<FieldSet> {
        let mut first = HashMap::new();
        let mut spellings = BTreeSet::new();
        for named in key.fields.iter().flatten() {
            let folded = reference_key(&named.name.value);
            // The decoder has reported entries that repeat an earlier spelling.
            let new_spelling = spellings.insert(&*named.name.value);
            if let Some(first) = first.get(&folded) {
                if new_spelling {
                    sink.push(repeated_field(&named.name, &named.path, *first));
                }
                continue;
            }
            first.insert(folded, named.name.span);
        }
        self.columns(key, Code::UndeclaredKeyField, sink)
    }

    /// The fields a list names, if every entry names a declared one.
    fn columns(&self, list: &OutlineKey, code: Code, sink: &mut Sink) -> Option<FieldSet> {
        let mut fields = FieldSet::new();
        let mut sound = true;
        for named in &list.fields {
            let Some(named) = named else {
                sound = false;
                continue;
            };
            let folded = reference_key(&named.name.value);
            if !self.fields.contains(&folded) {
                sound = false;
                if self.fields_complete {
                    let message = format!(
                        "the dataset declares no field named `{}`",
                        excerpt(&named.name.value)
                    );
                    sink.push(Diagnostic::error(code, named.name.span, message).at(&named.path));
                }
            }
            fields.insert(folded);
        }
        sound.then_some(fields)
    }
}

/// Finds the keys that a set of columns covers.
struct KeyIndex {
    /// Each key, under the field that the fewest other keys have.
    by_rarest_field: HashMap<String, Vec<FieldSet>>,
}

impl KeyIndex {
    fn new(mut keys: Vec<FieldSet>) -> Self {
        // A fixed order spends the same number of comparisons on every load.
        keys.sort_unstable();
        let mut uses: HashMap<String, usize> = HashMap::new();
        for field in keys.iter().flatten() {
            *uses.entry(field.clone()).or_default() += 1;
        }
        let mut by_rarest_field: HashMap<_, Vec<_>> = HashMap::new();
        for key in keys {
            let rarest = key.iter().min_by_key(|field| uses.get(*field)).cloned();
            by_rarest_field
                .entry(rarest.unwrap_or_default())
                .or_default()
                .push(key);
        }
        Self { by_rarest_field }
    }

    /// Whether the columns include every field of some key. `None` if finding out
    /// takes more comparisons than are left.
    fn is_covered_by(&self, columns: &FieldSet, comparisons_left: &mut usize) -> Option<bool> {
        for column in columns {
            for key in self.by_rarest_field.get(column).into_iter().flatten() {
                *comparisons_left = comparisons_left.checked_sub(1)?;
                if key.is_subset(columns) {
                    return Some(true);
                }
            }
        }
        Some(false)
    }
}

struct Relationships<'o> {
    /// `None` if several datasets have the name, so it is unclear which is meant.
    by_name: HashMap<&'o str, Option<&'o Dataset>>,
    /// Declared spellings, to suggest one that differs only in case or quotes.
    by_folded_name: HashMap<String, &'o str>,
    complete: bool,
    comparisons_left: usize,
    sink: &'o mut Sink,
}

impl<'o> Relationships<'o> {
    fn check(&mut self, relationship: &OutlineRelationship) {
        let from = self.dataset(relationship.from.as_ref());
        let to = self.dataset(relationship.to.as_ref());
        let from_columns = relationship.from_columns.as_ref();
        let to_columns = relationship.to_columns.as_ref();
        let mut columns = |dataset: Option<&Dataset>, list: Option<&OutlineKey>| {
            dataset?.columns(list?, Code::UndeclaredColumnField, self.sink)
        };
        let from_fields = columns(from, from_columns);
        let to_fields = columns(to, to_columns);

        let (Some(from_columns), Some(to_columns)) = (from_columns, to_columns) else {
            return;
        };
        let (left, right) = (from_columns.fields.len(), to_columns.fields.len());
        if left != right {
            let message = format!("{right} columns here, but {left} in `from_columns`");
            self.sink.push(
                Diagnostic::error(Code::ColumnCountMismatch, to_columns.span, message)
                    .at(&to_columns.path)
                    .related(from_columns.span, "paired with these by position"),
            );
            return;
        }
        let (from_is_one, to_is_one) = match relationship.cardinality {
            Some(Cardinality::ManyToOne) => (false, true),
            Some(Cardinality::OneToMany) => (true, false),
            Some(Cardinality::OneToOne) => (true, true),
            None => (false, false),
        };
        if from_is_one {
            self.check_covers_key(from, from_fields, from_columns);
        }
        if to_is_one {
            self.check_covers_key(to, to_fields, to_columns);
        }
    }

    fn dataset(&mut self, reference: Option<&Named>) -> Option<&'o Dataset> {
        let Named { name, path } = reference?;
        if let Some(dataset) = self.by_name.get(&*name.value) {
            return *dataset;
        }
        if self.complete {
            let message = format!("no dataset is named `{}`", excerpt(&name.value));
            let mut error = Diagnostic::error(Code::UnknownDataset, name.span, message).at(path);
            if let Some(declared) = self.by_folded_name.get(&collision_key(&name.value)) {
                // Only a name that is shown whole can be copied.
                let shown = excerpt(declared);
                error = error.hint(if shown == *declared {
                    format!("write `{shown}`, exactly as it is declared")
                } else {
                    "write the name exactly as it is declared".to_owned()
                });
            }
            self.sink.push(error);
        }
        None
    }

    fn check_covers_key(
        &mut self,
        dataset: Option<&Dataset>,
        fields: Option<FieldSet>,
        columns: &OutlineKey,
    ) {
        let keys = dataset.and_then(|dataset| dataset.keys.as_ref());
        let (Some(keys), Some(fields)) = (keys, fields) else {
            return;
        };
        if keys.by_rarest_field.is_empty() {
            return;
        }
        if keys.is_covered_by(&fields, &mut self.comparisons_left) == Some(false) {
            let message = "these columns cover no declared key, so they may match several rows";
            self.sink.push(
                Diagnostic::warning(Code::UncoveredKey, columns.span, message).at(&columns.path),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::{FieldSet, KeyIndex};
    use crate::diagnostic::{Code, Diagnostic, Severity};
    use crate::growth::assert_near_linear;
    use crate::loader::load_str;
    use crate::reader::Format;

    /// Orders and customers, with extra text for each and for the model.
    fn model(orders: &str, customers: &str, rest: &str) -> String {
        format!(
            "version: 0.3.0.dev0
name: shop
datasets:
  - name: orders
    source: s.orders
    fields:
      - {{name: id, expression: {{sql: id}}}}
      - {{name: customer_id, expression: {{sql: customer_id}}}}
      - {{name: straße, expression: {{sql: street}}}}
{orders}
  - name: customers
    source: s.customers
    fields:
      - {{name: id, expression: {{sql: id}}}}
      - {{name: region, expression: {{sql: region}}}}
{customers}
{rest}
"
        )
    }

    fn relationship(parts: &str) -> String {
        format!("relationships:\n  - {{name: r, {parts}}}")
    }

    fn check(text: &str) -> Vec<Diagnostic> {
        match load_str("test.yaml", text, Format::Yaml) {
            Ok(loaded) => loaded.report.diagnostics,
            Err(error) => error.report.diagnostics,
        }
    }

    fn found(text: &str) -> Vec<(Code, String)> {
        let path = |d: &Diagnostic| d.path.as_ref().map(ToString::to_string).unwrap_or_default();
        check(text).iter().map(|d| (d.code, path(d))).collect()
    }

    fn only(text: &str) -> Diagnostic {
        let mut all = check(text);
        assert_eq!(all.len(), 1, "{text}\n{all:#?}");
        all.remove(0)
    }

    /// The part of the document that a diagnostic points at, and its path.
    fn place(text: &str, diagnostic: &Diagnostic) -> (String, String) {
        let span = diagnostic.span.expect("a span");
        let path = diagnostic.path.as_ref().expect("a path");
        let written = &text[span.start.offset..span.end.offset];
        (written.to_owned(), path.to_string())
    }

    fn expect(text: &str, code: Code, written: &str, path: &str) -> Diagnostic {
        let diagnostic = only(text);
        assert_eq!(diagnostic.code, code, "{text}");
        assert_eq!(place(text, &diagnostic), (written.into(), path.into()));
        diagnostic
    }

    #[test]
    fn a_sound_model_has_no_findings() {
        let text = model(
            "    primary_key: [ID]\n    unique_keys: [[id, STRASSE], [customer_id]]",
            "    primary_key: [id]",
            &relationship(
                "from: orders, to: customers, from_columns: [CUSTOMER_ID], to_columns: [id]",
            ),
        );
        assert_eq!(check(&text), []);
    }

    #[test]
    fn names_are_unique_in_the_model() {
        let text = model("", "  - {name: '\"Orders\"', source: a}", "");
        let error = expect(
            &text,
            Code::DuplicateName,
            "'\"Orders\"'",
            "datasets[2].name",
        );
        let first = error.related[0].span.start;
        assert_eq!((first.line, first.column), (4, 11));

        let metrics = "metrics:\n  - {name: STRASSE, expression: {sql: a}}\n  - {name: straße, \
                       expression: {sql: a}}\n  - {name: strasse, expression: {sql: a}}";
        let text = model("", "", metrics);
        assert_eq!(
            found(&text),
            [
                (Code::DuplicateName, "metrics[1].name".to_owned()),
                (Code::DuplicateName, "metrics[2].name".to_owned()),
            ]
        );
        let first: Vec<_> = check(&text).iter().map(|d| d.related[0].span).collect();
        assert_eq!(first[0], first[1]);

        let join = "from: orders, to: customers, from_columns: [id], to_columns: [id]";
        let text = model(
            "",
            "",
            &format!("{}\n  - {{name: R, {join}}}", relationship(join)),
        );
        expect(&text, Code::DuplicateName, "R", "relationships[1].name");
        // Different kinds of elements can share a name.
        let text = model("", "", "metrics: [{name: orders, expression: {sql: a}}]");
        assert_eq!(check(&text), []);
    }

    #[test]
    fn fields_and_metrics_share_a_namespace() {
        let text = model("    metrics: [{name: ID, expression: {sql: a}}]", "", "");
        let error = expect(
            &text,
            Code::DuplicateMember,
            "ID",
            "datasets[0].metrics[0].name",
        );
        assert_eq!(error.related[0].span.start.line, 7);
        let text = model("      - {name: Id, expression: {sql: a}}", "", "");
        expect(
            &text,
            Code::DuplicateMember,
            "Id",
            "datasets[0].fields[3].name",
        );
    }

    #[test]
    fn keys_name_each_declared_field_once() {
        let text = model("    primary_key: [straße, STRASSE]", "", "");
        let error = expect(
            &text,
            Code::KeyRepeatsField,
            "STRASSE",
            "datasets[0].primary_key[1]",
        );
        assert_eq!(error.related.len(), 1);
        let text = model("    primary_key: [id, id]", "", "");
        expect(
            &text,
            Code::KeyRepeatsField,
            "id",
            "datasets[0].primary_key[1]",
        );
        let text = model("    unique_keys: [[id], [id, nope]]", "", "");
        expect(
            &text,
            Code::UndeclaredKeyField,
            "nope",
            "datasets[0].unique_keys[1][1]",
        );
        let text = model("    primary_key: ['']", "", "");
        expect(
            &text,
            Code::UndeclaredKeyField,
            "''",
            "datasets[0].primary_key[0]",
        );
        // Quotes are part of the name in a reference.
        let text = model("    primary_key: ['\"id\"']", "", "");
        assert_eq!(only(&text).code, Code::UndeclaredKeyField);

        let text = model("    primary_key: [null, missing, id, id, ID]", "", "");
        let codes: Vec<_> = found(&text).into_iter().map(|f| f.0).collect();
        assert_eq!(
            codes,
            [
                Code::WrongType,
                Code::UndeclaredKeyField,
                Code::KeyRepeatsField,
                Code::KeyRepeatsField,
            ]
        );
    }

    #[test]
    fn a_declaration_repeated_through_an_alias_is_a_repeat() {
        let text =
            model("", "", "").replace("  - name: orders", "  - &d\n    name: orders") + "  - *d\n";
        expect(&text, Code::DuplicateName, "orders", "datasets[2].name");
        let text = model(
            "      - &f {name: x, expression: {sql: a}}\n      - *f",
            "",
            "",
        );
        expect(
            &text,
            Code::DuplicateMember,
            "x",
            "datasets[0].fields[4].name",
        );
        let text = model("", "", "metrics: [&m {name: x, expression: {sql: a}}, *m]");
        expect(&text, Code::DuplicateName, "x", "metrics[1].name");
    }

    #[test]
    fn the_first_declaration_is_the_one_written_first() {
        let text = model("", "", "").replace(
            "    fields:\n      - {name: id, expression: {sql: id}}\n      - {name: region",
            "    metrics: [{name: REGION, expression: {sql: a}}]\n    fields:\n      - {name: region",
        );
        let error = expect(
            &text,
            Code::DuplicateMember,
            "region",
            "datasets[1].fields[0].name",
        );
        assert_eq!(&text[error.related[0].span.start.offset..][..6], "REGION");
    }

    #[test]
    fn a_shared_member_is_repeated_where_it_is_used_last() {
        let extra = "    metrics: [&m {name: x, expression: {sql: a}}]\n    fields: [*m]\n";
        let text = format!(
            "version: 0.3.0.dev0\nname: shop\ndatasets:\n  - name: orders\n    source: a\n{extra}"
        );
        expect(
            &text,
            Code::DuplicateMember,
            "x",
            "datasets[0].fields[0].name",
        );
    }

    #[test]
    fn coverage_does_not_depend_on_the_order_of_keys() {
        let set = |names: [&str; 2]| names.map(str::to_owned).into_iter().collect::<FieldSet>();
        let pairs = [
            ["a", "b"],
            ["a", "c"],
            ["b", "c"],
            ["a", "d"],
            ["b", "d"],
            ["c", "d"],
        ];
        let keys: Vec<_> = pairs.map(set).to_vec();
        let backwards = keys.iter().rev().cloned().collect();
        let (one, other) = (KeyIndex::new(keys.clone()), KeyIndex::new(backwards));
        for budget in 0..4 {
            for columns in &keys {
                let (mut left, mut also_left) = (budget, budget);
                assert_eq!(
                    one.is_covered_by(columns, &mut left),
                    other.is_covered_by(columns, &mut also_left)
                );
                assert_eq!(left, also_left);
            }
        }
    }

    #[test]
    fn unique_keys_should_differ() {
        let text = model(
            "    unique_keys: [[id, customer_id], [CUSTOMER_ID, id]]",
            "",
            "",
        );
        let warning = expect(
            &text,
            Code::RedundantUniqueKey,
            "[CUSTOMER_ID, id]",
            "datasets[0].unique_keys[1]",
        );
        assert_eq!(warning.severity, Severity::Warning);
        assert_eq!(warning.related.len(), 1);
        let text = model("    unique_keys: [[nope], [nope]]", "", "");
        let codes: Vec<_> = found(&text).into_iter().map(|f| f.0).collect();
        assert_eq!(codes, [Code::UndeclaredKeyField; 2]);
    }

    #[test]
    fn relationships_name_declared_datasets() {
        let join = |from: &str, to: &str| {
            let columns = "from_columns: [id], to_columns: [id]";
            model(
                "",
                "",
                &relationship(&format!("from: {from}, to: {to}, {columns}")),
            )
        };
        let text = join("Orders", "customers");
        let error = expect(
            &text,
            Code::UnknownDataset,
            "Orders",
            "relationships[0].from",
        );
        assert!(error.hint.expect("a hint").contains("`orders`"));
        let text = join("orders", "nope");
        let error = expect(&text, Code::UnknownDataset, "nope", "relationships[0].to");
        assert_eq!(error.hint, None);
        assert_eq!(check(&join("orders", "orders")), []);
    }

    #[test]
    fn relationship_columns_are_declared_and_paired() {
        let join = |from: &str, to: &str| {
            let parts =
                format!("from: orders, to: customers, from_columns: {from}, to_columns: {to}");
            model("", "", &relationship(&parts))
        };
        let text = join("[id, nope]", "[id, region]");
        expect(
            &text,
            Code::UndeclaredColumnField,
            "nope",
            "relationships[0].from_columns[1]",
        );
        let text = join("[id]", "[customer_id]");
        expect(
            &text,
            Code::UndeclaredColumnField,
            "customer_id",
            "relationships[0].to_columns[0]",
        );
        let text = join("[id]", "[id, region]");
        let error = expect(
            &text,
            Code::ColumnCountMismatch,
            "[id, region]",
            "relationships[0].to_columns",
        );
        assert_eq!(error.related.len(), 1);
        let codes: Vec<_> = found(&join("[id, 1]", "[id]"))
            .into_iter()
            .map(|f| f.0)
            .collect();
        assert_eq!(codes, [Code::WrongType, Code::ColumnCountMismatch]);
        // A column can be used twice.
        assert_eq!(check(&join("[id, id]", "[id, region]")), []);
    }

    #[test]
    fn the_one_side_should_cover_a_key() {
        let join = |cardinality: &str, from: &str, to: &str| {
            let parts = format!(
                "from: orders, to: customers, from_columns: {from}, to_columns: {to}{cardinality}"
            );
            model(
                "    primary_key: [id]",
                "    primary_key: [id]\n    unique_keys: [[region, id]]",
                &relationship(&parts),
            )
        };
        let paths = |text: &str| -> Vec<String> {
            let all = found(text);
            assert!(
                all.iter().all(|(code, _)| *code == Code::UncoveredKey),
                "{all:?}"
            );
            all.into_iter().map(|(_, path)| path).collect()
        };
        let (from, to) = (
            "relationships[0].from_columns",
            "relationships[0].to_columns",
        );
        let loose = ("[customer_id]", "[region]");
        assert_eq!(paths(&join("", loose.0, loose.1)), [to]);
        assert_eq!(
            paths(&join(", cardinality: ManyToOne", loose.0, loose.1)),
            [to]
        );
        assert_eq!(
            paths(&join(", cardinality: OneToMany", loose.0, loose.1)),
            [from]
        );
        assert_eq!(
            paths(&join(", cardinality: OneToOne", loose.0, loose.1)),
            [from, to]
        );
        assert_eq!(
            only(&join("", loose.0, loose.1)).severity,
            Severity::Warning
        );
        // More columns than the key needs still cover it.
        assert_eq!(
            paths(&join("", "[id, customer_id]", "[region, ID]")),
            [""; 0]
        );
        // A unique key counts without a primary key.
        for (to, expected) in [("[id, region]", 0), ("[region, customer_id]", 1)] {
            let parts = format!(
                "from: customers, to: orders, from_columns: [id, region], to_columns: {to}"
            );
            let field = "      - {name: region, expression: {sql: a}}\n";
            let keys = format!("{field}    unique_keys: [[region, id]]");
            assert_eq!(
                paths(&model(&keys, "", &relationship(&parts))).len(),
                expected
            );
        }
        // Without keys there is nothing to compare with.
        let parts = "from: orders, to: customers, from_columns: [id], to_columns: [region]";
        assert_eq!(check(&model("", "", &relationship(parts))), []);
    }

    #[test]
    fn one_mistake_gives_one_diagnostic() {
        let join = |to: &str, extra: &str| {
            relationship(&format!(
                "from: orders, to: {to}, from_columns: [customer_id], to_columns: [region]{extra}"
            ))
        };
        let key = "    primary_key: [other]";
        for (text, code) in [
            // A field with a mistake elsewhere still counts as declared.
            (
                model(
                    &format!(
                        "      - {{name: other, expression: {{sql: a}}, datatype: int}}\n{key}"
                    ),
                    "",
                    "",
                ),
                Code::InvalidValue,
            ),
            // The unreadable name could be the one the key means.
            (
                model(
                    &format!("      - {{name: 3, expression: {{sql: a}}}}\n{key}"),
                    "",
                    "",
                ),
                Code::WrongType,
            ),
            (
                model(&format!("      - other\n{key}"), "", ""),
                Code::WrongType,
            ),
            (model("", key, &join("nope", "")), Code::UndeclaredKeyField),
            (model("", "", &join("nope", "")), Code::UnknownDataset),
            (
                model(
                    "",
                    "    primary_key: [id]",
                    &join("customers", ", cardinality: many"),
                ),
                Code::InvalidValue,
            ),
            (
                model("", "    primary_key: id", &join("customers", "")),
                Code::WrongType,
            ),
            (
                model("", "    unique_keys: [[id], id]", &join("customers", "")),
                Code::WrongType,
            ),
            (
                model("", "  - {name: 3, source: a}", &join("other", "")),
                Code::WrongType,
            ),
            (
                model("", "    source: again", &join("customers", "")),
                Code::DuplicateKey,
            ),
        ] {
            let expected = if text.contains("nope") && text.contains("[other]") {
                vec![code, Code::UnknownDataset]
            } else {
                vec![code]
            };
            let codes: Vec<_> = found(&text).into_iter().map(|f| f.0).collect();
            assert_eq!(codes, expected, "{text}");
        }
        let misspelled = model("", "", "").replace("    fields:", "    feilds:");
        let keyed = misspelled.replace("s.orders\n", "s.orders\n    primary_key: [id]\n");
        let codes: Vec<_> = found(&keyed).into_iter().map(|f| f.0).collect();
        assert_eq!(codes, [Code::UnknownKey; 2]);
    }

    #[test]
    fn many_keys_and_relationships_are_quick_to_check() {
        use std::fmt::Write;
        assert_near_linear(10_000, |count| {
            let mut fields = String::new();
            let mut keys = String::new();
            let mut joins = String::from("relationships:\n");
            for n in 0..count {
                writeln!(fields, "      - {{name: f{n}, expression: {{sql: a}}}}").unwrap();
                write!(keys, "[id, f{n}],").unwrap();
                writeln!(
                    joins,
                    "  - {{name: r{n}, from: orders, to: orders, from_columns: [id], to_columns: [id]}}"
                )
                .unwrap();
            }
            let text = model(&format!("{fields}    unique_keys: [{keys}]"), "", &joins);
            let start = Instant::now();
            let report = load_str("test.yaml", &text, Format::Yaml)
                .expect("it loads")
                .report;
            assert_eq!(report.diagnostics.len() + report.omitted_warnings, count);
            start.elapsed()
        });
    }
}
