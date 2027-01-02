//! Reads TOML files and gives errors their places, without quoting the file.
#![forbid(unsafe_code)]

use std::fs::{File, OpenOptions};
use std::io::Read;
use std::ops::Range;
use std::path::Path;

use toml::Spanned;
use toml::de::{DeTable, DeValue};

use crate::error::{Code, Error, Location, shown, shown_path};

/// The most bytes that a file may have.
pub(crate) const FILE_LIMIT: u64 = 1 << 20;

/// The text of a TOML file, without a byte order mark. It has no `Debug`, since the text can
/// contain credentials.
pub(crate) struct Document {
    name: String,
    text: String,
}

/// Reads a file. It has to be a regular one, so that this never waits for a pipe.
pub(crate) fn read(path: &Path) -> Result<Document, Error> {
    let name = path.display().to_string();
    let failed = |why: &str| {
        Error::new(
            Code::ReadFailed,
            format!("Cannot read {}: {why}", shown_path(path)),
        )
    };
    let io = |error: std::io::Error| failed(&format!("it {}", why(&error)));
    let mut bytes = Vec::new();
    let file = open_regular(path).map_err(io)?;
    file.take(FILE_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(io)?;
    if bytes.len() as u64 > FILE_LIMIT {
        return Err(too_large(&name));
    }
    match String::from_utf8(bytes) {
        Ok(text) => Document::from_text(&name, &text),
        Err(_) => Err(failed("it is not UTF-8")),
    }
}

/// Opens a file for reading if it is a regular one. This never waits: a pipe is opened without
/// blocking, and what was opened is checked, so that it cannot be exchanged in between.
pub(crate) fn open_regular(path: &Path) -> std::io::Result<File> {
    let irregular = || std::io::Error::other("not a regular file");
    // Opening a pipe would already disturb whoever writes to it.
    if !std::fs::metadata(path)?.is_file() {
        return Err(irregular());
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    if file.metadata()?.is_file() {
        Ok(file)
    } else {
        Err(irregular())
    }
}

/// What is wrong with a file, to follow its name.
pub(crate) fn why(error: &std::io::Error) -> String {
    match error.kind() {
        std::io::ErrorKind::Other => "is not a regular file".to_owned(),
        std::io::ErrorKind::NotFound => "does not exist".to_owned(),
        kind => format!("cannot be read ({kind})"),
    }
}

fn too_large(name: &str) -> Error {
    Error::new(
        Code::ReadFailed,
        format!(
            "Cannot read {}: it is larger than 1 MiB",
            shown_path(Path::new(name))
        ),
    )
}

impl Document {
    pub(crate) fn from_text(name: &str, text: &str) -> Result<Self, Error> {
        if text.len() as u64 > FILE_LIMIT {
            return Err(too_large(name));
        }
        Ok(Self {
            name: name.to_owned(),
            text: text.strip_prefix('\u{feff}').unwrap_or(text).to_owned(),
        })
    }

    /// Parses the text. The parser's own message is dropped, since it can quote the file.
    pub(crate) fn table(&self) -> Result<Spanned<DeTable<'_>>, Error> {
        DeTable::parse(&self.text).map_err(|error| {
            let span = error.span().unwrap_or(0..0);
            self.error(Code::Syntax, span, "This is not valid TOML")
        })
    }

    /// Refuses keys other than these.
    pub(crate) fn allow(
        &self,
        table: &DeTable<'_>,
        keys: &[&str],
        code: Code,
    ) -> Result<(), Error> {
        let unknown = |key: &&Spanned<_>| {
            let key: &Spanned<toml::de::DeString<'_>> = key;
            !keys.contains(&key.get_ref().as_ref())
        };
        // The first in the file, whatever the order of the table.
        match table
            .keys()
            .filter(unknown)
            .min_by_key(|key| key.span().start)
        {
            None => Ok(()),
            Some(key) => {
                let message = format!("The key {} is not known here", shown(key.get_ref()));
                Err(self.error(code, key.span(), message))
            }
        }
    }

    /// The string of a key, which may be missing. It may not be empty or have a NUL.
    pub(crate) fn string<'t>(
        &self,
        table: &'t DeTable<'_>,
        key: &str,
        code: Code,
    ) -> Result<Option<Spanned<&'t str>>, Error> {
        let Some(value) = table.get(key) else {
            return Ok(None);
        };
        let wrong = |what: &str| Err(self.error(code, value.span(), format!("`{key}` {what}")));
        match value.get_ref() {
            DeValue::String(text) if text.is_empty() => wrong("must not be empty"),
            DeValue::String(text) if text.contains('\0') => wrong("must not have a NUL"),
            DeValue::String(text) => Ok(Some(Spanned::new(value.span(), text.as_ref()))),
            other => wrong(&format!("must be a string, not {}", kind(other))),
        }
    }

    /// The string of a key that has to be there.
    pub(crate) fn required<'t>(
        &self,
        table: &'t DeTable<'_>,
        place: Range<usize>,
        key: &str,
        code: Code,
    ) -> Result<Spanned<&'t str>, Error> {
        self.string(table, key, code)?
            .ok_or_else(|| self.error(code, place, format!("`{key}` is missing")))
    }

    /// Checks that `version` is 1.
    pub(crate) fn version(&self, table: &Spanned<DeTable<'_>>, code: Code) -> Result<(), Error> {
        match table.get_ref().get("version") {
            None => Err(self.error(code, 0..0, "`version` is missing. It must be 1")),
            Some(value) if integer(value.get_ref()) == Some(1) => Ok(()),
            Some(value) => Err(self.error(code, value.span(), "Only `version = 1` is supported")),
        }
    }

    /// An error at a place in this file.
    pub(crate) fn error(
        &self,
        code: Code,
        span: Range<usize>,
        message: impl Into<String>,
    ) -> Error {
        let before = self.text.get(..span.start).unwrap_or(&self.text);
        let line = before.rsplit('\n').next().unwrap_or_default();
        // The file limit keeps both numbers far below the limit of the type.
        let count = |n: usize| u32::try_from(n + 1).unwrap_or(u32::MAX);
        Error::new(code, message).with_location(Location {
            file: self.name.clone(),
            line: count(before.matches('\n').count()),
            column: count(line.chars().count()),
        })
    }
}

/// A whole number in the range of TOML's.
pub(crate) fn integer(value: &DeValue<'_>) -> Option<i64> {
    let number = value.as_integer()?;
    i64::from_str_radix(number.as_str(), number.radix()).ok()
}

/// What a value is, for messages.
pub(crate) fn kind(value: &DeValue<'_>) -> &'static str {
    match value {
        DeValue::String(_) => "a string",
        DeValue::Integer(_) => "a whole number",
        DeValue::Float(_) => "a decimal number",
        DeValue::Boolean(_) => "a boolean",
        DeValue::Datetime(_) => "a date or time",
        DeValue::Array(_) => "an array",
        DeValue::Table(_) => "a table",
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::process::Command;
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    use super::*;
    use crate::error::{Code, Error};

    fn syntax_error(text: &str) -> Error {
        let document = Document::from_text("a.toml", text).unwrap();
        document.table().unwrap_err()
    }

    #[test]
    fn a_syntax_error_has_a_place_and_no_text() {
        for (text, line) in [
            ("a = 1\nb = SENTINEL-1 x\n", 2),
            ("SENTINEL = 1\nSENTINEL = 2\n", 2),
            ("a = 1\nb = \"SENTINEL\n", 2),
            ("[SENTINEL\n", 1),
        ] {
            let error = syntax_error(text);
            assert_eq!(error.code(), Code::Syntax);
            assert_eq!(error.location().unwrap().line, line, "{text}");
            assert!(!format!("{error} {error:?}").contains("SENT"), "{error:?}");
        }
    }

    #[test]
    fn places_count_characters_after_a_mark_and_crlf() {
        let error = syntax_error("\u{feff}= 1\r\n");
        let place = error.location().unwrap();
        assert_eq!((place.line, place.column), (1, 1));
        let error = syntax_error("\u{feff}a = 1\r\n'ü' = x\r\n");
        let place = error.location().unwrap();
        assert_eq!((place.line, place.column), (2, 7));
        assert!(error.to_string().starts_with("a.toml:2:7: error[ADB002]: "));
    }

    #[test]
    fn a_file_at_the_limit_is_read() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.toml");
        for (size, fits) in [(1_048_576, true), (1_048_577, false)] {
            let text = format!("#{}", "x".repeat(size - 1));
            fs::write(&path, &text).unwrap();
            for result in [read(&path), Document::from_text("a.toml", &text)] {
                match result {
                    Ok(document) => {
                        assert!(fits);
                        document.table().unwrap();
                    }
                    Err(error) => {
                        assert!(!fits);
                        assert_eq!(error.code(), Code::ReadFailed);
                        assert!(error.message().contains("1 MiB"), "{error}");
                    }
                }
            }
        }
    }

    #[test]
    fn only_regular_files_are_read() {
        let folder = tempfile::tempdir().unwrap();
        let pipe = folder.path().join("pipe");
        assert!(
            Command::new("mkfifo")
                .arg(&pipe)
                .status()
                .unwrap()
                .success()
        );
        let binary = folder.path().join("binary");
        fs::write(&binary, [b'a', 0xff]).unwrap();
        let missing = folder.path().join("missing");
        for path in [missing, folder.path().to_owned(), pipe, binary] {
            // On a thread, so that a call that waits fails the test instead of stopping it.
            let (sender, receiver) = mpsc::channel();
            let file = path.clone();
            thread::spawn(move || sender.send(read(&file).err()));
            let error = receiver.recv_timeout(Duration::from_secs(1)).unwrap();
            let error = error.unwrap();
            assert_eq!(error.code(), Code::ReadFailed);
            assert!(error.message().contains(path.to_str().unwrap()), "{error}");
        }
    }

    #[test]
    fn a_file_name_shows_what_is_invisible() {
        let error = read(Path::new("no\u{202e}such")).err().unwrap();
        assert_eq!(
            error.message(),
            "Cannot read `no\\u{202e}such`: it does not exist"
        );
        let text = "a".repeat(FILE_LIMIT as usize + 1);
        let error = Document::from_text("a\u{202e}b", &text).err().unwrap();
        assert!(error.message().starts_with("Cannot read `a\\u{202e}b`: "));
    }

    #[test]
    fn codes_are_unique_and_listed() {
        let docs = include_str!("lib.rs");
        for (i, code) in Code::ALL.iter().enumerate() {
            assert!(docs.contains(&format!("//! | {code} | ")), "{code}");
            assert!(
                Code::ALL[..i]
                    .iter()
                    .all(|other| other.as_str() < code.as_str())
            );
        }
        assert_eq!(docs.matches("//! | ADB").count(), Code::ALL.len());
    }
}
