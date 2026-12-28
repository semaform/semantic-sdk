//! Lookups. The option `test.catalog` says how they answer:
//!
//! | Value | Meaning |
//! |---|---|
//! | `tree` | With what is in `tree`, whatever was asked for. This is the default |
//! | `fail` | With an error |
//! | `wait` | Not before it is cancelled, and then with an error |
//! | `late` | After 300 ms, cancelled or not |
//! | `untyped`, `unnamed`, `short` | With a name that is a number, no name, or no list of schemas |
//! | `no table`, `no schema` | With a record that is null |
//! | `empty`, `empty short` | Without a batch |
//! | `partial` | With one batch and then an error |
//! | `cut` | With one batch, and then with an end without an error when it is cancelled |

use std::ffi::{CStr, c_char, c_int};
use std::sync::Arc;
use std::time::Duration;

use adbc_core::constants::{
    ADBC_STATUS_CANCELLED, ADBC_STATUS_INTERNAL, ADBC_STATUS_NOT_FOUND, ADBC_STATUS_OK,
};
use adbc_core::error::AdbcStatusCode;
use adbc_ffi::{FFI_AdbcConnection, FFI_AdbcError};
use arrow_array::ffi_stream::FFI_ArrowArrayStream;
use arrow_array::{
    Array, ArrayRef, Int64Array, ListArray, RecordBatch, RecordBatchIterator, StringArray,
    StructArray,
};
use arrow_buffer::{NullBuffer, OffsetBuffer};
use arrow_schema::ffi::FFI_ArrowSchema;
use arrow_schema::{ArrowError, DataType, Field, Fields, Schema, UnionFields, UnionMode};

use crate::statement::{Failure, answer};
use crate::{Connected, connected, message, note, option};

impl Connected {
    fn note(&self, what: &str) {
        note(option(&self.options, "test.log"), what);
    }

    fn catalog(&self) -> &str {
        option(&self.options, "test.catalog").unwrap_or("tree")
    }

    /// `before` is how many cancels there were before this lookup was in the log.
    fn look_up(&self, before: u64) -> Result<(), Failure> {
        match self.catalog() {
            "fail" => Err((ADBC_STATUS_INTERNAL, message(&self.options))),
            "wait" => match self.cancels.wait(before, Duration::from_secs(10)) {
                true => Err((ADBC_STATUS_CANCELLED, "cancelled".to_owned())),
                false => Ok(()),
            },
            "late" => {
                std::thread::sleep(Duration::from_millis(300));
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

/// A name as it was given, for the log.
unsafe fn given(name: *const c_char) -> String {
    if name.is_null() {
        return "-".to_owned();
    }
    format!("{:?}", unsafe { CStr::from_ptr(name) }.to_str().unwrap())
}

fn records(columns: Vec<(&str, ArrayRef)>) -> StructArray {
    let field =
        |(name, column): &(&str, ArrayRef)| Field::new(*name, column.data_type().clone(), true);
    let fields: Fields = columns.iter().map(field).collect();
    let columns = columns.into_iter().map(|(_, column)| column).collect();
    StructArray::new(fields, columns, None)
}

/// The records, of which the first is null if `without`. Its columns keep their values.
fn without_first(records: StructArray, without: bool) -> StructArray {
    let (fields, columns, _) = records.into_parts();
    let count = columns[0].len();
    let nulls = NullBuffer::from_iter((0..count).map(|i| i > 0 || !without));
    StructArray::new(fields, columns, Some(nulls))
}

/// Lists with these lengths, of which `None` is null.
fn lists<const N: usize>(items: StructArray, lengths: [Option<usize>; N]) -> ArrayRef {
    let field = Arc::new(Field::new("item", items.data_type().clone(), true));
    let offsets = OffsetBuffer::from_lengths(lengths.map(Option::unwrap_or_default));
    let nulls = NullBuffer::from_iter(lengths.map(|length| length.is_some()));
    Arc::new(ListArray::new(field, offsets, Arc::new(items), Some(nulls)))
}

fn tree(form: &str) -> RecordBatch {
    let names =
        |names: &[Option<&str>]| -> ArrayRef { Arc::new(StringArray::from(names.to_vec())) };
    let first = if form == "unnamed" { None } else { Some("a_b") };
    let (table, view) = (Some("TABLE"), Some("VIEW"));
    let objects = records(vec![
        (
            "table_name",
            names(&[
                first,
                Some("a1b"),
                Some("A_B"),
                Some("a\\b"),
                Some("x%"),
                Some("loose"),
                Some("bare"),
                Some("free"),
            ]),
        ),
        (
            "table_type",
            names(&[table, view, table, table, None, table, table, view]),
        ),
    ]);
    let objects = without_first(objects, form == "no table");
    let schemas = records(vec![
        (
            "db_schema_name",
            names(&[Some("main"), None, Some(""), Some("main")]),
        ),
        (
            "db_schema_tables",
            lists(objects, [Some(5), Some(1), Some(1), Some(1)]),
        ),
    ]);
    let schemas = without_first(schemas, form == "no schema");
    let catalogs = names(&[Some("db"), Some(""), None, Some("hollow")]);
    let numbers = Arc::new(Int64Array::from(vec![1, 2, 3, 4]));
    let mut columns = vec![
        (
            "catalog_name",
            if form == "untyped" { numbers } else { catalogs },
        ),
        (
            "catalog_db_schemas",
            lists(schemas, [Some(2), Some(1), Some(1), None]),
        ),
    ];
    if form.ends_with("short") {
        columns.pop();
    }
    records(columns).into()
}

pub unsafe extern "C" fn get_objects(
    connection: *mut FFI_AdbcConnection,
    _depth: c_int,
    catalog: *const c_char,
    schema: *const c_char,
    name: *const c_char,
    _types: *const *const c_char,
    _column: *const c_char,
    result: *mut FFI_ArrowArrayStream,
    error: *mut FFI_AdbcError,
) -> AdbcStatusCode {
    unsafe {
        let connected = connected(connection);
        let before = connected.cancels.count();
        let names = [catalog, schema, name].map(|name| given(name));
        connected.note(&format!("objects {}", names.join(" ")));
        if let Err(failure) = connected.look_up(before) {
            return answer(Err(failure), error, &connected.options);
        }
        let batch = tree(connected.catalog());
        let schema = batch.schema();
        // In two parts, because a driver may do that.
        let mut batches = vec![Ok(batch.slice(0, 1)), Ok(batch.slice(1, 3))];
        match connected.catalog() {
            "partial" => {
                let text = message(&connected.options);
                batches[1] = Err(ArrowError::ComputeError(text));
            }
            "cut" => {
                let cancels = Arc::clone(&connected.cancels);
                let log = option(&connected.options, "test.log").map(str::to_owned);
                let first = Some(batches.swap_remove(0));
                let rest = std::iter::from_fn(move || {
                    note(log.as_deref(), "second batch");
                    cancels.wait(before, Duration::from_secs(10));
                    None
                });
                let batches = RecordBatchIterator::new(first.into_iter().chain(rest), schema);
                result.write_unaligned(FFI_ArrowArrayStream::new(Box::new(batches)));
                return ADBC_STATUS_OK;
            }
            form if form.starts_with("empty") => batches.clear(),
            _ => {}
        }
        let batches = RecordBatchIterator::new(batches, schema);
        result.write_unaligned(FFI_ArrowArrayStream::new(Box::new(batches)));
    }
    ADBC_STATUS_OK
}

pub unsafe extern "C" fn get_table_schema(
    connection: *mut FFI_AdbcConnection,
    catalog: *const c_char,
    schema: *const c_char,
    name: *const c_char,
    result: *mut FFI_ArrowSchema,
    error: *mut FFI_AdbcError,
) -> AdbcStatusCode {
    unsafe {
        let connected = connected(connection);
        let before = connected.cancels.count();
        let names = [catalog, schema, name].map(|name| given(name));
        connected.note(&format!("table {}", names.join(" ")));
        let known = match connected.look_up(before) {
            Ok(()) if names[2] == "\"t\"" => Ok(()),
            Ok(()) => Err((ADBC_STATUS_NOT_FOUND, format!("no table {}", names[2]))),
            failure => failure,
        };
        if known.is_err() {
            return answer(known, error, &connected.options);
        }
        let part = Arc::new(Field::new("a", DataType::Int64, true));
        let union = DataType::Union(UnionFields::from_iter([(0, part)]), UnionMode::Sparse);
        let schema = Schema::new(vec![
            Field::new("n", DataType::Int64, false),
            Field::new("u", union, true),
        ]);
        result.write_unaligned(FFI_ArrowSchema::try_from(&schema).unwrap());
    }
    ADBC_STATUS_OK
}

pub unsafe extern "C" fn cancel(
    connection: *mut FFI_AdbcConnection,
    _: *mut FFI_AdbcError,
) -> AdbcStatusCode {
    let connected = unsafe { connected(connection) };
    connected.note("cancel connection");
    connected.cancels.add();
    ADBC_STATUS_OK
}
