//! How names and types are read and written for Databricks.

mod common;

use common::cases::Setting;
use semaform_dialect::databricks::{CatalogError, Type, part, write_name};
use semaform_dialect::{Name, NameError};
use semaform_expr::{ExprKind, parse_text};

fn written(parts: &[&str]) -> Result<String, NameError> {
    write_name(&Name::new(parts.iter().copied())?)
}

#[test]
fn types_are_read_from_the_catalog() {
    let decimal = |precision, scale| Type::Decimal { precision, scale };
    for (text, expected) in [
        ("decimal(12,2)", decimal(12, 2)),
        ("DECIMAL(12, 2)", decimal(12, 2)),
        ("decimal(38,38)", decimal(38, 38)),
        ("tinyint", Type::TinyInt),
        ("smallint", Type::SmallInt),
        ("int", Type::Int),
        ("bigint", Type::BigInt),
        ("float", Type::Float),
        ("double", Type::Double),
        ("boolean", Type::Boolean),
        ("date", Type::Date),
        ("string", Type::Text),
        ("string collate UTF8_BINARY", Type::Text),
        ("string collate UTF8_LCASE", Type::Other),
        ("varchar(10)", Type::Other),
        ("timestamp_ntz", Type::Timestamp),
        ("timestamp_ntz(6)", Type::Timestamp),
        ("timestamp_ntz(9)", Type::Other),
        ("timestamp", Type::LocalTimestamp),
        ("time(6)", Type::Time),
        ("array<int>", Type::Other),
        ("decfloat", Type::Other),
        ("", Type::Other),
    ] {
        assert_eq!(Type::from_catalog(text), Ok(expected), "{text}");
    }
    for (text, expected) in [
        ("decimal", CatalogError::NoDigits),
        ("decimal(12)", CatalogError::NoDigits),
        ("decimal(39,2)", CatalogError::ImpossibleDigits),
        ("decimal(2,3)", CatalogError::ImpossibleDigits),
        ("decimal(0,0)", CatalogError::ImpossibleDigits),
        ("decimal(999,2)", CatalogError::ImpossibleDigits),
    ] {
        assert_eq!(Type::from_catalog(text), Err(expected), "{text}");
    }
}

#[test]
fn names_have_backticks() {
    for (parts, expected) in [
        (&["customer", "c_name"][..], "`customer`.`c_name`"),
        (&["a`b"], "`a``b`"),
        (&["select"], "`select`"),
        (&["a.b\"c"], "`a.b\"c`"),
    ] {
        assert_eq!(written(parts).as_deref(), Ok(expected));
    }
    for bad in ["a\nb", "a\u{7f}b", "a\tb", "\0", "\u{1f}"] {
        assert_eq!(written(&["t", bad]), Err(NameError::Control), "{bad:?}");
    }
    assert!(written(&["é".repeat(255).as_str()]).is_ok());
    let long = "é".repeat(256);
    assert_eq!(written(&[long.as_str()]), Err(NameError::TooLong));
}

#[test]
fn a_name_keeps_its_case() {
    for (sql, expected) in [
        ("Amount", "Amount"),
        (r#""Amount""#, "Amount"),
        ("größe", "größe"),
        (r#""a""b""#, r#"a"b"#),
    ] {
        let expr = parse_text(sql).expect("a name");
        let ExprKind::Name(name) = expr.kind() else {
            panic!("{sql}");
        };
        assert_eq!(part(&name.parts[0]).as_deref(), Ok(expected));
    }
}

#[test]
fn the_source_names_the_column() {
    // The column is `AMOUNT` in the files, and found without regard to case.
    let setting = Setting::new("field", "Amount").expect("a field");
    let written = setting.render_databricks().expect("it is written");
    assert_eq!(written.sql, "`AMOUNT`");
}

#[test]
fn a_catalog_can_have_no_impossible_column() {
    let setting = Setting::new("field", "amount").expect("a field");
    for (column_type, message) in [
        (Type::Null, "impossible type"),
        (
            Type::Decimal {
                precision: 39,
                scale: 0,
            },
            "impossible type",
        ),
    ] {
        let refused = setting
            .render_databricks_with("AMOUNT", column_type)
            .expect_err("refused");
        assert!(refused.to_string().contains(message), "{refused}");
    }
}
