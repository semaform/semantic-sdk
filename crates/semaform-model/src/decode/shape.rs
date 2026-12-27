//! Reads tree nodes as the types a schema position allows.

use std::collections::HashSet;
use std::sync::Arc;

use crate::diagnostic::{Code, Diagnostic, ModelPath, Sink, excerpt};
use crate::model::Member;
use crate::reader::scalar::Agreement;
use crate::reader::tree::{Entry, Node, NodeKind, Text};
use crate::span::Spanned;

/// The hint for an ambiguous value where a string belongs.
pub(super) const QUOTE: &str = "quote it to make it a string";

/// A node and its place in the model.
pub(super) struct At<'n> {
    pub(super) node: &'n Node,
    pub(super) path: ModelPath,
    /// The key can be left out.
    pub(super) optional: bool,
}

/// The keys of a mapping.
pub(super) struct Shape {
    /// What the mapping describes, with an article.
    pub(super) what: &'static str,
    pub(super) required: &'static [&'static str],
    pub(super) optional: &'static [&'static str],
    /// Earlier names and what they are called now.
    pub(super) renamed: &'static [(&'static str, &'static str)],
}

impl Shape {
    fn keys(&self) -> impl Iterator<Item = &'static str> {
        self.required.iter().chain(self.optional).copied()
    }
}

/// A mapping whose keys have been checked.
pub(super) struct Fields<'n> {
    entries: &'n [Entry],
    path: ModelPath,
    required: &'static [&'static str],
    incomplete: bool,
    repeated: &'n HashSet<Arc<str>>,
    /// Keys that an unknown key was probably meant to be.
    misspelled: HashSet<&'static str>,
}

impl<'n> Fields<'n> {
    pub(super) fn get(&self, key: &str) -> Option<At<'n>> {
        let entry = self.entries.iter().find(|entry| &*entry.key.value == key)?;
        Some(At {
            node: &entry.value,
            path: self.path.key(entry.key.value.clone()),
            optional: !self.required.contains(&key),
        })
    }

    /// Whether one of two keys is written first. False if both are absent.
    pub(super) fn is_before(&self, key: &str, other: &str) -> bool {
        let mut keys = self.entries.iter().map(|entry| &*entry.key.value);
        keys.find(|found| *found == key || *found == other) == Some(key)
    }

    /// Whether a key had more than one value, so the one `get` finds is in doubt.
    pub(super) fn is_repeated(&self, key: &str) -> bool {
        self.repeated.contains(key)
    }

    /// Whether `get` tells all there is to know about a key: a missing one was really
    /// left out, and a present one had no other value.
    pub(super) fn is_complete(&self, key: &str) -> bool {
        !self.incomplete && !self.is_repeated(key) && !self.misspelled.contains(key)
    }
}

/// Reads nodes and reports what does not fit. Every method that returns `None`
/// has reported why, or the reader did.
pub(super) struct Decoder<'s> {
    pub(super) sink: &'s mut Sink,
}

impl Decoder<'_> {
    pub(super) fn fields<'n>(&mut self, at: &At<'n>, shape: &Shape) -> Option<Fields<'n>> {
        let NodeKind::Map {
            entries,
            incomplete,
            repeated,
        } = &at.node.kind
        else {
            self.wrong_type(at, "a mapping");
            return None;
        };
        let mut present = HashSet::new();
        for entry in entries {
            present.extend(shape.keys().find(|known| **known == *entry.key.value));
        }
        let mut misspelled = HashSet::new();
        for entry in entries {
            let key = &*entry.key.value;
            if present.contains(key) {
                continue;
            }
            let renamed = shape.renamed.iter().find(|(old, _)| *old == key);
            let suggestion = renamed
                .map(|(_, new)| *new)
                .or_else(|| closest(key, shape.keys()))
                .filter(|known| !present.contains(known));
            let message = format!("unknown key `{}` in {}", excerpt(key), shape.what);
            let mut error = Diagnostic::error(Code::UnknownKey, entry.key.span, message)
                .at(&at.path.key(entry.key.value.clone()));
            if let Some(known) = suggestion {
                misspelled.insert(known);
                error = error.hint(if renamed.is_some() {
                    format!("this key is now called `{known}`")
                } else {
                    format!("did you mean `{known}`?")
                });
            }
            self.sink.push(error);
        }
        let fields = Fields {
            entries,
            path: at.path.clone(),
            required: shape.required,
            incomplete: *incomplete,
            repeated,
            misspelled,
        };
        for key in shape.required {
            if fields.is_complete(key) && fields.get(key).is_none() {
                let message = format!("{} needs the key `{key}`", shape.what);
                self.error(at, Code::MissingKey, message);
            }
        }
        Some(fields)
    }

    pub(super) fn items<'n>(&mut self, at: &At<'n>) -> Option<Vec<At<'n>>> {
        let NodeKind::Seq(items) = &at.node.kind else {
            self.wrong_type(at, "a list");
            return None;
        };
        let item = |(index, node): (usize, &'n std::rc::Rc<Node>)| At {
            node,
            path: at.path.index(index),
            optional: false,
        };
        Some(items.iter().enumerate().map(item).collect())
    }

    /// Like `items`, but at least one is needed.
    pub(super) fn some_items<'n>(&mut self, at: &At<'n>) -> Option<Vec<At<'n>>> {
        let items = self.items(at)?;
        if items.is_empty() {
            self.error(at, Code::Empty, "this list needs at least one entry");
            return None;
        }
        Some(items)
    }

    pub(super) fn text<'n>(&mut self, at: &At<'n>) -> Option<&'n Text> {
        if self.is_ambiguous(at, QUOTE) {
            return None;
        }
        let NodeKind::Str(text) = &at.node.kind else {
            self.wrong_type(at, "a string");
            return None;
        };
        Some(text)
    }

    /// Like `text`, but not empty.
    pub(super) fn some_text<'n>(&mut self, at: &At<'n>) -> Option<&'n Text> {
        let text = self.text(at)?;
        if text.value.is_empty() {
            self.error(at, Code::Empty, "this string must not be empty");
            return None;
        }
        Some(text)
    }

    pub(super) fn string(&mut self, at: &At<'_>) -> Option<Spanned<String>> {
        self.text(at).map(|text| owned(at, text))
    }

    pub(super) fn some_string(&mut self, at: &At<'_>) -> Option<Spanned<String>> {
        self.some_text(at).map(|text| owned(at, text))
    }

    pub(super) fn bool(&mut self, at: &At<'_>) -> Option<bool> {
        if self.is_ambiguous(at, "write `true` or `false`") {
            return None;
        }
        let NodeKind::Bool { value, .. } = at.node.kind else {
            self.wrong_type(at, "`true` or `false`");
            return None;
        };
        Some(value)
    }

    pub(super) fn member<T: Member>(&mut self, at: &At<'_>) -> Option<T> {
        let text = self.text(at)?;
        let members = T::MEMBERS.iter().copied();
        let found = members.clone().find(|member| member.name() == &*text.value);
        if found.is_none() {
            let names: Vec<_> = members.map(|m| format!("`{}`", m.name())).collect();
            let message = format!(
                "`{}` is not one of {}",
                excerpt(&text.value),
                names.join(", ")
            );
            self.error(at, Code::InvalidValue, message);
        }
        found
    }

    pub(super) fn error(&mut self, at: &At<'_>, code: Code, message: impl Into<String>) {
        self.sink
            .push(Diagnostic::error(code, at.node.span, message).at(&at.path));
    }

    /// Reports a scalar that YAML versions read differently.
    pub(super) fn is_ambiguous(&mut self, at: &At<'_>, hint: &str) -> bool {
        let agreement = match &at.node.kind {
            NodeKind::Bool { agreement, .. } | NodeKind::Number { agreement, .. } => *agreement,
            NodeKind::Str(text) => text.agreement,
            _ => Agreement::Same,
        };
        if agreement == Agreement::Same {
            return false;
        }
        let message = "YAML versions disagree on what this unquoted value means";
        self.sink.push(
            Diagnostic::error(Code::AmbiguousScalar, at.node.span, message)
                .at(&at.path)
                .hint(hint),
        );
        true
    }

    pub(super) fn wrong_type(&mut self, at: &At<'_>, expected: &str) {
        let found = match &at.node.kind {
            NodeKind::Invalid => return,
            NodeKind::Null => "null",
            NodeKind::Bool { .. } => "a boolean",
            NodeKind::Number { .. } => "a number",
            NodeKind::Str(_) => "a string",
            NodeKind::Seq(_) => "a list",
            NodeKind::Map { .. } => "a mapping",
        };
        let message = format!("expected {expected}, found {found}");
        let mut error = Diagnostic::error(Code::WrongType, at.node.span, message).at(&at.path);
        if at.optional && matches!(at.node.kind, NodeKind::Null) {
            error = error.hint("omit the key if it has no value");
        }
        self.sink.push(error);
    }
}

fn owned(at: &At<'_>, text: &Text) -> Spanned<String> {
    Spanned {
        value: text.value.as_ref().to_owned(),
        span: at.node.span,
    }
}

/// The known key that `key` is most likely a misspelling of.
fn closest(key: &str, known: impl Iterator<Item = &'static str>) -> Option<&'static str> {
    known
        .filter(|known| known.len().abs_diff(key.len()) <= 2 * MAX_EDITS)
        .map(|known| (edits(key, known), known))
        // Two edits can turn one short word into any other.
        .filter(|(edits, known)| *edits <= MAX_EDITS && edits * 2 <= known.len())
        .min_by_key(|(edits, _)| *edits)
        .map(|(_, known)| known)
}

const MAX_EDITS: usize = 2;

/// Levenshtein distance in characters.
fn edits(from: &str, to: &str) -> usize {
    let mut row: Vec<usize> = (0..=to.chars().count()).collect();
    for (line, a) in from.chars().enumerate() {
        let mut corner = line;
        let mut left = line + 1;
        for (cell, b) in row.iter_mut().skip(1).zip(to.chars()) {
            let replaced = corner + usize::from(a != b);
            corner = *cell;
            left = replaced.min(corner + 1).min(left + 1);
            *cell = left;
        }
        if let Some(first) = row.first_mut() {
            *first = line + 1;
        }
    }
    row.last().copied().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_are_counted_in_characters() {
        for (from, to, expected) in [
            ("", "", 0),
            ("", "abc", 3),
            ("name", "name", 0),
            ("nmae", "name", 2),
            ("descripton", "description", 1),
            ("naméé", "name", 2),
            ("kitten", "sitting", 3),
        ] {
            assert_eq!(edits(from, to), expected, "{from} {to}");
            assert_eq!(edits(to, from), expected, "{to} {from}");
        }
    }

    #[test]
    fn short_keys_need_closer_matches() {
        assert_eq!(closest("id", ["to", "from"].into_iter()), None);
        assert_eq!(closest("tp", ["to", "from"].into_iter()), Some("to"));
        assert_eq!(closest("form", ["to", "from"].into_iter()), Some("from"));
    }
}
