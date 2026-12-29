//! How far a result can be from the exact one.

use std::fmt;

use super::exact::{Size, power_of_ten, scaled, write_decimal};

/// How far a number can be from the exact result. At most 0.000001.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Bound(
    /// In units of the last of [`Bound::SCALE`] digits after the point.
    pub(crate) u128,
);

impl Bound {
    pub(crate) const SCALE: u8 = 37;
    const LIMIT: u128 = 10_u128.pow(Self::SCALE as u32 - 6);

    fn new(units: u128) -> Option<Self> {
        (units <= Self::LIMIT).then_some(Self(units))
    }

    /// One in the last of `scale` digits after the point.
    pub(crate) fn of_unit(scale: u8) -> Option<Self> {
        Self::new(Self::unit(scale)?)
    }

    /// Half of that, rounded up.
    pub(crate) fn of_half_unit(scale: u8) -> Option<Self> {
        Self::new(Self::unit(scale)?.div_ceil(2))
    }

    fn unit(scale: u8) -> Option<u128> {
        // A smaller one is rounded up.
        power_of_ten(Self::SCALE.saturating_sub(scale))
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
        let (mut digits, mut scale) = (self.0, Self::SCALE);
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
    use super::super::exact::Number;
    use super::super::exact::testing::number;
    use super::*;

    #[test]
    fn bounds_follow_the_operations() {
        let show = |it: Option<Bound>| it.map(|it| it.to_string());
        let quotient = Bound::of_half_unit(12).expect("a bound");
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
        let product = Bound::of_unit(12);
        assert_eq!(show(product).as_deref(), Some("0.000000000001"));
        // Half of the last unit is rounded up.
        assert_eq!(Bound::of_half_unit(37), Bound::of_unit(37));
        assert_eq!(Bound::of_unit(38), Bound::of_unit(37));
        assert_eq!(show(Bound::new(Bound::LIMIT)).as_deref(), Some("0.000001"));
        assert_eq!(Bound::new(Bound::LIMIT + 1), None);
        let zero = Size::Exactly(Number::whole(0));
        assert_eq!(quotient.times(zero).map(Error::at_most), Some(Error::None));
        assert_eq!(quotient.over(zero), Some(quotient));
        // The product of both would be too large before it is divided.
        let long = Size::Exactly(Number::parse("0.500000000000001", 37).expect("a number"));
        assert!(quotient.times(long).is_some_and(|it| it < quotient));
        assert!(quotient.over(long).is_some_and(|it| it > quotient));
        assert!(Error::None < Error::AtMost(quotient));
        assert!(Error::AtMost(quotient) < Error::Floating);
        assert!(Error::Floating < Error::Estimate);
    }
}
