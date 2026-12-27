//! Builds the positioned tree from `saphyr-parser` events.

use std::collections::HashMap;
use std::sync::Arc;

use saphyr_parser::{Event, Parser, ScalarStyle as ParserStyle, Span as ParserSpan, Tag};

use super::Read;
use super::lookahead::{Lookahead, property_length};
use super::scalar::{Agreement, Resolved, agreement, number_in_range, resolve};
use super::source_map::{MAX_RUNS, ScalarSourceMap, block_text, map_yaml};
use super::tree::{
    Budget, MapBuilder, Node, NodeKind, NodeRef, ScalarStyle, Text, Weight, out_of_range, too_deep,
};
use crate::diagnostic::{Code, Diagnostic, Sink, excerpt};
use crate::limits::LoadLimits;
use crate::span::{LineIndex, Spanned};

/// The parser's own nesting limits are above the largest `max_depth`, but it reads
/// ahead, so it can reach them before the budget sees the nodes.
const NESTING_ERROR: &str = "recursion limit exceeded";

const CORE_TAGS: &str = "tag:yaml.org,2002:";

pub(super) fn read(
    text: &str,
    index: &LineIndex<'_>,
    limits: &LoadLimits,
    sink: &mut Sink,
) -> Read<NodeRef> {
    if let Some((offset, c)) = text.char_indices().find(|(_, c)| !is_printable(*c)) {
        let message = format!(
            "YAML does not allow the character U+{:04X} here",
            u32::from(c)
        );
        let span = index.span(offset, offset + c.len_utf8());
        return Err(Diagnostic::error(Code::Syntax, span, message).into());
    }
    let mut builder = Builder {
        text,
        index,
        budget: Budget::new(limits),
        map_room: MAX_RUNS,
        sink,
        open: Vec::new(),
        anchors: HashMap::new(),
        root: None,
    };
    let mut documents = 0;
    let mut lookahead = Lookahead::default();
    let mut parser = Parser::new_from_str(text);
    while let Some(event) = parser.next_event() {
        let (event, span) = event.map_err(|error| {
            let offset = index.byte_of_char(error.marker().index());
            let span = index.span(offset, offset);
            if error.info() == NESTING_ERROR {
                return too_deep(span, limits);
            }
            Diagnostic::error(Code::Syntax, span, error.info())
        })?;
        let (start, end) = builder.offsets(span);
        if matches!(event, Event::DocumentStart(_)) {
            documents += 1;
            if documents > 1 {
                let message = "a second document starts here, but only one is allowed";
                let span = index.span(start, end);
                return Err(Diagnostic::error(Code::DocumentCount, span, message).into());
            }
        }
        builder.event(event, start, end)?;
        if !builder.open.iter().any(|open| open.flow) {
            lookahead.check(text, end, index, &builder.budget)?;
        }
    }
    builder.root.ok_or_else(|| {
        let span = index.span(text.len(), text.len());
        Diagnostic::error(Code::DocumentCount, span, "the document is empty").into()
    })
}

/// The characters YAML allows without escaping.
fn is_printable(c: char) -> bool {
    matches!(c,
        '\t' | '\n' | '\r' | ' '..='~' | '\u{85}' | '\u{a0}'..='\u{fffd}' | '\u{10000}'..)
}

struct Builder<'a> {
    text: &'a str,
    index: &'a LineIndex<'a>,
    budget: Budget,
    map_room: usize,
    sink: &'a mut Sink,
    open: Vec<Open>,
    /// Finished anchored nodes. `None` while the node is still open.
    anchors: HashMap<usize, Option<NodeRef>>,
    root: Option<NodeRef>,
}

/// A collection whose end has not been read yet.
struct Open {
    anchor: usize,
    /// Byte offset of the first character after any anchor and tag.
    start: usize,
    /// Byte offset of the end of the last child.
    end: usize,
    /// 0-based column of `start`.
    column: usize,
    flow: bool,
    /// The tag was rejected, so the finished node is `Invalid`.
    rejected: bool,
    items: Items,
}

enum Items {
    Seq(Vec<NodeRef>),
    Map {
        map: MapBuilder,
        /// The key waiting for its value.
        key: Option<Key>,
    },
}

enum Key {
    Usable(Spanned<Arc<str>>),
    /// Already reported. The value is read for its own errors, then dropped.
    Dropped,
}

impl<'a> Builder<'a> {
    fn event(&mut self, event: Event<'_>, start: usize, end: usize) -> Read<()> {
        match event {
            Event::Alias(anchor) => self.alias(anchor, start, end),
            Event::Scalar(value, style, anchor, tag) => {
                self.scalar(&value, style, anchor, tag.as_deref(), start, end)
            }
            Event::SequenceStart(anchor, tag) => {
                let items = Items::Seq(Vec::new());
                self.open(items, "seq", anchor, tag.as_deref(), start, end)
            }
            Event::MappingStart(anchor, tag) => {
                let items = Items::Map {
                    map: MapBuilder::default(),
                    key: None,
                };
                self.open(items, "map", anchor, tag.as_deref(), start, end)
            }
            Event::SequenceEnd | Event::MappingEnd => {
                self.close(start);
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// Where the value of the current mapping key starts, if a key is waiting.
    fn after_key(&self) -> Option<usize> {
        let parent = self.open.last()?;
        if !matches!(parent.items, Items::Map { key: Some(_), .. }) {
            return None;
        }
        let rest = self.text.get(parent.end..)?;
        let value = rest.get(separation(rest)..)?.strip_prefix(':')?;
        Some(self.text.len() - value.len() + separation(value))
    }

    /// Whether the next node is a mapping key.
    fn expects_key(&self) -> bool {
        let parent = self.open.last();
        parent.is_some_and(|open| matches!(open.items, Items::Map { key: None, .. }))
    }

    fn offsets(&self, span: ParserSpan) -> (usize, usize) {
        let start = self.index.byte_of_char(span.start.index());
        let end = self.index.byte_of_char(span.end.index());
        (start, end.max(start))
    }

    fn raw(&self, start: usize, end: usize) -> &'a str {
        self.text.get(start..end).unwrap_or_default()
    }

    fn alias(&mut self, anchor: usize, start: usize, end: usize) -> Read<()> {
        let span = self.index.span(start, end);
        let anchored = self.anchors.get(&anchor).cloned().flatten();
        let recursive = anchored.is_none();
        let node = anchored.unwrap_or_else(|| Node::scalar(NodeKind::Invalid, span, ""));
        self.budget
            .charge(node.weight, self.open.len(), span)
            .map_err(|error| match error.code {
                Code::TooManyNodes | Code::TooManyBytes => {
                    Box::new(error.hint("each alias counts as a full copy of its value"))
                }
                _ => error,
            })?;
        if recursive {
            let message = "this alias is inside the value it refers to";
            self.sink
                .push(Diagnostic::error(Code::RecursiveAlias, span, message));
        }
        self.add(node, start, end);
        Ok(())
    }

    fn scalar(
        &mut self,
        value: &str,
        style: ParserStyle,
        anchor: usize,
        tag: Option<&Tag>,
        start: usize,
        end: usize,
    ) -> Read<()> {
        let properties = Properties::find(self.raw(start, end), anchor != 0, tag.is_some());
        let content = start + properties.length;
        let raw = self.raw(content, end);
        let end = content + content_length(raw, style, end == self.text.len());
        let raw = self.raw(content, end);
        let style = scalar_style(style);
        let block = self.open.iter().rev().find(|open| !open.flow);
        let indent = block.map_or(0, |open| open.column);
        // The parser ends a block scalar with a line break even if the document
        // stops before one. YAML does not.
        let written = value
            .strip_suffix('\n')
            .filter(|_| matches!(style, ScalarStyle::Literal | ScalarStyle::Folded))
            .filter(|_| end == self.text.len() && !raw.ends_with(['\n', '\r']));
        let value = match written {
            Some(shorter)
                if block_text(raw, style, indent, self.index).as_deref() == Some(shorter) =>
            {
                shorter
            }
            _ => value,
        };
        let span = self.index.span(content, end);
        self.budget
            .charge(Weight::scalar(value), self.open.len(), span)?;
        let is_key = self.expects_key();
        // The map of a key is only of use if an alias can turn it into a value.
        let room = if is_key && anchor == 0 {
            &mut 0
        } else {
            &mut self.map_room
        };
        let index = self.index;
        let mut map = || map_yaml(raw, style, value, content, indent, index, room);
        let kind = match (tag, style) {
            (None, ScalarStyle::Plain) => plain(value, map),
            (None, _) => string(value, style, Agreement::Same, map()),
            (Some(tag), _) => {
                if let Some(kind) = tagged(value, style, tag, map) {
                    kind
                } else {
                    self.reject_tag(tag, start, &properties, Some(value));
                    NodeKind::Invalid
                }
            }
        };
        // A key that is a number is reported as such, whatever its size.
        let kind = if is_key || in_range(value, &kind, tag) {
            kind
        } else {
            self.sink.push(out_of_range(span, value));
            NodeKind::Invalid
        };
        let node = Node::scalar(kind, span, value);
        if anchor != 0 {
            self.anchors.insert(anchor, Some(node.clone()));
        }
        self.add(node, content, end);
        Ok(())
    }

    fn open(
        &mut self,
        items: Items,
        core_tag: &str,
        anchor: usize,
        tag: Option<&Tag>,
        start: usize,
        end: usize,
    ) -> Read<()> {
        let raw = self.raw(start, end);
        let flow = raw.ends_with(['[', '{']);
        let properties = Properties::find(raw, anchor != 0, tag.is_some());
        let mut content = start + properties.length;
        if matches!(items, Items::Seq(_)) && !flow && properties.length == 0 {
            // The event for a sequence indented like its key comes after the
            // first `-`, so look for the dash from the key.
            content = self.after_key().unwrap_or(content);
        }
        let span = self.index.span(content, end);
        self.budget
            .charge(Weight::COLLECTION, self.open.len(), span)?;
        let rejected = tag.is_some_and(|tag| core_suffix(tag).as_deref() != Some(core_tag));
        if let Some(tag) = tag.filter(|_| rejected) {
            self.reject_tag(tag, start, &properties, None);
        }
        if anchor != 0 {
            self.anchors.insert(anchor, None);
        }
        self.open.push(Open {
            anchor,
            start: content,
            end,
            column: usize::try_from(span.start.column - 1).unwrap_or(0),
            flow,
            rejected,
            items,
        });
        Ok(())
    }

    /// Finishes the innermost collection. `end_event` is where its end event
    /// starts: at the bracket for flow style, at the next token for block style.
    fn close(&mut self, end_event: usize) {
        let Some(open) = self.open.pop() else {
            return;
        };
        let end = if open.flow { end_event + 1 } else { open.end };
        let span = self.index.span(open.start, end);
        let node = match open.items {
            _ if open.rejected => Node::scalar(NodeKind::Invalid, span, ""),
            Items::Seq(items) => Node::seq(items, span),
            Items::Map { map, .. } => map.finish(span),
        };
        if open.anchor != 0 {
            self.anchors.insert(open.anchor, Some(node.clone()));
        }
        self.add(node, open.start, end);
    }

    /// Adds a finished node, written at `start..end`, to the collection around it.
    fn add(&mut self, node: NodeRef, start: usize, end: usize) {
        let Some(parent) = self.open.last_mut() else {
            self.root = Some(node);
            return;
        };
        parent.end = parent.end.max(end);
        match &mut parent.items {
            Items::Seq(items) => items.push(node),
            Items::Map { map, key } => match key.take() {
                Some(Key::Usable(key)) => map.insert(key, node, self.sink),
                Some(Key::Dropped) => {}
                None => {
                    let span = self.index.span(start, end);
                    *key = Some(match check_key(&node) {
                        Ok(Some(value)) => Key::Usable(Spanned { value, span }),
                        Ok(None) => {
                            // Its text is not known, so any key may be missing.
                            map.incomplete = true;
                            Key::Dropped
                        }
                        Err((code, message, hint)) => {
                            map.incomplete |= code == Code::MergeKey;
                            self.sink
                                .push(Diagnostic::error(code, span, message).hint(hint));
                            Key::Dropped
                        }
                    });
                }
            },
        }
    }

    fn reject_tag(&mut self, tag: &Tag, start: usize, found: &Properties, value: Option<&str>) {
        let (from, to) = found.tag;
        let span = self.index.span(start + from, start + to);
        let written = excerpt(self.raw(start + from, start + to));
        let message = match (core_suffix(tag).as_deref(), value) {
            (Some("null" | "bool" | "int" | "float"), Some(value)) => {
                format!("`{}` does not fit the tag `{written}`", excerpt(value))
            }
            _ => format!("the tag `{written}` is not supported here"),
        };
        self.sink
            .push(Diagnostic::error(Code::UnsupportedTag, span, message));
    }
}

/// The anchor and tag written before a node.
struct Properties {
    /// Bytes up to the node's content.
    length: usize,
    /// The tag's byte range, or an empty one.
    tag: (usize, usize),
}

impl Properties {
    fn find(raw: &str, mut anchor: bool, mut tag: bool) -> Self {
        let mut found = Self {
            length: 0,
            tag: (0, 0),
        };
        while anchor || tag {
            let rest = raw.get(found.length..).unwrap_or_default();
            let is_tag = match rest.chars().next() {
                Some('&') if anchor => false,
                Some('!') if tag => true,
                _ => break,
            };
            let length = property_length(rest);
            if is_tag {
                tag = false;
                found.tag = (found.length, found.length + length);
            } else {
                anchor = false;
            }
            found.length += length;
            found.length += separation(raw.get(found.length..).unwrap_or_default());
        }
        found
    }
}

/// The length of the white space and comments that `text` starts with.
pub(super) fn separation(text: &str) -> usize {
    let mut rest = text;
    loop {
        rest = rest.trim_start_matches([' ', '\t', '\n', '\r']);
        if !rest.starts_with('#') {
            return text.len() - rest.len();
        }
        rest = rest.trim_start_matches(|c| c != '\n' && c != '\r');
    }
}

/// How much of `raw` is the scalar itself. The parser's end can lie further on.
fn content_length(raw: &str, style: ParserStyle, at_end: bool) -> usize {
    match style {
        ParserStyle::Plain => raw.len(),
        ParserStyle::SingleQuoted => {
            let mut from = 1;
            while let Some(quote) = raw.get(from..).and_then(|rest| rest.find('\'')) {
                from += quote + 1;
                if !raw.get(from..).is_some_and(|rest| rest.starts_with('\'')) {
                    return from;
                }
                from += 1;
            }
            raw.len()
        }
        ParserStyle::DoubleQuoted => {
            let mut escaped = false;
            for (offset, byte) in raw.bytes().enumerate().skip(1) {
                match byte {
                    _ if escaped => escaped = false,
                    b'\\' => escaped = true,
                    b'"' => return offset + 1,
                    _ => {}
                }
            }
            raw.len()
        }
        ParserStyle::Literal | ParserStyle::Folded => {
            let text = raw.trim_end_matches(' ');
            if text.ends_with(['\n', '\r']) && !at_end {
                // The spaces indent a line that follows the block.
                text.len()
            } else {
                raw.len()
            }
        }
    }
}

fn plain(value: &str, map: impl FnOnce() -> ScalarSourceMap) -> NodeKind {
    let agreement = agreement(value);
    match resolve(value) {
        Resolved::Null => NodeKind::Null,
        Resolved::Bool(value) => NodeKind::Bool { value, agreement },
        Resolved::Int | Resolved::Float => NodeKind::Number {
            text: value.to_owned(),
            agreement,
        },
        Resolved::Str => string(value, ScalarStyle::Plain, agreement, map()),
    }
}

fn scalar_style(style: ParserStyle) -> ScalarStyle {
    match style {
        ParserStyle::Plain => ScalarStyle::Plain,
        ParserStyle::SingleQuoted => ScalarStyle::SingleQuoted,
        ParserStyle::DoubleQuoted => ScalarStyle::DoubleQuoted,
        ParserStyle::Literal => ScalarStyle::Literal,
        ParserStyle::Folded => ScalarStyle::Folded,
    }
}

fn string(value: &str, style: ScalarStyle, agreement: Agreement, map: ScalarSourceMap) -> NodeKind {
    NodeKind::Str(Text {
        value: value.into(),
        style,
        agreement,
        map,
    })
}

/// The value of a scalar with a tag, or `None` if the tag does not allow it.
fn tagged(
    value: &str,
    style: ScalarStyle,
    tag: &Tag,
    map: impl FnOnce() -> ScalarSourceMap,
) -> Option<NodeKind> {
    let resolved = resolve(value);
    match (core_suffix(tag)?.as_str(), resolved) {
        ("str", _) => Some(string(value, style, Agreement::Same, map())),
        ("null", Resolved::Null) => Some(NodeKind::Null),
        ("bool", Resolved::Bool(_)) | ("int", Resolved::Int) => Some(plain(value, map)),
        // Both YAML versions read these as the same decimal number.
        ("float", Resolved::Int | Resolved::Float) if !value.starts_with("0x") => {
            (!value.starts_with("0o")).then(|| NodeKind::Number {
                text: value.to_owned(),
                agreement: Agreement::Same,
            })
        }
        _ => None,
    }
}

/// Whether a scalar that some YAML version reads as a number fits one.
fn in_range(value: &str, kind: &NodeKind, tag: Option<&Tag>) -> bool {
    match kind {
        NodeKind::Number { .. } if tag.and_then(core_suffix).as_deref() == Some("float") => {
            value.parse::<f64>().is_ok_and(f64::is_finite)
        }
        NodeKind::Number { .. } => number_in_range(value),
        NodeKind::Str(text) => text.agreement == Agreement::Same || number_in_range(value),
        _ => true,
    }
}

/// `str` for `!!str`, however the tag is written. `None` for other tags.
fn core_suffix(tag: &Tag) -> Option<String> {
    let full = format!("{}{}", tag.handle, tag.suffix);
    full.strip_prefix(CORE_TAGS).map(str::to_owned)
}

/// The key a node stands for. `Ok(None)` if the node was already reported.
fn check_key(node: &Node) -> Result<Option<Arc<str>>, (Code, String, &'static str)> {
    let quote = "quote the key, without a tag, to make it a string";
    let text = match &node.kind {
        NodeKind::Invalid => return Ok(None),
        NodeKind::Str(text) => text,
        NodeKind::Seq(_) | NodeKind::Map { .. } => {
            let message = "a key must be a string, not a collection".to_owned();
            return Err((Code::InvalidKey, message, "use a plain string as the key"));
        }
        NodeKind::Null | NodeKind::Bool { .. } | NodeKind::Number { .. } => {
            let message = "a key must be a string".to_owned();
            return Err((Code::InvalidKey, message, quote));
        }
    };
    match text.agreement {
        Agreement::Same => Ok(Some(text.value.clone())),
        Agreement::Unsupported if &*text.value == "<<" => Err((
            Code::MergeKey,
            "merge keys (`<<`) are not supported".to_owned(),
            "write the merged keys out in full",
        )),
        Agreement::Differs | Agreement::Unsupported => {
            let key = excerpt(&text.value);
            let message = format!("the key `{key}` is not a string in every YAML version");
            Err((Code::InvalidKey, message, quote))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Write;
    use std::rc::Rc;
    use std::time::{Duration, Instant};

    use proptest::prelude::*;

    use crate::diagnostic::{Code, Report, Sink};
    use crate::limits::LoadLimits;
    use crate::reader::scalar::Agreement;
    use crate::reader::tree::{Node, NodeKind, NodeRef, ScalarStyle};
    use crate::reader::{Format, read};

    fn run(text: &str, limits: &LoadLimits) -> (Option<NodeRef>, Report) {
        let mut sink = Sink::new("test.yaml", limits);
        let tree = read(text, Format::Yaml, limits, &mut sink);
        (tree, sink.finish())
    }

    fn parse(text: &str) -> NodeRef {
        let (tree, report) = run(text, &LoadLimits::default());
        assert_eq!(report.diagnostics, [], "{text}");
        tree.expect("a tree")
    }

    /// A tree and the code, line and column of each diagnostic.
    fn flawed(text: &str) -> (NodeRef, Vec<(Code, u32, u32)>) {
        let (tree, report) = run(text, &LoadLimits::default());
        (tree.expect("a tree"), places(&report))
    }

    fn fatal(text: &str, limits: &LoadLimits) -> (Code, u32, u32) {
        let (tree, report) = run(text, limits);
        assert!(tree.is_none(), "{text:.60}");
        let places = places(&report);
        assert_eq!(places.len(), 1, "{text:.60}");
        places[0]
    }

    fn places(report: &Report) -> Vec<(Code, u32, u32)> {
        let place = |d: &crate::diagnostic::Diagnostic| {
            let start = d.span.expect("a span").start;
            (d.code, start.line, start.column)
        };
        report.diagnostics.iter().map(place).collect()
    }

    fn get<'a>(node: &'a Node, key: &str) -> &'a NodeRef {
        let entry = node.entries().iter().find(|e| &*e.key.value == key);
        &entry.expect("the key").value
    }

    fn string(node: &Node) -> &str {
        match &node.kind {
            NodeKind::Str(text) => &text.value,
            other => panic!("expected a string, got {other:?}"),
        }
    }

    fn items(node: &Node) -> &[NodeRef] {
        match &node.kind {
            NodeKind::Seq(items) => items,
            other => panic!("expected a sequence, got {other:?}"),
        }
    }

    fn source<'a>(text: &'a str, node: &Node) -> &'a str {
        &text[node.span.start.offset..node.span.end.offset]
    }

    #[test]
    fn scalars_get_yaml12_types() {
        let tree = parse("[~, true, 010, 1.5, yes, 'yes', \"\\0\", x]");
        let items = items(&tree);
        assert!(matches!(items[0].kind, NodeKind::Null));
        assert!(matches!(items[1].kind, NodeKind::Bool { value: true, .. }));
        assert!(matches!(
            &items[2].kind,
            NodeKind::Number { text, agreement: Agreement::Differs } if text == "010"
        ));
        assert!(matches!(
            &items[3].kind,
            NodeKind::Number { text, agreement: Agreement::Same } if text == "1.5"
        ));
        let agreement = |node: &Node| match &node.kind {
            NodeKind::Str(text) => (text.agreement, text.style),
            other => panic!("expected a string, got {other:?}"),
        };
        assert_eq!(
            agreement(&items[4]),
            (Agreement::Differs, ScalarStyle::Plain)
        );
        assert_eq!(
            agreement(&items[5]),
            (Agreement::Same, ScalarStyle::SingleQuoted)
        );
        assert_eq!(string(&items[6]), "\0");
        assert_eq!(agreement(&items[7]), (Agreement::Same, ScalarStyle::Plain));
    }

    #[test]
    fn spans_cover_only_the_value() {
        for (text, expected) in [
            ("a: x y  # note\n", "x y"),
            ("a: 'it''s'  # note\n", "'it''s'"),
            ("a: \"q\\\" \" # note\n", "\"q\\\" \""),
            ("a: !!str 12 # note\n", "12"),
            ("a: &x # note\n  'q' # note\n", "'q'"),
            ("a: !<tag:yaml.org,2002:str> q\n", "q"),
            ("a: |2-\n    x\n\n# note\n", "|2-\n    x\n\n"),
            ("a: |\n  x\n # note\nb: 1\n", "|\n  x\n"),
            ("a: &m {b: [1]} # note\n", "{b: [1]}"),
            ("a: &m # note\n  b: 1\n  c: x # note\n", "b: 1\n  c: x"),
            ("a:\n  - 1\n  - 'x' # note\nb: 1\n", "- 1\n  - 'x'"),
            ("a:\n- 1\n- 2\nb: 1\n", "- 1\n- 2"),
            ("a:\n- # note\n  1\n", "- # note\n  1"),
            ("a:\n- - -1\n", "- - -1"),
            ("a:\n  - - -1\n", "- - -1"),
            ("a: &x\n- -1\n", "- -1"),
            ("a: &z\nb: 1\n", ""),
            ("a: |-\n  x  ", "|-\n  x  "),
            ("a: >\n  x  ", ">\n  x  "),
            ("é: &é é\n", "é"),
        ] {
            let tree = parse(text);
            assert_eq!(source(text, &tree.entries()[0].value), expected, "{text}");
        }
        let tree = parse("\u{feff}é: 😀 \nb: x\n");
        let start = tree.entries()[1].value.span.start;
        assert_eq!((start.line, start.column, start.offset), (2, 4, 16));
    }

    #[test]
    fn a_block_scalar_gets_no_line_break_that_was_not_written() {
        for (text, expected) in [
            ("a: |\n  x", "x"),
            ("a: |+\n  x", "x"),
            ("a: |-\n  x", "x"),
            ("a: >\n  x\n  y", "x y"),
            ("a: |\n  x\n", "x\n"),
            ("a: |\n  x\n  ", "x\n"),
            ("a: |\n  x\n    ", "x\n  "),
            ("a: |+\n  x\n\n    ", "x\n\n  "),
        ] {
            assert_eq!(string(get(&parse(text), "a")), expected, "{text:?}");
        }
    }

    #[test]
    fn aliases_share_the_anchored_node() {
        let text = "a: &x {k: v}\nb: *x\nc: [*x, *x]\n";
        let tree = parse(text);
        assert!(Rc::ptr_eq(get(&tree, "a"), get(&tree, "b")));
        assert_eq!(source(text, get(&tree, "b")), "{k: v}");
        assert_eq!(items(get(&tree, "c")).len(), 2);
        assert_eq!(tree.weight.nodes, 5 + 4 * 3);
    }

    #[test]
    fn an_anchor_can_be_redefined() {
        let tree = parse("a: &x 1\nb: *x\nc: &x q\nd: *x\n");
        assert!(matches!(get(&tree, "b").kind, NodeKind::Number { .. }));
        assert_eq!(string(get(&tree, "d")), "q");
    }

    #[test]
    fn an_alias_inside_its_own_anchor_is_invalid() {
        let (tree, found) = flawed("a: &x [*x, 1]\n");
        assert_eq!(found, [(Code::RecursiveAlias, 1, 8)]);
        assert!(matches!(items(get(&tree, "a"))[0].kind, NodeKind::Invalid));
        let limits = LoadLimits::default().with_max_nodes(3);
        assert_eq!(fatal("a: &x [*x]\n", &limits), (Code::TooManyNodes, 1, 8));
    }

    #[test]
    fn long_flow_collections_are_rejected_before_they_are_parsed() {
        // The parser reads all of such a collection before its first event, so it
        // would find the closing brace first.
        let limits = LoadLimits::default().with_max_nodes(50);
        let collections = [
            ("[", "a, "),
            ("{", "a: , "),
            ("- [", "'' "),
            ("? &a !!seq [", "[],"),
            ("- # [\n  - {", ", "),
            ("[", ": "),
            ("- a\n- [", "&a "),
            ("\u{feff}[", "a, "),
            ("a\n...\n[", "a, "),
            ("[:#x, ", "a, "),
            ("[[a]\n:#x, ", "a, "),
            ("[?, ", "a, "),
        ];
        for (start, item) in collections {
            let text = format!("{start}{}}}]", item.repeat(100));
            assert_eq!(fatal(&text, &limits).0, Code::TooManyNodes, "{text}");
        }
        let text = format!("{}{}}}", "[".repeat(200), "a,".repeat(100));
        assert_eq!(fatal(&text, &LoadLimits::default()).0, Code::TooDeep);
        let limits_position = |text, nodes| fatal(text, &limits.with_max_nodes(nodes));
        assert_eq!(
            limits_position("a: [x, y, z]", 3),
            (Code::TooManyNodes, 1, 5)
        );
        assert_eq!(
            limits_position("a: [x, y, z]", 4),
            (Code::TooManyNodes, 1, 8)
        );
        // Scalars can hold any number of indicators.
        let commas = ",[{:;".repeat(100);
        for text in [
            format!("a: x{commas}"),
            format!("- |\n  {commas}"),
            format!("['{commas}''{commas}', \"\\\"{commas}\"] # {commas}"),
            format!("[a # {commas}\n]"),
        ] {
            assert!(run(&text, &limits).0.is_some(), "{text}");
        }
    }

    fn flow_text() -> impl Strategy<Value = String> {
        let leaf = prop::sample::select(vec![
            "a",
            "a b",
            "x,y",
            "'it''s, [ok]'",
            "\"q\\\", {\"",
            "-1",
            "null",
            "''",
            "a#b",
            "b:c",
            "é",
            "'#'",
            "!!str a",
            "!<tag:yaml.org,2002:str> a",
            "x\n  y",
            "a # it's, [\n",
            "-a",
            "?b",
            ":::x",
            ":#x",
            ":x: y",
            "?",
            "-",
        ])
        .prop_map(|leaf| {
            if leaf == "x,y" {
                "xy".to_owned()
            } else {
                leaf.to_owned()
            }
        });
        let comma = prop::sample::select(vec![",", ", ", " , ", ",\n ", ", # c, d\n "]);
        leaf.prop_recursive(4, 40, 5, move |inner| {
            let entry = prop_oneof![
                3 => (0..99, inner.clone()).prop_map(|(n, value)| format!("'k{n}': {value}")),
                1 => (0..99, inner.clone()).prop_map(|(n, value)| format!("? k{n} : {value}")),
                1 => (0..99, inner.clone()).prop_map(|(n, value)| format!("\"k{n}\":{value}")),
                1 => (0..99).prop_map(|n| format!("k{n}:")),
                1 => (0..99).prop_map(|n| format!("k{n}")),
            ];
            prop_oneof![
                (
                    prop::collection::vec(inner, 0..5),
                    comma.clone(),
                    any::<bool>()
                )
                    .prop_map(|(items, comma, trailing)| {
                        let end = if trailing && !items.is_empty() {
                            ","
                        } else {
                            ""
                        };
                        format!("[{}{end}]", items.join(comma))
                    }),
                (prop::collection::vec(entry.clone(), 0..5), comma.clone())
                    .prop_map(|(entries, comma)| format!("{{{}}}", entries.join(comma))),
                (prop::collection::vec(entry, 1..4), comma.clone())
                    .prop_map(|(entries, comma)| format!("[{}]", entries.join(comma))),
            ]
        })
        .boxed()
    }

    proptest! {
        #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::with_cases(4_000) })]

        /// Looking ahead rejects nothing that is within the limits.
        #[test]
        fn a_document_loads_with_limits_that_just_fit(
            start in prop::sample::select(vec!["", "- ", "- - ", "a: ", "? ", "--- ", "- &x ", "- a\n- "]),
            flow in flow_text(),
        ) {
            let text = format!("{start}{flow}");
            let (tree, report) = run(&text, &LoadLimits::default());
            if let Some(tree) = tree.filter(|_| report.diagnostics.is_empty()) {
                let weight = tree.weight;
                let exact = LoadLimits::default()
                    .with_max_nodes(weight.nodes)
                    .with_max_depth(weight.height);
                let (_, report) = run(&text, &exact);
                prop_assert!(report.diagnostics.is_empty(), "{text}\n{report:?}");
                let (_, report) = run(&text, &exact.with_max_nodes(weight.nodes - 1));
                prop_assert_eq!(report.diagnostics[0].code, Code::TooManyNodes);
            }
        }
    }

    #[test]
    fn repeated_and_merge_keys_are_reported() {
        let (tree, found) = flawed("a: 1\nb: 3\n'a': 2\n");
        assert_eq!(found, [(Code::DuplicateKey, 3, 1)]);
        assert_eq!(tree.entries().len(), 2);

        let (tree, found) = flawed("a: &x {k: v}\nb:\n  <<: *x\n  j: 1\n");
        assert_eq!(found, [(Code::MergeKey, 3, 3)]);
        let NodeKind::Map {
            entries,
            incomplete,
            ..
        } = &get(&tree, "b").kind
        else {
            panic!("expected a mapping");
        };
        assert!(*incomplete);
        assert_eq!(entries.len(), 1);
        parse("'<<': 1\n");
    }

    #[test]
    fn keys_must_be_strings_in_both_versions() {
        for text in [
            "on: 1",
            "1: 1",
            "2024-01-01: 1",
            "010: 1",
            "~: 1",
            "? [a]\n: 1",
            "? {a: 1}\n: 1",
            "1_0: 1",
            "1e400: 1",
            "!!float .inf: 1",
            "=: 1",
        ] {
            let (tree, found) = flawed(text);
            assert_eq!(found.len(), 1, "{text}");
            assert_eq!(found[0].0, Code::InvalidKey, "{text}");
            assert_eq!(tree.entries().len(), 0, "{text}");
        }
        for text in ["\"on\": 1", "y: 1", "'1': 1", "? long\n: 1", "!!str 1: 1"] {
            assert_eq!(parse(text).entries().len(), 1, "{text}");
        }
        let tree = parse("a: &k name\nb: {*k : 1}\n");
        assert_eq!(&*get(&tree, "b").entries()[0].key.value, "name");
    }

    #[test]
    fn tags_outside_the_core_schema_are_reported() {
        for text in [
            "a: !custom x",
            "a: !!int abc",
            "a: !!bool yes",
            "a: !!timestamp 2024-01-01",
            "a: !!binary eA==",
            "a: !!seq {b: 1}",
            "a: !!set {b: 1}",
            "a: !!str [b]",
            "a: ! x",
        ] {
            let (tree, found) = flawed(text);
            assert_eq!(found, [(Code::UnsupportedTag, 1, 4)], "{text}");
            assert!(matches!(get(&tree, "a").kind, NodeKind::Invalid), "{text}");
        }
        let tree = parse(
            "a: !!str 12\nb: !!int \"12\"\nc: !!float 1\nd: !!map {}\ne: !!null ''\nf: !!str\n",
        );
        assert_eq!(string(get(&tree, "a")), "12");
        assert!(matches!(get(&tree, "b").kind, NodeKind::Number { .. }));
        assert!(matches!(get(&tree, "c").kind, NodeKind::Number { .. }));
        assert!(matches!(get(&tree, "e").kind, NodeKind::Null));
        assert_eq!(string(get(&tree, "f")), "");
    }

    #[test]
    fn numbers_out_of_range_are_reported() {
        let nines = "9".repeat(400);
        parse(&format!("a: {nines}"));
        parse("a: !!float 1e-400");
        for value in ["1e400", ".nan", "-.INF", "!!float 1e400", "0b_", "1.0e+400"] {
            let (tree, found) = flawed(&format!("a: {value}"));
            assert_eq!(found.len(), 1, "{value}");
            assert_eq!(found[0].0, Code::NumberOutOfRange, "{value}");
            assert!(matches!(get(&tree, "a").kind, NodeKind::Invalid), "{value}");
        }
        for value in [format!("!!float {nines}"), "9".repeat(4301)] {
            let (_, found) = flawed(&format!("a: {value}"));
            assert_eq!(found.len(), 1, "{value}");
            assert_eq!(found[0].0, Code::NumberOutOfRange, "{value}");
        }
        for value in ["'1e400'", "!!str .nan", "\".inf\""] {
            parse(&format!("a: {value}"));
        }
    }

    #[test]
    fn the_hint_for_a_key_works_with_and_without_a_tag() {
        let hint = |text: &str| {
            let (_, report) = run(text, &LoadLimits::default());
            report.diagnostics[0].hint.clone().expect("a hint")
        };
        for text in ["1: a", "!!int 1: a", "!!int '1': a"] {
            assert_eq!(
                hint(text),
                "quote the key, without a tag, to make it a string"
            );
        }
        parse("'1': a");
    }

    #[test]
    fn there_must_be_exactly_one_document() {
        let limits = LoadLimits::default();
        assert_eq!(fatal("", &limits).0, Code::DocumentCount);
        assert_eq!(fatal("# only a comment\n", &limits).0, Code::DocumentCount);
        assert_eq!(
            fatal("a: 1\n---\nb: 2\n", &limits),
            (Code::DocumentCount, 2, 1)
        );
        assert_eq!(fatal("a: 1\n---\n", &limits), (Code::DocumentCount, 2, 1));
        parse("---\na: 1\n...\n");
    }

    #[test]
    fn syntax_errors_are_positioned() {
        let limits = LoadLimits::default();
        assert_eq!(fatal("a: *nope\n", &limits), (Code::Syntax, 1, 4));
        assert_eq!(fatal("a: b: c\n", &limits).0, Code::Syntax);
        assert_eq!(fatal("a: [1\nb: 2\n", &limits).0, Code::Syntax);
        for control in ['\0', '\u{1}', '\u{7f}', '\u{ffff}'] {
            let text = format!("é: x{control}y\n");
            assert_eq!(fatal(&text, &limits), (Code::Syntax, 1, 5), "{control:?}");
        }
    }

    #[test]
    fn alias_expansion_is_limited() {
        let mut text = "a0: &a0 [x, x, x, x, x, x, x, x, x, x]\n".to_owned();
        for level in 1..10 {
            let aliases = vec![format!("*a{}", level - 1); 10].join(", ");
            writeln!(text, "a{level}: &a{level} [{aliases}]").unwrap();
        }
        let start = Instant::now();
        assert_eq!(fatal(&text, &LoadLimits::default()).0, Code::TooManyNodes);
        assert!(start.elapsed() < Duration::from_secs(1));

        let limits = LoadLimits::default().with_max_scalar_bytes(1000);
        let text = format!("a: &x {}\nb: [*x, *x]\n", "y".repeat(400));
        assert_eq!(fatal(&text, &limits), (Code::TooManyBytes, 2, 9));
        let (_, report) = run(&text, &limits);
        let hint = report.diagnostics[0].hint.as_deref();
        assert_eq!(hint, Some("each alias counts as a full copy of its value"));
    }

    #[test]
    fn nesting_is_limited_through_aliases() {
        let limits = LoadLimits::default().with_max_depth(8);
        let mut text = "a0: &a0 [0]\n".to_owned();
        for level in 1..9 {
            writeln!(text, "a{level}: &a{level} [*a{}]", level - 1).unwrap();
        }
        // a7 would hold eight sequences inside the root mapping.
        assert_eq!(fatal(&text, &limits), (Code::TooDeep, 8, 10));
        for text in ["[".repeat(100_000), "- ".repeat(100_000)] {
            assert_eq!(fatal(&text, &LoadLimits::default()).0, Code::TooDeep);
        }
    }
}
