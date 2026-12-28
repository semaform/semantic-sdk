//! Results. The command `result NAME` chooses one:
//!
//! | Result | Content |
//! |---|---|
//! | `values` | One batch with columns of several types, whose second row is null |
//! | `batches` | `n` in batches of 2, 0 and 1 rows: 1, 2, 3 |
//! | `empty` | `n` and no batch |
//! | `none` | No column and no batch. This is the default |
//! | `union` | `n` and a column `u` of a type that is not supported |
//! | `named NAME` | One such column with this name and no batch. `{OPTION}` stands for an option |
//! | `plain NAME` | The same with a type that is supported |
//! | `unreadable` | Its schema cannot be read |
//!
//! `STEP` can be `batch N` in the commands of `statement.rs`.

use std::ffi::{CString, c_char, c_int, c_void};
use std::ptr::NonNull;
use std::sync::Arc;

use adbc_core::constants::ADBC_STATUS_CANCELLED;
use arrow_array::builder::{Decimal128Builder, Int64Builder, StringBuilder};
use arrow_array::ffi_stream::FFI_ArrowArrayStream;
use arrow_array::{
    Array, ArrayRef, Int64Array, RecordBatch, RecordBatchReader, TimestampMicrosecondArray,
    TimestampNanosecondArray, UnionArray, make_array,
};
use arrow_buffer::Buffer;
use arrow_schema::{ArrowError, DataType, Field, Schema, SchemaRef};

use crate::statement::Statement;
use crate::{filled, note, option};

struct Rows {
    statement: Statement,
    schema: SchemaRef,
    batches: std::vec::IntoIter<RecordBatch>,
    given: usize,
}

impl Iterator for Rows {
    type Item = Result<RecordBatch, ArrowError>;

    fn next(&mut self) -> Option<Self::Item> {
        let step = format!("batch {}", self.given);
        self.statement.note(&step);
        if let Err((status, text)) = self.statement.step(&step) {
            if status == ADBC_STATUS_CANCELLED && self.statement.command("cut").is_some() {
                return None;
            }
            return Some(Err(ArrowError::ComputeError(text)));
        }
        self.given += 1;
        self.batches.next().map(Ok)
    }
}

impl RecordBatchReader for Rows {
    fn schema(&self) -> SchemaRef {
        Arc::clone(&self.schema)
    }
}

impl Drop for Rows {
    fn drop(&mut self) {
        self.statement.note("result released");
    }
}

/// The memory of a batch.
struct Memory {
    /// Keeps the memory until this is dropped.
    buffer: Buffer,
    log: Option<String>,
}

impl Drop for Memory {
    fn drop(&mut self) {
        note(self.log.as_deref(), "batch released");
    }
}

/// The batch with a first column that writes a line when its memory is released.
fn noted(batch: &RecordBatch, log: Option<&str>) -> RecordBatch {
    let mut columns = batch.columns().to_vec();
    let data = columns[0].to_data();
    let memory = Arc::new(Memory {
        buffer: data.buffers()[0].clone(),
        log: log.map(str::to_owned),
    });
    let start = NonNull::new(memory.buffer.as_ptr().cast_mut()).unwrap();
    let length = memory.buffer.len();
    let buffer = unsafe { Buffer::from_custom_allocation(start, length, memory) };
    let data = data.into_builder().buffers(vec![buffer]).build().unwrap();
    columns[0] = make_array(data);
    RecordBatch::try_new(batch.schema(), columns).unwrap()
}

fn batch(columns: Vec<(&str, ArrayRef)>) -> RecordBatch {
    let field =
        |(name, column): &(&str, ArrayRef)| Field::new(*name, column.data_type().clone(), true);
    let schema = Schema::new(columns.iter().map(field).collect::<Vec<_>>());
    let columns = columns.into_iter().map(|(_, column)| column).collect();
    RecordBatch::try_new(Arc::new(schema), columns).unwrap()
}

fn values() -> RecordBatch {
    let largest = 99_999_999_999_999_999_999_999_999_999_999_999_999_i128;
    let mut n = Int64Builder::new();
    let mut d = Decimal128Builder::new().with_data_type(DataType::Decimal128(38, 2));
    let mut s = StringBuilder::new();
    for (number, decimal, text) in [
        (Some(i64::MIN), Some(largest), Some("ü")),
        (None, None, None),
        (Some(i64::MAX), Some(-largest), Some("")),
    ] {
        n.append_option(number);
        d.append_option(decimal);
        s.append_option(text);
    }
    let times = vec![Some(-1), None, Some(1_700_000_000_123_456)];
    batch(vec![
        ("n", Arc::new(n.finish())),
        ("d", Arc::new(d.finish())),
        (
            "t",
            Arc::new(TimestampMicrosecondArray::from(times.clone())),
        ),
        (
            "z",
            Arc::new(TimestampNanosecondArray::from(times).with_timezone("Europe/Berlin")),
        ),
        ("s", Arc::new(s.finish())),
    ])
}

fn union() -> ArrayRef {
    let field = Arc::new(Field::new("a", DataType::Int64, true));
    let fields = [(0, field)].into_iter().collect();
    let values = Arc::new(Int64Array::from(vec![1]));
    Arc::new(UnionArray::try_new(fields, vec![0].into(), None, vec![values]).unwrap())
}

/// The result that the SQL asks for.
pub fn result(statement: &Statement) -> FFI_ArrowArrayStream {
    let numbers = |numbers: &[i64]| -> RecordBatch {
        batch(vec![("n", Arc::new(Int64Array::from(numbers.to_vec())))])
    };
    let (schema, batches) = match statement.command("result").unwrap_or("none") {
        "values" => (values().schema(), vec![values()]),
        "batches" => {
            let batches = [&[1, 2][..], &[], &[3]].map(numbers);
            (batches[0].schema(), batches.to_vec())
        }
        "empty" => (numbers(&[]).schema(), Vec::new()),
        "none" => (Arc::new(Schema::empty()), Vec::new()),
        "union" => {
            let union = batch(vec![
                ("n", Arc::new(Int64Array::from(vec![1]))),
                ("u", union()),
            ]);
            (union.schema(), vec![union])
        }
        name if name.starts_with("named ") => {
            let name = filled(&statement.options, &name["named ".len()..]);
            (batch(vec![(name.as_str(), union())]).schema(), Vec::new())
        }
        name if name.starts_with("plain ") => {
            let name = filled(&statement.options, &name["plain ".len()..]);
            let column: ArrayRef = Arc::new(Int64Array::from(vec![1]));
            (batch(vec![(name.as_str(), column)]).schema(), Vec::new())
        }
        "unreadable" => return unreadable("no schema".to_owned()),
        other => panic!("there is no result {other}"),
    };
    let log = option(&statement.options, "test.log");
    let batches: Vec<_> = batches.iter().map(|batch| noted(batch, log)).collect();
    FFI_ArrowArrayStream::new(Box::new(Rows {
        statement: statement.clone(),
        schema,
        batches: batches.into_iter(),
        given: 0,
    }))
}

/// A stream as in Arrow's C interface. The one of the crate has no public fields.
#[repr(C)]
struct Raw {
    get_schema: unsafe extern "C" fn(*mut Raw, *mut c_void) -> c_int,
    get_next: unsafe extern "C" fn(*mut Raw, *mut c_void) -> c_int,
    get_last_error: unsafe extern "C" fn(*mut Raw) -> *const c_char,
    release: Option<unsafe extern "C" fn(*mut Raw)>,
    text: *mut c_char,
}

fn unreadable(text: String) -> FFI_ArrowArrayStream {
    unsafe extern "C" fn fails(_: *mut Raw, _: *mut c_void) -> c_int {
        5
    }
    unsafe extern "C" fn text_of(stream: *mut Raw) -> *const c_char {
        unsafe { (*stream).text }
    }
    unsafe extern "C" fn release(stream: *mut Raw) {
        unsafe {
            drop(CString::from_raw((*stream).text));
            (*stream).release = None;
        }
    }
    let raw = Raw {
        get_schema: fails,
        get_next: fails,
        get_last_error: text_of,
        release: Some(release),
        text: CString::new(text).unwrap().into_raw(),
    };
    // Both have the layout that Arrow's C interface prescribes.
    unsafe { std::mem::transmute::<Raw, FFI_ArrowArrayStream>(raw) }
}
