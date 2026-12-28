//! An open connection.
#![forbid(unsafe_code)]

use adbc_driver_manager::{ManagedConnection, ManagedDatabase};

use crate::redact::Secrets;

/// An open connection. It is closed when it is dropped.
pub struct Connection {
    // Fields are dropped in this order.
    #[expect(dead_code, reason = "used from Task 3 on")]
    pub(crate) connection: ManagedConnection,
    pub(crate) _database: ManagedDatabase,
    /// What must not be in a message.
    #[expect(dead_code, reason = "used from Task 3 on")]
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

impl std::fmt::Debug for Connection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connection")
            .field("name", &self.name)
            .field("driver", &self.driver)
            .finish_non_exhaustive()
    }
}
