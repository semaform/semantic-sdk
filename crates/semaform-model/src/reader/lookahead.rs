//! Bounds what the YAML parser reads ahead.
//!
//! A flow collection can turn out to be a mapping key, so the parser holds all of its
//! tokens in memory until it closes. The budget sees none of it before that. This
//! counts the tokens first.

use super::Read;
use super::tree::Budget;
use super::yaml::separation;
use crate::span::LineIndex;

/// How many tokens of each kind a flow collection has. In a valid document no count
/// is larger than the number of nodes, so a count over the limit is enough to reject.
#[derive(Default)]
struct Tokens {
    /// Scalars, aliases, collections, and values left empty.
    nodes: u64,
    commas: u64,
    keys: u64,
    values: u64,
    anchors: u64,
    tags: u64,
}

impl Tokens {
    fn largest(&self) -> u64 {
        let collection_parts = self.nodes.max(self.commas).max(self.keys);
        collection_parts
            .max(self.values)
            .max(self.anchors)
            .max(self.tags)
    }
}

/// Follows the parser through the document, outside flow collections.
#[derive(Default)]
pub(super) struct Lookahead {
    /// Everything before this byte offset has been looked at.
    seen: usize,
}

impl Lookahead {
    /// Checks the flow collection that comes next after `offset`, if one does.
    pub(super) fn check(
        &mut self,
        text: &str,
        offset: usize,
        index: &LineIndex<'_>,
        budget: &Budget,
    ) -> Read<()> {
        if offset < self.seen {
            return Ok(());
        }
        let mut at = offset;
        loop {
            let rest = text.get(at..).unwrap_or_default();
            at += separation(rest);
            let rest = text.get(at..).unwrap_or_default();
            let mut bytes = rest.bytes();
            match (bytes.next(), bytes.next()) {
                (Some(b'-' | b'?' | b':'), None | Some(b' ' | b'\t' | b'\r' | b'\n')) => at += 1,
                (Some(b'&' | b'!'), _) => at += property_length(rest),
                _ if rest.starts_with('\u{feff}') => at += '\u{feff}'.len_utf8(),
                _ => break,
            }
        }
        self.seen = at + 1;
        let rest = text.get(at..).unwrap_or_default();
        if rest.starts_with(['[', '{']) {
            check_flow(rest, at, index, budget)?;
        }
        Ok(())
    }
}

fn check_flow(text: &str, start: usize, index: &LineIndex<'_>, budget: &Budget) -> Read<()> {
    let mut tokens = Tokens::default();
    let mut depth = 0_usize;
    let mut at = 0;
    let mut after_value_indicator = false;
    let mut after_quoted = false;
    let mut after_bracket = false;
    loop {
        let gap = separation(text.get(at..).unwrap_or_default());
        let between = text.get(at..at + gap).unwrap_or_default();
        // After these, a colon can touch the value that follows it. After a bracket it
        // has to be on the same line.
        let colon_can_touch = after_quoted || (after_bracket && !between.contains(['\n', '\r']));
        at += gap;
        let rest = text.get(at..).unwrap_or_default();
        let mut bytes = rest.bytes();
        let Some(first) = bytes.next() else {
            return Ok(());
        };
        let next = bytes.next();
        let before_space = next.is_none_or(is_space);
        let value_is_empty = after_value_indicator && matches!(first, b',' | b']' | b'}');
        tokens.nodes += u64::from(value_is_empty);
        after_value_indicator = false;
        after_quoted = matches!(first, b'"' | b'\'');
        after_bracket = matches!(first, b']' | b'}');
        let mut length = 1;
        match first {
            b'[' | b'{' => {
                depth += 1;
                tokens.nodes += 1;
                if depth > budget.max_depth() {
                    let offset = start + at;
                    return Err(budget.too_deep(index.span(offset, offset + 1)).into());
                }
            }
            b']' | b'}' => depth -= 1,
            b',' => tokens.commas += 1,
            b':' if colon_can_touch || next.is_none_or(ends_word) => {
                tokens.values += 1;
                after_value_indicator = true;
            }
            b'?' if before_space => tokens.keys += 1,
            b'&' => {
                tokens.anchors += 1;
                length = property_length(rest);
            }
            b'!' => {
                tokens.tags += 1;
                length = property_length(rest);
            }
            _ => {
                tokens.nodes += 1;
                length = match first {
                    b'*' => property_length(rest),
                    b'"' => double_quoted_length(rest),
                    b'\'' => single_quoted_length(rest),
                    _ => plain_length(rest),
                };
            }
        }
        if tokens.largest() > budget.nodes_left() {
            let span = index.span(start + at, start + at + length);
            return Err(budget.too_many_nodes(span).into());
        }
        at += length;
        if depth == 0 {
            return Ok(());
        }
    }
}

fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\r' | b'\n')
}

fn ends_word(byte: u8) -> bool {
    is_space(byte) || matches!(byte, b',' | b'[' | b']' | b'{' | b'}')
}

/// The length of the anchor, alias or tag that `text` starts with.
pub(super) fn property_length(text: &str) -> usize {
    if text.starts_with("!<") {
        return text.find('>').map_or(text.len(), |end| end + 1);
    }
    text.bytes().position(ends_word).unwrap_or(text.len())
}

fn double_quoted_length(text: &str) -> usize {
    let mut escaped = false;
    let end = text.bytes().skip(1).position(|byte| {
        let ends = byte == b'"' && !escaped;
        escaped = byte == b'\\' && !escaped;
        ends
    });
    end.map_or(text.len(), |end| end + 2)
}

fn single_quoted_length(text: &str) -> usize {
    let mut bytes = text.bytes().enumerate().skip(1).peekable();
    while let Some((offset, byte)) = bytes.next() {
        // Two quotes stand for one.
        if byte == b'\'' && bytes.next_if(|(_, next)| *next == b'\'').is_none() {
            return offset + 1;
        }
    }
    text.len()
}

fn plain_length(text: &str) -> usize {
    let mut bytes = text.bytes().enumerate().peekable();
    let mut after_space = false;
    while let Some((offset, byte)) = bytes.next() {
        let ends = match byte {
            b',' | b'[' | b']' | b'{' | b'}' => true,
            b'#' => after_space,
            b':' => bytes.peek().is_none_or(|(_, next)| ends_word(*next)),
            _ => false,
        };
        if ends && offset > 0 {
            return offset;
        }
        after_space = is_space(byte);
    }
    text.len()
}
