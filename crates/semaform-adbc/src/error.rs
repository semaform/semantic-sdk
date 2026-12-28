//! The error type. It never has the value of an option or a reference in it.
#![forbid(unsafe_code)]

use std::fmt;
use std::path::Path;

macro_rules! codes {
    ($($(#[$doc:meta])* $name:ident = $text:literal,)*) => {
        /// A stable error code. A code is never reused for another meaning.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        #[non_exhaustive]
        pub enum Code {
            $($(#[$doc])* $name,)*
        }

        impl Code {
            /// Every code, in order.
            pub const ALL: &[Self] = &[$(Self::$name,)*];

            /// The code as printed, such as `ADB001`.
            #[must_use]
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$name => $text,)*
                }
            }
        }
    };
}

codes! {
    /// A file cannot be read, or is too large.
    ReadFailed = "ADB001",
    /// A file is not TOML.
    Syntax = "ADB002",
    /// A connections file has a wrong or missing key or value.
    InvalidConnections = "ADB003",
    /// A pins file has a wrong or missing key or value.
    InvalidPins = "ADB004",
    /// There is no such connection.
    UnknownConnection = "ADB005",
    /// A reference has no value.
    MissingValue = "ADB006",
    /// A reference's value cannot be used: the lookup failed, or it is not Unicode or has a
    /// NUL.
    UnusableValue = "ADB007",
    /// An option or a connection is too large after lookup.
    TooLarge = "ADB008",
    /// The driver was not found.
    DriverNotFound = "ADB010",
    /// A driver's manifest is broken or does not fit this platform.
    InvalidManifest = "ADB011",
    /// The driver has no pin for this platform.
    MissingPin = "ADB012",
    /// The driver's version is not the pinned one.
    VersionMismatch = "ADB013",
    /// The driver's checksum is not the pinned one.
    ChecksumMismatch = "ADB014",
    /// The library does not have the initializer itself.
    MissingInitializer = "ADB015",
    /// The library cannot be loaded, or not on this system.
    LoadFailed = "ADB016",
    /// The process already has a library from this path that may be another file. It has to be restarted.
    RestartNeeded = "ADB017",
    /// The driver failed to start.
    StartFailed = "ADB020",
    /// The driver failed to set up its database.
    DatabaseFailed = "ADB021",
    /// The driver failed to connect.
    ConnectionFailed = "ADB022",
    /// The connection is for another driver than the loaded one.
    OtherDriver = "ADB023",
}

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A place in a file.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Location {
    /// The file's path, or the name that was given with its text.
    pub file: String,
    /// The line, from 1.
    pub line: u32,
    /// The column in characters, from 1.
    pub column: u32,
}

macro_rules! statuses {
    ($($(#[$doc:meta])* $name:ident,)*) => {
        /// What kind of failure a driver reported. These are the statuses of ADBC without `Ok`,
        /// and with `Io` for `IO`.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        #[non_exhaustive]
        pub enum DriverStatus {
            $($(#[$doc])* $name,)*
        }

        impl DriverStatus {
            /// The status as printed, such as `Unauthenticated`.
            #[must_use]
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$name => stringify!($name),)*
                }
            }
        }
    };
}

statuses! {
    /// The driver does not say what kind it is, or reports a failure with the status `Ok`.
    Unknown,
    /// The driver does not support this.
    NotImplemented,
    /// Something that was asked for does not exist.
    NotFound,
    /// Something that was to be created exists already.
    AlreadyExists,
    /// An argument or option is wrong.
    InvalidArguments,
    /// The call is not possible now, for example because something is not set up yet.
    InvalidState,
    /// The data is wrong, for example a division by zero in a query. It is also used if a driver
    /// reports a status that ADBC does not have. The driver's own message is lost then.
    InvalidData,
    /// A constraint of the database would be violated, such as a foreign key.
    Integrity,
    /// The driver or the database has an error of its own.
    Internal,
    /// Reading or writing failed, for example because a server cannot be reached.
    Io,
    /// The call was cancelled, but not because of its time limit.
    Cancelled,
    /// The call took too long.
    Timeout,
    /// The login failed, for example because of a wrong password or an expired token.
    Unauthenticated,
    /// The login worked, but this user is not allowed to do it.
    Unauthorized,
}

impl fmt::Display for DriverStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What a driver reported beside its message.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct DriverFailure {
    /// What kind of failure it is.
    pub status: DriverStatus,
    /// The vendor's own code.
    pub vendor_code: Option<i32>,
    /// The SQLSTATE, if the driver gave a well-formed one.
    pub sqlstate: Option<String>,
}

/// Why a file, a driver or a connection cannot be used.
///
/// It has no [`source`](std::error::Error::source), because the original error could
/// contain a credential.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error(Box<Inner>);

#[derive(Clone, Debug, PartialEq, Eq)]
struct Inner {
    code: Code,
    message: String,
    location: Option<Location>,
    hint: Option<String>,
    driver: Option<DriverFailure>,
}

impl Error {
    /// The code.
    #[must_use]
    pub fn code(&self) -> Code {
        self.0.code
    }

    /// What is wrong, without the code and the place.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.0.message
    }

    /// Where in a file it is, if it is in one.
    #[must_use]
    pub fn location(&self) -> Option<&Location> {
        self.0.location.as_ref()
    }

    /// What to do about it.
    #[must_use]
    pub fn hint(&self) -> Option<&str> {
        self.0.hint.as_deref()
    }

    /// What the driver reported, if the error comes from one.
    #[must_use]
    pub fn driver(&self) -> Option<&DriverFailure> {
        self.0.driver.as_ref()
    }
}

impl Error {
    pub(crate) fn new(code: Code, message: impl Into<String>) -> Self {
        Self(Box::new(Inner {
            code,
            message: message.into(),
            location: None,
            hint: None,
            driver: None,
        }))
    }

    pub(crate) fn with_code(mut self, code: Code) -> Self {
        self.0.code = code;
        self
    }

    pub(crate) fn with_location(mut self, location: Location) -> Self {
        self.0.location = Some(location);
        self
    }

    pub(crate) fn with_driver(mut self, driver: DriverFailure) -> Self {
        self.0.driver = Some(driver);
        self
    }

    pub(crate) fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.0.hint = Some(hint.into());
        self
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(place) = &self.0.location {
            write!(f, "{}:{}:{}: ", place.file, place.line, place.column)?;
        }
        write!(f, "error[{}]: {}", self.0.code, self.0.message)?;
        if let Some(hint) = &self.0.hint {
            write!(f, "\n  hint: {hint}")?;
        }
        Ok(())
    }
}

impl std::error::Error for Error {}

/// The most names in one message.
pub(crate) const NAMES_SHOWN: usize = 20;

/// A name from a file as shown in a message: in backticks, without control characters and
/// not longer than 100 characters.
pub(crate) fn shown(name: &str) -> String {
    up_to(name, 100)
}

/// A path as shown in a message. Only absurd ones are cut.
pub(crate) fn shown_path(path: &Path) -> String {
    up_to(&path.to_string_lossy(), 4096)
}

fn up_to(name: &str, limit: usize) -> String {
    let mut out = String::from("`");
    for (i, c) in name.chars().enumerate() {
        if i == limit {
            out.push('…');
            break;
        }
        if c.is_control() {
            out.extend(c.escape_unicode());
        } else {
            out.push(c);
        }
    }
    out.push('`');
    out
}

/// Names for a message, of which only the first are shown.
pub(crate) fn list<'a>(names: impl IntoIterator<Item = &'a str>) -> String {
    list_shown(names.into_iter().map(shown))
}

/// As [`list`], for texts that are ready to be shown.
pub(crate) fn list_shown(mut names: impl Iterator<Item = String>) -> String {
    let first: Vec<String> = names.by_ref().take(NAMES_SHOWN).collect();
    match (first.is_empty(), names.count()) {
        (true, _) => "none".to_owned(),
        (false, 0) => first.join(", "),
        (false, more) => format!("{} and {more} more", first.join(", ")),
    }
}
