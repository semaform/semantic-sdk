//! References such as `${NAME}` in options, and looking them up.
#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;

use crate::connections::{ConnectionOption, ConnectionProfile};
use crate::error::{Code, Error, NAMES_SHOWN, list, shown};

/// The most bytes in the value of one option.
const OPTION_LIMIT: usize = 256 << 10;
/// The most bytes in the names and values of all options together.
const CONNECTION_LIMIT: usize = 1 << 20;

/// A piece of an option's text.
#[derive(Clone)]
pub(crate) enum Part {
    Text(String),
    /// The number of a reference in its connection.
    Reference(usize),
}

/// How often an option uses a reference.
#[derive(Clone, Copy)]
pub(crate) struct Use {
    pub(crate) option: usize,
    pub(crate) times: usize,
}

/// Divides the options of one connection, and collects what they refer to.
#[derive(Default)]
pub(crate) struct Template {
    numbers: BTreeMap<String, usize>,
    uses: Vec<Vec<Use>>,
}

impl Template {
    /// Divides the text of an option. `None` if a `${` is not a reference.
    pub(crate) fn parts(&mut self, option: usize, mut text: &str) -> Option<Vec<Part>> {
        let mut parts = Vec::new();
        let mut plain = String::new();
        while let Some(at) = text.find('$') {
            plain.push_str(&text[..at]);
            text = &text[at..];
            if let Some(rest) = text.strip_prefix("$${") {
                plain.push_str("${");
                text = rest;
            } else if let Some(rest) = text.strip_prefix("${") {
                let (name, rest) = rest.split_once('}')?;
                if !is_name(name) {
                    return None;
                }
                if !plain.is_empty() {
                    parts.push(Part::Text(std::mem::take(&mut plain)));
                }
                parts.push(Part::Reference(self.used(name, option)));
                text = rest;
            } else {
                plain.push('$');
                text = &text[1..];
            }
        }
        plain.push_str(text);
        if !plain.is_empty() {
            parts.push(Part::Text(plain));
        }
        Some(parts)
    }

    fn used(&mut self, name: &str, option: usize) -> usize {
        let number = match self.numbers.get(name) {
            Some(number) => *number,
            None => {
                self.numbers.insert(name.to_owned(), self.uses.len());
                self.uses.push(Vec::new());
                self.uses.len() - 1
            }
        };
        // Options come one after the other, so only the last entry can be for this one.
        match self.uses[number].last_mut() {
            Some(last) if last.option == option => last.times += 1,
            _ => self.uses[number].push(Use { option, times: 1 }),
        }
        number
    }

    /// The references sorted by name, with the options' numbers changed to match.
    pub(crate) fn finish(mut self, options: &mut [ConnectionOption]) -> Vec<(String, Vec<Use>)> {
        let mut sorted = vec![0; self.uses.len()];
        let mut references = Vec::with_capacity(self.uses.len());
        for (name, number) in self.numbers {
            sorted[number] = references.len();
            references.push((name, std::mem::take(&mut self.uses[number])));
        }
        for part in options.iter_mut().flat_map(|option| &mut option.parts) {
            if let Part::Reference(number) = part {
                *number = sorted[*number];
            }
        }
        references
    }
}

fn is_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// An environment variable has a value that is not Unicode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct NotUnicode;

impl fmt::Display for NotUnicode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the value is not Unicode")
    }
}

impl std::error::Error for NotUnicode {}

/// Looks a name up in the environment variables, for [`ConnectionProfile::resolve`].
///
/// # Errors
///
/// If the variable is set but not Unicode.
pub fn environment(name: &str) -> Result<Option<String>, NotUnicode> {
    std::env::var_os(name)
        .map(|value| value.into_string().map_err(|_| NotUnicode))
        .transpose()
}

/// A connection with everything looked up. It has credentials, and shows none.
#[derive(Clone)]
pub struct ResolvedProfile {
    pub(crate) name: String,
    pub(crate) driver: String,
    pub(crate) path: Option<PathBuf>,
    pub(crate) options: Vec<(String, String)>,
    /// What must not be in a message.
    pub(crate) secrets: Vec<String>,
}

impl ResolvedProfile {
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
}

impl fmt::Debug for ResolvedProfile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names: Vec<&str> = self.options.iter().map(|(name, _)| name.as_str()).collect();
        f.debug_struct("ResolvedProfile")
            .field("name", &self.name)
            .field("driver", &self.driver)
            .field("options", &names)
            .finish_non_exhaustive()
    }
}

/// The sizes of the options, as far as they are known.
struct Sizes {
    options: Vec<usize>,
    total: usize,
}

impl Sizes {
    /// Adds to one option. Gives the message if that is too much.
    fn add(&mut self, profile: &ConnectionProfile, option: usize, bytes: usize) -> Option<String> {
        self.options[option] = self.options[option].saturating_add(bytes);
        self.total = self.total.saturating_add(bytes);
        let connection = shown(&profile.name);
        if self.options[option] > OPTION_LIMIT {
            let name = shown(&profile.options[option].name);
            Some(format!(
                "The option {name} of connection {connection} is larger than 256 KiB"
            ))
        } else if self.total > CONNECTION_LIMIT {
            let name = shown(&profile.options[option].name);
            Some(format!(
                "The options of connection {connection} are larger than 1 MiB together, \
                 counted up to {name}"
            ))
        } else {
            None
        }
    }
}

impl ConnectionProfile {
    /// Looks up what the options refer to, each name once.
    ///
    /// `lookup` gives `None` for a name that has no value. An empty value is a value.
    /// What its error says is not shown to anyone. Values are not searched for further
    /// references.
    ///
    /// # Errors
    ///
    /// ADB006 if names have no value, ADB007 if values cannot be used, and ADB008 if the
    /// options get too large.
    pub fn resolve<E>(
        &self,
        lookup: impl FnMut(&str) -> Result<Option<String>, E>,
    ) -> Result<ResolvedProfile, Error> {
        self.resolve_counting(lookup, &mut 0)
    }

    /// Also gives the most bytes of values that were held at any time.
    fn resolve_counting<E>(
        &self,
        mut lookup: impl FnMut(&str) -> Result<Option<String>, E>,
        peak: &mut usize,
    ) -> Result<ResolvedProfile, Error> {
        let mut sizes = Sizes {
            options: vec![0; self.options.len()],
            total: self.options.iter().map(|option| option.name.len()).sum(),
        };
        let mut too_large = None;
        for (i, option) in self.options.iter().enumerate() {
            let text = option.parts.iter().map(|part| match part {
                Part::Text(text) => text.len(),
                Part::Reference(_) => 0,
            });
            let over = sizes.add(self, i, text.sum());
            too_large = too_large.or(over);
        }

        let mut values = Vec::new();
        let mut kept = 0;
        let mut missing: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        let mut unusable = Vec::new();
        for (number, (name, uses)) in self.references.iter().enumerate() {
            let value = match lookup(name) {
                Ok(Some(value)) if !value.contains('\0') => value,
                Ok(None) => {
                    for used in uses {
                        missing.entry(used.option).or_default().push(number);
                    }
                    continue;
                }
                Ok(Some(_)) | Err(_) => {
                    unusable.push(name.as_str());
                    continue;
                }
            };
            *peak = (*peak).max(kept + value.len());
            if too_large.is_none() {
                too_large = uses.iter().find_map(|used| {
                    sizes.add(self, used.option, value.len().saturating_mul(used.times))
                });
            }
            // Later names are still looked up, because missing ones are reported first.
            if too_large.is_some() {
                values = Vec::new();
                kept = 0;
            } else {
                kept += value.len();
                // The caller's text can have a buffer that is much larger than itself.
                values.push(value.into_boxed_str().into_string());
            }
        }

        if !missing.is_empty() {
            return Err(self.missing(&missing));
        }
        if !unusable.is_empty() {
            let message = format!(
                "Connection {} refers to names whose value cannot be used, because looking it up \
                 failed, or it is not Unicode or has a NUL: {}",
                shown(&self.name),
                list(unusable)
            );
            return Err(Error::new(Code::UnusableValue, message));
        }
        if let Some(message) = too_large {
            return Err(Error::new(Code::TooLarge, message));
        }
        Ok(self.build(values))
    }

    fn missing(&self, missing: &BTreeMap<usize, Vec<usize>>) -> Error {
        let mut left = NAMES_SHOWN;
        let mut groups = Vec::new();
        for (option, numbers) in missing {
            if left == 0 {
                break;
            }
            let names = numbers
                .iter()
                .take(left)
                .map(|i| self.references[*i].0.as_str());
            let names: Vec<String> = names.map(shown).collect();
            left -= names.len();
            let option = shown(&self.options[*option].name);
            groups.push(format!("{} in option {option}", names.join(", ")));
        }
        let mut message = format!(
            "Connection {} refers to names that have no value: {}",
            shown(&self.name),
            groups.join("; ")
        );
        let all: usize = missing.values().map(Vec::len).sum();
        if all > NAMES_SHOWN {
            message.push_str(&format!("; and {} more", all - NAMES_SHOWN));
        }
        Error::new(Code::MissingValue, message)
    }

    /// Puts the options together. Their sizes have been checked.
    fn build(&self, values: Vec<String>) -> ResolvedProfile {
        let mut options = Vec::with_capacity(self.options.len());
        let mut hidden = Vec::new();
        for option in &self.options {
            let parts = option.parts.iter().map(|part| match part {
                Part::Text(text) => text.as_str(),
                Part::Reference(number) => values[*number].as_str(),
            });
            let value: String = parts.collect();
            if !option.plain {
                // Not the text as written: all of it but the names is in here as well, and the
                // names are often words that messages need.
                hidden.push(value.clone());
            }
            options.push((option.name.clone(), value));
        }
        let mut secrets = values;
        secrets.append(&mut hidden);
        ResolvedProfile {
            name: self.name.clone(),
            driver: self.driver.clone(),
            path: self.path.clone(),
            options,
            secrets,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::Connections;

    /// A connection `c` with these options, given as TOML.
    fn profile(options: &str) -> Result<ConnectionProfile, Error> {
        let text = format!(
            "version = 1\n[connections.c]\ndriver = \"d\"\n[connections.c.options]\n{options}"
        );
        Ok(Connections::from_text("c.toml", &text)?.get("c")?.clone())
    }

    fn value(options: &str, looked_up: &str) -> String {
        let lookup = |_: &str| Ok::<_, ()>(Some(looked_up.to_owned()));
        let mut resolved = profile(options).unwrap().resolve(lookup).unwrap();
        resolved.options.remove(0).1
    }

    #[test]
    fn text_becomes_parts() {
        for (text, expected) in [
            ("a${B}c", "a<v>c"),
            ("$${B}", "${B}"),
            ("$$${B}", "$${B}"),
            ("$", "$"),
            ("$$", "$$"),
            ("$B", "$B"),
            ("${B}${_b1}", "<v><v>"),
            ("ü${B}ü", "ü<v>ü"),
        ] {
            assert_eq!(value(&format!("a = '{text}'"), "<v>"), expected, "{text}");
        }
        for text in [
            "${",
            "${SENTINEL",
            "${}",
            "${1B}",
            "${B-SENTINEL}",
            "${ B}",
            "${B${C}}",
        ] {
            let error = profile(&format!("a = '{text}'")).unwrap_err();
            assert_eq!(error.code(), Code::InvalidConnections);
            let place = error.location().unwrap();
            assert_eq!((place.line, place.column), (5, 5));
            assert!(!format!("{error}{error:?}").contains("SENT"), "{error}");
        }
    }

    #[test]
    fn each_reference_gets_its_own_value() {
        let profile = profile("a = '${Z}-${A}-${Z}'\nb = '${M}${A}'").unwrap();
        let lookup = |name: &str| Ok::<_, ()>(Some(name.to_ascii_lowercase()));
        let resolved = profile.resolve(lookup).unwrap();
        let expected = [("a", "z-a-z"), ("b", "ma")];
        let expected = expected.map(|(name, value)| (name.to_owned(), value.to_owned()));
        assert_eq!(resolved.options, expected);
    }

    #[test]
    fn values_do_not_keep_large_buffers() {
        let lookup = |_: &str| {
            let mut value = String::with_capacity(10 << 10);
            value.push('x');
            Ok::<_, ()>(Some(value))
        };
        let resolved = profile("a = '${A}${B}'").unwrap().resolve(lookup).unwrap();
        assert!(
            resolved
                .secrets
                .iter()
                .all(|secret| secret.capacity() < 100)
        );
    }

    #[test]
    fn numbers_and_booleans_are_text() {
        for (written, expected) in [
            ("443", "443"),
            ("0x1F", "31"),
            ("1_000", "1000"),
            ("-5", "-5"),
            ("true", "true"),
        ] {
            assert_eq!(value(&format!("a = {written}"), ""), expected);
        }
    }

    #[test]
    fn an_empty_value_is_a_value() {
        assert_eq!(value("a = 'x${B}'", ""), "x");
    }

    #[test]
    fn values_are_not_searched_again() {
        assert_eq!(value("a = '${B}'", "${X}$${"), "${X}$${");
    }

    #[test]
    fn secrets_are_values_and_the_whole() {
        let mut profile = profile("a = 'abc${E}xyz'\np = 'plain-${E}'").unwrap();
        profile.options[1].plain = true;
        let resolved = profile
            .resolve(|_| Ok::<_, ()>(Some("E!".to_owned())))
            .unwrap();
        assert_eq!(resolved.secrets, ["E!", "abcE!xyz"]);
        assert_eq!(resolved.path, None);
    }

    fn code_of(profile: &ConnectionProfile, value: &str) -> Option<Code> {
        let lookup = |_: &str| Ok::<_, ()>(Some(value.to_owned()));
        profile.resolve(lookup).err().map(|error| error.code())
    }

    #[test]
    fn limits_of_a_connection() {
        let one = profile("a = '1${B}'").unwrap();
        assert_eq!(code_of(&one, &"x".repeat(262_143)), None);
        assert_eq!(code_of(&one, &"x".repeat(262_144)), Some(Code::TooLarge));
        // The names have 5 bytes and the last option 5 more. It also makes up the difference.
        let size = (1_048_576 - 5 - 5) / 4;
        let rest = (1_048_576 - 5 - 5) % 4;
        let fits = format!(
            "a='${{B}}'\nb='${{B}}'\nc='${{B}}'\nd='${{B}}'\ne='12345{}'",
            "x".repeat(rest)
        );
        assert_eq!(code_of(&profile(&fits).unwrap(), &"x".repeat(size)), None);
        let over = fits.replace("12345", "123456");
        let over = profile(&over).unwrap();
        let value = "x".repeat(size);
        let error = over
            .resolve(|_| Ok::<_, ()>(Some(value.clone())))
            .unwrap_err();
        assert_eq!(error.code(), Code::TooLarge);
        assert!(error.message().contains("1 MiB") && error.message().contains("`d`"));
        // Without any reference.
        let written = profile(&format!("a = '{}'", "x".repeat(262_145))).unwrap();
        assert_eq!(code_of(&written, ""), Some(Code::TooLarge));
    }

    #[test]
    fn repeated_references_are_not_expanded() {
        let profile = profile(&format!("a = '{}'", "${B}".repeat(100_000))).unwrap();
        let mut calls = 0;
        let error = profile
            .resolve(|_| {
                calls += 1;
                Ok::<_, ()>(Some("x".repeat(10 << 10)))
            })
            .unwrap_err();
        assert_eq!((error.code(), calls), (Code::TooLarge, 1));
        assert!(error.message().contains("`a`"), "{error}");
        assert!(error.message().contains("256 KiB"), "{error}");
    }

    #[test]
    fn many_values_are_not_kept() {
        let names: String = (0..60_000).map(|i| format!("${{K{i:05}}}")).collect();
        let profile = profile(&format!("a = '{names}'")).unwrap();
        let start = Instant::now();
        for (missing, code) in [("none", Code::TooLarge), ("K59999", Code::MissingValue)] {
            let mut peak = 0;
            let lookup = |name: &str| Ok::<_, ()>((name != missing).then(|| "x".repeat(10 << 10)));
            let error = profile.resolve_counting(lookup, &mut peak).unwrap_err();
            assert_eq!(error.code(), code);
            assert!(peak <= (1 << 20) + (10 << 10), "{peak}");
        }
        assert!(start.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn many_missing_names_stay_small() {
        let names: String = (0..50_000).map(|i| format!("${{K{i:05}}}")).collect();
        let long = format!("{} = '{names}'", "n".repeat(100_000));
        let many: String = (0..20_000).map(|i| format!("o{i} = '${{K}}'\n")).collect();
        let start = Instant::now();
        for (options, more) in [(long, 49_980), (many, 19_980)] {
            let profile = profile(&options).unwrap();
            let error = profile.resolve(|_| Ok::<_, ()>(None)).unwrap_err();
            assert_eq!(error.code(), Code::MissingValue);
            assert!(error.message().len() < 16 << 10);
            let end = format!("and {more} more");
            assert!(error.message().ends_with(&end), "{error}");
        }
        assert!(start.elapsed() < Duration::from_secs(10));
    }
}
