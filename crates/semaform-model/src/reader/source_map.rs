//! Maps decoded scalar text back to the document.
//!
//! The YAML parser reports only decoded text and an overall span. This module
//! decodes the raw text again, following YAML 1.2.2 sections 6.5, 7.3 and 8.1, and
//! notes where each piece came from. If the result differs from the parser's, the
//! map falls back to the whole scalar.

use std::ops::Range;
use std::sync::Arc;

use super::tree::ScalarStyle;
use crate::span::{LineIndex, Position, Span};

/// Most runs kept for one document. This bounds the memory maps can take, since
/// every two-byte escape needs a run of its own.
pub(crate) const MAX_RUNS: usize = 1_000_000;

/// Most bytes in a run with characters of several bytes.
const LONGEST_RUN: usize = 256;

#[derive(Clone, Debug)]
pub(crate) struct ScalarSourceMap {
    /// Runs in order, covering the decoded text. Empty when not exact.
    runs: Arc<[Run]>,
    whole: Span,
    /// Where the text would go if there is none.
    content: Position,
    exact: bool,
}

/// Decoded bytes that came from one piece of source.
#[derive(Clone, Debug)]
struct Run {
    decoded: Range<usize>,
    source: Span,
    /// Copied as written, without a line break. Other runs are one unit.
    verbatim: bool,
}

impl ScalarSourceMap {
    /// The smallest source range that produced these bytes of `text`, which must
    /// be the scalar's decoded text.
    pub(crate) fn source_span(&self, text: &str, decoded: Range<usize>) -> Option<Span> {
        let wanted = text.get(decoded.clone())?;
        if !self.exact {
            let start = self.whole.start;
            return Some(if wanted.is_empty() {
                Span { start, end: start }
            } else {
                self.whole
            });
        }
        let Some(last) = self.runs.last() else {
            let start = self.content;
            return Some(Span { start, end: start });
        };
        let start = match self.run_at(decoded.start) {
            Some(run) if run.verbatim => run.position(text, decoded.start)?,
            Some(run) => run.source.start,
            None => last.source.end,
        };
        if wanted.is_empty() {
            return Some(Span { start, end: start });
        }
        let run = self.run_at(decoded.end - 1)?;
        let end = if run.verbatim {
            run.position(text, decoded.end)?
        } else {
            run.source.end
        };
        Some(Span { start, end })
    }

    /// False when positions are only as precise as the whole scalar.
    pub(crate) fn is_exact(&self) -> bool {
        self.exact
    }

    fn run_at(&self, offset: usize) -> Option<&Run> {
        let run = self.runs.partition_point(|run| run.decoded.end <= offset);
        self.runs.get(run)
    }
}

impl Run {
    /// The source position of a decoded offset inside a verbatim run.
    fn position(&self, text: &str, offset: usize) -> Option<Position> {
        let before = text.get(self.decoded.start..offset)?;
        let Span { start, end } = self.source;
        let columns = usize::try_from(end.column.saturating_sub(start.column));
        // With one byte for each character, there is nothing to count.
        let characters = if columns == Ok(self.decoded.len()) {
            before.len()
        } else {
            before.chars().count()
        };
        let characters = u32::try_from(characters).unwrap_or(u32::MAX);
        Some(Position {
            line: start.line,
            column: start.column.saturating_add(characters),
            offset: start.offset + before.len(),
        })
    }
}

/// Collects decoded text together with its runs.
pub(crate) struct Recorder<'a> {
    text: String,
    runs: Vec<Run>,
    index: &'a LineIndex<'a>,
    /// Where offsets passed to `push` count from.
    base: usize,
    /// How many runs may still be kept.
    room: usize,
    overflowed: bool,
}

impl<'a> Recorder<'a> {
    pub(crate) fn new(index: &'a LineIndex<'a>, base: usize, room: usize) -> Self {
        Self {
            text: String::new(),
            runs: Vec::new(),
            index,
            base,
            room,
            overflowed: false,
        }
    }

    /// Text copied as written. It must not contain a line break.
    pub(crate) fn verbatim(&mut self, text: &str, start: usize) {
        if text.is_ascii() {
            self.push(text, start..start + text.len(), true);
            return;
        }
        // Finding a position counts characters from the start of a run.
        let (mut rest, mut start) = (text, start);
        while !rest.is_empty() {
            let (run, after) = rest.split_at(rest.floor_char_boundary(LONGEST_RUN));
            self.push(run, start..start + run.len(), true);
            (rest, start) = (after, start + run.len());
        }
    }

    /// Text that stands for a different piece of source.
    pub(crate) fn replaced(&mut self, text: &str, source: Range<usize>) {
        self.push(text, source, false);
    }

    fn push(&mut self, text: &str, source: Range<usize>, verbatim: bool) {
        if text.is_empty() {
            return;
        }
        let start = self.text.len();
        self.text.push_str(text);
        // One run is always free. It costs no more than the scalar's own node.
        if self.runs.len() > self.room {
            self.overflowed = true;
            self.runs = Vec::new();
        }
        if !self.overflowed {
            self.runs.push(Run {
                decoded: start..self.text.len(),
                source: self
                    .index
                    .span(self.base + source.start, self.base + source.end),
                verbatim,
            });
        }
    }

    /// Line breaks that each stand for themselves.
    fn breaks(&mut self, breaks: impl Iterator<Item = Range<usize>>) {
        for source in breaks {
            self.replaced("\n", source);
        }
    }

    /// The decoded text and its map, taking the runs used out of `room`.
    /// `content` is where text would go in an empty scalar.
    pub(crate) fn finish(
        self,
        whole: Span,
        content: usize,
        room: &mut usize,
    ) -> (String, ScalarSourceMap) {
        *room = room.saturating_sub(self.runs.len().saturating_sub(1));
        let map = ScalarSourceMap {
            runs: self.runs.into(),
            whole,
            content: self.index.position(content),
            exact: !self.overflowed,
        };
        (self.text, map)
    }
}

/// Maps a YAML scalar. `raw` is the scalar as written, starting at byte `base`.
/// `parent_indent` is the 0-based column of the innermost open block collection,
/// which explicit indentation indicators count from.
pub(crate) fn map_yaml(
    raw: &str,
    style: ScalarStyle,
    decoded: &str,
    base: usize,
    parent_indent: usize,
    index: &LineIndex<'_>,
    room: &mut usize,
) -> ScalarSourceMap {
    let whole = index.span(base, base + raw.len());
    let mut out = Recorder::new(index, base, *room);
    let (decoder, content) = match style {
        ScalarStyle::Literal | ScalarStyle::Folded => (
            block(raw, style == ScalarStyle::Folded, parent_indent, &mut out),
            raw.len(),
        ),
        ScalarStyle::Plain => (flow(raw, style, &mut out), raw.len()),
        _ => (flow(raw, style, &mut out), 1),
    };
    if decoder.is_some() && out.text == decoded {
        return out.finish(whole, base + content, room).1;
    }
    ScalarSourceMap {
        runs: Arc::default(),
        whole,
        content: whole.start,
        exact: false,
    }
}

/// The text of a block scalar. See [`map_yaml`] for the parameters.
pub(crate) fn block_text(
    raw: &str,
    style: ScalarStyle,
    parent_indent: usize,
    index: &LineIndex<'_>,
) -> Option<String> {
    let mut out = Recorder::new(index, 0, 0);
    block(raw, style == ScalarStyle::Folded, parent_indent, &mut out)?;
    Some(out.text)
}

const BREAKS: [char; 2] = ['\n', '\r'];
const BLANKS: [char; 2] = [' ', '\t'];

/// Bytes in the line break at the start of `text`, or 0.
fn break_length(text: &str) -> usize {
    if text.starts_with("\r\n") {
        2
    } else {
        usize::from(text.starts_with(BREAKS))
    }
}

/// Plain and quoted scalars. `None` if `raw` is not what the style allows.
fn flow(raw: &str, style: ScalarStyle, out: &mut Recorder<'_>) -> Option<()> {
    let (quote, special): (&str, &[char]) = match style {
        ScalarStyle::SingleQuoted => ("'", &['\n', '\r', '\'']),
        ScalarStyle::DoubleQuoted => ("\"", &['\n', '\r', '\\']),
        _ => ("", &BREAKS),
    };
    let text = raw.strip_suffix(quote)?;
    let mut at = quote.len();
    raw.strip_prefix(quote)?;
    loop {
        let rest = text.get(at..)?;
        let Some(length) = rest.find(special) else {
            out.verbatim(rest, at);
            return Some(());
        };
        let segment = rest.get(..length)?;
        let next = at + length;
        match rest.as_bytes().get(length)? {
            b'\'' => {
                out.verbatim(segment, at);
                text.get(next..)?.strip_prefix("''")?;
                out.replaced("'", next..next + 2);
                at = next + 2;
            }
            b'\\' => {
                out.verbatim(segment, at);
                at = escape(text, next, out)?;
            }
            _ => {
                let kept = segment.trim_end_matches(BLANKS);
                out.verbatim(kept, at);
                let (breaks, end) = skip_breaks(text, next)?;
                if breaks == 1 {
                    out.replaced(" ", at + kept.len()..end);
                } else {
                    out.breaks(line_breaks(text, next..end).skip(1));
                }
                at = end;
            }
        }
    }
}

/// The line breaks within a part of `text`.
fn line_breaks(text: &str, within: Range<usize>) -> impl Iterator<Item = Range<usize>> {
    let mut at = within.start;
    std::iter::from_fn(move || {
        let rest = text.get(at..within.end)?;
        let start = at + rest.find(BREAKS)?;
        at = start + break_length(text.get(start..)?);
        Some(start..at)
    })
}

/// Steps over line breaks and the white space after each. Returns how many
/// there were and where the next text starts.
fn skip_breaks(text: &str, mut at: usize) -> Option<(usize, usize)> {
    let mut breaks = 0;
    loop {
        let length = break_length(text.get(at..)?);
        if length == 0 {
            return Some((breaks, at));
        }
        breaks += 1;
        let rest = text.get(at + length..)?;
        at = text.len() - rest.trim_start_matches(BLANKS).len();
    }
}

/// Decodes the double-quoted escape at `at` and returns where it ends.
fn escape(text: &str, at: usize, out: &mut Recorder<'_>) -> Option<usize> {
    let rest = text.get(at + 1..)?;
    if rest.starts_with(BREAKS) {
        let (_, end) = skip_breaks(text, at + 1)?;
        out.breaks(line_breaks(text, at + 1..end).skip(1));
        return Some(end);
    }
    let letter = rest.chars().next()?;
    let digits = match letter {
        'x' => 2,
        'u' => 4,
        'U' => 8,
        _ => 0,
    };
    let decoded = match letter {
        '0' => '\0',
        'a' => '\u{7}',
        'b' => '\u{8}',
        't' | '\t' => '\t',
        'n' => '\n',
        'v' => '\u{b}',
        'f' => '\u{c}',
        'r' => '\r',
        'e' => '\u{1b}',
        ' ' | '"' | '/' | '\\' => letter,
        'N' => '\u{85}',
        '_' => '\u{a0}',
        'L' => '\u{2028}',
        'P' => '\u{2029}',
        'x' | 'u' | 'U' => {
            let code = u32::from_str_radix(rest.get(1..=digits)?, 16).ok()?;
            char::from_u32(code)?
        }
        _ => return None,
    };
    let end = at + 2 + digits;
    out.replaced(decoded.encode_utf8(&mut [0; 4]), at..end);
    Some(end)
}

/// One line of a block scalar, as offsets into its raw text.
struct Line {
    start: usize,
    /// Where the text starts, after spaces.
    text: usize,
    /// Where the line break starts.
    end: usize,
    next: usize,
}

fn lines(raw: &str, mut at: usize) -> impl Iterator<Item = Line> {
    std::iter::from_fn(move || {
        let start = at;
        let rest = raw.get(start..).filter(|rest| !rest.is_empty())?;
        let end = start + rest.find(BREAKS).unwrap_or(rest.len());
        at = end + break_length(raw.get(end..)?);
        let line = raw.get(start..end)?;
        Some(Line {
            start,
            text: end - line.trim_start_matches(' ').len(),
            end,
            next: at,
        })
    })
}

/// Literal and folded scalars.
fn block(raw: &str, folded: bool, parent_indent: usize, out: &mut Recorder<'_>) -> Option<()> {
    let header_end = raw.find(BREAKS).unwrap_or(raw.len());
    let header = raw.get(1..header_end)?;
    let header = header.split([' ', '\t', '#']).next()?;
    let body = header_end + break_length(raw.get(header_end..)?);

    let indent = if let Some(digit) = header.chars().find_map(|c| c.to_digit(10)) {
        parent_indent + usize::try_from(digit).ok()?
    } else {
        let first = lines(raw, body).find(|line| line.text < line.end);
        let widest = || lines(raw, body).map(|line| line.text - line.start).max();
        first
            .map(|line| line.text - line.start)
            .or_else(widest)
            .unwrap_or(0)
    };

    // Line breaks since the last line with text: where they start and how many.
    let mut pending = (body, 0);
    // Whether the last line with text started with white space, if there was one.
    let mut last_indented = None;
    for line in lines(raw, body) {
        let start = line.text.min(line.start + indent);
        let text = raw.get(start..line.end)?;
        if !text.is_empty() {
            let indented = text.starts_with(BLANKS);
            let (from, count) = pending;
            let folds = folded && !indented && last_indented == Some(false);
            if folds && count == 1 {
                out.replaced(" ", from..start);
            } else {
                out.breaks(line_breaks(raw, from..start).skip(usize::from(folds)));
            }
            pending = (line.end, 0);
            out.verbatim(text, start);
            last_indented = Some(indented);
        }
        pending.1 += usize::from(line.next > line.end);
    }
    let kept = if header.contains('+') {
        pending.1
    } else {
        usize::from(!header.contains('-') && last_indented.is_some())
    };
    out.breaks(line_breaks(raw, pending.0..raw.len()).take(kept));
    Some(())
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::diagnostic::Sink;
    use crate::limits::LoadLimits;
    use crate::reader::tree::{Node, NodeKind, NodeRef, Text};
    use crate::reader::{Format, read};

    /// The string reached by following `path` through mappings, where `-`
    /// takes the last item of a sequence.
    fn text_at(doc: &str, format: Format, path: &[&str]) -> Text {
        fn step(node: &Node, name: &str) -> NodeRef {
            match &node.kind {
                NodeKind::Seq(items) if name == "-" => items.last().cloned(),
                _ => node
                    .entries()
                    .iter()
                    .find(|entry| &*entry.key.value == name)
                    .map(|entry| entry.value.clone()),
            }
            .unwrap_or_else(|| panic!("no {name}"))
        }
        let limits = LoadLimits::default();
        let mut sink = Sink::new("test", &limits);
        let tree = read(doc, format, &limits, &mut sink);
        let report = sink.finish();
        assert_eq!(report.diagnostics, [], "{doc:?}");
        let mut node = tree.expect("a tree");
        for name in path {
            node = step(&node, name);
        }
        match &node.kind {
            NodeKind::Str(text) => text.clone(),
            other => panic!("expected a string, got {other:?}"),
        }
    }

    fn lookup(doc: &str, text: &Text, decoded: Range<usize>) -> (String, u32, u32) {
        assert!(text.map.is_exact(), "{doc:?} decodes to {:?}", text.value);
        let span = text.map.source_span(&text.value, decoded).expect("a span");
        assert_eq!(
            LineIndex::new(doc).span(span.start.offset, span.end.offset),
            span
        );
        let covered = doc[span.start.offset..span.end.offset].to_owned();
        (covered, span.start.line, span.start.column)
    }

    fn at(doc: &str, format: Format, path: &[&str], needle: &str) -> (String, u32, u32) {
        let text = text_at(doc, format, path);
        let start = text.value.find(needle).expect("the needle");
        lookup(doc, &text, start..start + needle.len())
    }

    #[test]
    fn decoded_text_maps_to_what_was_written() {
        let folded = "sql: >\n    SUM(amount)\n    / COUNT(x)\n";
        for (doc, needle, covered, line, column) in [
            (folded, "COUNT", "COUNT", 3, 7),
            (folded, " /", "\n    /", 2, 16),
            ("sql: |2-\n    é(x)\n  + y\n", "y", "y", 3, 5),
            ("sql: |\r\n  a\r\n  + b\r\n", "b", "b", 3, 5),
            ("sql: |\r\n  a\r\n  + b\r\n", "\n", "\r\n", 2, 4),
            (
                "sql: \"a \\\"b\\\" \\u00e9 \\\n   c\"",
                "é",
                "\\u00e9",
                1,
                15,
            ),
            ("sql: \"a \\\"b\\\" \\u00e9 \\\n   c\"", "c", "c", 2, 4),
            ("sql: 'it''s x'", "'", "''", 1, 9),
            ("sql: SUM(a)\n   + b # note", "b", "b", 2, 6),
            ("sql: !!str &x\n  a b", "b", "b", 2, 5),
        ] {
            assert_eq!(
                at(doc, Format::Yaml, &["sql"], needle),
                (covered.to_owned(), line, column),
                "{doc:?}"
            );
        }
        let space = text_at(folded, Format::Yaml, &["sql"]);
        assert_eq!(lookup(folded, &space, 11..12), ("\n    ".into(), 2, 16));
        assert_eq!(
            at("a: &x \"q z\"\nb: *x", Format::Yaml, &["b"], "z"),
            ("z".to_owned(), 1, 10)
        );
        let json = r#"{"sql":"a\ud83d\ude00z\n"}"#;
        assert_eq!(
            at(json, Format::Json, &["sql"], "😀"),
            ("\\ud83d\\ude00".to_owned(), 1, 10)
        );
        assert_eq!(at(json, Format::Json, &["sql"], "z"), ("z".into(), 1, 22));
    }

    #[test]
    fn explicit_indentation_counts_from_the_enclosing_collection() {
        for header in ["|2-", ">2+", "|"] {
            for newline in ["\n", "\r\n"] {
                for (before, indent, path) in [
                    ("m:\n  sql: ", 4, &["m", "sql"][..]),
                    ("- a: 1\n- sql: ", 4, &["-", "sql"]),
                    ("m:\n- b\n- ", 2, &["m", "-"]),
                    ("m:\n  - b\n  - ", 4, &["m", "-"]),
                    ("&k sql: ", 2, &["sql"]),
                    ("m: &m\n  &k sql: ", 4, &["m", "sql"]),
                ] {
                    let pad = " ".repeat(indent);
                    let doc = format!("{before}{header}\n{pad}a\n{pad}  + b\n{pad}c\n")
                        .replace('\n', newline);
                    let line = 3 + u32::try_from(before.matches('\n').count()).unwrap();
                    let column = u32::try_from(indent).unwrap() + 5;
                    let found = at(&doc, Format::Yaml, path, "b");
                    assert_eq!(found, ("b".to_owned(), line, column), "{doc:?}");
                }
            }
        }
    }

    #[test]
    fn ranges_are_checked_and_joined() {
        let doc = "sql: 'é''s  \n  end'";
        let text = text_at(doc, Format::Yaml, &["sql"]);
        assert_eq!(&*text.value, "é's end");
        let find = |range| text.map.source_span(&text.value, range);
        assert_eq!(find(0..1), None);
        assert_eq!(find(1..2), None);
        assert_eq!(find(0..99), None);
        assert_eq!(find(99..99), None);
        #[allow(clippy::reversed_empty_ranges)]
        let reversed = 3..2;
        assert_eq!(find(reversed), None);
        assert_eq!(lookup(doc, &text, 0..5).0, "é''s  \n  ");
        assert_eq!(lookup(doc, &text, 0..text.value.len()).0, "é''s  \n  end");
        assert_eq!(lookup(doc, &text, 5..5), (String::new(), 2, 3));
        let end = text.value.len();
        assert_eq!(lookup(doc, &text, end..end), (String::new(), 2, 6));
        let blank = "sql: |+\n\n \n";
        let text = text_at(blank, Format::Yaml, &["sql"]);
        assert_eq!(&*text.value, "\n\n");
        assert_eq!(lookup(blank, &text, 1..2), ("\n".to_owned(), 3, 2));
        for (doc, column) in [("sql: ''", 7), ("sql: \"\"", 7), ("sql: !!str", 11)] {
            let text = text_at(doc, Format::Yaml, &["sql"]);
            assert_eq!(lookup(doc, &text, 0..0), (String::new(), 1, column));
        }
        let text = text_at(r#"{"a":""}"#, Format::Json, &["a"]);
        assert_eq!(lookup(r#"{"a":""}"#, &text, 0..0), (String::new(), 1, 7));
        for doc in [
            "sql: ''",
            "sql: \"\"",
            "sql: |\n",
            "sql: >\n\n  \n",
            "sql: !!str",
        ] {
            let text = text_at(doc, Format::Yaml, &["sql"]);
            assert_eq!(lookup(doc, &text, 0..0).0, "", "{doc:?}");
        }
    }

    #[test]
    fn folded_line_breaks_are_told_apart() {
        for doc in [
            "sql: 'a \n\n \n  b'",
            "sql: \"a \n\n \n  b\"",
            "sql: \"a\\\n\n \n  b\"",
            "sql: a \n\n \n  b",
            "sql: >\n  a\n\n \n  b",
        ] {
            let text = text_at(doc, Format::Yaml, &["sql"]);
            assert_eq!(&*text.value.replace('\n', "|"), "a||b", "{doc:?}");
            let line = 2 + u32::from(doc.contains('>'));
            assert_eq!(lookup(doc, &text, 1..2), ("\n".into(), line, 1), "{doc:?}");
            assert_eq!(lookup(doc, &text, 2..3), ("\n".into(), line + 1, 2));
            assert_eq!(lookup(doc, &text, 2..2), (String::new(), line + 1, 2));
        }
    }

    #[test]
    fn keys_do_not_use_up_the_room_for_maps() {
        let key = "\\n".repeat(MAX_RUNS + 1);
        let json = format!(r#"{{"{key}": 1, "sql": "a\nb"}}"#);
        assert!(text_at(&json, Format::Json, &["sql"]).map.is_exact());
        let yaml = format!("? \"{key}\"\n: 1\nsql: \"a\\nb\"\n");
        assert!(text_at(&yaml, Format::Yaml, &["sql"]).map.is_exact());
    }

    #[test]
    fn unexpected_text_falls_back_to_the_whole_scalar() {
        let doc = "'a b'";
        let index = LineIndex::new(doc);
        let mut room = MAX_RUNS;
        let map = map_yaml(
            doc,
            ScalarStyle::SingleQuoted,
            "a c",
            0,
            0,
            &index,
            &mut room,
        );
        assert!(!map.is_exact());
        assert_eq!(map.source_span("a c", 0..1), Some(index.span(0, 5)));
        assert_eq!(map.source_span("a c", 0..9), None);
        assert_eq!(map.source_span("a c", 1..1), Some(index.span(0, 0)));
    }

    #[test]
    fn maps_stop_being_exact_when_there_are_too_many_runs() {
        let doc = "'a''b''c'";
        let index = LineIndex::new(doc);
        let map = |room: &mut usize| {
            map_yaml(doc, ScalarStyle::SingleQuoted, "a'b'c", 0, 0, &index, room).is_exact()
        };
        let mut room = 5;
        assert!(map(&mut room));
        assert_eq!(room, 1);
        assert!(!map(&mut room));
        assert_eq!(room, 1);
    }

    /// Turns random bytes into choices.
    struct Tape<'a>(std::slice::Iter<'a, u8>);

    impl Tape<'_> {
        fn below(&mut self, limit: u8) -> usize {
            usize::from(self.0.next().copied().unwrap_or(0) % limit)
        }

        fn one(&mut self, among: &[&'static str]) -> &'static str {
            among[self.below(u8::try_from(among.len()).unwrap())]
        }
    }

    /// A document, and where each word was written in it.
    struct Written {
        doc: String,
        newline: &'static str,
        words: Vec<(String, usize)>,
    }

    impl Written {
        fn word(&mut self, tape: &mut Tape) {
            let letters = tape.one(&["a", "é", "😀b", "(x)", "é+é", "#", "\u{a0}"]);
            let word = format!("k{:02}{letters}", self.words.len());
            self.words.push((word.clone(), self.doc.len()));
            self.doc.push_str(&word);
        }

        fn lines(&mut self, count: usize, spaces: usize) {
            for _ in 0..count {
                self.doc.push_str(&" ".repeat(spaces));
                self.doc.push_str(self.newline);
            }
        }

        fn flow(&mut self, tape: &mut Tape, style: ScalarStyle, indent: usize) {
            let quote = match style {
                ScalarStyle::SingleQuoted => "'",
                ScalarStyle::DoubleQuoted => "\"",
                _ => "",
            };
            self.doc.push_str(quote);
            for count in 0..=tape.below(8) {
                if count > 0 || (!quote.is_empty() && tape.below(4) == 0) {
                    let spaces = tape.below(3);
                    match (tape.below(4), style) {
                        (0, _) => {
                            self.doc.push_str(tape.one(&["", " ", "\t "]));
                            self.lines(1, 0);
                            let blank = tape.below(3);
                            self.lines(blank, spaces);
                            self.doc.push_str(&" ".repeat(indent + spaces));
                        }
                        (1, ScalarStyle::SingleQuoted) => self.doc.push_str("'' ''''"),
                        (1, ScalarStyle::DoubleQuoted) => self.doc.push_str(tape.one(&[
                            "\\n",
                            "\\\"",
                            "\\\\",
                            "\\t ",
                            "\\x41",
                            "\\u00e9",
                            "\\U0001F600",
                            "\\ ",
                            "\\/",
                            "\\_",
                            "\\0",
                            "\\N\\L\\P",
                            "\\e\\a\\b\\v\\f\\r",
                        ])),
                        (2, ScalarStyle::DoubleQuoted) => {
                            self.doc.push_str(tape.one(&["\\", " \\", "\\n\\"]));
                            self.lines(1, 0);
                            let blank = tape.below(2);
                            self.lines(blank, spaces);
                            self.doc.push_str(&" ".repeat(indent + spaces));
                        }
                        _ => self.doc.push_str(&" ".repeat(1 + spaces)),
                    }
                }
                self.word(tape);
            }
            self.doc.push_str(quote);
            self.doc.push_str(tape.one(&["", " ", "  # note"]));
            if tape.below(4) > 0 {
                self.lines(1, 0);
            }
        }

        fn block(&mut self, tape: &mut Tape, style: ScalarStyle, parent: usize) {
            let extra = 1 + tape.below(4);
            let explicit = tape.below(2) == 1;
            let indent = parent + extra;
            self.doc.push_str(if style == ScalarStyle::Folded {
                ">"
            } else {
                "|"
            });
            let chomping = tape.one(&["", "-", "+"]);
            let indicator = if explicit {
                extra.to_string()
            } else {
                String::new()
            };
            if tape.below(2) == 0 {
                self.doc.push_str(&format!("{indicator}{chomping}"));
            } else {
                self.doc.push_str(&format!("{chomping}{indicator}"));
            }
            self.doc.push_str(tape.one(&["", " ", " # note"]));
            self.lines(1, 0);
            let blank = tape.below(3);
            self.lines(blank, 0);
            for count in 0..=tape.below(6) {
                let deeper = if count > 0 || explicit {
                    tape.below(3)
                } else {
                    0
                };
                self.doc.push_str(&" ".repeat(indent + deeper));
                if deeper == 0 && (count > 0 || explicit) && tape.below(6) == 0 {
                    self.doc.push('\t');
                }
                for word in 0..=tape.below(3) {
                    if word > 0 {
                        self.doc.push_str(tape.one(&[" ", "  ", "\t"]));
                    }
                    self.word(tape);
                }
                self.doc.push_str(tape.one(&["", "", "  "]));
                if tape.below(12) == 11 {
                    return;
                }
                self.lines(1, 0);
                let (blank, spaces) = (tape.below(3), tape.below(8));
                self.lines(blank, spaces.min(indent + 2));
            }
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(4000))]

        #[test]
        fn every_word_maps_to_where_it_was_written(
            choices in proptest::collection::vec(any::<u8>(), 0..160),
        ) {
            let mut tape = Tape(choices.iter());
            let (before, parent, path) = [
                ("sql: ", 0, &["sql"][..]),
                ("é: 1\nsql: ", 0, &["sql"]),
                ("m:\n  sql: ", 2, &["m", "sql"]),
                ("m:\n   - a: 1\n     sql: ", 5, &["m", "-", "sql"]),
                ("m:\n- ", 0, &["m", "-"]),
                ("m:\n- sql: &x ", 2, &["m", "-", "sql"]),
                ("m:\n  sql: !!str ", 2, &["m", "sql"]),
                ("- - ", 2, &["-", "-"]),
            ][tape.below(8)];
            let newline = tape.one(&["\n", "\r\n", "\r"]);
            let mut written = Written {
                doc: before.replace('\n', newline),
                newline,
                words: Vec::new(),
            };
            let style = [
                ScalarStyle::Plain,
                ScalarStyle::SingleQuoted,
                ScalarStyle::DoubleQuoted,
                ScalarStyle::Literal,
                ScalarStyle::Folded,
            ][tape.below(5)];
            if matches!(style, ScalarStyle::Literal | ScalarStyle::Folded) {
                written.block(&mut tape, style, parent);
            } else {
                written.flow(&mut tape, style, parent + 1);
            }
            let doc = &written.doc;
            let text = text_at(doc, Format::Yaml, path);
            prop_assert_eq!(text.style, style);
            for (word, offset) in &written.words {
                let start = text.value.find(word.as_str());
                prop_assert!(start.is_some(), "{:?} is not in {:?}", word, text.value);
                let start = start.unwrap();
                let (covered, line, column) = lookup(doc, &text, start..start + word.len());
                prop_assert_eq!(&covered, word);
                let expected = LineIndex::new(doc).position(*offset);
                prop_assert_eq!((line, column), (expected.line, expected.column));
            }
        }
    }
}
