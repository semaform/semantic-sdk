//! Running statements.
#![forbid(unsafe_code)]

use std::fmt;
use std::iter::FusedIterator;

use adbc_core::{Connection as _, Statement as _};
use arrow_array::RecordBatch;
use arrow_schema::SchemaRef;

use crate::connection::{Connection, Running, stopped_error};
use crate::control::{Control, Stop};
use crate::driver::{driver_error, text_error};
use crate::error::{Code, Error, shown};
use crate::redact::Redacted;
use crate::types::{Refused, refused};

impl Connection {
    /// Runs one statement that has no result, such as DDL, to its end. Gives how many rows it
    /// has changed if the driver knows that.
    ///
    /// **Use [`query`](Self::query) for a `SELECT`.** Here the result is not read, and success does not mean that
    /// all of it could have been computed.
    ///
    /// The SQL goes to the driver as it is. Drivers differ in what they do with several
    /// statements in one text. It should not have credentials in it, because drivers repeat it in
    /// their messages.
    ///
    /// # Errors
    ///
    /// ADB030 if the SQL is empty or has a NUL, ADB031 if the statement fails, ADB032 if it
    /// reaches the time limit, and ADB033 if it is cancelled. After a failed change, see
    /// [`Error::may_have_run`] before you repeat it. After ADB032 and ADB033 it is better to go on
    /// with a new connection, since nothing is known about the state of this one.
    pub fn execute(&mut self, sql: &str, control: &Control) -> Result<Option<u64>, Error> {
        let stop = control.start();
        let mut running = self.give(sql, &stop)?;
        let changed = running.statement.execute_update();
        self.go_on(&stop, true)?;
        let changed = changed.map_err(|error| self.failed("run the statement", &error, true))?;
        Ok(changed.and_then(|rows| u64::try_from(rows).ok()))
    }

    /// Runs one statement and gives its result, batch by batch. See [`Rows`] for how to read it.
    ///
    /// Values are given as the driver gives them. The SQL goes to the driver as for
    /// [`execute`](Self::execute).
    ///
    /// # Errors
    ///
    /// As for [`execute`](Self::execute), and ADB034 if a column has a type that is not
    /// supported. These are unions, dictionaries, run-end encoded data, and what the driver marks
    /// as having no Arrow type. The statement has run by then. More errors can come while the
    /// result is read.
    pub fn query(&mut self, sql: &str, control: &Control) -> Result<Rows<'_>, Error> {
        let stop = control.start();
        let mut running = self.give(sql, &stop)?;
        // `running` has the result at once, so that it is released after the helper has ended.
        let schema = running.statement.execute().map(|result| {
            let schema = result.schema();
            running.result = Some(result);
            schema
        });
        self.go_on(&stop, true)?;
        let schema = schema.map_err(|error| self.failed("run the statement", &error, true))?;
        if let Some(refused) = refused(&schema) {
            return Err(self.unsupported(&refused));
        }
        self.running = Some(running);
        Ok(Rows {
            connection: self,
            stop,
            schema,
            done: false,
        })
    }

    /// Makes a statement and gives the driver its SQL, but does not run it.
    fn give(&mut self, sql: &str, stop: &Stop) -> Result<Running, Error> {
        self.end_running();
        let unusable = if sql.trim().is_empty() {
            Some("is empty")
        } else if sql.contains('\0') {
            Some("has a NUL")
        } else {
            None
        };
        if let Some(why) = unusable {
            let message = format!("The SQL for connection {} {why}", shown(&self.name));
            return Err(Error::new(Code::InvalidStatement, message));
        }
        self.go_on(stop, false)?;
        let made = self.connection.new_statement();
        self.go_on(stop, false)?;
        let statement = made.map_err(|error| self.failed("make a statement", &error, false))?;
        let helper = stop.watch(statement.get_cancel_handle()).map_err(|_| {
            let message = format!(
                "The statement on connection {} was not started, because the system has no thread \
                 that could stop it",
                shown(&self.name)
            );
            Error::new(Code::StatementFailed, message)
        })?;
        let mut running = Running {
            _helper: helper,
            result: None,
            statement,
        };
        self.go_on(stop, false)?;
        // From here on the statement may have run. Some drivers run a part of it now.
        let accepted = running.statement.set_sql_query(sql);
        self.go_on(stop, true)?;
        accepted.map_err(|error| self.failed("accept the statement", &error, true))?;
        Ok(running)
    }

    fn unsupported(&self, refused: &Refused) -> Error {
        // Some databases take the name of a column from the SQL, so it can be a secret.
        let name = match self.secrets.redact(&refused.path) {
            Redacted::Text(path) => format!(", {},", shown(&path)),
            Redacted::Withheld(_) => String::new(),
        };
        let message = format!(
            "Column {}{name} is {}, which is not supported",
            refused.position, refused.what
        );
        Error::new(Code::UnsupportedType, message)
            .with_hint("convert the column in the SQL")
            .with_may_have_run(true)
    }

    /// An error if the statement has to stop.
    fn go_on(&self, stop: &Stop, may_have_run: bool) -> Result<(), Error> {
        let stopped = |stopped| stopped_error(&self.name, "statement", stopped, may_have_run);
        stop.check().map_err(stopped)
    }

    fn failed(&self, what: &str, error: &adbc_core::error::Error, may_have_run: bool) -> Error {
        let step = format!("failed to {what}");
        driver_error(
            Code::StatementFailed,
            &self.name,
            &step,
            error,
            &self.secrets,
        )
        .with_may_have_run(may_have_run)
    }
}

/// The result of a statement: an iterator over its batches. Some of them can have no rows.
///
/// **An error can come after good batches.** The result is complete only if `None` comes without
/// an error before it. After an error there is `None` too. So look at each item, for example with
/// `?`:
///
/// ```no_run
/// # use semaform_adbc::{Connection, Control, Error};
/// # fn count(connection: &mut Connection) -> Result<usize, Error> {
/// let mut count = 0;
/// for batch in connection.query("SELECT 1 AS a", &Control::default())? {
///     count += batch?.num_rows();
/// }
/// # Ok(count)
/// # }
/// ```
///
/// Dropping it early ends the statement. A batch can be kept for longer than everything else.
pub struct Rows<'c> {
    pub(crate) connection: &'c mut Connection,
    stop: Stop,
    schema: SchemaRef,
    done: bool,
}

impl Rows<'_> {
    /// The names and types of the columns.
    #[must_use]
    pub fn schema(&self) -> SchemaRef {
        SchemaRef::clone(&self.schema)
    }

    fn read(&mut self) -> Result<Option<RecordBatch>, Error> {
        self.connection.go_on(&self.stop, true)?;
        let running = self.connection.running.as_mut();
        let Some(result) = running.and_then(|running| running.result.as_mut()) else {
            // This cannot happen, since nothing else can use the connection meanwhile. But `None`
            // would say that the result is complete.
            let message = format!(
                "The statement on connection {} has ended before all of its result was read",
                shown(&self.connection.name)
            );
            return Err(Error::new(Code::StatementFailed, message).with_may_have_run(true));
        };
        let batch = result.next().transpose();
        // A driver may end a result early when it is cancelled, without an error. So what it
        // gave counts only if there was no reason to stop.
        self.connection.go_on(&self.stop, true)?;
        batch.map_err(|error| {
            text_error(
                Code::StatementFailed,
                &self.connection.name,
                "failed to read the result",
                &error.to_string(),
                &self.connection.secrets,
            )
            .with_may_have_run(true)
        })
    }
}

impl Iterator for Rows<'_> {
    type Item = Result<RecordBatch, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        let batch = self.read().transpose();
        if !matches!(batch, Some(Ok(_))) {
            self.done = true;
            self.connection.end_running();
        }
        batch
    }
}

impl FusedIterator for Rows<'_> {}

impl Drop for Rows<'_> {
    fn drop(&mut self) {
        self.connection.end_running();
    }
}

impl fmt::Debug for Rows<'_> {
    /// Without the names of the columns, since some databases take them from the SQL.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Rows")
            .field("connection", &self.connection.name)
            .field("columns", &self.schema.fields().len())
            .field("done", &self.done)
            .finish_non_exhaustive()
    }
}
