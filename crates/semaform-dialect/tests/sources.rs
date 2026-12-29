//! What a caller can get wrong about its names and columns.

mod common;

use common::Shop;
use common::cases::Setting;
use semaform_dialect::snowflake::{CatalogError, Column, Refused, Source, Type, render};
use semaform_dialect::{Code, Name};
use semaform_expr::{DatasetId, DatasetMetricId, FieldId, Ident};

/// The shop, but with one name for everything of a kind.
#[derive(Default)]
struct Odd {
    shop: Option<Shop>,
    column: Option<Option<Column>>,
    field: Option<Option<Name>>,
    metric: Option<Option<Name>>,
}

impl Source for Odd {
    fn column(&self, dataset: DatasetId, column: &Ident) -> Option<Column> {
        let shop = self.shop.as_ref()?;
        self.column
            .clone()
            .unwrap_or_else(|| shop.column(dataset, column))
    }

    fn field(&self, field: FieldId) -> Option<Name> {
        let shop = self.shop.as_ref()?;
        self.field.clone().unwrap_or_else(|| shop.field(field))
    }

    fn metric(&self, metric: DatasetMetricId) -> Option<Name> {
        let shop = self.shop.as_ref()?;
        self.metric.clone().unwrap_or_else(|| shop.metric(metric))
    }
}

#[track_caller]
fn refuses(kind: &str, expression: &str, at: &str, mut odd: Odd) -> Refused {
    let setting = Setting::new(kind, expression).expect("valid");
    let columns = setting.shop.columns.clone();
    let model = setting.shop.model.clone();
    odd.shop = Some(Shop { model, columns });
    let refused = render(&setting.shop.model, setting.owner, &odd).expect_err("it is refused");
    assert_eq!(setting.refusals(&refused), [format!("DIA003 at {at}")]);
    assert_eq!(refused.refusals[0].code, Code::UnknownName);
    refused
}

fn name(text: &str) -> Name {
    Name::new([text]).expect("a name")
}

#[test]
fn a_missing_name_is_refused() {
    let odd = Odd {
        column: Some(None),
        ..Odd::default()
    };
    refuses("field", "amount", "amount", odd);
    let odd = Odd {
        field: Some(None),
        ..Odd::default()
    };
    refuses("model_metric", "SUM(orders.amount)", "orders.amount", odd);
    let odd = Odd {
        metric: Some(None),
        ..Odd::default()
    };
    refuses(
        "model_metric",
        "AGG(orders.revenue)",
        "AGG(orders.revenue)",
        odd,
    );
}

#[test]
fn a_name_that_cannot_be_written_is_refused() {
    let long = "x".repeat(256);
    for bad in ["a\nb", "a\rb", "a\0b", &long] {
        let column = Column {
            name: name(bad),
            column_type: Type::Boolean,
        };
        let odd = Odd {
            column: Some(Some(column)),
            ..Odd::default()
        };
        let refused = refuses("field", "amount", "amount", odd);
        assert!(!refused.to_string().contains(bad), "{refused}");
        let odd = Odd {
            field: Some(Some(name(bad))),
            ..Odd::default()
        };
        refuses("model_metric", "SUM(orders.amount)", "orders.amount", odd);
    }
}

#[test]
fn an_impossible_type_is_refused_wherever_it_is_used() {
    let number = |precision, scale| Type::Number { precision, scale };
    for column_type in [
        number(0, 0),
        number(3, 5),
        number(39, 0),
        number(38, 38),
        number(255, 255),
        Type::Null,
    ] {
        for expression in ["amount", "COALESCE(amount, 0)", "amount IS NULL"] {
            let column = Column {
                name: name("X"),
                column_type,
            };
            let odd = Odd {
                column: Some(Some(column)),
                ..Odd::default()
            };
            refuses("field", expression, "amount", odd);
        }
        let column = Column {
            name: name("X"),
            column_type,
        };
        let odd = Odd {
            column: Some(Some(column)),
            ..Odd::default()
        };
        refuses(
            "dataset_metric",
            "COUNT(source.amount)",
            "source.amount",
            odd,
        );
    }
}

#[test]
fn types_are_read_from_the_catalog() {
    for (name, expected) in [
        ("FLOAT", Type::Float),
        ("TEXT", Type::Text),
        ("text", Type::Text),
        ("BOOLEAN", Type::Boolean),
        ("DATE", Type::Date),
        ("TIME", Type::Time),
        ("TIMESTAMP_NTZ", Type::Timestamp),
        ("TIMESTAMP_TZ", Type::OffsetTimestamp),
        ("TIMESTAMP_LTZ", Type::LocalTimestamp),
        ("VARIANT", Type::Other),
        ("DECFLOAT", Type::Other),
        ("", Type::Other),
    ] {
        assert_eq!(Type::from_catalog(name, None, None), Ok(expected), "{name}");
    }
    let number = |precision, scale| Type::from_catalog("NUMBER", precision, scale);
    let expected = Type::Number {
        precision: 12,
        scale: 2,
    };
    assert_eq!(number(Some(12), Some(2)), Ok(expected));
    for (precision, scale) in [(None, None), (Some(12), None), (None, Some(0))] {
        assert_eq!(number(precision, scale), Err(CatalogError::NoDigits));
    }
    for (precision, scale) in [
        (0, 0),
        (3, 5),
        (39, 0),
        (38, 38),
        (u32::MAX, 0),
        (12, u32::MAX),
    ] {
        let found = number(Some(precision), Some(scale));
        assert_eq!(
            found,
            Err(CatalogError::ImpossibleDigits),
            "{precision}, {scale}"
        );
    }
}
