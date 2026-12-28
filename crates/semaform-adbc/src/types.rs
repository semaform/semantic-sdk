//! Which types of columns a result can have.
#![forbid(unsafe_code)]

use arrow_schema::{DataType, Field, Schema};

/// The key for the name of an extension in a field's metadata.
const NAME: &str = arrow_schema::extension::EXTENSION_TYPE_NAME_KEY;

/// A column of a type that is not supported.
pub(crate) struct Refused {
    /// From 1.
    pub(crate) position: usize,
    /// The column's name, and the way to the part of it that has the type.
    pub(crate) path: String,
    pub(crate) what: &'static str,
}

/// The first column with a type that is not supported.
pub(crate) fn refused(schema: &Schema) -> Option<Refused> {
    let mut columns = schema.fields().iter().enumerate();
    columns.find_map(|(i, field)| {
        let (path, what) = inside(field)?;
        let position = i + 1;
        Some(Refused {
            position,
            path,
            what,
        })
    })
}

/// The path to the first part of a field that is not supported, and what that is.
fn inside(field: &Field) -> Option<(String, &'static str)> {
    let here = |what| Some((field.name().clone(), what));
    let within = |part: &Field| {
        let (path, what) = inside(part)?;
        Some((format!("{}.{path}", field.name()), what))
    };
    // A driver marks a type like this if Arrow has none for it.
    if field.metadata().get(NAME).map(String::as_str) == Some("arrow.opaque") {
        return here("a type without an Arrow type");
    }
    // There is no arm for other types, so that a new one is noticed.
    match field.data_type() {
        DataType::Null
        | DataType::Boolean
        | DataType::Int8
        | DataType::Int16
        | DataType::Int32
        | DataType::Int64
        | DataType::UInt8
        | DataType::UInt16
        | DataType::UInt32
        | DataType::UInt64
        | DataType::Float16
        | DataType::Float32
        | DataType::Float64
        | DataType::Timestamp(..)
        | DataType::Date32
        | DataType::Date64
        | DataType::Time32(_)
        | DataType::Time64(_)
        | DataType::Duration(_)
        | DataType::Interval(_)
        | DataType::Binary
        | DataType::FixedSizeBinary(_)
        | DataType::LargeBinary
        | DataType::BinaryView
        | DataType::Utf8
        | DataType::LargeUtf8
        | DataType::Utf8View
        | DataType::Decimal32(..)
        | DataType::Decimal64(..)
        | DataType::Decimal128(..)
        | DataType::Decimal256(..) => None,
        DataType::List(item)
        | DataType::LargeList(item)
        | DataType::ListView(item)
        | DataType::LargeListView(item)
        | DataType::FixedSizeList(item, _)
        | DataType::Map(item, _) => within(item),
        DataType::Struct(fields) => fields.iter().find_map(|field| within(field)),
        DataType::Union(..) => here("a union"),
        DataType::Dictionary(..) => here("a dictionary"),
        DataType::RunEndEncoded(..) => here("run-end encoded data"),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use arrow_schema::{IntervalUnit, TimeUnit, UnionFields, UnionMode};

    use super::*;

    fn field(name: &str, data_type: DataType) -> Arc<Field> {
        Arc::new(Field::new(name, data_type, true))
    }

    fn check(data_type: DataType) -> Option<(usize, String, &'static str)> {
        let first = Field::new("first", DataType::Int64, true);
        let schema = Schema::new(vec![first, Field::new("a", data_type, true)]);
        refused(&schema).map(|refused| (refused.position, refused.path, refused.what))
    }

    /// Every type that can have others in it, with this one, and the path to it.
    fn around(inner: &Field) -> Vec<(DataType, &'static str)> {
        let item = || Arc::new(inner.clone().with_name("item"));
        let entries = vec![
            field("key", DataType::Utf8),
            Arc::new(inner.clone().with_name("value")),
        ];
        let entries = field("entries", DataType::Struct(entries.into()));
        vec![
            (DataType::List(item()), "a.item"),
            (DataType::LargeList(item()), "a.item"),
            (DataType::FixedSizeList(item(), 2), "a.item"),
            (DataType::ListView(item()), "a.item"),
            (DataType::LargeListView(item()), "a.item"),
            (DataType::Struct(vec![item()].into()), "a.item"),
            (DataType::Map(entries, false), "a.entries.value"),
        ]
    }

    #[test]
    fn every_accepted_type() {
        let units = [
            TimeUnit::Second,
            TimeUnit::Millisecond,
            TimeUnit::Microsecond,
            TimeUnit::Nanosecond,
        ];
        let mut accepted = vec![
            DataType::Null,
            DataType::Boolean,
            DataType::Int8,
            DataType::Int16,
            DataType::Int32,
            DataType::Int64,
            DataType::UInt8,
            DataType::UInt16,
            DataType::UInt32,
            DataType::UInt64,
            DataType::Float16,
            DataType::Float32,
            DataType::Float64,
            DataType::Date32,
            DataType::Date64,
            DataType::Time32(TimeUnit::Second),
            DataType::Time64(TimeUnit::Nanosecond),
            DataType::Interval(IntervalUnit::MonthDayNano),
            DataType::Binary,
            DataType::FixedSizeBinary(16),
            DataType::LargeBinary,
            DataType::BinaryView,
            DataType::Utf8,
            DataType::LargeUtf8,
            DataType::Utf8View,
            DataType::Decimal32(9, 2),
            DataType::Decimal64(18, 2),
            DataType::Decimal128(38, 2),
            DataType::Decimal256(76, -2),
        ];
        for unit in units {
            accepted.push(DataType::Timestamp(unit, None));
            accepted.push(DataType::Timestamp(unit, Some("UTC".into())));
            accepted.push(DataType::Duration(unit));
        }
        for inner in accepted {
            assert_eq!(check(inner.clone()), None, "{inner}");
            for (outer, _) in around(&Field::new("x", inner, true)) {
                assert_eq!(check(outer.clone()), None, "{outer}");
            }
        }
        // Other extensions say more about a type that Arrow has.
        let uuid = Field::new("x", DataType::FixedSizeBinary(16), true);
        let uuid = uuid.with_metadata([(NAME.to_owned(), "arrow.uuid".to_owned())]);
        assert!(refused(&Schema::new(vec![uuid])).is_none());
    }

    #[test]
    fn refused_at_every_depth() {
        let int = || field("i", DataType::Int64);
        let union = UnionFields::from_iter([(0, int())]);
        let ends = field("run_ends", DataType::Int32);
        let opaque = Field::new("x", DataType::Utf8, true)
            .with_metadata([(NAME.to_owned(), "arrow.opaque".to_owned())]);
        let plain = |data_type| Field::new("x", data_type, true);
        for (inner, what) in [
            (plain(DataType::Union(union, UnionMode::Dense)), "a union"),
            (
                plain(DataType::Dictionary(
                    Box::new(DataType::Int32),
                    Box::new(DataType::Utf8),
                )),
                "a dictionary",
            ),
            (
                plain(DataType::RunEndEncoded(ends, int())),
                "run-end encoded data",
            ),
            (opaque, "a type without an Arrow type"),
        ] {
            let found = refused(&Schema::new(vec![inner.clone()])).unwrap();
            assert_eq!((found.position, found.what), (1, what));
            for (outer, path) in around(&inner) {
                assert_eq!(check(outer), Some((2, path.to_owned(), what)));
            }
        }
    }
}
