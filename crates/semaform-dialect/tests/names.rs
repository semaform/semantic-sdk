//! How names are written for Snowflake.

use semaform_dialect::snowflake::{part, write_name};
use semaform_dialect::{Name, NameError};
use semaform_expr::{ExprKind, Ident, parse_text};

fn written(parts: &[&str]) -> Result<String, NameError> {
    write_name(&Name::new(parts.iter().copied())?)
}

#[test]
fn names_are_quoted() {
    for (parts, expected) in [
        (&["ORDERS", "AMOUNT"][..], r#""ORDERS"."AMOUNT""#),
        (&[r#"a"b"#], r#""a""b""#),
        (&["select"], r#""select""#),
        (&["a--b"], r#""a--b""#),
        (&["a.b", "c"], r#""a.b"."c""#),
        (&["a\tb"], "\"a\tb\""),
    ] {
        assert_eq!(written(parts).as_deref(), Ok(expected));
    }
}

#[test]
fn bad_names_are_refused() {
    let no_parts: [&str; 0] = [];
    assert_eq!(Name::new(no_parts), Err(NameError::NoParts));
    assert_eq!(Name::new([""]), Err(NameError::EmptyPart));
    assert_eq!(Name::new(["a", ""]), Err(NameError::EmptyPart));
    assert!(written(&["é".repeat(255).as_str()]).is_ok());
    let long = "é".repeat(256);
    assert_eq!(written(&[long.as_str()]), Err(NameError::TooLong));
    for bad in ["a\0", "a\rb", "\n"] {
        assert_eq!(written(&["t", bad]), Err(NameError::Control), "{bad:?}");
    }
}

fn ident(sql: &str) -> Ident {
    let expr = parse_text(sql).expect("a name");
    match expr.kind() {
        ExprKind::Name(name) => name.parts[0].clone(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn parts_follow_the_expression() {
    for (sql, expected) in [
        ("amount", Ok("AMOUNT")),
        ("Amount", Ok("AMOUNT")),
        (r#""amount""#, Ok("amount")),
        (r#""a""b""#, Ok(r#"a"b"#)),
        (r#""größe""#, Ok("größe")),
        ("größe", Err(NameError::NotAscii)),
    ] {
        assert_eq!(
            part(&ident(sql)).as_deref(),
            expected.as_ref().map(|it| *it)
        );
    }
}
