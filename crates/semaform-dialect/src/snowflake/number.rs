//! How many digits Snowflake's numbers have, and how far they can be from the exact result.
//!
//! Snowflake documents the digits of each result, but not what happens past 38. So each
//! operation is planned here: what its operands are cast to, so that 38 are enough.

use std::fmt;

/// The most digits of a number.
pub(crate) const MAX_DIGITS: u8 = 38;
/// The most digits after the point.
pub(crate) const MAX_SCALE: u8 = 37;
/// How many digits before the point a cast has to leave, if there were more.
pub(crate) const ROOM: u8 = 15;
/// The digits after the point that products and quotients keep.
const KEPT: u8 = 12;

/// Digits before and after the point, 1 to 38 together.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Digits {
    pub(crate) before: u8,
    pub(crate) after: u8,
}

impl Digits {
    /// `None` if there is no such type.
    pub(crate) fn new(before: u8, after: u8) -> Option<Self> {
        let precision = before.checked_add(after)?;
        let exists = (1..=MAX_DIGITS).contains(&precision) && after <= MAX_SCALE;
        exists.then_some(Self { before, after })
    }

    /// `None` if there is no such type.
    pub(crate) fn of_type(precision: u8, scale: u8) -> Option<Self> {
        Self::new(precision.checked_sub(scale)?, scale)
    }

    pub(crate) fn precision(self) -> u8 {
        self.before.saturating_add(self.after)
    }

    /// With at most `room` digits before the point.
    fn within(self, room: u8) -> Result<Self, TooWide> {
        if self.before <= room {
            Ok(self)
        } else if room >= ROOM {
            Self::new(room, self.after).ok_or(TooWide { room })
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

/// What the operands of an operation are cast to, if they have other digits, and what the
/// documentation says that the result then has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Plan {
    pub(crate) left: Digits,
    pub(crate) right: Digits,
    pub(crate) result: Digits,
}

impl Plan {
    fn new(left: Digits, right: Digits, before: u8, after: u8) -> Result<Self, TooWide> {
        let result = Digits::new(before, after).ok_or(TooWide {
            room: MAX_DIGITS.saturating_sub(after),
        })?;
        Ok(Self {
            left,
            right,
            result,
        })
    }
}

/// `left + right`, and also `left - right`.
pub(crate) fn sum(left: Digits, right: Digits) -> Result<Plan, TooWide> {
    let after = left.after.max(right.after);
    let room = MAX_DIGITS.saturating_sub(1).saturating_sub(after);
    let (left, right) = (left.within(room)?, right.within(room)?);
    let before = left.before.max(right.before).saturating_add(1);
    Plan::new(left, right, before, after)
}

/// The digits after the point of `left * right`.
pub(crate) fn scale_of_product(left: Digits, right: Digits) -> u8 {
    let exact = left.after.saturating_add(right.after);
    exact.min(left.after.max(right.after).max(KEPT))
}

/// `left * right`. An operand that is a literal is `fixed`, and keeps all of its digits,
/// because casting it to less would always fail.
pub(crate) fn product(left: Digits, right: Digits, fixed: (bool, bool)) -> Result<Plan, TooWide> {
    let after = scale_of_product(left, right);
    let room = MAX_DIGITS.saturating_sub(after);
    let half = room / 2;
    let (for_left, for_right) = if left.before.saturating_add(right.before) <= room {
        (left.before, right.before)
    } else if fixed.0 || (!fixed.1 && left.before <= half) {
        (left.before, room.saturating_sub(left.before))
    } else if fixed.1 || right.before <= half {
        (room.saturating_sub(right.before), right.before)
    } else {
        (half, half)
    };
    let (left, right) = (left.within(for_left)?, right.within(for_right)?);
    let before = left.before.saturating_add(right.before);
    Plan::new(left, right, before, after)
}

/// `left / right`.
pub(crate) fn quotient(left: Digits, right: Digits) -> Result<Plan, TooWide> {
    let after = left.after.max(KEPT);
    let room = MAX_DIGITS.saturating_sub(after).saturating_sub(right.after);
    let left = left.within(room)?;
    let left = Digits::new(left.before, after).ok_or(TooWide { room })?;
    let before = left.before.saturating_add(right.after);
    Plan::new(left, right, before, after)
}

/// `left / right`, where the result is known to be a whole number and both are.
pub(crate) fn whole_quotient(left: Digits, right: Digits) -> Result<Plan, TooWide> {
    // Snowflake adds this many digits after the point, which are all zero.
    const ADDED: u8 = 6;
    let left = left.within(MAX_DIGITS.saturating_sub(ADDED))?;
    Plan::new(left, right, left.before, ADDED)
}

/// `MOD(left, right)`.
pub(crate) fn remainder(left: Digits, right: Digits) -> Result<Plan, TooWide> {
    let after = left.after.max(right.after);
    let room = MAX_DIGITS.saturating_sub(after);
    let (left, right) = (left.within(room)?, right.within(room)?);
    Plan::new(left, right, left.before.max(right.before), after)
}

/// One type for all of these. `None` if there are none.
pub(crate) fn common(all: &[Digits]) -> Option<Result<Digits, TooWide>> {
    let after = all.iter().map(|it| it.after).max()?;
    let before = all.iter().map(|it| it.before).max()?;
    let room = MAX_DIGITS.saturating_sub(after);
    let widest = Digits { before, after };
    Some(widest.within(room))
}

/// An operand, as it is cast, and the digits of the result.
pub(crate) type Narrowed = (Digits, Digits);

/// `ROUND`, `FLOOR` and `CEIL` to fewer digits after the point than there are.
pub(crate) fn rounded(x: Digits, digits: i8) -> Result<Narrowed, TooWide> {
    let after = u8::try_from(digits).unwrap_or(0);
    // 99.9 can become 100.
    let x = x.within(MAX_DIGITS.saturating_sub(1).saturating_sub(after))?;
    let least = if digits < 0 { digits.unsigned_abs() } else { 0 };
    let before = x.before.max(least).saturating_add(1);
    let result = Digits::new(before, after).ok_or(TooWide { room: MAX_DIGITS })?;
    Ok((x, result))
}

/// `TRUNC` to fewer digits after the point than there are.
pub(crate) fn truncated(x: Digits, digits: i8) -> Digits {
    Digits {
        before: x.before.max(1),
        after: u8::try_from(digits).unwrap_or(0).min(x.after),
    }
}

fn power_of_ten(exponent: u8) -> Option<u128> {
    10_u128.checked_pow(u32::from(exponent))
}

/// `value * by / over`, rounded up, for an `over` that is not zero and has at most 38
/// digits. `None` if the result is too large. The product can be larger than any integer
/// here, so this goes through the bits of `by`.
fn scaled(value: u128, by: u128, over: u128) -> Option<u128> {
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
fn write_decimal(f: &mut fmt::Formatter<'_>, digits: u128, scale: u8) -> fmt::Result {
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
    digits: u128,
    scale: u8,
}

impl Number {
    /// `None` if Snowflake has no type for it. Zeros at the end of the fraction are left
    /// out, and an exponent is carried out.
    pub(crate) fn parse(text: &str) -> Option<Self> {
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
        number.checked_digits().map(|_| number)
    }

    /// `10^exponent`.
    pub(crate) fn power_of_ten(exponent: i8) -> Option<Self> {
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
        number.checked_digits().map(|_| number)
    }

    /// A small whole number.
    pub(crate) fn whole(value: u8) -> Self {
        Self {
            digits: u128::from(value),
            scale: 0,
        }
    }

    /// Twice as much. `None` if Snowflake has no type for it.
    pub(crate) fn doubled(self) -> Option<Self> {
        let number = Self {
            digits: self.digits.checked_mul(2)?,
            ..self
        };
        number.checked_digits().map(|_| number)
    }

    pub(crate) fn is_zero(self) -> bool {
        self.digits == 0
    }

    fn checked_digits(self) -> Option<Digits> {
        let length = u8::try_from(self.digits.checked_ilog10().map_or(1, |it| it + 1)).ok()?;
        Digits::new(length.saturating_sub(self.scale), self.scale)
    }

    /// The digits that it needs.
    pub(crate) fn digits(self) -> Digits {
        // Every way to make a number checks this.
        self.checked_digits().unwrap_or(Digits {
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

/// How far a number can be from the exact result. At most 0.000001.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Bound(
    /// In units of the last digit that a number can have.
    u128,
);

impl Bound {
    const LIMIT: u128 = 10_u128.pow(MAX_SCALE as u32 - 6);

    fn new(units: u128) -> Option<Self> {
        (units <= Self::LIMIT).then_some(Self(units))
    }

    /// Of a quotient that is rounded to `scale` digits after the point.
    pub(crate) fn of_quotient(scale: u8) -> Option<Self> {
        Self::new(Self::unit(scale)?.div_ceil(2))
    }

    /// Of a product with `scale` digits after the point. It is not documented whether it is
    /// rounded or cut.
    pub(crate) fn of_product(scale: u8) -> Option<Self> {
        Self::new(Self::unit(scale)?)
    }

    fn unit(scale: u8) -> Option<u128> {
        power_of_ten(MAX_SCALE.checked_sub(scale)?)
    }

    pub(crate) fn plus(self, other: Self) -> Option<Self> {
        Self::new(self.0.checked_add(other.0)?)
    }

    /// After multiplying by an exact number.
    pub(crate) fn times(self, size: Size) -> Option<Self> {
        Self::new(match size {
            Size::Digits(it) => self.0.checked_mul(power_of_ten(it.before)?)?,
            Size::Exactly(it) => scaled(self.0, it.digits, power_of_ten(it.scale)?)?,
        })
    }

    /// After dividing by an exact number.
    pub(crate) fn over(self, size: Size) -> Option<Self> {
        Self::new(match size {
            // The smallest that is not zero has one unit in its last digit.
            Size::Digits(it) => self.0.checked_mul(power_of_ten(it.after)?)?,
            // The query ends here.
            Size::Exactly(it) if it.is_zero() => self.0,
            Size::Exactly(it) => scaled(self.0, power_of_ten(it.scale)?, it.digits)?,
        })
    }

    /// Whether this is nothing.
    pub(crate) fn is_zero(self) -> bool {
        self.0 == 0
    }
}

impl fmt::Display for Bound {
    /// Writes a decimal number, such as `0.0000000000005`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (mut digits, mut scale) = (self.0, MAX_SCALE);
        while scale > 0 && digits.is_multiple_of(10) {
            digits /= 10;
            scale -= 1;
        }
        write_decimal(f, digits, scale)
    }
}

/// How far a result can be from the exact one.
///
/// There may be more later. Treat one that you do not know like [`Error::Estimate`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[non_exhaustive]
pub enum Error {
    /// It is exact, or no number.
    None,
    /// A division or multiplication had to round.
    AtMost(Bound),
    /// It was calculated in floating point, which has about 15 digits. Errors can add up, so
    /// there is no bound.
    Floating,
    /// It comes from a function that estimates, so another warehouse gives another number.
    Estimate,
}

impl Error {
    pub(crate) fn at_most(bound: Bound) -> Self {
        if bound.is_zero() {
            Self::None
        } else {
            Self::AtMost(bound)
        }
    }
}

#[cfg(test)]
mod tests {
    use num_bigint::BigInt;
    use num_rational::BigRational;
    use num_traits::{Signed, Zero};
    use proptest::prelude::*;

    use super::*;

    /// By precision and scale.
    fn number(precision: u8, scale: u8) -> Digits {
        Digits::of_type(precision, scale).expect("a type")
    }

    type Pair = (u8, u8);
    type Expected = Option<(Pair, Pair, Pair)>;

    #[track_caller]
    fn all(plan: fn(Digits, Digits) -> Result<Plan, TooWide>, cases: &[(Pair, Pair, Expected)]) {
        for ((a, b), (c, d), expected) in cases {
            let show = |it: Digits| (it.precision(), it.after);
            let found = plan(number(*a, *b), number(*c, *d)).ok();
            let found = found.map(|it| (show(it.left), show(it.right), show(it.result)));
            assert_eq!(found, *expected, "({a}, {b}) and ({c}, {d})");
        }
    }

    #[test]
    fn sums_have_room_for_one_more_digit() {
        all(
            sum,
            &[
                ((12, 2), (5, 0), Some(((12, 2), (5, 0), (13, 2)))),
                ((38, 0), (38, 0), Some(((37, 0), (37, 0), (38, 0)))),
                ((38, 20), (38, 2), Some(((37, 20), (19, 2), (38, 20)))),
                ((38, 30), (38, 2), None),
                ((37, 30), (3, 0), Some(((37, 30), (3, 0), (38, 30)))),
                // It would leave 7 digits of 8.
                ((38, 30), (3, 0), None),
            ],
        );
    }

    #[test]
    fn products_share_the_room() {
        all(
            |l, r| product(l, r, (false, false)),
            &[
                ((12, 2), (5, 0), Some(((12, 2), (5, 0), (17, 2)))),
                ((12, 2), (38, 0), Some(((12, 2), (26, 0), (38, 2)))),
                ((38, 0), (12, 2), Some(((26, 0), (12, 2), (38, 2)))),
                ((38, 4), (38, 4), Some(((19, 4), (19, 4), (38, 8)))),
                ((38, 9), (38, 9), None),
                ((18, 9), (18, 9), Some(((18, 9), (18, 9), (30, 12)))),
                ((30, 20), (10, 5), Some(((30, 20), (10, 5), (35, 20)))),
            ],
        );
    }

    #[test]
    fn quotients_keep_twelve_digits() {
        all(
            quotient,
            &[
                ((12, 2), (38, 0), Some(((22, 12), (38, 0), (22, 12)))),
                ((38, 2), (38, 2), Some(((36, 12), (38, 2), (38, 12)))),
                ((38, 2), (15, 0), Some(((38, 12), (15, 0), (38, 12)))),
                ((20, 15), (5, 0), Some(((20, 15), (5, 0), (20, 15)))),
                ((38, 2), (38, 12), None),
            ],
        );
    }

    #[test]
    fn whole_quotients_need_less_room() {
        all(
            whole_quotient,
            &[
                ((38, 0), (38, 0), Some(((32, 0), (38, 0), (38, 6)))),
                ((5, 0), (3, 0), Some(((5, 0), (3, 0), (11, 6)))),
            ],
        );
    }

    #[test]
    fn remainders_need_no_more_digits() {
        all(
            remainder,
            &[
                ((12, 2), (1, 0), Some(((12, 2), (1, 0), (12, 2)))),
                ((38, 0), (38, 2), Some(((36, 0), (38, 2), (38, 2)))),
            ],
        );
    }

    #[test]
    fn mixed_numbers_get_one_type() {
        let of = |all: &[Pair]| {
            let all: Vec<_> = all.iter().map(|it| number(it.0, it.1)).collect();
            common(&all).map(|it| it.ok().map(|it| (it.precision(), it.after)))
        };
        assert_eq!(of(&[]), None);
        assert_eq!(of(&[(38, 0), (2, 1)]), Some(Some((38, 1))));
        assert_eq!(of(&[(12, 2), (1, 0)]), Some(Some((12, 2))));
        assert_eq!(of(&[(4, 4), (3, 0)]), Some(Some((7, 4))));
        assert_eq!(of(&[(38, 0), (30, 25)]), Some(None));
    }

    #[test]
    fn rounding_can_add_a_digit() {
        for (x, digits, expected) in [
            ((5, 3), 2, Some(((5, 3), (5, 2)))),
            ((4, 4), 0, Some(((4, 4), (1, 0)))),
            ((5, 2), -3, Some(((5, 2), (4, 0)))),
            ((38, 0), -3, Some(((37, 0), (38, 0)))),
            ((38, 2), 1, Some(((38, 2), (38, 1)))),
            ((38, 30), 29, Some(((38, 30), (38, 29)))),
            ((5, 0), -38, None),
        ] {
            let show = |it: Digits| (it.precision(), it.after);
            let found = rounded(number(x.0, x.1), digits).ok();
            let found = found.map(|it| (show(it.0), show(it.1)));
            assert_eq!(found, expected, "{x:?} to {digits}");
        }
        for (x, digits, expected) in [
            ((5, 3), 2, (4, 2)),
            ((4, 4), 0, (1, 0)),
            ((4, 4), 1, (2, 1)),
            ((38, 0), -3, (38, 0)),
        ] {
            let found = truncated(number(x.0, x.1), digits);
            assert_eq!(found, number(expected.0, expected.1), "{x:?} to {digits}");
        }
    }

    #[test]
    fn only_types_that_exist_have_digits() {
        for (precision, scale) in [(0, 0), (3, 5), (39, 0), (38, 38), (255, 255), (255, 0)] {
            assert_eq!(Digits::of_type(precision, scale), None);
        }
        assert_eq!(Digits::new(255, 255), None);
        assert_eq!(number(38, 37).before, 1);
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
            let found = Number::parse(text);
            let shown = found.map(|it| (it.to_string(), it.digits()));
            let expected =
                expected.map(|(text, digits)| (text.to_owned(), number(digits.0, digits.1)));
            assert_eq!(shown, expected, "{text}");
        }
    }

    #[test]
    fn powers_of_ten_are_numbers() {
        let show = |it| Number::power_of_ten(it).map(|it| it.to_string());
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
            let divisor = Number::parse(divisor).expect("a number");
            assert_eq!(divisor.scale_after_dividing(scale), expected, "{divisor}");
        }
    }

    #[test]
    fn bounds_follow_the_operations() {
        let show = |it: Option<Bound>| it.map(|it| it.to_string());
        let quotient = Bound::of_quotient(12).expect("a bound");
        assert_eq!(quotient.to_string(), "0.0000000000005");
        let hundred = Size::Exactly(Number::whole(100));
        assert_eq!(
            show(quotient.times(hundred)).as_deref(),
            Some("0.00000000005")
        );
        assert_eq!(
            show(quotient.over(hundred)).as_deref(),
            Some("0.000000000000005")
        );
        assert_eq!(quotient.times(Size::Digits(number(38, 2))), None);
        let more = quotient.over(Size::Digits(number(3, 2)));
        assert_eq!(show(more).as_deref(), Some("0.00000000005"));
        let both = more.and_then(|it| it.plus(quotient));
        assert_eq!(show(both).as_deref(), Some("0.0000000000505"));
        let product = Bound::of_product(12);
        assert_eq!(show(product).as_deref(), Some("0.000000000001"));
        // Half of the last unit is rounded up.
        assert_eq!(Bound::of_quotient(37), Bound::of_product(37));
        assert_eq!(show(Bound::new(Bound::LIMIT)).as_deref(), Some("0.000001"));
        assert_eq!(Bound::new(Bound::LIMIT + 1), None);
        let zero = Size::Exactly(Number::whole(0));
        assert_eq!(quotient.times(zero).map(Error::at_most), Some(Error::None));
        assert_eq!(quotient.over(zero), Some(quotient));
        // The product of both would be too large before it is divided.
        let long = Size::Exactly(Number::parse("0.500000000000001").expect("a number"));
        assert!(quotient.times(long).is_some_and(|it| it < quotient));
        assert!(quotient.over(long).is_some_and(|it| it > quotient));
        assert!(Error::None < Error::AtMost(quotient));
        assert!(Error::AtMost(quotient) < Error::Floating);
        assert!(Error::Floating < Error::Estimate);
    }

    fn ten_to(exponent: u8) -> BigInt {
        BigInt::from(10).pow(u32::from(exponent))
    }

    fn exact(units: &BigInt, scale: u8) -> BigRational {
        BigRational::new(units.clone(), ten_to(scale))
    }

    fn bound(it: Bound) -> BigRational {
        exact(&BigInt::from(it.0), MAX_SCALE)
    }

    /// Digits, and a number with them.
    fn operand() -> impl Strategy<Value = (Digits, BigInt)> {
        let digits =
            (1..=38_u8).prop_flat_map(|precision| (Just(precision), 0..=precision.min(37)));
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
    fn keep(value: &BigRational, scale: u8, rounds: bool) -> BigRational {
        let scaled = value * BigRational::from(ten_to(scale));
        let whole = if rounds {
            scaled.round()
        } else {
            scaled.trunc()
        };
        whole / BigRational::from(ten_to(scale))
    }

    fn holds(digits: Digits, value: &BigRational) -> bool {
        value.abs() < BigRational::from(ten_to(digits.before))
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(10_000))]

        #[test]
        fn plans_keep_the_documented_digits((l, a) in operand(), (r, b) in operand()) {
            let (a, b) = (exact(&a, l.after), exact(&b, r.after));
            let max = l.after.max(r.after);
            // The formulas of the documentation, for the operands as they are cast.
            let documented = |plan: &Plan, name: &str| {
                let (l, r) = (plan.left, plan.right);
                match name {
                    "sum" => (l.before.max(r.before) + 1, max),
                    "product" => (
                        l.before + r.before,
                        (l.after + r.after).min(l.after.max(r.after).max(12)),
                    ),
                    "quotient" => (l.before + r.after, l.after.max((l.after + 6).min(12))),
                    _ => (l.before.max(r.before), max),
                }
            };
            for (name, plan) in [
                ("sum", sum(l, r)),
                ("product", product(l, r, (false, false))),
                ("quotient", quotient(l, r)),
                ("remainder", remainder(l, r)),
            ] {
                let Ok(plan) = plan else { continue };
                prop_assert_eq!((plan.result.before, plan.result.after), documented(&plan, name));
                prop_assert!(plan.result.precision() <= 38);
                prop_assert!(plan.left.after >= l.after && plan.right.after == r.after);
                for (cast, given) in [(plan.left, l), (plan.right, r)] {
                    prop_assert!(cast.before >= given.before.min(15), "{} {:?}", name, plan);
                }
                if !holds(plan.left, &a) || !holds(plan.right, &b) {
                    continue;
                }
                let value = match name {
                    "sum" => &a + &b,
                    "product" => &a * &b,
                    "quotient" if b.is_zero() => continue,
                    "quotient" => &a / &b,
                    _ => continue,
                };
                let limit = match name {
                    "sum" => BigRational::zero(),
                    "product" if l.after + r.after == plan.result.after => BigRational::zero(),
                    "product" => Bound::of_product(plan.result.after).map_or(value.clone(), bound),
                    _ => Bound::of_quotient(plan.result.after).map_or(value.clone(), bound),
                };
                for rounds in [true, name == "quotient"] {
                    let kept = keep(&value, plan.result.after, rounds);
                    prop_assert!((&kept - &value).abs() <= limit, "{} {}", name, value);
                    prop_assert!(holds(plan.result, &kept) || name == "quotient");
                }
            }
        }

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
            prop_assume!(divisor.checked_digits().is_some());
            if let Some(needed) = divisor.scale_after_dividing(l.after) {
                let value = exact(&a, l.after) / exact(&BigInt::from(digits), scale);
                prop_assert_eq!(keep(&value, needed, false), value);
            }
        }

        #[test]
        fn numbers_are_read_as_written(digits in any::<u64>(), scale in 0..=18_u8, exponent in -15..15_i8) {
            let text = format!("{}e{exponent}", Number { digits: digits.into(), scale });
            let read = Number::parse(&text).expect("it has at most 38 digits");
            let value = exact(&BigInt::from(digits), scale);
            let power = BigRational::from(ten_to(exponent.unsigned_abs()));
            let value = if exponent < 0 { value / power } else { value * power };
            prop_assert_eq!(exact(&BigInt::from(read.digits), read.scale), value);
        }
    }
}
