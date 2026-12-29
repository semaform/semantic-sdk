//! How many digits Snowflake's numbers have, and how far they can be from the exact result.
//!
//! Snowflake documents the digits of each result, but not what happens past 38. So each
//! operation is planned here: what its operands are cast to, so that 38 are enough.

use crate::shared::error::Bound;
pub(crate) use crate::shared::exact::MAX_DIGITS;
use crate::shared::exact::{Digits, KEPT, TooWide};

/// The most digits after the point.
pub(crate) const MAX_SCALE: u8 = 37;
/// `None` if Snowflake has no such type.
pub(crate) fn digits_of(before: u8, after: u8) -> Option<Digits> {
    Digits::new(before, after, MAX_SCALE)
}

/// How far a quotient can be off that is rounded to `scale` digits after the point.
pub(crate) fn bound_of_quotient(scale: u8) -> Option<Bound> {
    Bound::of_half_unit(scale)
}

/// The same for a product. It is not documented whether it is rounded or cut.
pub(crate) fn bound_of_product(scale: u8) -> Option<Bound> {
    Bound::of_unit(scale)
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
        let result = digits_of(before, after).ok_or(TooWide {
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
    let left = digits_of(left.before, after).ok_or(TooWide { room })?;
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
    let result = digits_of(before, after).ok_or(TooWide { room: MAX_DIGITS })?;
    Ok((x, result))
}

/// `TRUNC` to fewer digits after the point than there are.
pub(crate) fn truncated(x: Digits, digits: i8) -> Digits {
    Digits {
        before: x.before.max(1),
        after: u8::try_from(digits).unwrap_or(0).min(x.after),
    }
}

#[cfg(test)]
mod tests {
    use num_bigint::BigInt;
    use num_rational::BigRational;
    use num_traits::{Signed, Zero};
    use proptest::prelude::*;

    use super::*;
    use crate::shared::exact::testing::{exact, keep, number, operand, ten_to};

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

    fn bound(it: Bound) -> BigRational {
        exact(&BigInt::from(it.0), MAX_SCALE)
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
                    "product" => bound_of_product(plan.result.after).map_or(value.clone(), bound),
                    _ => bound_of_quotient(plan.result.after).map_or(value.clone(), bound),
                };
                for rounds in [true, name == "quotient"] {
                    let kept = keep(&value, plan.result.after, rounds);
                    prop_assert!((&kept - &value).abs() <= limit, "{} {}", name, value);
                    prop_assert!(holds(plan.result, &kept) || name == "quotient");
                }
            }
        }

    }
}
