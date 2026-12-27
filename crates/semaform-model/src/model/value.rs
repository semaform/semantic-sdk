//! Free-form data: vendor extensions and AI context.

use crate::reader::scalar::{Resolved, resolve};
use crate::span::{Span, Spanned};

/// A JSON-like value from a free-form part of the document.
#[derive(Clone, Debug)]
pub struct Value {
    pub(crate) kind: ValueKind,
    pub(crate) span: Span,
    pub(crate) ambiguous: bool,
}

impl Value {
    #[must_use]
    pub fn kind(&self) -> &ValueKind {
        &self.kind
    }

    #[must_use]
    pub fn span(&self) -> Span {
        self.span
    }

    /// Whether YAML versions read this unquoted value differently, such as `010` or
    /// `yes`. The value given here follows YAML 1.2.
    #[must_use]
    pub fn ambiguous(&self) -> bool {
        self.ambiguous
    }

    /// Whether this value or any inside it is [`ambiguous`](Self::ambiguous).
    #[must_use]
    pub fn contains_ambiguity(&self) -> bool {
        self.ambiguous
            || match &self.kind {
                ValueKind::Array(items) => items.iter().any(Self::contains_ambiguity),
                ValueKind::Object(object) => object.contains_ambiguity(),
                _ => false,
            }
    }
}

#[derive(Clone, Debug)]
pub enum ValueKind {
    Null,
    Bool(bool),
    Number(Number),
    String(String),
    Array(Vec<Value>),
    Object(Object),
}

/// A number exactly as it was written.
///
/// [`as_str`](Self::as_str) is authoritative. The conversions are for callers who
/// accept their limits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Number(pub(crate) String);

impl Number {
    /// The number as written. YAML numbers can start with `+`, `0x` or `0o`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether it was written without a decimal point or exponent.
    #[must_use]
    pub fn is_integer(&self) -> bool {
        resolve(&self.0) == Resolved::Int
    }

    /// The value of an integer that fits.
    #[must_use]
    pub fn as_i64(&self) -> Option<i64> {
        match self.radix() {
            Some((digits, bits)) => i64::from_str_radix(digits, 1 << bits).ok(),
            None => self.0.parse().ok(),
        }
    }

    /// The nearest 64-bit float. This can round, and can turn a tiny number into
    /// zero. Returns `None` if the number is too large.
    #[must_use]
    pub fn to_f64_lossy(&self) -> Option<f64> {
        let value = match self.radix() {
            Some((digits, bits)) => from_digits(digits, bits),
            None => self.0.parse().ok()?,
        };
        value.is_finite().then_some(value)
    }

    /// The digits and bits per digit of a hexadecimal or octal number.
    fn radix(&self) -> Option<(&str, u32)> {
        let hexadecimal = self.0.strip_prefix("0x").map(|digits| (digits, 4));
        hexadecimal.or_else(|| self.0.strip_prefix("0o").map(|digits| (digits, 3)))
    }
}

/// Converts digits of `bits` bits each, rounding once.
fn from_digits(digits: &str, bits: u32) -> f64 {
    let mut leading: u128 = 0;
    let mut dropped = 0;
    for digit in digits.chars().filter_map(|c| c.to_digit(1 << bits)) {
        if leading.leading_zeros() > bits {
            leading = leading << bits | u128::from(digit);
        } else {
            // Too low to be part of the result, but it can decide the rounding.
            leading |= u128::from(digit != 0);
            dropped += 1;
        }
    }
    #[allow(clippy::cast_precision_loss)] // rounding is the point
    let value = leading as f64;
    let exponent = i32::try_from(bits).unwrap_or(0).saturating_mul(dropped);
    value * 2f64.powi(exponent)
}

/// Keys and values in document order. Keys do not repeat.
#[derive(Clone, Debug, Default)]
pub struct Object(pub(crate) Vec<(Spanned<String>, Value)>);

impl Object {
    pub fn iter(&self) -> impl Iterator<Item = (&Spanned<String>, &Value)> {
        self.0.iter().map(|(key, value)| (key, value))
    }

    #[must_use]
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.iter()
            .find(|(name, _)| name.value == key)
            .map(|(_, value)| value)
    }

    fn contains_ambiguity(&self) -> bool {
        self.iter().any(|(_, value)| value.contains_ambiguity())
    }
}

record! {
    /// Data for one vendor's tools. Other tools can ignore it.
    Extension {
        [ref] vendor_name: Spanned<String>,
        [ref] data: Object,
        [copy] span: Span,
    }
}

impl Extension {
    /// Whether any value in the data is [`ambiguous`](Value::ambiguous).
    #[must_use]
    pub fn contains_ambiguity(&self) -> bool {
        self.data.contains_ambiguity()
    }
}

/// Context for AI tools.
#[derive(Clone, Debug)]
pub enum AiContext {
    Text(Spanned<String>),
    Structured(StructuredContext),
}

record! {
    /// AI context given as a mapping.
    StructuredContext {
        [opt] instructions: Spanned<String>,
        [list] synonyms: Spanned<String>,
        [list] examples: Spanned<String>,
        /// Keys the specification does not define.
        [ref] extra: Object,
    }
}

impl StructuredContext {
    /// Whether any extra value is [`ambiguous`](Value::ambiguous).
    #[must_use]
    pub fn contains_ambiguity(&self) -> bool {
        self.extra.contains_ambiguity()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn number(text: &str) -> Number {
        Number(text.to_owned())
    }

    #[test]
    fn numbers_convert_only_when_asked() {
        for (text, integer, as_i64, as_f64) in [
            ("10", true, Some(10), Some(10.0)),
            ("+12", true, Some(12), Some(12.0)),
            (
                "-9223372036854775808",
                true,
                Some(i64::MIN),
                Some(-9_223_372_036_854_775_808.0),
            ),
            (
                "9223372036854775808",
                true,
                None,
                Some(9_223_372_036_854_775_808.0),
            ),
            ("010", true, Some(10), Some(10.0)),
            ("0x1F", true, Some(31), Some(31.0)),
            ("0o17", true, Some(15), Some(15.0)),
            (
                "0x8000000000000000",
                true,
                None,
                Some(9_223_372_036_854_775_808.0),
            ),
            (
                "0x20000000000001",
                true,
                Some(9_007_199_254_740_993),
                Some(9_007_199_254_740_992.0),
            ),
            ("1.0", false, None, Some(1.0)),
            ("5.", false, None, Some(5.0)),
            ("-.5", false, None, Some(-0.5)),
            ("1e3", false, None, Some(1000.0)),
            ("1e-400", false, None, Some(0.0)),
            ("0.1000000000000000055", false, None, Some(0.1)),
        ] {
            let number = number(text);
            assert_eq!(number.is_integer(), integer, "{text}");
            assert_eq!(number.as_i64(), as_i64, "{text}");
            assert_eq!(number.to_f64_lossy(), as_f64, "{text}");
            assert_eq!(number.as_str(), text);
        }
        assert!(number("-0.0").to_f64_lossy().unwrap().is_sign_negative());
    }

    #[test]
    fn long_integers_round_once_or_overflow() {
        assert_eq!(number(&"9".repeat(400)).to_f64_lossy(), None);
        assert_eq!(
            number(&format!("0x{}", "f".repeat(400))).to_f64_lossy(),
            None
        );
        let large = format!("0x{:0>40}{}", "1", "0".repeat(40));
        assert_eq!(number(&large).to_f64_lossy(), Some(2f64.powi(160)));
        // Halfway between two floats until the last digit is taken into account.
        let above_half = format!("0x20000000000001{}1", "0".repeat(40));
        let expected = 9_007_199_254_740_994.0 * 2f64.powi(164);
        assert_eq!(number(&above_half).to_f64_lossy(), Some(expected));
        let octal = format!("0o1{}", "0".repeat(100));
        assert_eq!(number(&octal).to_f64_lossy(), Some(2f64.powi(300)));
    }
}
