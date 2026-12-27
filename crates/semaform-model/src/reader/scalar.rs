//! What an unquoted YAML scalar means.
//!
//! This crate follows the YAML 1.2 core schema. Upstream's validator uses PyYAML,
//! which follows YAML 1.1, so this module also says when the two disagree.

/// Longest accepted integer, in digits. Matches the decimal conversion limit of
/// the Python that runs the pinned upstream validator.
const MAX_INTEGER_DIGITS: usize = 4_300;

/// The YAML 1.2 core schema type of a plain scalar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Resolved {
    Null,
    Bool(bool),
    Int,
    Float,
    Str,
}

/// The type `PyYAML` gives a plain scalar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Yaml11 {
    Null,
    Bool,
    Int,
    Float,
    Timestamp,
    /// A bare `=` or `<<`, which `PyYAML` cannot load as a value.
    Special,
    Str,
}

/// Whether both YAML versions read a scalar the same way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Agreement {
    Same,
    /// Both can load it, as different types or values.
    Differs,
    /// YAML 1.1 reads a date, a timestamp, `=` or `<<`, which JSON cannot hold.
    Unsupported,
}

pub(crate) fn resolve(text: &str) -> Resolved {
    match text {
        "" | "~" | "null" | "Null" | "NULL" => return Resolved::Null,
        "true" | "True" | "TRUE" => return Resolved::Bool(true),
        "false" | "False" | "FALSE" => return Resolved::Bool(false),
        ".nan" | ".NaN" | ".NAN" => return Resolved::Float,
        _ => {}
    }
    let unsigned = without_sign(text);
    let radix = |prefix, digit: fn(u8) -> bool| {
        text.strip_prefix(prefix)
            .is_some_and(|digits| all(digits, digit))
    };
    if all(unsigned, digit)
        || radix("0o", |b| matches!(b, b'0'..=b'7'))
        || radix("0x", |b| b.is_ascii_hexdigit())
    {
        Resolved::Int
    } else if is_infinity(unsigned) || is_float(unsigned, digit, false) {
        Resolved::Float
    } else {
        Resolved::Str
    }
}

pub(crate) fn yaml11(text: &str) -> Yaml11 {
    match text {
        "" | "~" | "null" | "Null" | "NULL" => return Yaml11::Null,
        "yes" | "Yes" | "YES" | "no" | "No" | "NO" | "true" | "True" | "TRUE" | "false"
        | "False" | "FALSE" | "on" | "On" | "ON" | "off" | "Off" | "OFF" => return Yaml11::Bool,
        "=" | "<<" => return Yaml11::Special,
        ".nan" | ".NaN" | ".NAN" => return Yaml11::Float,
        _ => {}
    }
    let unsigned = without_sign(text);
    if is_float11(text, unsigned) {
        Yaml11::Float
    } else if is_int11(unsigned) {
        Yaml11::Int
    } else if is_timestamp(text) {
        Yaml11::Timestamp
    } else {
        Yaml11::Str
    }
}

pub(crate) fn agreement(text: &str) -> Agreement {
    let same = match (resolve(text), yaml11(text)) {
        (_, Yaml11::Timestamp | Yaml11::Special) => return Agreement::Unsupported,
        (Resolved::Int, Yaml11::Int) => !is_octal_with_another_value(text),
        (Resolved::Null, Yaml11::Null)
        | (Resolved::Bool(_), Yaml11::Bool)
        | (Resolved::Float, Yaml11::Float)
        | (Resolved::Str, Yaml11::Str) => true,
        _ => false,
    };
    if same {
        Agreement::Same
    } else {
        Agreement::Differs
    }
}

/// Whether every reading of `text` that is a number is finite and short enough.
pub(crate) fn number_in_range(text: &str) -> bool {
    let core = match resolve(text) {
        Resolved::Int => integer_fits(text),
        Resolved::Float => text.parse::<f64>().is_ok_and(f64::is_finite),
        _ => true,
    };
    let older = match yaml11(text) {
        Yaml11::Int => text
            .split(':')
            .all(|part| integer_fits(without_octal_prefix(part))),
        Yaml11::Float => is_finite11(text),
        _ => true,
    };
    core && older
}

fn without_sign(text: &str) -> &str {
    text.strip_prefix(['-', '+']).unwrap_or(text)
}

fn digit(byte: u8) -> bool {
    byte.is_ascii_digit()
}

fn digit_or_underscore(byte: u8) -> bool {
    byte.is_ascii_digit() || byte == b'_'
}

/// Whether `text` is not empty and every byte passes.
fn all(text: &str, test: fn(u8) -> bool) -> bool {
    !text.is_empty() && text.bytes().all(test)
}

fn is_infinity(unsigned: &str) -> bool {
    matches!(unsigned, ".inf" | ".Inf" | ".INF")
}

/// A decimal with a point or exponent. YAML 1.1 needs the point, and a sign in
/// the exponent.
fn is_float(unsigned: &str, digit_test: fn(u8) -> bool, yaml11: bool) -> bool {
    let (mantissa, exponent) = match unsigned.split_once(['e', 'E']) {
        Some((mantissa, exponent)) => (mantissa, Some(exponent)),
        None => (unsigned, None),
    };
    let exponent_fits = exponent.is_none_or(|exponent| {
        let digits = without_sign(exponent);
        (!yaml11 || digits.len() < exponent.len()) && all(digits, digit)
    });
    let mantissa_fits = match mantissa.split_once('.') {
        Some((whole, fraction)) => {
            let fraction_fits = fraction.is_empty() || all(fraction, digit_test);
            if whole.is_empty() {
                fraction_fits && fraction.starts_with(|c: char| c.is_ascii_digit())
            } else {
                fraction_fits
                    && all(whole, digit_test)
                    && whole.starts_with(|c: char| c.is_ascii_digit())
            }
        }
        None => !yaml11 && exponent.is_some() && all(mantissa, digit_test),
    };
    exponent_fits && mantissa_fits
}

fn is_float11(text: &str, unsigned: &str) -> bool {
    if is_infinity(unsigned) {
        return true;
    }
    if let Some((whole, fraction)) = unsigned.rsplit_once('.')
        && whole.contains(':')
    {
        return is_base60(whole, false) && fraction.bytes().all(digit_or_underscore);
    }
    // A leading point takes no sign.
    is_float(unsigned, digit_or_underscore, true)
        && !(unsigned.starts_with('.') && text != unsigned)
}

fn is_int11(unsigned: &str) -> bool {
    if let Some(rest) = unsigned.strip_prefix('0') {
        return rest.is_empty()
            || all(rest, |b| matches!(b, b'0'..=b'7' | b'_'))
            || rest
                .strip_prefix('b')
                .is_some_and(|digits| all(digits, |b| matches!(b, b'0' | b'1' | b'_')))
            || rest
                .strip_prefix('x')
                .is_some_and(|digits| all(digits, |b| b.is_ascii_hexdigit() || b == b'_'));
    }
    let decimal = unsigned.starts_with(|c: char| c.is_ascii_digit());
    decimal && (all(unsigned, digit_or_underscore) || is_base60(unsigned, true))
}

/// `1:30:00`: a number followed by parts below 60.
fn is_base60(text: &str, nonzero_start: bool) -> bool {
    let mut parts = text.split(':');
    let first = parts.next().unwrap_or_default();
    let starts = first
        .bytes()
        .next()
        .is_some_and(|b| b.is_ascii_digit() && !(nonzero_start && b == b'0'));
    let mut rest = parts.peekable();
    starts
        && all(first, digit_or_underscore)
        && rest.peek().is_some()
        && rest.all(|part| match part.as_bytes() {
            [ones] => digit(*ones),
            [tens, ones] => matches!(tens, b'0'..=b'5') && digit(*ones),
            _ => false,
        })
}

/// A leading zero makes YAML 1.1 read octal, which changes the value unless only
/// one digit follows the zeros.
fn is_octal_with_another_value(text: &str) -> bool {
    let unsigned = without_sign(text);
    unsigned.starts_with('0')
        && !unsigned.starts_with("0x")
        && unsigned.trim_start_matches('0').len() > 1
}

/// Drops the `0` that marks a YAML 1.1 octal number, unless it is the only digit.
fn without_octal_prefix(text: &str) -> &str {
    let unsigned = without_sign(text);
    match unsigned.strip_prefix('0') {
        Some(rest) if rest.starts_with(|c: char| c.is_ascii_digit() || c == '_') => {
            if all(rest, |b| b == b'_') {
                unsigned
            } else {
                rest
            }
        }
        _ => unsigned,
    }
}

fn integer_fits(text: &str) -> bool {
    let unsigned = without_sign(text);
    let digits = ["0x", "0o", "0b"]
        .iter()
        .find_map(|prefix| unsigned.strip_prefix(prefix))
        .unwrap_or(unsigned);
    let count = digits.bytes().filter(|byte| *byte != b'_').count();
    (1..=MAX_INTEGER_DIGITS).contains(&count)
}

fn is_finite11(text: &str) -> bool {
    let text = text.replace('_', "");
    let mut value = 0.0;
    for part in without_sign(&text).split(':') {
        let Ok(part) = part.parse::<f64>() else {
            return false;
        };
        value = value * 60.0 + part;
    }
    value.is_finite()
}

/// `2024-01-01`, or a looser date with a time.
fn is_timestamp(text: &str) -> bool {
    if text.len() < 10 || !text.is_ascii() {
        return false;
    }
    let mut rest = Cursor(text);
    if !(rest.digits(4, 4) && rest.eat("-")) {
        return false;
    }
    let date_only = {
        let mut rest = Cursor(rest.0);
        rest.digits(2, 2) && rest.eat("-") && rest.digits(2, 2) && rest.0.is_empty()
    };
    date_only || is_date_and_time(rest)
}

fn is_date_and_time(mut rest: Cursor<'_>) -> bool {
    let date = rest.digits(1, 2) && rest.eat("-") && rest.digits(1, 2);
    let separated = rest.eat("T") || rest.eat("t") || rest.blanks();
    let time = rest.digits(1, 2)
        && rest.eat(":")
        && rest.digits(2, 2)
        && rest.eat(":")
        && rest.digits(2, 2);
    if !(date && separated && time) {
        return false;
    }
    if rest.eat(".") {
        rest.0 = rest.0.trim_start_matches(|c: char| c.is_ascii_digit());
    }
    if rest.0.is_empty() {
        return true;
    }
    rest.blanks();
    if rest.eat("Z") {
        return rest.0.is_empty();
    }
    (rest.eat("-") || rest.eat("+"))
        && rest.digits(1, 2)
        && (rest.0.is_empty() || (rest.eat(":") && rest.digits(2, 2) && rest.0.is_empty()))
}

struct Cursor<'a>(&'a str);

impl Cursor<'_> {
    fn eat(&mut self, text: &str) -> bool {
        self.0.strip_prefix(text).is_some_and(|rest| {
            self.0 = rest;
            true
        })
    }

    /// Takes as many digits as it can, up to `max`.
    fn digits(&mut self, min: usize, max: usize) -> bool {
        let count = self.0.bytes().take(max).take_while(|b| digit(*b)).count();
        self.0 = self.0.get(count..).unwrap_or_default();
        count >= min
    }

    fn blanks(&mut self) -> bool {
        let rest = self.0.trim_start_matches([' ', '\t']);
        let found = rest.len() < self.0.len();
        self.0 = rest;
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yaml11_matches_pyyaml() {
        let recorded = include_str!("../../tests/fixtures/yaml11_scalars.tsv");
        let mut rows = 0;
        for row in recorded.lines().filter(|row| !row.starts_with('#')) {
            let (text, tag) = row.split_once('\t').expect("two columns");
            let expected = match tag {
                "null" => Yaml11::Null,
                "bool" => Yaml11::Bool,
                "int" => Yaml11::Int,
                "float" => Yaml11::Float,
                "timestamp" => Yaml11::Timestamp,
                "merge" | "value" => Yaml11::Special,
                "str" => Yaml11::Str,
                other => panic!("unexpected tag {other}"),
            };
            assert_eq!(yaml11(text), expected, "{text:?}");
            rows += 1;
        }
        assert!(rows > 50);
    }

    #[test]
    fn yaml12_core_schema() {
        for text in ["", "~", "null", "Null", "NULL"] {
            assert_eq!(resolve(text), Resolved::Null, "{text:?}");
        }
        assert_eq!(resolve("True"), Resolved::Bool(true));
        assert_eq!(resolve("FALSE"), Resolved::Bool(false));
        for text in ["0", "-0", "+12", "010", "0o17", "0x1F", "0xdeadBEEF"] {
            assert_eq!(resolve(text), Resolved::Int, "{text:?}");
        }
        for text in ["1.", ".5", "-1.5e3", "1e3", "1E+3", ".inf", "-.INF", ".NaN"] {
            assert_eq!(resolve(text), Resolved::Float, "{text:?}");
        }
        for text in [
            "yes",
            "tRue",
            "-0x1F",
            "0o8",
            "0x",
            "1_0",
            "1:30",
            ".",
            "-",
            "+",
            "e3",
            "1e",
            "-.nan",
            "0b11",
            "2024-01-01",
            "0.3.0.dev0",
        ] {
            assert_eq!(resolve(text), Resolved::Str, "{text:?}");
        }
    }

    #[test]
    fn agreement_between_versions() {
        for text in [
            "010", "yes", "1e3", "1_000", "1:30", "0o17", "0b11", "-0x1F", "0888", "+.5", "1.5e3",
        ] {
            assert_eq!(agreement(text), Agreement::Differs, "{text:?}");
        }
        for text in [
            "10", "007", "00", "-0", "0x1F", "true", "1.5", "5.", "1.0e+3", "y", "orders", "", "~",
        ] {
            assert_eq!(agreement(text), Agreement::Same, "{text:?}");
        }
        for text in ["2024-01-01", "2024-02-30", "=", "<<"] {
            assert_eq!(agreement(text), Agreement::Unsupported, "{text:?}");
        }
    }

    #[test]
    fn numbers_out_of_range() {
        let nines = |count: usize| "9".repeat(count);
        for text in [
            "1e-400".to_owned(),
            "1.00000000000000000001".to_owned(),
            nines(4300),
            format!("-{}", nines(4300)),
            format!("0{}", "1".repeat(300)),
            format!("0o{}", "7".repeat(4300)),
            format!("0x{}", "f".repeat(4300)),
            format!("0_{}", "7".repeat(4300)),
            "0".to_owned(),
            "0_".to_owned(),
            "1:30.5".to_owned(),
            "orders".to_owned(),
        ] {
            assert!(number_in_range(&text), "{}", &text[..text.len().min(6)]);
        }
        for text in [
            "1e400".to_owned(),
            "1.0e+400".to_owned(),
            ".inf".to_owned(),
            "-.INF".to_owned(),
            ".nan".to_owned(),
            nines(4301),
            format!("0o{}", "7".repeat(4301)),
            format!("0x{}", "f".repeat(4301)),
            format!("0b{}", "1".repeat(4301)),
            format!("1_{}", nines(4300)),
            "0b_".to_owned(),
            "0x_".to_owned(),
            format!("0_{}", "7".repeat(4301)),
            format!("{}:00.0", nines(400)),
            format!("{}:00.0", nines(308)),
        ] {
            assert!(!number_in_range(&text), "{}", &text[..text.len().min(6)]);
        }
    }
}
