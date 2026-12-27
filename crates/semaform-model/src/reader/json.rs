//! A strict RFC 8259 reader that keeps positions.

use std::sync::Arc;

use super::Read;
use super::scalar::{Agreement, number_in_range};
use super::source_map::{MAX_RUNS, Recorder, ScalarSourceMap};
use super::tree::{
    Budget, MapBuilder, Node, NodeKind, NodeRef, ScalarStyle, Text, Weight, out_of_range,
};
use crate::diagnostic::{Code, Diagnostic, Sink, excerpt};
use crate::limits::LoadLimits;
use crate::span::{LineIndex, Span, Spanned};

pub(super) fn read(
    text: &str,
    index: &LineIndex<'_>,
    limits: &LoadLimits,
    sink: &mut Sink,
) -> Read<NodeRef> {
    let mut reader = Reader {
        text,
        offset: text
            .strip_prefix('\u{feff}')
            .map_or(0, |_| '\u{feff}'.len_utf8()),
        depth: 0,
        index,
        budget: Budget::new(limits),
        map_room: MAX_RUNS,
        sink,
    };
    reader.skip_whitespace();
    if reader.peek().is_none() {
        let span = reader.span_from(reader.offset);
        return Err(Diagnostic::error(Code::DocumentCount, span, "the document is empty").into());
    }
    let root = reader.value()?;
    reader.skip_whitespace();
    if reader.peek().is_some() {
        return Err(reader.unexpected("the end of the document"));
    }
    Ok(root)
}

struct Reader<'a> {
    text: &'a str,
    offset: usize,
    /// Collections currently open.
    depth: usize,
    index: &'a LineIndex<'a>,
    budget: Budget,
    map_room: usize,
    sink: &'a mut Sink,
}

impl<'a> Reader<'a> {
    fn rest(&self) -> &'a str {
        self.text.get(self.offset..).unwrap_or_default()
    }

    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.offset).copied()
    }

    fn eat(&mut self, byte: u8) -> bool {
        let found = self.peek() == Some(byte);
        if found {
            self.offset += 1;
        }
        found
    }

    fn skip_whitespace(&mut self) {
        while let Some(b' ' | b'\t' | b'\n' | b'\r') = self.peek() {
            self.offset += 1;
        }
    }

    fn span_from(&self, start: usize) -> Span {
        self.index.span(start, self.offset)
    }

    fn error_at(&self, offset: usize, message: impl Into<String>) -> Box<Diagnostic> {
        Diagnostic::error(Code::Syntax, self.index.span(offset, offset), message).into()
    }

    fn unexpected(&self, expected: &str) -> Box<Diagnostic> {
        let found = match self.rest().chars().next() {
            Some(c) => format!("`{}`", excerpt(c.encode_utf8(&mut [0; 4]))),
            None => "the end of the document".to_owned(),
        };
        self.error_at(self.offset, format!("expected {expected}, found {found}"))
    }

    fn value(&mut self) -> Read<NodeRef> {
        let start = self.offset;
        match self.peek() {
            Some(b'{') => self.object(),
            Some(b'[') => self.array(),
            Some(b'"') => {
                let mut room = self.map_room;
                let (value, map) = self.string(&mut room)?;
                self.map_room = room;
                let span = self.span_from(start);
                self.budget
                    .charge(Weight::scalar(&value), self.depth, span)?;
                let text = value.clone();
                let kind = NodeKind::Str(Text {
                    value,
                    style: ScalarStyle::Json,
                    agreement: Agreement::Same,
                    map,
                });
                Ok(Node::scalar(kind, span, &text))
            }
            Some(b'-' | b'0'..=b'9') => {
                self.number()?;
                let text = self.text.get(start..self.offset).unwrap_or_default();
                let kind = NodeKind::Number {
                    text: text.to_owned(),
                    agreement: Agreement::Same,
                };
                let node = self.scalar(kind, start)?;
                if number_in_range(text) {
                    return Ok(node);
                }
                self.sink.push(out_of_range(node.span, text));
                Ok(Node::scalar(NodeKind::Invalid, node.span, text))
            }
            _ => {
                let agreement = Agreement::Same;
                for (word, kind) in [
                    ("null", NodeKind::Null),
                    (
                        "true",
                        NodeKind::Bool {
                            value: true,
                            agreement,
                        },
                    ),
                    (
                        "false",
                        NodeKind::Bool {
                            value: false,
                            agreement,
                        },
                    ),
                ] {
                    if self.rest().starts_with(word) {
                        self.offset += word.len();
                        return self.scalar(kind, start);
                    }
                }
                Err(self.unexpected("a value"))
            }
        }
    }

    fn scalar(&mut self, kind: NodeKind, start: usize) -> Read<NodeRef> {
        let text = self.text.get(start..self.offset).unwrap_or_default();
        let span = self.span_from(start);
        self.budget.charge(Weight::scalar(text), self.depth, span)?;
        Ok(Node::scalar(kind, span, text))
    }

    /// Charges for a collection and steps over its opening bracket.
    fn open(&mut self) -> Read<()> {
        let span = self.index.span(self.offset, self.offset + 1);
        self.budget.charge(Weight::COLLECTION, self.depth, span)?;
        self.depth += 1;
        self.offset += 1;
        self.skip_whitespace();
        Ok(())
    }

    /// After an item: `true` for a comma, `false` for the closing bracket.
    fn more(&mut self, close: u8, expected: &str) -> Read<bool> {
        self.skip_whitespace();
        if self.eat(b',') {
            self.skip_whitespace();
            return Ok(true);
        }
        if self.eat(close) {
            return Ok(false);
        }
        Err(self.unexpected(expected))
    }

    fn array(&mut self) -> Read<NodeRef> {
        let start = self.offset;
        self.open()?;
        let mut items = Vec::new();
        if !self.eat(b']') {
            loop {
                items.push(self.value()?);
                if !self.more(b']', "`,` or `]`")? {
                    break;
                }
            }
        }
        self.depth -= 1;
        Ok(Node::seq(items, self.span_from(start)))
    }

    fn object(&mut self) -> Read<NodeRef> {
        let start = self.offset;
        self.open()?;
        let mut map = MapBuilder::default();
        if !self.eat(b'}') {
            loop {
                let key_start = self.offset;
                if self.peek() != Some(b'"') {
                    return Err(self.unexpected("a quoted key"));
                }
                let (value, _) = self.string(&mut 0)?;
                let span = self.span_from(key_start);
                self.budget
                    .charge(Weight::scalar(&value), self.depth, span)?;
                self.skip_whitespace();
                if !self.eat(b':') {
                    return Err(self.unexpected("`:`"));
                }
                self.skip_whitespace();
                let node = self.value()?;
                map.insert(Spanned { value, span }, node, self.sink);
                if !self.more(b'}', "`,` or `}`")? {
                    break;
                }
            }
        }
        self.depth -= 1;
        Ok(map.finish(self.span_from(start)))
    }

    fn digits(&mut self) -> Read<()> {
        if !matches!(self.peek(), Some(b'0'..=b'9')) {
            return Err(self.unexpected("a digit"));
        }
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.offset += 1;
        }
        Ok(())
    }

    fn number(&mut self) -> Read<()> {
        self.eat(b'-');
        if !self.eat(b'0') {
            self.digits()?;
        }
        if self.eat(b'.') {
            self.digits()?;
        }
        if self.eat(b'e') || self.eat(b'E') {
            if !self.eat(b'-') {
                self.eat(b'+');
            }
            self.digits()?;
        }
        Ok(())
    }

    /// Reads a string, taking the runs for its source map out of `room`.
    fn string(&mut self, room: &mut usize) -> Read<(Arc<str>, ScalarSourceMap)> {
        let quote = self.offset;
        self.offset += 1;
        let mut decoded = Recorder::new(self.index, 0, *room);
        loop {
            let rest = self.rest();
            let plain = rest
                .find(|c: char| c == '"' || c == '\\' || c < ' ')
                .ok_or_else(|| self.error_at(quote, "this string is never closed"))?;
            decoded.verbatim(rest.get(..plain).unwrap_or_default(), self.offset);
            self.offset += plain;
            match self.peek() {
                Some(b'"') => {
                    self.offset += 1;
                    let whole = self.span_from(quote);
                    let (text, map) = decoded.finish(whole, quote + 1, room);
                    return Ok((text.into(), map));
                }
                Some(b'\\') => {
                    let start = self.offset;
                    let c = self.escape()?;
                    decoded.replaced(c.encode_utf8(&mut [0; 4]), start..self.offset);
                }
                _ => {
                    return Err(self.error_at(
                        self.offset,
                        "control characters must be escaped in a string",
                    ));
                }
            }
        }
    }

    fn escape(&mut self) -> Read<char> {
        let start = self.offset;
        let letter = self.text.as_bytes().get(start + 1).copied();
        self.offset += 2;
        Ok(match letter {
            Some(b'"') => '"',
            Some(b'\\') => '\\',
            Some(b'/') => '/',
            Some(b'b') => '\u{8}',
            Some(b'f') => '\u{c}',
            Some(b'n') => '\n',
            Some(b'r') => '\r',
            Some(b't') => '\t',
            Some(b'u') => {
                let first = self.hex(start)?;
                let code = if (0xd800..0xdc00).contains(&first) {
                    let next = self.offset;
                    let second = if self.eat(b'\\') && self.eat(b'u') {
                        self.hex(next)?
                    } else {
                        0
                    };
                    if (0xdc00..0xe000).contains(&second) {
                        0x10000 + ((first - 0xd800) << 10) + (second - 0xdc00)
                    } else {
                        first
                    }
                } else {
                    first
                };
                char::from_u32(code)
                    .ok_or_else(|| self.error_at(start, "this escape is half of a character"))?
            }
            _ => return Err(self.error_at(start, "unknown escape")),
        })
    }

    fn hex(&mut self, escape: usize) -> Read<u32> {
        let digits = self.rest().get(..4).unwrap_or_default();
        self.offset += 4;
        if digits.len() == 4 && digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            u32::from_str_radix(digits, 16).map_err(|_| self.error_at(escape, "unknown escape"))
        } else {
            Err(self.error_at(escape, "`\\u` needs four hexadecimal digits"))
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::diagnostic::{Code, Report, Sink};
    use crate::limits::LoadLimits;
    use crate::reader::tree::{NodeKind, NodeRef};
    use crate::reader::{Format, read};
    use crate::span::Span;

    fn run(text: &str, limits: &LoadLimits) -> (Option<NodeRef>, Report) {
        let mut sink = Sink::new("test.json", limits);
        let tree = read(text, Format::Json, limits, &mut sink);
        (tree, sink.finish())
    }

    fn parse(text: &str) -> NodeRef {
        let (tree, report) = run(text, &LoadLimits::default());
        assert_eq!(report.diagnostics, [], "{text}");
        tree.expect("a tree")
    }

    /// The only diagnostic's code, line and column, when no tree is returned.
    fn fatal(text: &str, limits: &LoadLimits) -> (Code, u32, u32) {
        let (tree, report) = run(text, limits);
        assert!(tree.is_none(), "{text:.40}");
        let [only] = report.diagnostics.as_slice() else {
            panic!("expected one diagnostic, got {report:?}");
        };
        let start = only.span.expect("a span").start;
        (only.code, start.line, start.column)
    }

    fn string(node: &NodeRef) -> &str {
        match &node.kind {
            NodeKind::Str(text) => &text.value,
            other => panic!("expected a string, got {other:?}"),
        }
    }

    fn corners(span: Span) -> [u32; 4] {
        [
            span.start.line,
            span.start.column,
            span.end.line,
            span.end.column,
        ]
    }

    #[test]
    fn escapes_are_decoded() {
        let tree = parse(r#"{"a":"\ud83d\ude00","b":"x\/y","c":"\u0000\"\\\b\f\n\r\t\u00e9"}"#);
        let entries = tree.entries();
        assert_eq!(string(&entries[0].value), "😀");
        assert_eq!(string(&entries[1].value), "x/y");
        assert_eq!(string(&entries[2].value), "\0\"\\\u{8}\u{c}\n\r\té");
    }

    #[test]
    fn values_have_types_and_spans() {
        let tree = parse("{\n\t\"é\": 1e-7,\n\"b\": [true, false, null, {}, -0]}");
        let entries = tree.entries();
        assert_eq!(&*entries[0].key.value, "é");
        assert_eq!(corners(entries[0].key.span), [2, 2, 2, 5]);
        assert_eq!(corners(entries[0].value.span), [2, 7, 2, 11]);
        assert!(matches!(&entries[0].value.kind, NodeKind::Number { text, .. } if text == "1e-7"));
        assert_eq!(corners(entries[1].value.span), [3, 6, 3, 33]);
        let NodeKind::Seq(items) = &entries[1].value.kind else {
            panic!("expected a sequence");
        };
        assert!(matches!(items[0].kind, NodeKind::Bool { value: true, .. }));
        assert!(matches!(items[1].kind, NodeKind::Bool { value: false, .. }));
        assert!(matches!(items[2].kind, NodeKind::Null));
        assert!(matches!(&items[3].kind, NodeKind::Map { entries, .. } if entries.is_empty()));
        assert!(matches!(&items[4].kind, NodeKind::Number { text, .. } if text == "-0"));
        assert_eq!(corners(tree.span), [1, 1, 3, 34]);
    }

    #[test]
    fn a_byte_order_mark_is_skipped() {
        assert_eq!(corners(parse("\u{feff}[]").span), [1, 1, 1, 3]);
    }

    #[test]
    fn syntax_errors_are_positioned() {
        for (text, line, column) in [
            ("[1,]", 1, 4),
            ("{\"a\":1,}", 1, 8),
            ("{\"a\" 1}", 1, 6),
            ("{a:1}", 1, 2),
            ("[\n// x\n1]", 2, 1),
            ("[NaN]", 1, 2),
            ("[Infinity]", 1, 2),
            ("[nul]", 1, 2),
            ("[01]", 1, 3),
            ("[1.]", 1, 4),
            ("[-]", 1, 3),
            ("[1e]", 1, 4),
            ("[+1]", 1, 2),
            ("['a']", 1, 2),
            (r#"["é\ud83d"]"#, 1, 4),
            (r#"["\ud83d\u0041"]"#, 1, 3),
            (r#"["\ude00"]"#, 1, 3),
            (r#"["\u12g4"]"#, 1, 3),
            (r#"["\ud83d\u12g4"]"#, 1, 9),
            (r#"["\x"]"#, 1, 3),
            ("[\"a\0b\"]", 1, 4),
            ("[\"a\nb\"]", 1, 4),
            ("[] []", 1, 4),
            ("[\"abc", 1, 2),
            ("[1", 1, 3),
            ("{\"a\":", 1, 6),
        ] {
            let limits = LoadLimits::default();
            assert_eq!(fatal(text, &limits), (Code::Syntax, line, column), "{text}");
        }
    }

    #[test]
    fn numbers_out_of_range_are_reported() {
        for text in ["[1e400]".to_owned(), format!("[-{}]", "9".repeat(4301))] {
            let (tree, report) = run(&text, &LoadLimits::default());
            assert!(tree.is_some());
            assert_eq!(report.diagnostics.len(), 1);
            assert_eq!(report.diagnostics[0].code, Code::NumberOutOfRange);
        }
        parse(&format!("[{}, 1e-400]", "9".repeat(4300)));
    }

    #[test]
    fn empty_input_is_not_a_document() {
        for text in ["", " \n\t", "\u{feff}"] {
            let limits = LoadLimits::default();
            assert_eq!(fatal(text, &limits).0, Code::DocumentCount, "{text:?}");
        }
    }

    #[test]
    fn duplicate_keys_keep_the_first_value() {
        let (tree, report) = run(r#"{"a":1,"\u0061":2}"#, &LoadLimits::default());
        let tree = tree.expect("a tree");
        assert_eq!(tree.entries().len(), 1);
        assert!(
            matches!(&tree.entries()[0].value.kind, NodeKind::Number { text, .. } if text == "1")
        );
        let [only] = report.diagnostics.as_slice() else {
            panic!("expected one diagnostic");
        };
        assert_eq!(only.code, Code::DuplicateKey);
        assert_eq!(corners(only.span.unwrap()), [1, 8, 1, 16]);
        assert_eq!(corners(only.related[0].span), [1, 2, 1, 5]);
    }

    #[test]
    fn nesting_is_limited() {
        let nested = |depth: usize| "[".repeat(depth) + &"]".repeat(depth);
        let limits = LoadLimits::default();
        parse(&nested(128));
        assert_eq!(fatal(&nested(129), &limits), (Code::TooDeep, 1, 129));
        let endless = "[".repeat(100_000);
        assert_eq!(fatal(&endless, &limits).0, Code::TooDeep);
    }

    #[test]
    fn nodes_and_text_are_limited() {
        let nodes = LoadLimits::default().with_max_nodes(3);
        assert!(run("[1,2]", &nodes).0.is_some());
        assert_eq!(fatal("[1,2,3]", &nodes), (Code::TooManyNodes, 1, 6));
        assert_eq!(run("[1,2,3]", &nodes).1.diagnostics[0].hint, None);
        assert!(run(r#"{"a":1}"#, &nodes).0.is_some());
        assert_eq!(
            fatal(r#"{"a":1,"b":2}"#, &nodes),
            (Code::TooManyNodes, 1, 8)
        );
        let bytes = LoadLimits::default().with_max_scalar_bytes(4);
        assert!(run(r#"["ab","é"]"#, &bytes).0.is_some());
        assert_eq!(fatal(r#"["ab","éx"]"#, &bytes), (Code::TooManyBytes, 1, 7));
        assert_eq!(fatal("[1e400]", &bytes), (Code::TooManyBytes, 1, 2));
    }

    #[test]
    fn input_size_is_limited() {
        let limits = LoadLimits::default().with_max_input_bytes(4);
        assert!(run("[12]", &limits).0.is_some());
        let (tree, report) = run("[123]", &limits);
        assert!(tree.is_none());
        assert_eq!(report.diagnostics[0].code, Code::InputTooLarge);
        assert_eq!(report.diagnostics[0].span, None);
    }
}
