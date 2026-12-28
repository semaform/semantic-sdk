//! The connections file.
#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use toml::Spanned;
use toml::de::{DeTable, DeValue};

use crate::error::{Code, Error, list, shown};
use crate::file::{Document, integer, kind, read};
use crate::reference::{Part, Template, Use};

const CODE: Code = Code::InvalidConnections;

/// The connections of one file. `docs/drivers.md` in the repository describes the format.
#[derive(Clone, Debug)]
pub struct Connections(Vec<ConnectionProfile>);

/// One connection as written, before anything is looked up.
///
/// `Debug` shows the text of an option only if the file lists it as `plain`.
#[derive(Clone)]
pub struct ConnectionProfile {
    pub(crate) name: String,
    pub(crate) driver: String,
    pub(crate) path: Option<PathBuf>,
    pub(crate) options: Vec<ConnectionOption>,
    /// Every name that is referred to, sorted, with the options that use it.
    pub(crate) references: Vec<(String, Vec<Use>)>,
}

#[derive(Clone)]
pub(crate) struct ConnectionOption {
    pub(crate) name: String,
    pub(crate) written: String,
    pub(crate) parts: Vec<Part>,
    pub(crate) plain: bool,
}

impl Connections {
    /// Reads a connections file. Nothing is looked up yet.
    ///
    /// # Errors
    ///
    /// ADB001, ADB002 or ADB003, with the place in the file.
    pub fn load(path: &Path) -> Result<Self, Error> {
        Self::from_document(&read(path)?)
    }

    /// Reads the text of a connections file. `name` stands for the file in errors.
    ///
    /// # Errors
    ///
    /// As for [`load`](Self::load).
    pub fn from_text(name: &str, text: &str) -> Result<Self, Error> {
        Self::from_document(&Document::from_text(name, text)?)
    }

    fn from_document(document: &Document) -> Result<Self, Error> {
        let file = document.table()?;
        document.version(&file, CODE)?;
        document.allow(file.get_ref(), &["version", "connections"], CODE)?;
        let Some(connections) = file.get_ref().get("connections") else {
            return Err(document.error(CODE, 0..0, "The table `connections` is missing"));
        };
        let mut profiles = Vec::new();
        for (name, value) in table(document, connections, "connections")?
            .get_ref()
            .iter()
        {
            let profile = table(document, value, name.get_ref())?;
            profiles.push(ConnectionProfile::new(document, name.get_ref(), &profile)?);
        }
        profiles.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(Self(profiles))
    }

    /// The names of the connections, sorted.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(ConnectionProfile::name)
    }

    /// The connection with this name. Upper and lower case differ.
    ///
    /// # Errors
    ///
    /// ADB005 if there is none.
    pub fn get(&self, name: &str) -> Result<&ConnectionProfile, Error> {
        self.0.iter().find(|p| p.name == name).ok_or_else(|| {
            let message = format!(
                "There is no connection {}. There are: {}",
                shown(name),
                list(self.names())
            );
            Error::new(Code::UnknownConnection, message)
        })
    }
}

/// The value as a table, which keeps its place.
fn table<'t, 'i>(
    document: &Document,
    value: &'t Spanned<DeValue<'i>>,
    name: &str,
) -> Result<Spanned<&'t DeTable<'i>>, Error> {
    match value.get_ref() {
        DeValue::Table(table) => Ok(Spanned::new(value.span(), table)),
        other => {
            let message = format!("{} must be a table, not {}", shown(name), kind(other));
            Err(document.error(CODE, value.span(), message))
        }
    }
}

impl ConnectionProfile {
    fn new(document: &Document, name: &str, table: &Spanned<&DeTable<'_>>) -> Result<Self, Error> {
        let keys = table.get_ref();
        document.allow(keys, &["driver", "path", "options", "plain"], CODE)?;
        let fixed = |key: &str| -> Result<Option<Spanned<&str>>, Error> {
            let value = document.string(keys, key, CODE)?;
            match &value {
                Some(text) if text.get_ref().contains("${") => {
                    let message = format!("`{key}` cannot have references. They work in options");
                    Err(document.error(CODE, text.span(), message))
                }
                _ => Ok(value),
            }
        };
        let path = fixed("path")?;
        if let Some(path) = &path
            && !Path::new(path.get_ref()).is_absolute()
        {
            return Err(document.error(CODE, path.span(), "`path` must be absolute"));
        }
        let Some(driver) = fixed("driver")? else {
            return Err(document.error(CODE, table.span(), "`driver` is missing"));
        };
        if path.is_none() && driver.get_ref().contains(['/', '\\', '.']) {
            let message = "`driver` is a name, without folders and extension. \
                           Use `path` for a file";
            return Err(document.error(CODE, driver.span(), message));
        }
        let mut profile = Self {
            name: name.to_owned(),
            driver: (*driver.get_ref()).to_owned(),
            path: path.map(|path| PathBuf::from(*path.get_ref())),
            options: Vec::new(),
            references: Vec::new(),
        };
        profile.read_options(document, keys)?;
        profile.read_plain(document, keys)?;
        Ok(profile)
    }

    fn read_options(&mut self, document: &Document, keys: &DeTable<'_>) -> Result<(), Error> {
        let Some(value) = keys.get("options") else {
            return Ok(());
        };
        let mut template = Template::default();
        for (key, value) in table(document, value, "options")?.get_ref().iter() {
            let name = key.get_ref();
            let wrong = |what: &str| {
                let message = format!("The option {} {what}", shown(name));
                document.error(CODE, value.span(), message)
            };
            let written = match value.get_ref() {
                DeValue::String(text) => text.to_string(),
                DeValue::Boolean(value) => value.to_string(),
                DeValue::Integer(_) => integer(value.get_ref())
                    .ok_or_else(|| wrong("is too large a number. Write it as a string"))?
                    .to_string(),
                DeValue::Table(_) => {
                    let hint = "a name with dots needs quotes, as in `\"a.b\" = 1`";
                    return Err(wrong("must not be a table").with_hint(hint));
                }
                other => {
                    let what = format!(
                        "must be a string, a whole number or a boolean, not {}",
                        kind(other)
                    );
                    return Err(wrong(&what));
                }
            };
            if name.contains('\0') || written.contains('\0') {
                return Err(wrong("must not have a NUL"));
            }
            let Some(parts) = template.parts(self.options.len(), &written) else {
                let hint = "a name has ASCII letters, digits and `_`, and does not start with a \
                            digit. Write `$${` for a plain `${`";
                return Err(wrong("has a `${` without a name and `}` after it").with_hint(hint));
            };
            self.options.push(ConnectionOption {
                name: name.to_string(),
                written,
                parts,
                plain: false,
            });
        }
        self.references = template.finish(&mut self.options);
        Ok(())
    }

    fn read_plain(&mut self, document: &Document, keys: &DeTable<'_>) -> Result<(), Error> {
        let Some(plain) = keys.get("plain") else {
            return Ok(());
        };
        let wrong = |at: &Spanned<_>, what: String| Err(document.error(CODE, at.span(), what));
        let DeValue::Array(names) = plain.get_ref() else {
            let kind = kind(plain.get_ref());
            return wrong(plain, format!("`plain` must be an array, not {kind}"));
        };
        let options = self.options.iter().enumerate();
        let numbers: BTreeMap<String, usize> = options
            .map(|(i, option)| (option.name.clone(), i))
            .collect();
        for item in names.iter() {
            let DeValue::String(name) = item.get_ref() else {
                let kind = kind(item.get_ref());
                return wrong(item, format!("`plain` must have only strings, not {kind}"));
            };
            match numbers.get(name.as_ref()) {
                Some(number) => self.options[*number].plain = true,
                None => {
                    let message = format!("`plain` has {}, which is no option here", shown(name));
                    return wrong(item, message);
                }
            }
        }
        Ok(())
    }

    /// The connection's name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The name of the driver's pin.
    #[must_use]
    pub fn driver(&self) -> &str {
        &self.driver
    }

    /// Where the driver is, if the file says so.
    #[must_use]
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// The names of the options.
    pub fn options(&self) -> impl Iterator<Item = &str> {
        self.options.iter().map(|option| option.name.as_str())
    }

    /// The names that the options refer to, each once and sorted.
    pub fn references(&self) -> impl Iterator<Item = &str> {
        self.references.iter().map(|(name, _)| name.as_str())
    }
}

impl fmt::Debug for ConnectionProfile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        struct Options<'a>(&'a ConnectionProfile);
        impl fmt::Debug for Options<'_> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                let mut map = f.debug_map();
                for option in &self.0.options {
                    if option.plain {
                        map.entry(&option.name, &option.written);
                    } else {
                        let names = option.parts.iter().filter_map(|part| match part {
                            Part::Reference(i) => Some(format!("${{{}}}", self.0.references[*i].0)),
                            Part::Text(_) => None,
                        });
                        let hidden = std::iter::once("***".to_owned()).chain(names);
                        map.entry(&option.name, &hidden.collect::<Vec<_>>());
                    }
                }
                map.finish()
            }
        }
        f.debug_struct("ConnectionProfile")
            .field("name", &self.name)
            .field("driver", &self.driver)
            .field("path", &self.path)
            .field("options", &Options(self))
            .finish()
    }
}
