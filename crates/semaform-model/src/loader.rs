//! Runs the stages that turn a document into a model.

use std::error::Error;
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;

use crate::SPEC_COMMIT;
use crate::SUPPORTED_VERSION;
use crate::decode::decode;
use crate::diagnostic::{Code, Diagnostic, ModelPath, Report, Severity, Sink, excerpt};
use crate::limits::LoadOptions;
use crate::model::SemanticModel;
use crate::reader::tree::{Node, NodeKind};
use crate::reader::{Format, read, too_large};
use crate::span::{LineIndex, Span};
use crate::validate::check;

/// A model and any warnings about it.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Loaded {
    pub model: SemanticModel,
    pub report: Report,
}

/// Why a document did not load. The report has at least one error.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct LoadError {
    pub report: Report,
}

impl fmt::Display for LoadError {
    /// Writes one line for each error, followed by its hint if it has one, and a last
    /// line if some errors were left out.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let all = self.report.diagnostics.iter();
        for (index, error) in all.filter(|d| d.severity == Severity::Error).enumerate() {
            if index > 0 {
                writeln!(f)?;
            }
            write!(f, "{error}")?;
            if let Some(hint) = &error.hint {
                write!(f, "\n  hint: {hint}")?;
            }
        }
        match self.report.omitted_errors {
            0 => Ok(()),
            1 => write!(f, "\n1 more error"),
            more => write!(f, "\n{more} more errors"),
        }
    }
}

impl Error for LoadError {}

/// Loads a file with the default options. A `.json` file is read as JSON, and any
/// other as YAML.
///
/// # Errors
///
/// Returns every problem found if the file cannot be read or is not a valid model.
pub fn load_path(path: &Path) -> Result<Loaded, LoadError> {
    load_path_with(path, &LoadOptions::default())
}

/// Like [`load_path`], with options.
///
/// # Errors
///
/// Returns every problem found if the file cannot be read or is not a valid model.
pub fn load_path_with(path: &Path, options: &LoadOptions) -> Result<Loaded, LoadError> {
    let source_name = path.display().to_string();
    let is_json = path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("json"));
    let format = if is_json { Format::Json } else { Format::Yaml };
    match read_file(path, options) {
        Ok(text) => load_str_with(&source_name, &text, format, options),
        Err(error) => {
            let mut sink = Sink::new(&source_name, &options.limits);
            sink.push(*error);
            Err(LoadError {
                report: sink.finish(),
            })
        }
    }
}

/// Loads a document from memory with the default options. `source_name` is only
/// used in diagnostics.
///
/// # Errors
///
/// Returns every problem found if the text is not a valid model.
pub fn load_str(source_name: &str, text: &str, format: Format) -> Result<Loaded, LoadError> {
    load_str_with(source_name, text, format, &LoadOptions::default())
}

/// Like [`load_str`], with options.
///
/// # Errors
///
/// Returns every problem found if the text is not a valid model.
pub fn load_str_with(
    source_name: &str,
    text: &str,
    format: Format,
    options: &LoadOptions,
) -> Result<Loaded, LoadError> {
    let mut sink = Sink::new(source_name, &options.limits);
    let model = read(text, format, &options.limits, &mut sink)
        .filter(|root| has_supported_version(root, &mut sink))
        .filter(|root| !has_old_wrapper(root, &mut sink))
        .and_then(|root| {
            let (model, outline) = decode(&root, &mut sink);
            check(&outline, &mut sink);
            model
        });
    let failed = sink.failed();
    let report = sink.finish();
    debug_assert!(failed || model.is_some(), "a failure was not reported");
    match model {
        Some(model) if !failed => Ok(Loaded { model, report }),
        _ => Err(LoadError { report }),
    }
}

/// Reports a document with the supported version whose model is still inside the
/// wrapper that earlier versions had. Nothing else in it is where it should be.
fn has_old_wrapper(root: &Node, sink: &mut Sink) -> bool {
    let find = |key: &str| root.entries().iter().find(|e| &*e.key.value == key);
    let Some(wrapper) = find("semantic_model") else {
        return false;
    };
    let holds_a_model = matches!(wrapper.value.kind, NodeKind::Seq(_) | NodeKind::Map { .. });
    if !holds_a_model || find("datasets").is_some() {
        return false;
    }
    let message = "the model must not be inside `semantic_model`";
    let error = Diagnostic::error(Code::UnknownKey, wrapper.key.span, message);
    let path = ModelPath::default().key("semantic_model");
    sink.push_fatal(error.at(&path).hint(wrapper_hint()));
    true
}

fn wrapper_hint() -> String {
    format!(
        "this loader reads version `{SUPPORTED_VERSION}`, which has no `semantic_model` \
         wrapper; see https://github.com/apache/ossie/blob/{SPEC_COMMIT}/\
         core-spec/spec.md#migrating-earlier-document-shapes"
    )
}

/// Reports a version other than the supported one, and nothing else. Other problems
/// mean little when the document follows a different version.
pub(crate) fn has_supported_version(root: &Node, sink: &mut Sink) -> bool {
    let path = ModelPath::default();
    let incomplete = match &root.kind {
        NodeKind::Map { incomplete, .. } => *incomplete,
        NodeKind::Invalid => return false,
        _ => {
            let message = "expected a mapping at the top of the document";
            sink.push(Diagnostic::error(Code::WrongType, root.span, message).at(&path));
            return false;
        }
    };
    let find = |key: &str| root.entries().iter().find(|e| &*e.key.value == key);
    let (span, path, message) = if let Some(version) = find("version") {
        let written = match &version.value.kind {
            NodeKind::Str(text) if &*text.value == SUPPORTED_VERSION => return true,
            NodeKind::Str(text) => Some(&*text.value),
            NodeKind::Number { text, .. } => Some(text.as_str()),
            NodeKind::Invalid => return false,
            _ => None,
        };
        let message = match written {
            Some(text) => format!("version `{}` is not supported", excerpt(text)),
            None => "the version must be a string".to_owned(),
        };
        (version.value.span, path.key("version"), message)
    } else if incomplete {
        return false;
    } else {
        (root.span, path, "the key `version` is missing".to_owned())
    };
    let hint = if find("semantic_model").is_some() {
        wrapper_hint()
    } else {
        format!("this loader reads version `{SUPPORTED_VERSION}`")
    };
    let error = Diagnostic::error(Code::UnsupportedVersion, span, message);
    sink.clear();
    sink.push(error.at(&path).hint(hint));
    false
}

/// Reads a file without taking in more than the limit allows.
fn read_file(path: &Path, options: &LoadOptions) -> Result<String, Box<Diagnostic>> {
    let failed = |error: io::Error| {
        let message = format!("the file could not be read: {error}");
        Diagnostic::without_span(Code::ReadFailed, message)
    };
    let max = options.limits.max_input_bytes();
    // Opening a pipe or device could block, so look before opening.
    let metadata = fs::metadata(path).map_err(failed)?;
    if !metadata.is_file() {
        return Err(Diagnostic::without_span(Code::ReadFailed, "not a regular file").into());
    }
    if usize::try_from(metadata.len()).map_or(true, |size| size > max) {
        return Err(too_large(&options.limits).into());
    }
    let mut bytes = Vec::new();
    let file = File::open(path).map_err(failed)?;
    file.take(max as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(failed)?;
    if bytes.len() > max {
        return Err(too_large(&options.limits).into());
    }
    String::from_utf8(bytes).map_err(|error| {
        let valid = error.utf8_error().valid_up_to();
        let start = error.as_bytes().get(..valid).unwrap_or_default();
        let start = LineIndex::new(std::str::from_utf8(start).unwrap_or_default()).position(valid);
        let span = Span { start, end: start };
        Diagnostic::error(Code::InvalidUtf8, span, "this is not UTF-8 text")
            .hint("save the file as UTF-8")
            .into()
    })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::time::Instant;

    use super::*;
    use crate::diagnostic::{Code, Diagnostic};
    use crate::growth::assert_near_linear;
    use crate::limits::LoadLimits;
    use crate::model::{
        Cardinality, DataType, DefaultAggregation, DesiredDirection, DialectExpression, Field,
        Metric, Source, SourceText, TimeGranularity,
    };

    const MINIMAL: &str = include_str!("../tests/fixtures/ossie-f04ba81/examples/minimal.yaml");

    const HEAD: &str = "version: 0.3.0.dev0\nname: shop\n";

    fn yaml(text: &str) -> Result<Loaded, LoadError> {
        load_str("test.yaml", text, Format::Yaml)
    }

    fn diagnostics(text: &str) -> Vec<Diagnostic> {
        match yaml(text) {
            Ok(loaded) => loaded.report.diagnostics,
            Err(error) => error.report.diagnostics,
        }
    }

    /// Codes and paths of everything found in `text`.
    fn found(text: &str) -> Vec<(Code, String)> {
        let path = |d: &Diagnostic| d.path.as_ref().map(ToString::to_string).unwrap_or_default();
        diagnostics(text)
            .iter()
            .map(|d| (d.code, path(d)))
            .collect()
    }

    fn only(text: &str) -> Diagnostic {
        let mut all = diagnostics(text);
        assert_eq!(all.len(), 1, "{text}\n{all:#?}");
        all.remove(0)
    }

    /// A document with one dataset whose keys are given, indented by four.
    fn dataset(keys: &str) -> String {
        format!("{HEAD}datasets:\n  - name: orders\n    source: s.orders\n{keys}")
    }

    /// A document with one field, given as a flow mapping without its braces.
    fn field(keys: &str) -> String {
        dataset(&format!("    fields:\n      - {{{keys}}}\n"))
    }

    fn load_field(keys: &str) -> crate::model::Field {
        let loaded = yaml(&field(keys)).expect("it loads");
        loaded.model.datasets()[0].fields()[0].clone()
    }

    #[test]
    fn the_smallest_upstream_model_loads() {
        let loaded = yaml(MINIMAL).expect("it loads");
        assert_eq!(loaded.report, Report::default());
        let model = &loaded.model;
        assert_eq!(model.name().value, "minimal");
        let [orders] = model.datasets() else {
            panic!("expected one dataset");
        };
        let Source::Text(source) = orders.source() else {
            panic!("expected a text source");
        };
        assert_eq!(source.as_str(), "sales.public.orders");
        let key = orders.primary_key().expect("a key");
        assert_eq!(key.fields()[0].value, "order_id");
        assert_eq!(orders.fields()[0].datatype(), Some(DataType::Integer));
        let sql = model.metrics()[0].expression().sql().expect("sql");
        assert_eq!(sql.as_str(), "COUNT(orders.order_id)");
        assert!(sql.has_exact_source_map());
        let count = sql.source_span(0..5).expect("a span");
        assert_eq!(&MINIMAL[count.start.offset..count.end.offset], "COUNT");
        assert_eq!(model.relationships().len(), 0);
    }

    #[test]
    fn only_the_supported_version_loads() {
        for version in [
            "",
            "version: 0.1.1",
            "version: 0.3.0",
            "version: 1.0",
            "version: null",
        ] {
            let error = only(&format!("{version}\nname: []\nnonsense: 1\n"));
            assert_eq!(error.code, Code::UnsupportedVersion, "{version}");
        }
        let wrapped = only("version: 0.1.1\nsemantic_model:\n  - name: 3\n");
        assert_eq!(wrapped.code, Code::UnsupportedVersion);
        let hint = wrapped.hint.expect("a hint");
        assert!(hint.contains("semantic_model"));
        assert!(hint.contains("core-spec/spec.md#migrating-earlier-document-shapes"));
        // Mistakes the reader finds are noise as well.
        for text in [
            "a: 1\na: 2\nversion: 0.1.1",
            "version: 0.1.1\nsemantic_model: [1e400]",
        ] {
            assert_eq!(only(text).code, Code::UnsupportedVersion, "{text}");
        }
        yaml(&MINIMAL.replace("\"0.3.0.dev0\"", "0.3.0.dev0")).expect("it loads");
    }

    #[test]
    fn the_root_must_be_a_mapping() {
        for text in ["- a", "text", "~"] {
            assert_eq!(only(text).code, Code::WrongType, "{text}");
        }
    }

    #[test]
    fn exact_repeats_in_a_key_are_errors() {
        let text = dataset(
            "    primary_key: [order_id, order_id]\n    fields:\n      - {name: order_id, expression: {sql: a}}\n",
        );
        let error = only(&text);
        assert_eq!(error.code, Code::KeyRepeatsField);
        assert_eq!(
            error.path.unwrap().to_string(),
            "datasets[0].primary_key[1]"
        );
        assert_eq!(error.related.len(), 1);
    }

    #[test]
    fn wrong_types_come_with_a_way_out() {
        let sql = "expression: {sql: a}";
        for (keys, code, hint) in [
            (
                "name: a, description: null",
                Code::WrongType,
                "omit the key",
            ),
            ("name: yes", Code::AmbiguousScalar, "quote it"),
            ("name: 2024-01-01", Code::AmbiguousScalar, "quote it"),
            ("name: 010", Code::AmbiguousScalar, "quote it"),
            (
                "name: a, extended_metadata: {hidden: yes}",
                Code::AmbiguousScalar,
                "`true` or `false`",
            ),
        ] {
            let error = only(&field(&format!("{keys}, {sql}")));
            assert_eq!(error.code, code, "{keys}");
            let given = error.hint.expect("a hint");
            assert!(given.contains(hint), "{keys}: {given}");
        }
        for (keys, code) in [
            ("name: [a]", Code::WrongType),
            ("name: 3", Code::WrongType),
            (
                "name: a, extended_metadata: {hidden: 'yes'}",
                Code::WrongType,
            ),
            ("name: a, dimension: 3", Code::WrongType),
            ("name: null", Code::WrongType),
        ] {
            assert_eq!(only(&field(&format!("{keys}, {sql}"))).code, code, "{keys}");
        }
        let required = only(&field(&format!("name: null, {sql}")));
        assert_eq!(required.hint, None);
    }

    #[test]
    fn unknown_keys_get_suggestions() {
        let sql = "name: a, expression: {sql: a}";
        for (keys, hint) in [
            (
                format!("{sql}, custom_extensions: []"),
                "nonportable_extensions",
            ),
            (format!("{sql}, descripton: a"), "description"),
            (
                "name: a, expression: {dialects: []}".into(),
                "nonportable_dialects",
            ),
            ("nmae: a, expression: {sql: a}".into(), "name"),
        ] {
            let error = only(&field(&keys));
            assert_eq!(error.code, Code::UnknownKey, "{keys}");
            assert!(error.hint.expect("a hint").contains(hint), "{keys}");
        }
        for keys in [
            format!("{sql}, extended_metadata: {{desired_direction: neutral}}"),
            format!("{sql}, unrelated: 1"),
        ] {
            let error = only(&field(&keys));
            assert_eq!(error.code, Code::UnknownKey, "{keys}");
            assert_eq!(error.hint, None);
        }
    }

    #[test]
    fn enumerations_list_their_members() {
        let text = field("name: a, expression: {sql: a}")
            + "relationships:\n  - {name: r, from: orders, to: orders, from_columns: [a], \
               to_columns: [a], cardinality: manytoone}\n";
        let error = only(&text);
        assert_eq!(error.code, Code::InvalidValue);
        for member in ["ManyToOne", "OneToOne", "OneToMany"] {
            assert!(error.message.contains(member), "{}", error.message);
        }
        let error = only(&field("name: a, expression: {sql: a}, datatype: integer"));
        assert_eq!(error.code, Code::InvalidValue);
        assert!(error.message.contains("DateTimeTz"));
    }

    #[test]
    fn empty_values_are_errors_where_one_is_needed() {
        use Code::{Empty, EmptyExpression};
        for (text, code, path) in [
            (
                field("name: a, expression: {}"),
                EmptyExpression,
                "datasets[0].fields[0].expression",
            ),
            (
                field("name: a, expression: {nonportable_dialects: []}"),
                Empty,
                "datasets[0].fields[0].expression.nonportable_dialects",
            ),
            (
                field("name: '', expression: {sql: a}"),
                Empty,
                "datasets[0].fields[0].name",
            ),
            (
                field("name: a, expression: {sql: ''}"),
                Empty,
                "datasets[0].fields[0].expression.sql",
            ),
            (
                dataset("    primary_key: []\n"),
                Empty,
                "datasets[0].primary_key",
            ),
            (
                dataset("    unique_keys: []\n"),
                Empty,
                "datasets[0].unique_keys",
            ),
            (
                dataset("    unique_keys: [[]]\n"),
                Empty,
                "datasets[0].unique_keys[0]",
            ),
            (format!("{HEAD}datasets: []\n"), Empty, "datasets"),
        ] {
            assert_eq!(found(&text), [(code, path.to_owned())], "{text}");
        }
        yaml(&dataset("    fields: []\n    metrics: []\n")).expect("it loads");
    }

    #[test]
    fn sources_are_text_or_tables() {
        let source = |source: &str| format!("{HEAD}datasets:\n  - name: a\n    source: {source}\n");
        let loaded = yaml(&source("{kind: table, identifier: [db, a.b]}")).expect("it loads");
        let Source::Table(table) = loaded.model.datasets()[0].source() else {
            panic!("expected a table");
        };
        let parts: Vec<_> = table
            .identifier()
            .iter()
            .map(|p| p.value.as_str())
            .collect();
        assert_eq!(parts, ["db", "a.b"]);
        for (text, code) in [
            ("{kind: query, sql: SELECT 1}", Code::UnsupportedSourceKind),
            ("{identifier: [a]}", Code::MissingKey),
            ("{kind: table}", Code::MissingKey),
            ("{kind: table, identifier: []}", Code::Empty),
            ("{kind: table, identifier: ['']}", Code::Empty),
            ("{kind: table, identifier: [a], other: 1}", Code::UnknownKey),
            ("''", Code::Empty),
            ("[a]", Code::WrongType),
            ("010", Code::AmbiguousScalar),
            ("{kind: yes, identifier: [a]}", Code::AmbiguousScalar),
        ] {
            assert_eq!(only(&source(text)).code, code, "{text}");
        }
    }

    #[test]
    fn dialects_never_stand_in_for_portable_sql() {
        let field = load_field(
            "name: a, expression: {nonportable_dialects: [{dialect: OSSIE_SQL_2026, expression: b}]}",
        );
        assert!(field.expression().sql().is_none());
        let [entry] = field.expression().nonportable_dialects() else {
            panic!("expected one entry");
        };
        assert_eq!(entry.dialect().value, "OSSIE_SQL_2026");
        assert_eq!(entry.expression().as_str(), "b");
        assert!(entry.expression().has_exact_source_map());
    }

    #[test]
    fn dates_are_time_dimensions_unless_told_otherwise() {
        for (keys, expected) in [
            ("datatype: Date", true),
            ("datatype: Time", true),
            ("datatype: DateTime", true),
            ("datatype: DateTimeTz", true),
            ("datatype: Date, dimension: {is_time: false}", false),
            ("datatype: Date, dimension: {}", true),
            ("datatype: Integer", false),
            ("datatype: Integer, dimension: {is_time: true}", true),
            ("label: a", false),
        ] {
            let field = load_field(&format!("name: a, expression: {{sql: a}}, {keys}"));
            assert_eq!(field.is_time(), expected, "{keys}");
        }
    }

    #[test]
    fn metadata_is_kept() {
        let text = field(
            "name: a, expression: {sql: a}, label: L, display_name: D, extended_metadata: \
             {hidden: false, group_labels: [x, y], default_aggregation: none, \
             default_time_granularity: week}",
        ) + "metrics:\n  - {name: m, expression: {sql: b}, extended_metadata: {hidden: true, \
             group_labels: [z], desired_direction: lower_is_better}}\n";
        let model = yaml(&text).expect("it loads").model;
        let field = &model.datasets()[0].fields()[0];
        assert_eq!(field.label().unwrap().value, "L");
        assert_eq!(field.display_name().unwrap().value, "D");
        let metadata = field.extended_metadata();
        assert_eq!(metadata.hidden(), Some(false));
        let labels: Vec<_> = metadata.group_labels().iter().map(|l| &*l.value).collect();
        assert_eq!(labels, ["x", "y"]);
        assert_eq!(
            metadata.default_aggregation(),
            Some(DefaultAggregation::None)
        );
        assert_eq!(
            metadata.default_time_granularity(),
            Some(TimeGranularity::Week)
        );
        let metadata = model.metrics()[0].extended_metadata();
        assert_eq!(metadata.hidden(), Some(true));
        assert_eq!(metadata.group_labels()[0].value, "z");
        assert_eq!(
            metadata.desired_direction(),
            Some(DesiredDirection::LowerIsBetter)
        );
    }

    #[test]
    fn many_similar_unknown_keys_are_quick_to_report() {
        assert_near_linear(80_000, |count| {
            let keys: String = (0x4e00..)
                .filter_map(char::from_u32)
                .take(count)
                .map(|c| format!("\"name{c}\":1,"))
                .collect();
            let text = format!("{{{keys}\"version\":\"{SUPPORTED_VERSION}\"}}");
            let start = Instant::now();
            load_str("a.json", &text, Format::Json).expect_err("it fails");
            start.elapsed()
        });
    }

    #[test]
    fn relationships_default_to_many_to_one() {
        let text = |extra: &str| {
            field("name: id, expression: {sql: id}")
                + "relationships:\n  - name: r\n    from: orders\n    to: orders\n    \
                   from_columns: [id]\n    to_columns: [id]\n"
                + extra
        };
        let one = yaml(&text("")).expect("it loads");
        let relationship = &one.model.relationships()[0];
        assert_eq!(relationship.cardinality(), Cardinality::ManyToOne);
        assert_eq!(relationship.declared_cardinality(), None);
        let one = yaml(&text("    cardinality: OneToOne\n")).expect("it loads");
        let relationship = &one.model.relationships()[0];
        assert_eq!(relationship.cardinality(), Cardinality::OneToOne);
        assert_eq!(
            relationship.declared_cardinality(),
            Some(Cardinality::OneToOne)
        );
    }

    #[test]
    fn dropped_merge_keys_do_not_cause_missing_keys() {
        let text = dataset(
            "    fields:\n      - &f {name: a, expression: {sql: a}}\n      - {<<: *f, name: b}\n",
        );
        assert_eq!(only(&text).code, Code::MergeKey);
        assert_eq!(only("<<: {version: 0.3.0.dev0}").code, Code::MergeKey);
        let codes: Vec<_> = found(&field("name: a, name: b"))
            .into_iter()
            .map(|f| f.0)
            .collect();
        assert_eq!(codes, [Code::MissingKey, Code::DuplicateKey]);
    }

    #[test]
    fn unrelated_mistakes_are_all_reported() {
        let text = "version: 0.3.0.dev0\nname: 3\ndatasets:\n  - name: a\n    source: b\n    \
                    description: [x]\n    fields:\n      - name: c\n        expression: {sql: 1}\n\
                    metrics:\n  - name: m\n";
        assert_eq!(
            found(text),
            [
                (Code::WrongType, "name".to_owned()),
                (Code::WrongType, "datasets[0].description".to_owned()),
                (
                    Code::WrongType,
                    "datasets[0].fields[0].expression.sql".to_owned()
                ),
                (Code::MissingKey, "metrics[0]".to_owned()),
            ]
        );
    }

    #[test]
    fn errors_print_one_line_each() {
        let error = yaml("version: 1\n").expect_err("it fails");
        let text = error.to_string();
        assert!(
            text.starts_with("test.yaml:1:10: error[OSS020]: "),
            "{text}"
        );
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[1].starts_with("  hint: "));
        let error = yaml(&format!("{HEAD}datasets: 1\nmetrics: 1\n")).expect_err("it fails");
        assert_eq!(error.to_string().lines().count(), 2);
    }

    /// A new directory for one test.
    fn directory(test: &str) -> PathBuf {
        let name = format!("semaform-model-{}-{test}", std::process::id());
        let path = std::env::temp_dir().join(name);
        fs::create_dir_all(&path).expect("a directory");
        path
    }

    #[test]
    fn files_are_read_by_extension() {
        let folder = directory("extension");
        let json = include_str!("../tests/fixtures/ossie-f04ba81/examples/minimal.json");
        let path = folder.join("model.JSON");
        fs::write(&path, json).unwrap();
        assert_eq!(
            load_path(&path).expect("it loads").model.name().value,
            "minimal"
        );
        fs::write(&path, MINIMAL).unwrap();
        let error = load_path(&path).expect_err("YAML is not JSON");
        assert_eq!(error.report.diagnostics[0].code, Code::Syntax);
        assert_eq!(
            error.report.diagnostics[0].source,
            path.display().to_string()
        );
        let path = folder.join("model.txt");
        fs::write(&path, MINIMAL).unwrap();
        load_path(&path).expect("it loads as YAML");
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn unreadable_files_are_reported() {
        let folder = directory("unreadable");
        let code = |path: &Path, limit: usize| {
            let limits = LoadLimits::default().with_max_input_bytes(limit);
            let result = load_path_with(path, &LoadOptions::with_limits(limits));
            let mut report = result.expect_err("it fails").report;
            assert_eq!(report.diagnostics.len(), 1);
            let error = report.diagnostics.remove(0);
            (
                error.code,
                error
                    .span
                    .map(|s| (s.start.line, s.start.column, s.start.offset)),
            )
        };
        assert_eq!(code(&folder, 99), (Code::ReadFailed, None));
        assert_eq!(
            code(&folder.join("absent.yaml"), 99),
            (Code::ReadFailed, None)
        );
        let path = folder.join("latin1.yaml");
        fs::write(&path, b"a: \xc3\xa9\nb: \xe9\n").unwrap();
        assert_eq!(code(&path, 99), (Code::InvalidUtf8, Some((2, 4, 9))));
        assert_eq!(code(&path, 10), (Code::InputTooLarge, None));
        assert_eq!(code(&path, 11).0, Code::InvalidUtf8);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn an_old_wrapper_under_the_new_version_gets_one_error() {
        let found = diagnostics("version: 0.3.0.dev0\nsemantic_model:\n  - name: shop\n");
        let [error] = found.as_slice() else {
            panic!("expected one error: {found:#?}");
        };
        assert_eq!(error.code, Code::UnknownKey);
        assert_eq!(error.span.unwrap().start.line, 2);
        assert_eq!(error.path.as_ref().unwrap().to_string(), "semantic_model");
        assert!(error.hint.as_ref().unwrap().contains("#migrating-earlier"));

        // Not a wrapper, so the rest of the document is checked as usual.
        let found = diagnostics("version: 0.3.0.dev0\nsemantic_model: shop\nmetrics: 1\n");
        assert!(
            found.iter().any(|d| d.code == Code::WrongType),
            "{found:#?}"
        );

        // The error that stops the loader is shown even if the report is full.
        let options = LoadOptions::with_limits(
            LoadLimits::default().with_max_errors(std::num::NonZeroUsize::MIN),
        );
        let text = "version: 0.3.0.dev0\nsemantic_model: [{name: a, name: b}]\n";
        let error = load_str_with("test.yaml", text, Format::Yaml, &options).unwrap_err();
        let codes: Vec<_> = error.report.diagnostics.iter().map(|d| d.code).collect();
        assert!(codes.contains(&Code::UnknownKey), "{codes:?}");
    }

    #[test]
    fn messages_show_what_is_invisible() {
        for (keys, shown) in [
            ("a\u{202e}b: 1", "unknown key `a\\u{202e}b`"),
            ("\"a\u{2028}b\": 1", "unknown key `a\\u{2028}b`"),
        ] {
            let message = only(&dataset(&format!("    {keys}\n"))).message;
            assert!(message.starts_with(shown), "{message}");
        }
        let error = load_str("test.json", "[\u{a0}]", Format::Json).expect_err("it fails");
        let message = &error.report.diagnostics[0].message;
        assert!(message.ends_with("found `\\u{a0}`"), "{message}");
    }

    #[test]
    fn a_hint_has_only_names_that_can_be_copied() {
        let hint = |declared: &str, written: &str| {
            let text = format!(
                "{HEAD}datasets:\n  - name: {declared}\n    source: s.a\n    primary_key: [id]\n\
                 relationships:\n  - {{name: r, from: {declared}, to: {written}, \
                 from_columns: [id], to_columns: [id]}}\n"
            );
            let found = diagnostics(&text);
            let unknown = found.iter().find(|it| it.code == Code::UnknownDataset);
            unknown.expect("the dataset is unknown").hint.clone()
        };
        let whole = Some("write `orders`, exactly as it is declared".to_owned());
        assert_eq!(hint("orders", "Orders"), whole);
        let other = Some("write the name exactly as it is declared".to_owned());
        assert_eq!(hint("or\u{ad}ders", "Or\u{ad}ders"), other);
        let long = "a".repeat(100);
        assert_eq!(hint(&long, &long.to_uppercase()), other);
    }

    #[test]
    fn printed_errors_include_their_hints() {
        let error = yaml(&format!("{HEAD}datasets: []\ndescripton: a\n")).unwrap_err();
        let printed = error.to_string();
        let hint = "\n  hint: did you mean `description`?";
        assert!(printed.contains(hint), "{printed}");
    }

    #[test]
    fn looking_up_every_character_of_long_text_is_quick() {
        for unit in ["a + ", "\u{e9} + "] {
            assert_near_linear(100_000, |count| {
                let sql = unit.repeat(count);
                let text = format!(
                    "{HEAD}datasets: [{{name: a, source: b}}]\nmetrics: [{{name: m, expression: {{sql: \"{sql}\"}}}}]\n"
                );
                let loaded = yaml(&text).unwrap();
                let sql = loaded.model.metrics()[0].expression().sql().unwrap();
                let start = Instant::now();
                for (offset, c) in sql.as_str().char_indices() {
                    let span = sql.source_span(offset..offset + c.len_utf8()).unwrap();
                    assert!(text[span.start.offset..].starts_with(c));
                }
                start.elapsed()
            });
        }
    }

    #[test]
    fn a_repeated_declaration_is_the_only_error() {
        let field = |name: &str| format!("{{name: {name}, expression: {{sql: x}}}}");
        let (a, b) = (field("a"), field("b"));
        let dataset = |name: &str, field: &str| {
            format!("  - {{name: {name}, source: s, fields: [{field}]}}\n")
        };
        let to_p =
            "relationships:\n  - {name: r, from: o, to: p, from_columns: [a], to_columns: [b]}\n";
        let o = "datasets:\n  - name: o\n    source: s\n";
        let models = [
            (
                Code::DuplicateKey,
                format!(
                    "datasets:\n{}{}datasets:\n{}{to_p}",
                    dataset("o", &a),
                    dataset("p", &a),
                    dataset("p", &b)
                ),
            ),
            (
                Code::DuplicateKey,
                format!("{o}    primary_key: [b]\n    fields: [{a}]\n    fields: [{b}]\n"),
            ),
            (
                Code::DuplicateKey,
                format!(
                    "{o}    primary_key: [b]\n    fields: [{{name: a, name: b, expression: {{sql: x}}}}]\n"
                ),
            ),
            (
                Code::DuplicateKey,
                format!(
                    "datasets:\n{}datasets:\n{}{to_p}",
                    dataset("o", &a),
                    dataset("p", &b)
                ),
            ),
            (
                Code::DuplicateKey,
                format!(
                    "datasets:\n{}  - {{name: x, name: p, source: s, fields: [{b}]}}\n{to_p}",
                    dataset("o", &a)
                ),
            ),
            (
                Code::DuplicateName,
                format!(
                    "datasets:\n{}{}{}{to_p}",
                    dataset("o", &a),
                    dataset("p", &a),
                    dataset("p", &b)
                ),
            ),
            (
                Code::DuplicateKey,
                format!(
                    "datasets:\n{}{}{}",
                    dataset("o", &a),
                    dataset("p", &b),
                    to_p.replace("to_columns", "to_columns: [b, b], to_columns")
                ),
            ),
            (
                Code::DuplicateKey,
                format!(
                    "datasets:\n{}{}{}",
                    dataset("o", &a),
                    dataset("p", &b),
                    to_p.replace("to: p", "to: q, to: p")
                ),
            ),
            (
                Code::UnsupportedTag,
                format!(
                    "{o}    primary_key: [b]\n    fields: [{{!x name: b, expression: {{sql: x}}}}]\n"
                ),
            ),
        ];
        for (code, model) in models {
            let found = diagnostics(&format!("{HEAD}{model}"));
            let codes: Vec<_> = found.iter().map(|d| d.code).collect();
            assert_eq!(codes, [code], "{model}\n{found:#?}");
        }
    }

    fn texts(model: &SemanticModel) -> Vec<&SourceText> {
        let mut texts = Vec::new();
        let mut expressions: Vec<_> = model.metrics().iter().map(Metric::expression).collect();
        for dataset in model.datasets() {
            if let Source::Text(text) = dataset.source() {
                texts.push(text);
            }
            expressions.extend(dataset.fields().iter().map(Field::expression));
            expressions.extend(dataset.metrics().iter().map(Metric::expression));
        }
        for expression in expressions {
            texts.extend(expression.sql());
            let dialects = expression.nonportable_dialects().iter();
            texts.extend(dialects.map(DialectExpression::expression));
        }
        texts
    }

    #[test]
    fn every_source_map_in_the_fixtures_is_exact() {
        let tests = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests");
        let mut checked = 0;
        for folder in ["fixtures/ossie-f04ba81/examples", "cases"] {
            for entry in fs::read_dir(tests.join(folder)).unwrap() {
                let path = entry.unwrap().path();
                // The other JSON files in `cases` do not load as models.
                let Ok(loaded) = load_path(&path) else {
                    continue;
                };
                for text in texts(&loaded.model) {
                    assert!(text.has_exact_source_map(), "{path:?}: {}", text.as_str());
                    checked += 1;
                }
            }
        }
        assert!(checked > 100, "only {checked} texts");
    }
}
