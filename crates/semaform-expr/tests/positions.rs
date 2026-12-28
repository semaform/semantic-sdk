//! Expressions from loaded documents, and where their errors are.

use semaform_expr::{
    Code, Direction, ExprKind, NullPlacement, ParseError, Portable, parse, parse_text,
};
use semaform_model::{Expression, Format, SemanticModel, load_str};

fn load(text: &str, format: Format) -> SemanticModel {
    load_str("model", text, format)
        .unwrap_or_else(|error| panic!("{error}"))
        .model
}

/// A model whose first metric has this YAML after `sql:`.
fn yaml(sql: &str) -> String {
    format!(
        "version: \"0.3.0.dev0\"\nname: m\ndatasets:\n  - name: orders\n    \
         source: a.b.orders\n    fields:\n      - name: id\n        expression:\n          \
         sql: id\nmetrics:\n  - name: total\n    expression:\n      sql: {sql}\n"
    )
}

fn metric(model: &SemanticModel) -> &Expression {
    model.metrics()[0].expression()
}

fn error(text: &str, format: Format) -> ParseError {
    parse(metric(&load(text, format))).expect_err("it is rejected")
}

/// Checks that the error covers what is between the two `^` in the document.
#[track_caller]
fn check(marked: &str, format: Format) {
    let start = marked.find('^').expect("a first mark");
    let text = marked.replace('^', "");
    let end = marked.rfind('^').expect("a second mark") - 1;
    let error = error(&text, format);
    let span = error.span.expect("a place");
    assert!(error.span_is_exact);
    assert_eq!(
        (span.start.offset, span.end.offset),
        (start, end),
        "{error}\n{marked}"
    );
    let before = &text[..start];
    let line = before.matches('\n').count() + 1;
    let column = before
        .rsplit('\n')
        .next()
        .unwrap_or_default()
        .chars()
        .count()
        + 1;
    assert_eq!(
        (span.start.line as usize, span.start.column as usize),
        (line, column)
    );
    assert!(
        error
            .to_string()
            .starts_with(&format!("{line}:{column}: EXP")),
        "{error}"
    );
}

#[test]
fn errors_are_placed_in_every_style() {
    for sql in [
        "a ^b^",
        "SUM(a^^",
        "'a ^b^'",
        "'x = ''it'' ^b^'",
        "\"a\\u00e9 ^b^\"",
        "\"SUM(\\u00e9^^\"",
        "gr\u{f6}\u{df}e + gr\u{f6}\u{df}e ^b^",
        "|\n        a +\n        b\n        ^c^",
        ">\n        a +\n        b +\n        c ^d^\n        + e",
        ">-\n        SUM(\n        a^^",
        "|\n        SUM(\n        a\n^^",
        "'SUM(a^^'",
        "\"SUM(a^^\"",
    ] {
        check(&yaml(sql), Format::Yaml);
    }
    let json = |sql: &str| {
        format!(
            r#"{{"version": "0.3.0.dev0", "name": "m", "datasets": [{{"name": "orders",
            "source": "a.b.orders", "fields": [{{"name": "id", "expression": {{"sql": "id"}}}}]}}],
            "metrics": [{{"name": "total", "expression": {{"sql": "{sql}"}}}}]}}"#
        )
    };
    check(&json(r"caf\u00e9 ^b^"), Format::Json);
    check(&json(r"SUM(caf\u00e9^^"), Format::Json);
}

#[test]
fn approximate_positions_are_marked() {
    // Every escape is a run of its own, and this has more than a document may keep.
    let filler = "\\t".repeat(1_000_001);
    let text = yaml("\"SUM(\\u00e9\"").replacen(
        "name: m",
        &format!("name: m\ndescription: \"{filler}\""),
        1,
    );
    let model = load(&text, Format::Yaml);
    let source = metric(&model).sql().expect("portable text");
    assert!(!source.has_exact_source_map());
    let error = parse(metric(&model)).expect_err("it is rejected");
    assert_eq!(error.code, Code::Unexpected);
    assert_eq!(error.span, Some(source.span()));
    assert!(!error.span_is_exact);
    assert_eq!(error.range, source.as_str().len()..source.as_str().len());
}

#[test]
fn dialect_entries_are_never_portable() {
    let dialects = "\n        nonportable_dialects:\n          - dialect: OSSIE_SQL_2026\n            expression: \"a b (\"";
    let only = yaml("x").replacen(" sql: x", dialects, 1);
    let model = load(&only, Format::Yaml);
    assert!(matches!(parse(metric(&model)), Ok(Portable::DialectOnly)));
    let both = only.replacen(
        "        nonportable",
        "        sql: x\n        nonportable",
        1,
    );
    let model = load(&both, Format::Yaml);
    let Ok(Portable::Sql(expr)) = parse(metric(&model)) else {
        panic!("it has portable SQL");
    };
    assert_eq!(format!("{expr:?}"), "x");
}

#[test]
fn text_without_a_document_has_no_span() {
    let error = parse_text("a b").unwrap_err();
    assert_eq!((error.span, error.span_is_exact), (None, false));
}

#[test]
fn parts_of_literals_and_sort_items_have_ranges() {
    for (text, value) in [
        ("DATE '2026-02-30'", "'2026-02-30'"),
        ("TIMESTAMP 'a''b'", "'a''b'"),
    ] {
        let expr = parse_text(text).expect(text);
        let ExprKind::TypedLiteral(literal) = expr.kind() else {
            panic!("{expr:?}");
        };
        assert_eq!(&text[literal.value_range.clone()], value);
    }
    for (order, direction, nulls) in [
        (
            "a DESC NULLS /**/ LAST",
            Some((Direction::Descending, "DESC")),
            Some((NullPlacement::Last, "NULLS /**/ LAST")),
        ),
        (
            "a NULLS FIRST",
            None,
            Some((NullPlacement::First, "NULLS FIRST")),
        ),
        ("a asc", Some((Direction::Ascending, "asc")), None),
    ] {
        let text = format!("f() OVER (ORDER BY {order})");
        let expr = parse_text(&text).expect(&text);
        let ExprKind::Call(call) = expr.kind() else {
            panic!("{expr:?}");
        };
        let window = call.over.as_ref().expect("a window");
        let item = &window.order_by.as_ref().expect("an order").items[0];
        let written = item.direction.as_ref();
        let written = written.map(|it| (it.value, &text[it.range.clone()]));
        assert_eq!(written, direction, "{text}");
        let written = item.nulls.as_ref();
        let written = written.map(|it| (it.value, &text[it.range.clone()]));
        assert_eq!(written, nulls, "{text}");
    }
}
