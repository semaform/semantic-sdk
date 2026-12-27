//! Pins the `saphyr-parser` behavior the YAML reader and source maps rely on.
//! If an upgrade breaks one of these, the reader needs review, not the test.

use saphyr_parser::{Event, Parser, ScalarStyle};

type Scalar = (String, ScalarStyle, String, (usize, usize, usize));

/// Each scalar's decoded text, style, raw text between its markers, and the
/// line, column and index of its start marker.
fn scalars(text: &str) -> Vec<Scalar> {
    let bytes: Vec<usize> = text
        .char_indices()
        .map(|(i, _)| i)
        .chain([text.len()])
        .collect();
    let mut found = Vec::new();
    let mut parser = Parser::new_from_str(text);
    while let Some(event) = parser.next_event() {
        if let (Event::Scalar(value, style, ..), span) = event.expect("document parses") {
            let raw = &text[bytes[span.start.index()]..bytes[span.end.index()]];
            let start = (span.start.line(), span.start.col(), span.start.index());
            found.push((value.into_owned(), style, raw.to_owned(), start));
        }
    }
    found
}

fn error(text: &str) -> Option<String> {
    let mut parser = Parser::new_from_str(text);
    while let Some(event) = parser.next_event() {
        if let Err(error) = event {
            return Some(error.info().to_owned());
        }
    }
    None
}

fn raw(text: &str) -> String {
    scalars(text).remove(1).2
}

#[test]
fn lines_are_one_based_and_columns_and_indexes_count_characters_from_zero() {
    let found = scalars("é: x\nb: \"é\" \nc: z\n");
    assert_eq!(found[0].3, (1, 0, 0));
    assert_eq!(found[1].3, (1, 3, 3));
    assert_eq!(found[2].3, (2, 0, 5));
    assert_eq!(found[5].3, (3, 3, 16));
}

#[test]
fn a_byte_order_mark_counts_in_the_index_but_not_the_column() {
    assert_eq!(scalars("\u{feff}a: b\n")[0].3, (1, 0, 1));
}

#[test]
fn raw_text_is_exact_for_plain_and_block_scalars() {
    assert_eq!(raw("a: b\n   + c # note\n"), "b\n   + c");
    assert_eq!(
        raw("a: | # note\n  x\n\n# note\nb: 1\n"),
        "| # note\n  x\n\n"
    );
    assert_eq!(
        raw("a: >2-\r\n    x\r\n\r\n\r\nb: 1\r\n"),
        ">2-\r\n    x\r\n\r\n\r\n"
    );
    // Indentation before a following comment is included.
    assert_eq!(raw("a: |\n  x\n # note\nb: 1\n"), "|\n  x\n ");
}

#[test]
fn raw_text_of_quoted_scalars_starts_exactly_but_can_run_past_the_closing_quote() {
    assert_eq!(raw("a: 'it''s'  # note\n"), "'it''s'  # note");
    assert_eq!(raw("a: \"x\\\n  y\" \n"), "\"x\\\n  y\" ");
}

#[test]
fn collection_starts_end_at_the_content_and_flow_ends_start_at_the_bracket() {
    let text = "a: &m\n  b: 1\nc: &n {d: 1} # note\n";
    let mut parser = Parser::new_from_str(text);
    let mut seen = Vec::new();
    while let Some(event) = parser.next_event() {
        let (event, span) = event.expect("document parses");
        let raw = &text[span.start.index()..span.end.index()];
        match event {
            Event::MappingStart(..) => seen.push(format!("start {raw:?}")),
            Event::MappingEnd => seen.push(format!("end {raw:?}")),
            _ => {}
        }
    }
    assert_eq!(
        seen,
        [
            r#"start """#,
            r#"start "&m\n  ""#,
            r#"end """#,
            r#"start "&n {""#,
            r##"end "} # note""##,
            r#"end """#,
        ]
    );
}

#[test]
fn raw_text_includes_anchors_and_tags() {
    assert_eq!(raw("a: &x \"q\"\n"), "&x \"q\"");
    assert_eq!(raw("a: !!str 12\n"), "!!str 12");
    assert_eq!(raw("a: &x !!str |\n  b\n"), "&x !!str |\n  b\n");
}

#[test]
fn an_alias_inside_its_own_anchor_is_an_event() {
    let events: Vec<_> = Parser::new_from_str("a: &x [*x]\n")
        .map(|event| event.expect("document parses").0)
        .collect();
    let start = events
        .iter()
        .position(|event| matches!(event, Event::SequenceStart(..)))
        .expect("a sequence");
    let Event::SequenceStart(anchor, ..) = &events[start] else {
        unreachable!()
    };
    assert_ne!(*anchor, 0);
    assert_eq!(events[start + 1], Event::Alias(*anchor));
    assert_eq!(events[start + 2], Event::SequenceEnd);
}

#[test]
fn a_block_scalar_at_the_end_of_the_file_gains_a_line_break() {
    assert_eq!(scalars("a: |\n  x")[1].0, "x\n");
    assert_eq!(scalars("a: |-\n  x")[1].0, "x");
}

#[test]
fn deep_nesting_has_its_own_error() {
    for text in ["[".repeat(1000), "- ".repeat(1000)] {
        assert_eq!(error(&text).as_deref(), Some("recursion limit exceeded"));
    }
    assert_eq!(error(&("[".repeat(200) + &"]".repeat(200))), None);
    assert_eq!(error(&"- ".repeat(200)), None);
}

#[test]
fn unknown_aliases_and_raw_nul_are_errors() {
    assert!(error("a: *nope\n").is_some());
    assert!(error("a: x\0y\n").is_some());
    assert_eq!(scalars("a: \"\\0\"\n")[1].0, "\0");
}
