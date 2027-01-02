//! What a driver says, as an [`Error`] without secrets.
#![forbid(unsafe_code)]

use adbc_core::constants::ADBC_ERROR_VENDOR_CODE_PRIVATE_DATA;
use adbc_core::error::Status;

use crate::error::{Code, DriverFailure, DriverStatus, Error, is_invisible, shown};
use crate::redact::{MESSAGE_LIMIT, Reason, Redacted, Secrets};

/// ADBC's status as ours. There is no arm for other ones, so that a new one is noticed.
fn status(status: Status) -> DriverStatus {
    match status {
        // A failure cannot be `Ok`.
        Status::Ok | Status::Unknown => DriverStatus::Unknown,
        Status::NotImplemented => DriverStatus::NotImplemented,
        Status::NotFound => DriverStatus::NotFound,
        Status::AlreadyExists => DriverStatus::AlreadyExists,
        Status::InvalidArguments => DriverStatus::InvalidArguments,
        Status::InvalidState => DriverStatus::InvalidState,
        Status::InvalidData => DriverStatus::InvalidData,
        Status::Integrity => DriverStatus::Integrity,
        Status::Internal => DriverStatus::Internal,
        Status::IO => DriverStatus::Io,
        Status::Cancelled => DriverStatus::Cancelled,
        Status::Timeout => DriverStatus::Timeout,
        Status::Unauthenticated => DriverStatus::Unauthenticated,
        Status::Unauthorized => DriverStatus::Unauthorized,
    }
}

/// What an ADBC error says beside its message.
fn failure(error: &adbc_core::error::Error) -> DriverFailure {
    let sqlstate = error.sqlstate.map(|c| char::from(c as u8));
    let valid = |c: &char| c.is_ascii_uppercase() || c.is_ascii_digit();
    DriverFailure {
        status: status(error.status),
        vendor_code: Some(error.vendor_code)
            .filter(|code| *code != ADBC_ERROR_VENDOR_CODE_PRIVATE_DATA),
        sqlstate: sqlstate
            .iter()
            .all(valid)
            .then(|| sqlstate.iter().collect()),
    }
}

/// The error of a call to the driver. ADBC's details are dropped, because they can have
/// anything in any encoding.
///
/// `step` says what the driver failed to do.
pub(crate) fn driver_error(
    code: Code,
    connection: &str,
    step: &str,
    error: &adbc_core::error::Error,
    secrets: &Secrets,
) -> Error {
    text_error(code, connection, step, &error.message, secrets).with_driver(failure(error))
}

/// As [`driver_error`], for a text without a status.
pub(crate) fn text_error(
    code: Code,
    connection: &str,
    step: &str,
    text: &str,
    secrets: &Secrets,
) -> Error {
    let start = format!("The driver of connection {} {step}", shown(connection));
    let withheld = |why: &str| format!("{start}. Its message is withheld, because {why}");
    let (message, hint) = match secrets.redact(text) {
        Redacted::Text(text) => match printable(&text) {
            Some(text) => (format!("{start}: {text}"), None),
            None => (withheld(TOO_LONG), None),
        },
        Redacted::Withheld(Reason::ShortSecret) => (
            withheld("the connection has a secret that is too short to be found in it"),
            Some("list options that are no secrets under `plain`"),
        ),
        Redacted::Withheld(Reason::TooLong) => (withheld(TOO_LONG), None),
    };
    let error = Error::new(code, message);
    match hint {
        Some(hint) => error.with_hint(hint),
        None => error,
    }
}

const TOO_LONG: &str = "it is longer than 64 KiB";

/// The text with characters escaped that cannot be seen, except for line breaks, tabs and all
/// kinds of spaces. A terminal could take them as commands, or show the text in another
/// order. `None` if that makes it too long.
fn printable(text: &str) -> Option<String> {
    let mut printable = String::with_capacity(text.len());
    for c in text.chars() {
        let is_kept = match c {
            '\n' | '\t' => true,
            '\u{2028}' | '\u{2029}' => false,
            c if c.is_control() => false,
            c => c.is_whitespace() || !is_invisible(c),
        };
        if is_kept {
            printable.push(c);
        } else {
            printable.extend(c.escape_default());
        }
    }
    (printable.len() <= MESSAGE_LIMIT).then_some(printable)
}

/// The message is left out: no value has been looked up yet that it could be compared with,
/// and the driver can read the same environment variables.
pub(crate) fn not_started(driver: &str, error: &adbc_core::error::Error) -> Error {
    let message = format!(
        "The driver {} did not start: {}",
        shown(driver),
        status(error.status)
    );
    let failed = Error::new(Code::StartFailed, message).with_driver(failure(error));
    match error.status {
        // A driver answers so if it does not have the version that it is asked for.
        Status::NotImplemented => failed.with_hint(
            "the driver may not support ADBC 1.1.0, which is needed. Try a newer version of it",
        ),
        _ => failed,
    }
}

#[cfg(test)]
mod tests {
    use adbc_core::error::Error as AdbcError;

    use super::*;

    #[test]
    fn what_a_driver_says_shows_what_is_invisible() {
        let shown = printable("a\u{202e}b\u{2028}c\u{ad}\x1b[0m");
        assert_eq!(
            shown.as_deref(),
            Some("a\\u{202e}b\\u{2028}c\\u{ad}\\u{1b}[0m")
        );
        // Some languages have such spaces in every sentence.
        let text = "Erreur\u{a0}: a\u{202f}!\n\tb";
        assert_eq!(printable(text).as_deref(), Some(text));
    }

    #[test]
    fn text_error_is_redacted_and_has_no_failure() {
        let secrets = Secrets::new(["QXZQQXXZ".to_owned()]);
        let text = "Cannot get next batch: password QXZQQXXZ";
        let step = "failed to read the result";
        let error = text_error(Code::ConnectionFailed, "c", step, text, &secrets);
        assert_eq!(
            error.message(),
            "The driver of connection `c` failed to read the result: \
             Cannot get next batch: password ***"
        );
        assert_eq!(error.driver(), None);
    }

    #[test]
    fn text_error_withholds_a_short_secret() {
        let secrets = Secrets::new(["ab".to_owned()]);
        let error = text_error(Code::ConnectionFailed, "c", "failed", "x ab", &secrets);
        assert!(error.message().contains("withheld"), "{error}");
        assert!(!error.message().contains("ab"), "{error}");
        assert!(error.hint().unwrap().contains("plain"), "{error}");
    }

    #[test]
    fn every_status_has_its_own_name() {
        for (theirs, ours, text) in [
            (Status::Ok, DriverStatus::Unknown, "Unknown"),
            (Status::Unknown, DriverStatus::Unknown, "Unknown"),
            (
                Status::NotImplemented,
                DriverStatus::NotImplemented,
                "NotImplemented",
            ),
            (Status::NotFound, DriverStatus::NotFound, "NotFound"),
            (
                Status::AlreadyExists,
                DriverStatus::AlreadyExists,
                "AlreadyExists",
            ),
            (
                Status::InvalidArguments,
                DriverStatus::InvalidArguments,
                "InvalidArguments",
            ),
            (
                Status::InvalidState,
                DriverStatus::InvalidState,
                "InvalidState",
            ),
            (
                Status::InvalidData,
                DriverStatus::InvalidData,
                "InvalidData",
            ),
            (Status::Integrity, DriverStatus::Integrity, "Integrity"),
            (Status::Internal, DriverStatus::Internal, "Internal"),
            (Status::IO, DriverStatus::Io, "Io"),
            (Status::Cancelled, DriverStatus::Cancelled, "Cancelled"),
            (Status::Timeout, DriverStatus::Timeout, "Timeout"),
            (
                Status::Unauthenticated,
                DriverStatus::Unauthenticated,
                "Unauthenticated",
            ),
            (
                Status::Unauthorized,
                DriverStatus::Unauthorized,
                "Unauthorized",
            ),
        ] {
            assert_eq!(status(theirs), ours);
            assert_eq!((ours.as_str(), ours.to_string().as_str()), (text, text));
            let error = not_started("d", &AdbcError::with_message_and_status("", theirs));
            assert!(error.message().ends_with(&format!(": {text}")), "{error}");
        }
    }

    #[test]
    fn what_a_driver_reports_is_checked() {
        let mut error = AdbcError::with_message_and_status("SENTINEL", Status::Unauthenticated);
        for (sqlstate, vendor_code, expected) in [
            (b"28P01", 7, (Some("28P01"), Some(7))),
            (b"ab\"c1", ADBC_ERROR_VENDOR_CODE_PRIVATE_DATA, (None, None)),
            (b"\0\0\0\0\0", 0, (None, Some(0))),
            (b"\xff\xff000", -1, (None, Some(-1))),
        ] {
            error.sqlstate = sqlstate.map(|byte| byte as std::ffi::c_char);
            error.vendor_code = vendor_code;
            let failure = failure(&error);
            assert_eq!(failure.status, DriverStatus::Unauthenticated);
            assert_eq!((failure.sqlstate.as_deref(), failure.vendor_code), expected);
            assert!(!format!("{:?}", not_started("d", &error)).contains("SENTINEL"));
        }
    }
}
