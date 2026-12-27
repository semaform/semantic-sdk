//! Decodes parts whose content the specification leaves open.

use super::Shape;
use super::shape::{At, Decoder, QUOTE};
use crate::diagnostic::{Code, Diagnostic};
use crate::model::{AiContext, Extension, Number, Object, StructuredContext, Value, ValueKind};
use crate::reader::scalar::Agreement;
use crate::reader::tree::{Entry, NodeKind};
use crate::span::Spanned;

const EXTENSION: Shape = Shape {
    what: "an extension",
    required: &["vendor_name", "data"],
    optional: &[],
    renamed: &[],
};

impl Decoder<'_> {
    pub(super) fn extension(&mut self, at: &At<'_>) -> Option<Extension> {
        let fields = self.fields(at, &EXTENSION)?;
        let vendor_name = self.get(&fields, "vendor_name", Self::some_string);
        let data = self.get(&fields, "data", |decoder, at| {
            let NodeKind::Map { entries, .. } = &at.node.kind else {
                decoder.wrong_type(at, "a mapping");
                return None;
            };
            Some(decoder.object(at, entries))
        });
        Some(Extension {
            vendor_name: vendor_name?,
            data: data?,
            span: at.node.span,
        })
    }

    pub(super) fn ai_context(&mut self, at: &At<'_>) -> Option<AiContext> {
        if self.is_ambiguous(at, QUOTE) {
            return None;
        }
        let entries = match &at.node.kind {
            NodeKind::Map { entries, .. } => entries,
            NodeKind::Str(_) => return self.string(at).map(AiContext::Text),
            _ => {
                self.wrong_type(at, "a string or a mapping");
                return None;
            }
        };
        let mut context = StructuredContext {
            instructions: None,
            synonyms: Vec::new(),
            examples: Vec::new(),
            extra: Object::default(),
        };
        for entry in entries {
            let at = child(at, entry);
            match &*entry.key.value {
                "instructions" => context.instructions = self.string(&at),
                "synonyms" => context.synonyms = self.strings(&at),
                "examples" => context.examples = self.strings(&at),
                _ => context.extra.0.extend(self.member_of(&at, entry)),
            }
        }
        Some(AiContext::Structured(context))
    }

    fn object(&mut self, at: &At<'_>, entries: &[Entry]) -> Object {
        let members = entries
            .iter()
            .filter_map(|entry| self.member_of(&child(at, entry), entry));
        Object(members.collect())
    }

    fn member_of(&mut self, at: &At<'_>, entry: &Entry) -> Option<(Spanned<String>, Value)> {
        let key = Spanned {
            value: entry.key.value.as_ref().to_owned(),
            span: entry.key.span,
        };
        Some((key, self.value(at)?))
    }

    /// Reads any value. The depth limit keeps this recursion shallow.
    fn value(&mut self, at: &At<'_>) -> Option<Value> {
        let mut agreement = Agreement::Same;
        let kind = match &at.node.kind {
            NodeKind::Invalid => return None,
            NodeKind::Null => ValueKind::Null,
            NodeKind::Bool { value, .. } => ValueKind::Bool(*value),
            NodeKind::Number { text, agreement: a } => {
                agreement = *a;
                ValueKind::Number(Number(text.clone()))
            }
            NodeKind::Str(text) => {
                agreement = text.agreement;
                ValueKind::String(text.value.as_ref().to_owned())
            }
            NodeKind::Seq(_) => {
                let items = self.items(at)?;
                ValueKind::Array(items.iter().filter_map(|at| self.value(at)).collect())
            }
            NodeKind::Map { entries, .. } => ValueKind::Object(self.object(at, entries)),
        };
        match agreement {
            Agreement::Same => {}
            Agreement::Differs => {
                let message = "YAML versions disagree on what this unquoted value means";
                self.sink.push(
                    Diagnostic::warning(Code::AmbiguousScalar, at.node.span, message)
                        .at(&at.path)
                        .hint("quote it if it is text, or write a plain decimal number"),
                );
            }
            Agreement::Unsupported => {
                let message = "some YAML versions read this unquoted value as a type JSON lacks";
                self.sink.push(
                    Diagnostic::error(Code::NotJson, at.node.span, message)
                        .at(&at.path)
                        .hint(QUOTE),
                );
                return None;
            }
        }
        Some(Value {
            kind,
            span: at.node.span,
            ambiguous: agreement == Agreement::Differs,
        })
    }
}

fn child<'n>(parent: &At<'n>, entry: &'n Entry) -> At<'n> {
    At {
        node: &entry.value,
        path: parent.path.key(entry.key.value.clone()),
        optional: true,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::diagnostic::{Code, PathSegment, Report, Severity};
    use crate::limits::{LoadLimits, LoadOptions};
    use crate::loader::{load_str, load_str_with};
    use crate::model::{AiContext, Extension, Object, SemanticModel, ValueKind};
    use crate::reader::Format;
    use crate::span::Spanned;

    fn document(rest: &str) -> String {
        format!("version: 0.3.0.dev0\nname: shop\ndatasets:\n  - {{name: a, source: b}}\n{rest}\n")
    }

    fn data(value: &str) -> String {
        document(&format!(
            "nonportable_extensions:\n  - vendor_name: acme\n    data: {value}"
        ))
    }

    fn load(text: &str) -> (SemanticModel, Report) {
        let loaded = load_str("test.yaml", text, Format::Yaml).expect(text);
        (loaded.model, loaded.report)
    }

    fn extension(value: &str) -> Extension {
        load(&data(value)).0.nonportable_extensions()[0].clone()
    }

    /// Codes and paths of the errors in `text`.
    fn errors(text: &str) -> Vec<(Code, String)> {
        let error = load_str("test.yaml", text, Format::Yaml).expect_err(text);
        let all = error.report.diagnostics.iter();
        all.map(|d| {
            (
                d.code,
                d.path.as_ref().map(ToString::to_string).unwrap_or_default(),
            )
        })
        .collect()
    }

    fn number<'o>(object: &'o Object, key: &str) -> &'o str {
        match object.get(key).expect(key).kind() {
            ValueKind::Number(number) => number.as_str(),
            other => panic!("expected a number, got {other:?}"),
        }
    }

    #[test]
    fn ambiguous_values_are_kept_and_marked() {
        let (model, report) = load(&data("{retention_days: 010, enabled: yes}"));
        let codes: Vec<_> = report
            .diagnostics
            .iter()
            .map(|d| (d.code, d.severity))
            .collect();
        assert_eq!(codes, [(Code::AmbiguousScalar, Severity::Warning); 2]);
        let path = report.diagnostics[0].path.as_ref().unwrap().to_string();
        assert_eq!(path, "nonportable_extensions[0].data.retention_days");
        let extension = &model.nonportable_extensions()[0];
        assert_eq!(extension.vendor_name().value, "acme");
        assert!(extension.contains_ambiguity());
        let days = extension.data().get("retention_days").unwrap();
        assert!(days.ambiguous());
        let ValueKind::Number(number) = days.kind() else {
            panic!("expected a number");
        };
        assert_eq!((number.as_str(), number.as_i64()), ("010", Some(10)));
        let enabled = extension.data().get("enabled").unwrap();
        assert!(enabled.ambiguous());
        assert!(matches!(enabled.kind(), ValueKind::String(text) if text == "yes"));

        let (model, report) = load(&data("{a: '010', b: [{c: 'yes'}]}"));
        assert_eq!(report, Report::default());
        assert!(!model.nonportable_extensions()[0].contains_ambiguity());
        assert!(extension.data().iter().count() == 2);
        assert!(self::extension("{a: [{b: yes}]}").contains_ambiguity());
    }

    #[test]
    fn omitted_warnings_leave_the_marks() {
        let limits = LoadLimits::default().with_max_warnings(1);
        let options = LoadOptions::with_limits(limits);
        let text = data("{a: yes, b: no}");
        let loaded = load_str_with("a", &text, Format::Yaml, &options).expect("it loads");
        assert_eq!(loaded.report.diagnostics.len(), 1);
        assert_eq!(loaded.report.omitted_warnings, 1);
        let data = loaded.model.nonportable_extensions()[0].data();
        assert!(data.iter().all(|(_, value)| value.ambiguous()));
    }

    #[test]
    fn dates_must_be_quoted() {
        for value in ["2024-01-01", "2024-01-01T00:00:00Z", "="] {
            let path = "nonportable_extensions[0].data.a[0]";
            let text = data(&format!("{{a: [{value}]}}"));
            assert_eq!(errors(&text), [(Code::NotJson, path.to_owned())]);
            let text = document(&format!("ai_context: {{since: {value}}}"));
            assert_eq!(
                errors(&text),
                [(Code::NotJson, "ai_context.since".to_owned())]
            );
            load(&data(&format!("{{a: ['{value}']}}")));
        }
    }

    #[test]
    fn numbers_keep_their_text() {
        let texts = [
            "123456789012345678901234567890",
            "1.00000000000000000001",
            "1e-400",
            "-0.0",
        ];
        for text in texts {
            let json = format!(
                r#"{{"version":"0.3.0.dev0","name":"a","datasets":[{{"name":"a","source":"b"}}],
                "nonportable_extensions":[{{"vendor_name":"v","data":{{"n":{text}}}}}]}}"#
            );
            let model = load_str("a.json", &json, Format::Json)
                .expect("it loads")
                .model;
            assert_eq!(number(model.nonportable_extensions()[0].data(), "n"), text);
        }
        for text in [".nan", "1e400", &"9".repeat(4301)] {
            let codes: Vec<_> = errors(&data(&format!("{{a: {text}}}")));
            assert_eq!(codes.len(), 1);
            assert_eq!(codes[0].0, Code::NumberOutOfRange);
        }
    }

    #[test]
    fn data_must_be_a_mapping_but_can_hold_null() {
        let kept = extension("{b: null, a: {}, c: [1, true, ~]}");
        let keys: Vec<_> = kept
            .data()
            .iter()
            .map(|(key, _)| key.value.as_str())
            .collect();
        assert_eq!(keys, ["b", "a", "c"]);
        assert!(matches!(
            kept.data().get("b").unwrap().kind(),
            ValueKind::Null
        ));
        assert!(extension("{}").data().iter().next().is_none());
        for value in ["null", "[]", "text"] {
            let path = "nonportable_extensions[0].data".to_owned();
            assert_eq!(errors(&data(value)), [(Code::WrongType, path)], "{value}");
        }
        let nameless = document("nonportable_extensions: [{data: {}}]");
        assert_eq!(errors(&nameless)[0].0, Code::MissingKey);
        let extra = document("nonportable_extensions: [{vendor_name: a, data: {}, x: 1}]");
        assert_eq!(errors(&extra)[0].0, Code::UnknownKey);
    }

    #[test]
    fn ai_context_is_text_or_a_mapping() {
        let (model, _) = load(&document("ai_context: hello"));
        assert!(matches!(model.ai_context(), Some(AiContext::Text(text)) if text.value == "hello"));
        let (model, report) = load(&document(
            "ai_context:\n  synonyms: [b, a]\n  tone: {formal: yes}\n  instructions: ''\n  \
             examples: [y, x]",
        ));
        assert_eq!(report.diagnostics.len(), 1);
        let Some(AiContext::Structured(context)) = model.ai_context() else {
            panic!("expected structured context");
        };
        assert_eq!(context.instructions().unwrap().value, "");
        let values = |list: &[Spanned<String>]| -> Vec<String> {
            list.iter().map(|item| item.value.clone()).collect()
        };
        assert_eq!(values(context.synonyms()), ["b", "a"]);
        assert_eq!(values(context.examples()), ["y", "x"]);
        assert_eq!(context.extra().iter().count(), 1);
        assert!(context.contains_ambiguity());

        for (value, code, path) in [
            (
                "{synonyms: [NO]}",
                Code::AmbiguousScalar,
                "ai_context.synonyms[0]",
            ),
            ("{synonyms: hello}", Code::WrongType, "ai_context.synonyms"),
            (
                "{instructions: 1}",
                Code::WrongType,
                "ai_context.instructions",
            ),
            ("[a]", Code::WrongType, "ai_context"),
            ("010", Code::AmbiguousScalar, "ai_context"),
            ("null", Code::WrongType, "ai_context"),
        ] {
            let text = document(&format!("ai_context: {value}"));
            assert_eq!(errors(&text), [(code, path.to_owned())], "{value}");
        }
    }

    #[test]
    fn paths_share_long_keys() {
        let key = "k".repeat(1024 * 1024);
        let items = vec!["yes"; 1000].join(", ");
        let text = data(&format!("\n      ? {key}\n      : [{items}]"));
        let (_, report) = load(&text);
        assert_eq!(report.diagnostics.len(), 1000);
        let long: Vec<_> = report
            .diagnostics
            .iter()
            .map(|d| match &d.path.as_ref().unwrap().segments()[3] {
                PathSegment::Key(key) => key.clone(),
                other => panic!("expected a key, got {other:?}"),
            })
            .collect();
        assert!(long.iter().all(|key| Arc::ptr_eq(key, &long[0])));
    }
}
