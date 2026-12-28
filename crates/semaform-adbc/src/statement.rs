//! Running statements.
#![forbid(unsafe_code)]

use adbc_core::{Connection as _, Statement as _};
use adbc_driver_manager::ManagedStatement;

use crate::connection::{Connection, stopped_error};
use crate::control::{Control, Helper, Stop};
use crate::driver::driver_error;
use crate::error::{Code, Error, shown};

/// A statement that the driver has. Its helper is dropped first, so that nothing cancels a
/// statement that is gone.
struct Running {
    _helper: Option<Helper>,
    statement: ManagedStatement,
}

impl Connection {
    /// Runs one statement that has no result, such as DDL, to its end. Gives how many rows it
    /// has changed if the driver knows that.
    ///
    /// **Do not use it for a `SELECT`.** The result is not read, and success does not mean that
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

    /// Makes a statement and gives the driver its SQL, but does not run it.
    fn give(&mut self, sql: &str, stop: &Stop) -> Result<Running, Error> {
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
            statement,
        };
        self.go_on(stop, false)?;
        // From here on the statement may have run. Some drivers run a part of it now.
        let accepted = running.statement.set_sql_query(sql);
        self.go_on(stop, true)?;
        accepted.map_err(|error| self.failed("accept the statement", &error, true))?;
        Ok(running)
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
