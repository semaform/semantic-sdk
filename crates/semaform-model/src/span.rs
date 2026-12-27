//! Positions in the original document.

/// A place in the original document.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Position {
    /// Line, starting at 1.
    pub line: u32,
    /// Column in Unicode characters, starting at 1.
    pub column: u32,
    /// UTF-8 byte offset, counting any byte order mark.
    pub offset: usize,
}

/// A range in the original document. The end is exclusive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub start: Position,
    pub end: Position,
}

/// A value and where it was written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spanned<T> {
    pub value: T,
    pub span: Span,
}

const BOM: char = '\u{feff}';
const CHECKPOINT: usize = 256;

/// Converts byte offsets and character indexes to positions without rescanning
/// the document.
pub(crate) struct LineIndex<'a> {
    text: &'a str,
    /// Byte offset of the first character of each line, after any byte order mark.
    lines: Vec<usize>,
    /// Characters before each multiple of `CHECKPOINT` bytes. Empty for ASCII,
    /// where the two counts are the same.
    characters: Vec<usize>,
}

impl<'a> LineIndex<'a> {
    pub(crate) fn new(text: &'a str) -> Self {
        let bytes = text.as_bytes();
        let mut lines = vec![if text.starts_with(BOM) {
            BOM.len_utf8()
        } else {
            0
        }];
        for (offset, byte) in bytes.iter().enumerate() {
            let ends_line =
                *byte == b'\n' || (*byte == b'\r' && bytes.get(offset + 1) != Some(&b'\n'));
            if ends_line {
                lines.push(offset + 1);
            }
        }
        let mut characters = Vec::new();
        if !text.is_ascii() {
            let mut count = 0;
            for chunk in bytes.chunks(CHECKPOINT) {
                characters.push(count);
                count += chunk.iter().filter(|byte| starts_character(**byte)).count();
            }
        }
        Self {
            text,
            lines,
            characters,
        }
    }

    /// The position of a byte offset, clamped to the end of the document.
    pub(crate) fn position(&self, offset: usize) -> Position {
        let offset = offset.min(self.text.len());
        let line = self
            .lines
            .partition_point(|start| *start <= offset)
            .saturating_sub(1);
        let start = self.lines.get(line).copied().unwrap_or(0);
        let column = self
            .characters_before(offset)
            .saturating_sub(self.characters_before(start));
        Position {
            line: narrow(line + 1),
            column: narrow(column + 1),
            offset,
        }
    }

    pub(crate) fn span(&self, start: usize, end: usize) -> Span {
        Span {
            start: self.position(start),
            end: self.position(end),
        }
    }

    /// The byte offset of the character with this index, clamped to the end.
    pub(crate) fn byte_of_char(&self, index: usize) -> usize {
        if self.characters.is_empty() {
            return index.min(self.text.len());
        }
        let chunk = self
            .characters
            .partition_point(|count| *count <= index)
            .saturating_sub(1);
        let base = chunk * CHECKPOINT;
        let before = self.characters.get(chunk).copied().unwrap_or(0);
        self.text
            .as_bytes()
            .iter()
            .enumerate()
            .skip(base)
            .filter(|(_, byte)| starts_character(**byte))
            .nth(index - before)
            .map_or(self.text.len(), |(offset, _)| offset)
    }

    fn characters_before(&self, offset: usize) -> usize {
        if self.characters.is_empty() {
            return offset;
        }
        let chunk = (offset / CHECKPOINT).min(self.characters.len() - 1);
        let before = self.characters.get(chunk).copied().unwrap_or(0);
        let rest = self.text.as_bytes().get(chunk * CHECKPOINT..offset);
        before
            + rest
                .unwrap_or_default()
                .iter()
                .filter(|byte| starts_character(**byte))
                .count()
    }
}

fn starts_character(byte: u8) -> bool {
    byte & 0b1100_0000 != 0b1000_0000
}

fn narrow(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(line: u32, column: u32, offset: usize) -> Position {
        Position {
            line,
            column,
            offset,
        }
    }

    #[test]
    fn positions_count_characters_and_original_bytes() {
        let index = LineIndex::new("\u{feff}é: x\r\ny");
        assert_eq!(index.position(3), at(1, 1, 3));
        assert_eq!(index.position(5), at(1, 2, 5));
        assert_eq!(index.position(10), at(2, 1, 10));
    }

    #[test]
    fn every_line_break_style_ends_one_line() {
        let index = LineIndex::new("a\nb\r\nc\rd");
        assert_eq!(index.position(2), at(2, 1, 2));
        assert_eq!(index.position(5), at(3, 1, 5));
        assert_eq!(index.position(7), at(4, 1, 7));
    }

    #[test]
    fn positions_past_the_end_are_clamped_to_it() {
        assert_eq!(LineIndex::new("ab\n").position(99), at(2, 1, 3));
        assert_eq!(LineIndex::new("").position(0), at(1, 1, 0));
    }

    #[test]
    fn positions_and_character_indexes_agree_across_checkpoints() {
        // The prefix makes checkpoints fall inside characters.
        let text = format!("xx{}", "aé😀\n".repeat(700));
        let index = LineIndex::new(&text);
        let (mut line, mut column) = (1, 1);
        for (count, (offset, c)) in text.char_indices().enumerate() {
            assert_eq!(index.position(offset), at(line, column, offset));
            assert_eq!(index.byte_of_char(count), offset);
            if c == '\n' {
                (line, column) = (line + 1, 1);
            } else {
                column += 1;
            }
        }
        assert_eq!(index.byte_of_char(text.chars().count()), text.len());
        assert_eq!(index.byte_of_char(usize::MAX), text.len());
    }
}
