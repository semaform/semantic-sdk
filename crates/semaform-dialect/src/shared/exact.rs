//! Exact numbers, and how many digits they have.

use std::fmt;

/// The most digits of a number.
pub(crate) const MAX_DIGITS: u8 = 38;
/// How many digits before the point a cast has to leave, if there were more.
pub(crate) const ROOM: u8 = 15;
/// The digits after the point that products and quotients keep.
pub(crate) const KEPT: u8 = 12;

/// Digits before and after the point, 1 to 38 together.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct Digits {
    pub(crate) before: u8,
    pub(crate) after: u8,
}

impl Digits {
    /// `None` if there is no type with these digits, where the point can have at most
    /// `max_scale` after it.
    pub(crate) fn new(before: u8, after: u8, max_scale: u8) -> Option<Self> {
        let precision = before.checked_add(after)?;
        let exists = (1..=MAX_DIGITS).contains(&precision) && after <= max_scale;
        exists.then_some(Self { before, after })
    }

    /// The same, from the precision and scale of a type.
    pub(crate) fn of_type(precision: u8, scale: u8, max_scale: u8) -> Option<Self> {
        Self::new(precision.checked_sub(scale)?, scale, max_scale)
    }

    pub(crate) fn precision(self) -> u8 {
        self.before.saturating_add(self.after)
    }

    /// With at most `room` digits before the point.
    pub(crate) fn within(self, room: u8) -> Result<Self, TooWide> {
        if self.before <= room {
            Ok(self)
        } else if room >= ROOM {
            Self::new(room, self.after, self.after).ok_or(TooWide { room })
        } else {
            Err(TooWide { room })
        }
    }

    /// Whether every number with these digits has a place in `other`.
    pub(crate) fn fits(self, other: Self) -> bool {
        self.before <= other.before && self.after <= other.after
    }
}

/// An operation would leave too few digits before the point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TooWide {
    /// How many it could leave.
    pub(crate) room: u8,
}

pub(crate) fn power_of_ten(exponent: u8) -> Option<u128> {
    10_u128.checked_pow(u32::from(exponent))
}

/// `value * by / over`, rounded up, for an `over` that is not zero and has at most 38
/// digits. `None` if the result is too large. The product can be larger than any integer
/// here, so this goes through the bits of `by`.
pub(crate) fn scaled(value: u128, by: u128, over: u128) -> Option<u128> {
    let (each, each_rest) = (value.checked_div(over)?, value.checked_rem(over)?);
    let (mut result, mut rest) = (0_u128, 0_u128);
    for bit in (0..u128::BITS - by.leading_zeros()).rev() {
        let mut add = |more: u128, more_rest: u128| {
            result = result.checked_add(more)?;
            rest = rest.checked_add(more_rest)?;
            if rest >= over {
                rest -= over;
                result = result.checked_add(1)?;
            }
            Some((result, rest))
        };
        let (half, half_rest) = add(0, 0)?;
        add(half, half_rest)?;
        if by >> bit & 1 == 1 {
            add(each, each_rest)?;
        }
    }
    result.checked_add(u128::from(rest > 0))
}

/// Writes `digits` with a point before the last `scale` of them.
pub(crate) fn write_decimal(f: &mut fmt::Formatter<'_>, digits: u128, scale: u8) -> fmt::Result {
    let scale = usize::from(scale);
    let text = format!("{digits:0>width$}", width = scale.saturating_add(1));
    let (whole, fraction) = text.split_at(text.len().saturating_sub(scale));
    match fraction {
        "" => f.write_str(whole),
        _ => write!(f, "{whole}.{fraction}"),
    }
}

/// An exact number without a sign, written in an expression.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Number {
    pub(crate) digits: u128,
    pub(crate) scale: u8,
}

impl Number {
    /// `None` if there is no type for it, with at most `max_scale` digits after the point. Zeros
    /// at the end of the fraction are left out, and an exponent is carried out.
    pub(crate) fn parse(text: &str, max_scale: u8) -> Option<Self> {
        let (mantissa, exponent) = text.split_once(['e', 'E']).unwrap_or((text, "0"));
        let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
        let all = format!("{whole}{fraction}");
        if !all.bytes().all(|it| it.is_ascii_digit()) {
            return None;
        }
        let significant = all.trim_start_matches('0').trim_end_matches('0');
        if significant.is_empty() {
            return Some(Self {
                digits: 0,
                scale: 0,
            });
        }
        let zeros = all.len() - all.trim_end_matches('0').len();
        let exponent: i64 = exponent.parse().ok()?;
        // The power of ten of the last digit that is not zero.
        let unit = exponent
            .checked_sub(i64::try_from(fraction.len()).ok()?)?
            .checked_add(i64::try_from(zeros).ok()?)?;
        let (more, scale) = match u8::try_from(unit) {
            Ok(more) => (more, 0),
            Err(_) => (0, u8::try_from(unit.checked_neg()?).ok()?),
        };
        let digits = significant
            .parse::<u128>()
            .ok()?
            .checked_mul(power_of_ten(more)?)?;
        let number = Self { digits, scale };
        number.checked_digits(max_scale).map(|_| number)
    }

    /// `10^exponent`.
    pub(crate) fn power_of_ten(exponent: i8, max_scale: u8) -> Option<Self> {
        let size = exponent.unsigned_abs();
        let number = if exponent < 0 {
            Self {
                digits: 1,
                scale: size,
            }
        } else {
            Self {
                digits: power_of_ten(size)?,
                scale: 0,
            }
        };
        number.checked_digits(max_scale).map(|_| number)
    }

    /// A small whole number.
    pub(crate) fn whole(value: u32) -> Self {
        Self {
            digits: u128::from(value),
            scale: 0,
        }
    }

    /// Twice as much. `None` if it has too many digits.
    pub(crate) fn doubled(self) -> Option<Self> {
        let number = Self {
            digits: self.digits.checked_mul(2)?,
            ..self
        };
        number.checked_digits(self.scale).map(|_| number)
    }

    pub(crate) fn is_at_most_one(self) -> bool {
        power_of_ten(self.scale).is_none_or(|one| self.digits <= one)
    }

    pub(crate) fn is_zero(self) -> bool {
        self.digits == 0
    }

    /// Whether a type with these digits holds it. Zero needs none before the point.
    pub(crate) fn has_place_in(self, digits: Digits) -> bool {
        self.is_zero() || self.digits().fits(digits)
    }

    fn checked_digits(self, max_scale: u8) -> Option<Digits> {
        let length = u8::try_from(self.digits.checked_ilog10().map_or(1, |it| it + 1)).ok()?;
        Digits::new(length.saturating_sub(self.scale), self.scale, max_scale)
    }

    /// The digits that it needs.
    pub(crate) fn digits(self) -> Digits {
        // Every way to make a number checks this.
        self.checked_digits(self.scale).unwrap_or(Digits {
            before: MAX_DIGITS,
            after: 0,
        })
    }

    /// How many digits after the point a number with `scale` of them needs after it is
    /// divided by this one. `None` if a quotient may have to round.
    pub(crate) fn scale_after_dividing(self, scale: u8) -> Option<u8> {
        let mut rest = self.digits;
        if rest == 0 {
            return None;
        }
        let mut count = |factor: u128| {
            let mut times = 0_u8;
            while rest.is_multiple_of(factor) {
                rest /= factor;
                times = times.saturating_add(1);
            }
            times
        };
        let more = count(2).max(count(5));
        let needed = scale.saturating_add(more).saturating_sub(self.scale);
        (rest == 1 && needed <= scale.max(KEPT)).then_some(needed)
    }
}

impl fmt::Display for Number {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_decimal(f, self.digits, self.scale)
    }
}

/// What is known about the size of a number.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Size {
    Digits(Digits),
    Exactly(Number),
}

/// What tests of exact numbers need.
#[cfg(test)]
pub(crate) mod testing {
    use num_bigint::BigInt;
    use num_rational::BigRational;
    use proptest::prelude::*;

    use super::Digits;

    /// By precision and scale.
    pub(crate) fn number(precision: u8, scale: u8) -> Digits {
        Digits::of_type(precision, scale, 38).expect("a type")
    }

    pub(crate) fn ten_to(exponent: u8) -> BigInt {
        BigInt::from(10).pow(u32::from(exponent))
    }

    pub(crate) fn exact(units: &BigInt, scale: u8) -> BigRational {
        BigRational::new(units.clone(), ten_to(scale))
    }

    /// Digits, and a number with them.
    pub(crate) fn operand() -> impl Strategy<Value = (Digits, BigInt)> {
        operand_to(37)
    }

    /// The same, with at most `max_scale` digits after the point.
    pub(crate) fn operand_to(max_scale: u8) -> impl Strategy<Value = (Digits, BigInt)> {
        let digits = (1..=38_u8)
            .prop_flat_map(move |precision| (Just(precision), 0..=precision.min(max_scale)));
        (digits, any::<u128>(), any::<bool>(), 0..4_u8).prop_map(|(it, value, negative, edge)| {
            let limit = ten_to(it.0);
            let value = match edge {
                0 => &limit - 1,
                _ => BigInt::from(value) % &limit,
            };
            (number(it.0, it.1), if negative { -value } else { value })
        })
    }

    /// To `scale` digits after the point, rounded with half away from zero, or cut.
    pub(crate) fn keep(value: &BigRational, scale: u8, rounds: bool) -> BigRational {
        let scaled = value * BigRational::from(ten_to(scale));
        let whole = if rounds {
            scaled.round()
        } else {
            scaled.trunc()
        };
        whole / BigRational::from(ten_to(scale))
    }
}

#[cfg(test)]
mod tests {
    use num_bigint::BigInt;
    use num_rational::BigRational;
    use proptest::prelude::*;

    use super::testing::{exact, keep, number, operand, ten_to};
    use super::*;

    #[test]
    fn only_types_that_exist_have_digits() {
        for (precision, scale) in [(0, 0), (3, 5), (39, 0), (38, 38), (255, 255), (255, 0)] {
            assert_eq!(Digits::of_type(precision, scale, 37), None);
        }
        assert_eq!(Digits::new(255, 255, 37), None);
        assert_eq!(number(38, 37).before, 1);
        let all_after = Digits::of_type(38, 38, 38).expect("a type");
        assert_eq!((all_after.before, all_after.after), (0, 38));
    }

    #[test]
    fn numbers_are_read_exactly() {
        let nines = "9".repeat(38);
        let long = "9".repeat(39);
        for (text, expected) in [
            ("100", Some(("100", (3, 0)))),
            ("1.50", Some(("1.5", (2, 1)))),
            (".5", Some(("0.5", (1, 1)))),
            ("5.", Some(("5", (1, 0)))),
            ("0", Some(("0", (1, 0)))),
            ("0.00e99999999999999999999", Some(("0", (1, 0)))),
            ("007", Some(("7", (1, 0)))),
            ("1.5e3", Some(("1500", (4, 0)))),
            ("15e-03", Some(("0.015", (3, 3)))),
            ("1.5E+1", Some(("15", (2, 0)))),
            ("0.01", Some(("0.01", (2, 2)))),
            (&nines, Some((&nines, (38, 0)))),
            (&long, None),
            ("1e37", Some((&format!("1{}", "0".repeat(37)), (38, 0)))),
            ("1e38", None),
            ("1e-37", Some((&format!("0.{}1", "0".repeat(36)), (37, 37)))),
            ("1e-38", None),
            ("1e99999999999999999999", None),
            ("1e-9223372036854775808", None),
            ("1x", None),
        ] {
            let found = Number::parse(text, 37);
            let shown = found.map(|it| (it.to_string(), it.digits()));
            let expected =
                expected.map(|(text, digits)| (text.to_owned(), number(digits.0, digits.1)));
            assert_eq!(shown, expected, "{text}");
        }
    }

    #[test]
    fn powers_of_ten_are_numbers() {
        let show = |it| Number::power_of_ten(it, 37).map(|it| it.to_string());
        assert_eq!(show(2).as_deref(), Some("100"));
        assert_eq!(show(0).as_deref(), Some("1"));
        assert_eq!(show(-2).as_deref(), Some("0.01"));
        assert_eq!((show(38), show(-38), show(-128)), (None, None, None));
    }

    #[test]
    fn some_literals_divide_evenly() {
        for (scale, divisor, expected) in [
            (2, "100", Some(4)),
            (2, "3", None),
            (2, "8", Some(5)),
            (2, "0.5", Some(2)),
            (2, "1.2", None),
            (2, "0.01", Some(0)),
            (12, "2", None),
            (12, "0.1", Some(11)),
            (15, "1", Some(15)),
            (2, "0", None),
        ] {
            let divisor = Number::parse(divisor, 37).expect("a number");
            assert_eq!(divisor.scale_after_dividing(scale), expected, "{divisor}");
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(10_000))]

        #[test]
        fn scaling_is_exact(value in any::<u128>(), by in any::<u128>(), over in 1..10_u128.pow(38), small in 0..128_u32) {
            for (value, by) in [(value >> small, by >> (127 - small)), (value, by)] {
                let product = BigInt::from(value) * BigInt::from(by);
                let expected = (product + BigInt::from(over - 1)) / BigInt::from(over);
                prop_assert_eq!(scaled(value, by, over), u128::try_from(expected).ok());
            }
        }

        #[test]
        fn even_divisions_are_exact((l, a) in operand(), digits in 1..100_000_u128, scale in 0..5_u8) {
            let divisor = Number { digits, scale };
            prop_assume!(divisor.checked_digits(37).is_some());
            if let Some(needed) = divisor.scale_after_dividing(l.after) {
                let value = exact(&a, l.after) / exact(&BigInt::from(digits), scale);
                prop_assert_eq!(keep(&value, needed, false), value);
            }
        }

        #[test]
        fn numbers_are_read_as_written(digits in any::<u64>(), scale in 0..=18_u8, exponent in -15..15_i8) {
            let text = format!("{}e{exponent}", Number { digits: digits.into(), scale });
            let read = Number::parse(&text, 37).expect("it has at most 38 digits");
            let value = exact(&BigInt::from(digits), scale);
            let power = BigRational::from(ten_to(exponent.unsigned_abs()));
            let value = if exponent < 0 { value / power } else { value * power };
            prop_assert_eq!(exact(&BigInt::from(read.digits), read.scale), value);
        }
    }
}
