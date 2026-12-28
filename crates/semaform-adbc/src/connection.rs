//! An open connection.
#![forbid(unsafe_code)]

use adbc_driver_manager::{ManagedConnection, ManagedDatabase, ManagedStatement};
use arrow_array::RecordBatchReader;

use crate::control::{Helper, Stopped};
use crate::error::{Code, Error, shown};
use crate::redact::Secrets;

/// A statement that the driver has, and its result.
pub(crate) struct Running {
    // Fields are dropped in this order, so that nothing cancels what is gone.
    pub(crate) _helper: Option<Helper>,
    pub(crate) result: Option<Box<dyn RecordBatchReader + Send>>,
    pub(crate) statement: ManagedStatement,
}

/// An open connection. It is closed when it is dropped.
///
/// It runs one statement at a time. To run two at once, open two connections.
pub struct Connection {
    // Fields are dropped in this order.
    /// The statement whose result is being read. It is here and not in `Rows`, because safe code
    /// can forget those without a drop.
    pub(crate) running: Option<Running>,
    pub(crate) connection: ManagedConnection,
    pub(crate) _database: ManagedDatabase,
    /// What must not be in a message.
    pub(crate) secrets: Secrets,
    pub(crate) name: String,
    pub(crate) driver: String,
}

impl Connection {
    /// The connection's name in the connections file.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The driver's name in the connections file.
    #[must_use]
    pub fn driver(&self) -> &str {
        &self.driver
    }
}

impl Connection {
    /// Ends the statement whose result was being read, if there is one.
    pub(crate) fn end_running(&mut self) {
        self.running = None;
    }
}

impl std::fmt::Debug for Connection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connection")
            .field("name", &self.name)
            .field("driver", &self.driver)
            .finish_non_exhaustive()
    }
}

/// The error of a `what`, a statement or a lookup, that had to stop.
pub(crate) fn stopped_error(
    connection: &str,
    what: &str,
    stopped: Stopped,
    may_have_run: bool,
) -> Error {
    let (code, why) = match stopped {
        Stopped::TimeLimit(limit) => (
            Code::TimeLimit,
            format!("reached its time limit of {limit:?}"),
        ),
        Stopped::Cancelled => (Code::Cancelled, "was cancelled".to_owned()),
    };
    let message = format!("The {what} on connection {} {why}", shown(connection));
    let error = Error::new(code, message).with_may_have_run(may_have_run);
    if may_have_run {
        error.with_hint(
            "it can still be running. Make sure that it has ended before you read its target or \
             repeat it",
        )
    } else {
        error
    }
}
