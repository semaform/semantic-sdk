//! Looking up objects and tables.
#![forbid(unsafe_code)]

use adbc_core::Connection as _;
use adbc_core::options::ObjectDepth;
use arrow_array::cast::AsArray;
use arrow_array::{Array, RecordBatchReader, StringArray, StructArray};
use arrow_schema::{DataType, Fields, SchemaRef};

use crate::connection::{Connection, stopped_error};
use crate::control::{Control, Helper, Stop};
use crate::driver::{driver_error, text_error};
use crate::error::{Code, Error, shown};

/// Which objects to look for. `None` means all.
///
/// Names are compared exactly, with upper and lower case, and are no patterns.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ObjectFilter {
    /// The catalog. `Some("")` means the objects that have none.
    pub catalog: Option<String>,
    /// The schema. `Some("")` means the objects that have none.
    pub schema: Option<String>,
    /// The object's own name, which cannot be empty.
    pub name: Option<String>,
}

/// A table, a view or another object that the driver knows.
///
/// This is what was asked for, like the rows of a query, so nothing in it is redacted.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct CatalogObject {
    /// The catalog, if it has one.
    pub catalog: Option<String>,
    /// The schema, if it has one.
    pub schema: Option<String>,
    /// Its own name.
    pub name: String,
    /// What it is, in the driver's own words, such as `VIEW`.
    pub kind: Option<String>,
}

/// The name of a table. It goes to the driver as it is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TableName {
    /// The catalog. `None` leaves it to the driver.
    pub catalog: Option<String>,
    /// The schema. `None` leaves it to the driver.
    pub schema: Option<String>,
    /// The table's own name, which cannot be empty.
    pub name: String,
}

/// A lookup, and its answer if that is a stream.
struct Lookup {
    // Fields are dropped in this order, so that nothing cancels what is gone.
    _helper: Option<Helper>,
    answer: Option<Box<dyn RecordBatchReader + Send>>,
}

impl Connection {
    /// Lists tables, views and whatever else the driver knows.
    ///
    /// **An empty list only means that the driver showed nothing.** An object can exist without
    /// the right to see it. If you need the difference, ask the database in its own SQL.
    ///
    /// # Errors
    ///
    /// ADB035 if the lookup fails, if a name is empty or has a NUL, or if the driver does not
    /// answer in the form that ADBC prescribes. ADB032 if it reaches the time limit, and ADB033
    /// if it is cancelled.
    pub fn objects(
        &mut self,
        filter: &ObjectFilter,
        control: &Control,
    ) -> Result<Vec<CatalogObject>, Error> {
        let stop = control.start();
        let [catalog, schema, name] =
            [&filter.catalog, &filter.schema, &filter.name].map(Option::as_deref);
        let mut lookup = self.look_up(&stop, [catalog, schema, name])?;
        // ADBC takes these as patterns. So the driver can find too much, but not too little,
        // unless there is a backslash, which only some drivers read as an escape.
        let [catalog, schema, name] =
            [catalog, schema, name].map(|name| name.filter(|name| !name.contains('\\')));
        let answer =
            self.connection
                .get_objects(ObjectDepth::Tables, catalog, schema, name, None, None);
        let answer = answer.map(|answer| lookup.answer = Some(answer));
        self.look_on(&stop)?;
        answer.map_err(|error| self.not_found("list objects", &error))?;
        let strange = || {
            let message = format!(
                "The driver of connection {} did not answer in the form of ADBC",
                shown(&self.name)
            );
            Error::new(Code::LookupFailed, message)
        };
        let mut objects = Vec::new();
        // An answer without a batch has to have the right form too.
        let form = lookup.answer.as_ref().map(|answer| answer.schema());
        if !form.is_some_and(|form| is_catalog(form.fields())) {
            return Err(strange());
        }
        loop {
            self.look_on(&stop)?;
            let batch = lookup.answer.as_mut().and_then(Iterator::next);
            self.look_on(&stop)?;
            let Some(batch) = batch else { break };
            let batch = batch.map_err(|error| {
                let step = "failed to list objects";
                let text = error.to_string();
                text_error(Code::LookupFailed, &self.name, step, &text, &self.secrets)
            })?;
            read(&batch.into(), filter, &mut objects).ok_or_else(strange)?;
        }
        Ok(objects)
    }

    /// The columns of a table with their Arrow types. There can be types that
    /// [`query`](Self::query) refuses.
    ///
    /// Do not rely on `nullable`: some drivers say it of every column.
    ///
    /// # Errors
    ///
    /// As for [`objects`](Self::objects). A missing table is ADB035. Its status differs between
    /// drivers and need not be `NotFound`.
    pub fn table_schema(
        &mut self,
        table: &TableName,
        control: &Control,
    ) -> Result<SchemaRef, Error> {
        let stop = control.start();
        let (catalog, schema) = (table.catalog.as_deref(), table.schema.as_deref());
        let _lookup = self.look_up(&stop, [catalog, schema, Some(&table.name)])?;
        let answer = self
            .connection
            .get_table_schema(catalog, schema, &table.name);
        self.look_on(&stop)?;
        let found = answer.map_err(|error| self.not_found("describe the table", &error))?;
        Ok(SchemaRef::new(found))
    }

    /// Prepares a lookup of a catalog, a schema and an object with these names.
    fn look_up(&mut self, stop: &Stop, names: [Option<&str>; 3]) -> Result<Lookup, Error> {
        self.end_running();
        let failed = |what: &str| {
            let message = format!("The lookup on connection {} {what}", shown(&self.name));
            Error::new(Code::LookupFailed, message)
        };
        if names.iter().flatten().any(|name| name.contains('\0')) {
            return Err(failed("has a name with a NUL"));
        }
        if names[2] == Some("") {
            return Err(failed("has an empty name"));
        }
        self.look_on(stop)?;
        let helper = stop.watch(self.connection.get_cancel_handle());
        let helper = helper.map_err(|_| {
            failed("was not started, because the system has no thread that could stop it")
        })?;
        self.look_on(stop)?;
        Ok(Lookup {
            _helper: helper,
            answer: None,
        })
    }

    /// An error if the lookup has to stop.
    fn look_on(&self, stop: &Stop) -> Result<(), Error> {
        let stopped = |stopped| stopped_error(&self.name, "lookup", stopped, false);
        stop.check().map_err(stopped)
    }

    fn not_found(&self, what: &str, error: &adbc_core::error::Error) -> Error {
        let step = format!("failed to {what}");
        driver_error(Code::LookupFailed, &self.name, &step, error, &self.secrets)
    }
}

/// Whether these columns are what ADBC prescribes: catalogs with lists of schemas with lists of
/// tables. Others are allowed beside them.
fn is_catalog(fields: &Fields) -> bool {
    let has_text = |fields: &Fields, name| {
        let field = fields.find(name);
        field.is_some_and(|(_, field)| *field.data_type() == DataType::Utf8)
    };
    let records = |fields: &Fields, name| match fields.find(name)?.1.data_type() {
        DataType::List(item) => match item.data_type() {
            DataType::Struct(fields) => Some(fields.clone()),
            _ => None,
        },
        _ => None,
    };
    has_text(fields, "catalog_name")
        && records(fields, "catalog_db_schemas").is_some_and(|schemas| {
            has_text(&schemas, "db_schema_name")
                && records(&schemas, "db_schema_tables").is_some_and(|tables| {
                    has_text(&tables, "table_name") && has_text(&tables, "table_type")
                })
        })
}

/// Reads the objects that are looked for from an answer. `None` if a record is null or has no
/// name where ADBC prescribes one.
fn read(
    catalogs: &StructArray,
    filter: &ObjectFilter,
    objects: &mut Vec<CatalogObject>,
) -> Option<()> {
    let names = texts(catalogs, "catalog_name")?;
    for i in 0..catalogs.len() {
        let catalog = present(names, i);
        let Some(schemas) = list(catalogs, "catalog_db_schemas", i)? else {
            continue;
        };
        let names = texts(&schemas, "db_schema_name")?;
        for i in 0..schemas.len() {
            let schema = present(names, i);
            let Some(tables) = list(&schemas, "db_schema_tables", i)? else {
                continue;
            };
            let names = texts(&tables, "table_name")?;
            let kinds = texts(&tables, "table_type")?;
            for i in 0..tables.len() {
                let name = names.is_valid(i).then(|| names.value(i))?;
                if matches(filter.catalog.as_deref(), catalog)
                    && matches(filter.schema.as_deref(), schema)
                    && filter.name.as_deref().is_none_or(|wanted| wanted == name)
                {
                    objects.push(CatalogObject {
                        catalog: catalog.map(str::to_owned),
                        schema: schema.map(str::to_owned),
                        name: name.to_owned(),
                        kind: kinds.is_valid(i).then(|| kinds.value(i).to_owned()),
                    });
                }
            }
        }
    }
    Some(())
}

/// Whether this is what is looked for, with `Some("")` for an object that has none.
fn matches(wanted: Option<&str>, is: Option<&str>) -> bool {
    wanted.is_none_or(|wanted| wanted == is.unwrap_or_default())
}

fn texts<'a>(records: &'a StructArray, name: &str) -> Option<&'a StringArray> {
    records.column_by_name(name)?.as_string_opt()
}

/// The records in a list. `Some(None)` if there is no list.
fn list(records: &StructArray, name: &str, i: usize) -> Option<Option<StructArray>> {
    let lists = records.column_by_name(name)?.as_list_opt::<i32>()?;
    if lists.is_null(i) {
        return Some(None);
    }
    let records = lists.value(i).as_struct_opt()?.clone();
    // The columns can have values even where the whole record is null.
    (records.null_count() == 0).then_some(Some(records))
}

/// The text, if there is one that is not empty. Drivers say in both ways that there is none.
fn present(texts: &StringArray, i: usize) -> Option<&str> {
    texts
        .is_valid(i)
        .then(|| texts.value(i))
        .filter(|text| !text.is_empty())
}
