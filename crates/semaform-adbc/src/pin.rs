//! The drivers that a team agreed on, and comparing a driver with them.
#![forbid(unsafe_code)]

use std::collections::BTreeSet;
use std::path::Path;

use toml::Spanned;
use toml::de::DeValue;

use crate::error::{Code, Error, list, shown, shown_path};
use crate::file::{Document, kind, read};
use crate::find::{FoundDriver, platform};

const CODE: Code = Code::InvalidPins;

/// The initializer that ADBC expects in a driver.
const INITIALIZER: &str = "AdbcDriverInit";

/// The drivers that may be loaded. A `dbc.lock` can be read as it is.
///
/// Pins decide which native code runs, so they have to come from a source that is trusted
/// with that, such as a reviewed file in the project's repository.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DriverPins(Vec<DriverPin>);

/// One driver for one platform.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct DriverPin {
    /// The name that connections use.
    pub name: String,
    /// The version. It is compared if the driver's manifest has one too.
    pub version: Option<String>,
    /// The platform, as [`platform`] gives it.
    pub platform: String,
    /// The SHA-256 of the library as 64 hexadecimal digits.
    pub checksum: String,
    /// The driver's initializer, if it is not `AdbcDriverInit`. Whoever writes it here
    /// vouches that it is one.
    pub entrypoint: Option<String>,
}

impl DriverPin {
    /// A pin without a version and with ADBC's usual initializer. [`DriverPins::new`] checks
    /// it.
    pub fn new(
        name: impl Into<String>,
        platform: impl Into<String>,
        checksum: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            version: None,
            platform: platform.into(),
            checksum: checksum.into(),
            entrypoint: None,
        }
    }

    /// What is wrong with it, if it was not read from a file.
    fn problem(&self) -> Option<String> {
        let texts = [
            ("name", Some(&self.name)),
            ("version", self.version.as_ref()),
            ("platform", Some(&self.platform)),
            ("entrypoint", self.entrypoint.as_ref()),
        ];
        for (key, text) in texts {
            if text.is_some_and(|text| text.is_empty() || text.contains('\0')) {
                return Some(format!("`{key}` must not be empty or have a NUL"));
            }
        }
        (!is_checksum(&self.checksum)).then(|| WRONG_CHECKSUM.to_owned())
    }
}

const WRONG_CHECKSUM: &str = "`checksum` must be a SHA-256 of 64 hexadecimal digits";

fn is_checksum(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

impl DriverPins {
    /// Reads a pins file.
    ///
    /// # Errors
    ///
    /// ADB001, ADB002 or ADB004, with the place in the file.
    pub fn load(path: &Path) -> Result<Self, Error> {
        Self::from_document(&read(path)?)
    }

    /// Reads the text of a pins file. `name` stands for the file in errors.
    ///
    /// # Errors
    ///
    /// As for [`load`](Self::load).
    pub fn from_text(name: &str, text: &str) -> Result<Self, Error> {
        Self::from_document(&Document::from_text(name, text)?)
    }

    /// Pins made in code, usually with [`FoundDriver::to_pin`].
    ///
    /// # Errors
    ///
    /// ADB004 if one is malformed, or two are for the same driver and platform.
    pub fn new(pins: impl IntoIterator<Item = DriverPin>) -> Result<Self, Error> {
        Self::collect(pins.into_iter().map(|pin| match pin.problem() {
            Some(problem) => {
                let message = format!("The pin {}: {problem}", shown(&pin.name));
                Err(Error::new(CODE, message))
            }
            None => Ok((pin, None)),
        }))
    }

    fn from_document(document: &Document) -> Result<Self, Error> {
        let file = document.table()?;
        document.version(&file, CODE)?;
        let Some(drivers) = file.get_ref().get("drivers") else {
            return Ok(Self(Vec::new()));
        };
        let wrong = |value: &Spanned<DeValue<'_>>| {
            let kind = kind(value.get_ref());
            let message = format!("`drivers` must be an array of tables, not {kind}");
            document.error(CODE, value.span(), message)
        };
        let entries = drivers.get_ref().as_array().ok_or_else(|| wrong(drivers))?;
        Self::collect(entries.iter().map(|entry| {
            let keys = entry.get_ref().as_table().ok_or_else(|| wrong(entry))?;
            let optional = |key| -> Result<Option<String>, Error> {
                let value = document.string(keys, key, CODE)?;
                Ok(value.map(|value| (*value.get_ref()).to_owned()))
            };
            let required = |key| document.required(keys, entry.span(), key, CODE);
            let checksum = required("checksum")?;
            if !is_checksum(checksum.get_ref()) {
                return Err(document.error(CODE, checksum.span(), WRONG_CHECKSUM));
            }
            let pin = DriverPin {
                name: (*required("name")?.get_ref()).to_owned(),
                version: optional("version")?,
                platform: (*required("platform")?.get_ref()).to_owned(),
                checksum: (*checksum.get_ref()).to_owned(),
                entrypoint: optional("entrypoint")?,
            };
            Ok((pin, Some((document, entry.span()))))
        }))
    }

    /// Collects pins, each with its place if it has one, and refuses repeated ones.
    fn collect<'d>(
        pins: impl Iterator<
            Item = Result<(DriverPin, Option<(&'d Document, std::ops::Range<usize>)>), Error>,
        >,
    ) -> Result<Self, Error> {
        let mut seen = BTreeSet::new();
        let mut all = Vec::new();
        for pin in pins {
            let (mut pin, place) = pin?;
            pin.checksum.make_ascii_lowercase();
            if !seen.insert((pin.name.clone(), pin.platform.clone())) {
                let message = format!(
                    "The driver {} is pinned twice for {}",
                    shown(&pin.name),
                    shown(&pin.platform)
                );
                return Err(match place {
                    Some((document, span)) => document.error(CODE, span, message),
                    None => Error::new(CODE, message),
                });
            }
            all.push(pin);
        }
        Ok(Self(all))
    }

    /// The pins in the order of the file.
    #[must_use]
    pub fn pins(&self) -> &[DriverPin] {
        &self.0
    }
}

/// A driver whose library is the pinned one. Only this can be loaded.
#[derive(Clone, Debug)]
pub struct PinnedDriver {
    pub(crate) found: FoundDriver,
    pub(crate) initializer: String,
}

impl PinnedDriver {
    /// What was found and compared.
    #[must_use]
    pub fn found(&self) -> &FoundDriver {
        &self.found
    }

    /// The function that starts the driver. It comes from the pin, or is ADBC's usual one.
    #[must_use]
    pub fn initializer(&self) -> &str {
        &self.initializer
    }
}

impl FoundDriver {
    /// A pin for exactly this library on this platform.
    ///
    /// It has no `entrypoint`, even if the manifest names one: nothing has checked the
    /// manifest, and calling a function that is no initializer is undefined behavior.
    #[must_use]
    pub fn to_pin(&self) -> DriverPin {
        DriverPin {
            version: self
                .manifest()
                .and_then(|manifest| manifest.version.clone()),
            ..DriverPin::new(&self.driver, platform(), self.checksum())
        }
    }

    /// Compares the driver with its pin.
    ///
    /// # Errors
    ///
    /// ADB012 if it has no pin for this platform, ADB013 if the version is another, and
    /// ADB014 if the checksum is.
    pub fn check(self, pins: &DriverPins) -> Result<PinnedDriver, Error> {
        let driver = shown(&self.driver);
        let own = pins.0.iter().filter(|pin| pin.name == self.driver);
        let Some(pin) = own.clone().find(|pin| pin.platform == platform()) else {
            let mut platforms = own.map(|pin| pin.platform.as_str()).peekable();
            let message = if platforms.peek().is_some() {
                format!(
                    "The driver {driver} has no pin for this platform, `{}`. It has pins for: {}",
                    platform(),
                    list(platforms)
                )
            } else {
                let names: BTreeSet<&str> = pins.0.iter().map(|pin| pin.name.as_str()).collect();
                format!(
                    "The driver {driver} has no pin. There are pins for: {}",
                    list(names)
                )
            };
            return Err(Error::new(Code::MissingPin, message));
        };
        let version = self
            .manifest()
            .and_then(|manifest| manifest.version.as_ref());
        if let (Some(version), Some(pinned)) = (version, &pin.version)
            && version != pinned
        {
            let message = format!(
                "The driver {driver} has version {}, but {} is pinned",
                shown(version),
                shown(pinned)
            );
            return Err(Error::new(Code::VersionMismatch, message).with_hint(HINT));
        }
        if self.checksum() != pin.checksum {
            return Err(wrong_checksum(&self, self.checksum(), &pin.checksum));
        }
        let initializer = pin.entrypoint.as_deref().unwrap_or(INITIALIZER);
        Ok(PinnedDriver {
            initializer: initializer.to_owned(),
            found: self,
        })
    }
}

const HINT: &str = "install the pinned driver, or change the pin if the new one is wanted";

pub(crate) fn wrong_checksum(found: &FoundDriver, is: &str, pinned: &str) -> Error {
    let message = format!(
        "The driver {} is not the pinned one: {} has the SHA-256 {is}, but {pinned} is pinned",
        shown(&found.driver),
        shown_path(found.library())
    );
    Error::new(Code::ChecksumMismatch, message).with_hint(HINT)
}
